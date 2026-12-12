//! Xvnc speaks RFB 3.8 with None security behind the gateway's ticketed
//! bridge. A binary WebSocket message is an arbitrary slice of that stream.
use anyhow::{Result, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use gpui::RenderImage;
use image::{Frame, RgbaImage};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::mpsc,
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream, connect_async,
    tungstenite::{Bytes, Message, protocol::CloseFrame, protocol::frame::coding::CloseCode},
};
use url::Url;

const TIMEOUT: Duration = Duration::from_secs(30);
const VERSION: &[u8; 12] = b"RFB 003.008\n";
const RAW: i32 = 0;
const COPY_RECT: i32 = 1;
const DESKTOP_SIZE: i32 = -223;

pub(super) enum Input {
    Key(u32, bool),
    Pointer(u16, u16, u8),
}

impl Input {
    fn bytes(self) -> Vec<u8> {
        match self {
            Self::Key(symbol, down) => {
                let [a, b, c, d] = symbol.to_be_bytes();
                vec![4, down.into(), 0, 0, a, b, c, d]
            }
            Self::Pointer(x, y, mask) => {
                let [a, b] = x.to_be_bytes();
                let [c, d] = y.to_be_bytes();
                vec![5, mask, a, b, c, d]
            }
        }
    }
}

pub(super) fn display_url(mut endpoint: Url, ticket: &str) -> Option<Url> {
    let scheme = match endpoint.scheme() {
        "https" => "wss",
        "http" => "ws",
        _ => return None,
    };
    endpoint.set_scheme(scheme).ok()?;
    endpoint.set_query(None);
    endpoint
        .query_pairs_mut()
        .append_pair("display_ticket", ticket);
    Some(endpoint)
}

// Dropping the pane cancels even a pending dial or a read on an idle desktop.
// Never surface transport errors containing the ticket URL.
pub(super) async fn run(
    url: Url,
    input: mpsc::Receiver<Input>,
    frames: mpsc::Sender<Arc<RenderImage>>,
) -> Option<u16> {
    let dial = timeout(TIMEOUT, connect_async(url.as_str()));
    let mut socket = tokio::select! {
        result = dial => match result {
            Ok(Ok((socket, _))) => socket,
            _ => return None,
        },
        _ = frames.closed() => return None,
    };
    let mut client = Client {
        socket: &mut socket,
        input,
        chunk: Bytes::new(),
        close_code: None,
    };
    tokio::select! {
        _ = frames.closed() => {}
        _ = client.stream(&frames) => {}
    }
    let code = client.close_code;
    if code.is_some() {
        // tungstenite queued the reply when we read the peer's close.
        let _ = timeout(Duration::from_secs(1), socket.flush()).await;
    } else {
        let close = CloseFrame {
            code: CloseCode::Normal,
            reason: Default::default(),
        };
        let _ = timeout(Duration::from_secs(1), socket.close(Some(close))).await;
    }
    code
}

struct Client<'a, T> {
    socket: &'a mut WebSocketStream<T>,
    input: mpsc::Receiver<Input>,
    chunk: Bytes,
    close_code: Option<u16>,
}

impl<T: AsyncRead + AsyncWrite + Unpin> Client<'_, T> {
    async fn send(&mut self, data: Vec<u8>) -> Result<()> {
        self.socket.send(Message::Binary(data.into())).await?;
        Ok(())
    }

    async fn read_into(&mut self, mut dest: &mut [u8]) -> Result<()> {
        while !dest.is_empty() {
            if self.chunk.is_empty() {
                tokio::select! {
                    input = self.input.recv() => match input {
                        Some(input) => self.send(input.bytes()).await?,
                        None => bail!("viewer closed"),
                    },
                    msg = self.socket.next() => match msg {
                        Some(Ok(Message::Binary(bytes))) => self.chunk = bytes,
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => self.socket.flush().await?,
                        Some(Ok(Message::Close(frame))) => {
                            self.close_code = frame.map(|frame| frame.code.into());
                            bail!("display stream closed");
                        }
                        _ => bail!("display stream ended"),
                    }
                }
                continue;
            }
            let n = dest.len().min(self.chunk.len());
            dest[..n].copy_from_slice(&self.chunk.split_to(n));
            dest = &mut dest[n..];
        }
        Ok(())
    }

    async fn read<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut bytes = [0; N];
        self.read_into(&mut bytes).await?;
        Ok(bytes)
    }

    async fn discard(&mut self, len: u32) -> Result<()> {
        ensure!(len <= 1024 * 1024, "oversized RFB metadata");
        self.read_into(&mut vec![0; len as usize]).await
    }

    async fn handshake(&mut self) -> Result<RgbaImage> {
        ensure!(
            &self.read::<12>().await? == VERSION,
            "unsupported RFB version"
        );
        self.send(VERSION.to_vec()).await?;
        let [n] = self.read().await?;
        let mut types = vec![0; n as usize];
        self.read_into(&mut types).await?;
        ensure!(types.contains(&1), "unsupported RFB security");
        self.send(vec![1]).await?;
        ensure!(self.read::<4>().await? == [0; 4], "RFB security failed");
        self.send(vec![1]).await?; // shared ClientInit
        let width = u16::from_be_bytes(self.read().await?);
        let height = u16::from_be_bytes(self.read().await?);
        self.read::<16>().await?; // server pixel format, overridden below
        let name = u32::from_be_bytes(self.read().await?);
        self.discard(name).await?;
        let image = framebuffer(width, height)?;

        // Little-endian BGRX. GPUI expects BGRA, so only alpha needs fixing.
        self.send(vec![
            0, 0, 0, 0, 32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0,
        ])
        .await?;
        let mut encodings = vec![2, 0, 0, 3];
        for encoding in [COPY_RECT, RAW, DESKTOP_SIZE] {
            encodings.extend(encoding.to_be_bytes());
        }
        self.send(encodings).await?;
        Ok(image)
    }

    async fn request(&mut self, image: &RgbaImage, incremental: bool) -> Result<()> {
        let mut request = vec![3, incremental.into(), 0, 0, 0, 0];
        request.extend((image.width() as u16).to_be_bytes());
        request.extend((image.height() as u16).to_be_bytes());
        self.send(request).await
    }

    async fn stream(&mut self, frames: &mpsc::Sender<Arc<RenderImage>>) -> Result<()> {
        let mut image = timeout(TIMEOUT, self.handshake()).await??;
        self.request(&image, false).await?;
        let mut first = true;
        loop {
            let resized = if first {
                timeout(TIMEOUT, self.update(&mut image)).await??
            } else {
                self.update(&mut image).await?
            };
            if !resized {
                // Keep just one pending frame, regardless of renderer speed.
                let slot = frames.reserve().await?;
                slot.send(Arc::new(RenderImage::new([Frame::new(image.clone())])));
                first = false;
            }
            self.request(&image, !resized).await?;
        }
    }

    async fn update(&mut self, image: &mut RgbaImage) -> Result<bool> {
        loop {
            match self.read::<1>().await?[0] {
                0 => break,
                1 => {
                    let [_, _, _, hi, lo] = self.read().await?;
                    self.discard(u16::from_be_bytes([hi, lo]) as u32 * 6)
                        .await?;
                }
                2 => continue, // Bell
                3 => {
                    self.read::<3>().await?;
                    let len = u32::from_be_bytes(self.read().await?);
                    self.discard(len).await?; // ServerCutText never changes the local clipboard
                }
                _ => bail!("unknown RFB message"),
            }
        }
        let [_, hi, lo] = self.read().await?;
        let count = u16::from_be_bytes([hi, lo]);
        for i in 0..count {
            let x = u16::from_be_bytes(self.read().await?) as usize;
            let y = u16::from_be_bytes(self.read().await?) as usize;
            let width = u16::from_be_bytes(self.read().await?);
            let height = u16::from_be_bytes(self.read().await?);
            let encoding = i32::from_be_bytes(self.read().await?);
            if encoding == DESKTOP_SIZE {
                ensure!(i + 1 == count, "misplaced DesktopSize");
                *image = framebuffer(width, height)?;
                return Ok(true);
            }
            let (w, h) = (width as usize, height as usize);
            let stride = image.width() as usize;
            let rows = image.height() as usize;
            ensure!(
                w > 0 && h > 0 && x + w <= stride && y + h <= rows,
                "invalid RFB rectangle"
            );
            let pixels: &mut [u8] = image.as_mut();
            match encoding {
                RAW => {
                    for row in y..y + h {
                        let start = (row * stride + x) * 4;
                        let line = &mut pixels[start..start + w * 4];
                        self.read_into(line).await?;
                        for alpha in line.iter_mut().skip(3).step_by(4) {
                            *alpha = 255;
                        }
                    }
                }
                COPY_RECT => {
                    let sx = u16::from_be_bytes(self.read().await?) as usize;
                    let sy = u16::from_be_bytes(self.read().await?) as usize;
                    ensure!(
                        sx + w <= stride && sy + h <= rows,
                        "invalid CopyRect source"
                    );
                    // Like memmove, copy bottom-up when moving down across the source.
                    for line in 0..h {
                        let row = if y > sy { h - 1 - line } else { line };
                        let from = ((sy + row) * stride + sx) * 4;
                        pixels.copy_within(from..from + w * 4, ((y + row) * stride + x) * 4);
                    }
                }
                _ => bail!("unsupported RFB encoding"),
            }
        }
        Ok(false)
    }
}

fn framebuffer(width: u16, height: u16) -> Result<RgbaImage> {
    ensure!(
        width > 0
            && height > 0
            && width <= 8192
            && height <= 8192
            && u32::from(width) * u32::from(height) <= 16 * 1024 * 1024,
        "invalid framebuffer size"
    );
    Ok(RgbaImage::new(width.into(), height.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{DuplexStream, duplex};
    use tokio_tungstenite::tungstenite::protocol::Role;

    #[test]
    fn sibling_route_keeps_gateway_prefix_and_only_the_encoded_ticket() {
        let endpoint = Url::parse("https://gateway.test/base/api/display/ws?old=value").unwrap();
        let url = display_url(endpoint, "a+b&c").unwrap();
        assert_eq!(
            url.as_str(),
            "wss://gateway.test/base/api/display/ws?display_ticket=a%2Bb%26c"
        );
    }

    #[test]
    fn input_is_network_order() {
        assert_eq!(Input::Pointer(300, 512, 5).bytes(), [5, 5, 1, 44, 2, 0]);
        assert_eq!(
            Input::Key(0xff0d, true).bytes(),
            [4, 1, 0, 0, 0, 0, 255, 13]
        );
        assert_eq!(
            Input::Key(0x01004e2d, false).bytes(),
            [4, 0, 0, 0, 1, 0, 78, 45]
        );
    }

    async fn sockets() -> (WebSocketStream<DuplexStream>, WebSocketStream<DuplexStream>) {
        let (client, server) = duplex(4096);
        (
            WebSocketStream::from_raw_socket(client, Role::Client, None).await,
            WebSocketStream::from_raw_socket(server, Role::Server, None).await,
        )
    }

    #[tokio::test]
    async fn preserves_control_taken_code_even_during_handshake() {
        let (mut socket, mut server) = sockets().await;
        let (_tx, input) = mpsc::channel(1);
        let mut client = Client {
            socket: &mut socket,
            input,
            chunk: Bytes::new(),
            close_code: None,
        };
        server
            .close(Some(CloseFrame {
                code: 4000.into(),
                reason: "control-taken".into(),
            }))
            .await
            .unwrap();
        assert!(client.handshake().await.is_err());
        assert_eq!(client.close_code, Some(4000));
    }

    #[tokio::test]
    async fn fragmented_handshake_and_overlapping_copy() {
        let (mut socket, mut server) = sockets().await;
        let (_tx, input) = mpsc::channel(1);
        let mut client = Client {
            socket: &mut socket,
            input,
            chunk: Bytes::new(),
            close_code: None,
        };
        let mut wire = VERSION.to_vec();
        wire.extend([2, 2, 1, 0, 0, 0, 0]); // security list and success
        wire.extend([0, 1, 0, 3]); // 1 x 3
        wire.extend([0; 16]);
        wire.extend([0, 0, 0, 1, b'x']);
        wire.extend([2, 3, 0, 0, 0, 0, 0, 0, 1, b'a']); // bell, clipboard
        wire.extend([0, 0, 0, 2]);
        wire.extend([0, 0, 0, 0, 0, 1, 0, 3, 0, 0, 0, 0]); // Raw
        wire.extend([1, 2, 3, 0, 4, 5, 6, 0, 7, 8, 9, 0]);
        wire.extend([0, 0, 0, 1, 0, 1, 0, 2, 0, 0, 0, 1]); // CopyRect down one row
        wire.extend([0, 0, 0, 0]);
        for chunk in wire.chunks(5) {
            server
                .send(Message::Binary(chunk.to_vec().into()))
                .await
                .unwrap();
        }

        let mut image = client.handshake().await.unwrap();
        client.request(&image, false).await.unwrap();
        assert!(!client.update(&mut image).await.unwrap());
        assert_eq!(
            image.as_raw().as_slice(),
            &[1, 2, 3, 255, 1, 2, 3, 255, 4, 5, 6, 255]
        );
        client.request(&image, true).await.unwrap();
        for expected in [
            VERSION.to_vec(),
            vec![1],
            vec![1],
            vec![
                0, 0, 0, 0, 32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0,
            ],
            vec![2, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0, 0, 255, 255, 255, 33],
            vec![3, 0, 0, 0, 0, 0, 0, 1, 0, 3],
            vec![3, 1, 0, 0, 0, 0, 0, 1, 0, 3],
        ] {
            assert_eq!(
                server.next().await.unwrap().unwrap(),
                Message::Binary(expected.into())
            );
        }
    }

    #[tokio::test]
    async fn resize_and_untrusted_rectangles() {
        assert!(framebuffer(0, 1).is_err());
        assert!(framebuffer(u16::MAX, u16::MAX).is_err());
        let (mut socket, _server) = sockets().await;
        let (_tx, input) = mpsc::channel(1);
        let mut image = framebuffer(2, 2).unwrap();
        let mut client = Client {
            socket: &mut socket,
            input,
            close_code: None,
            chunk: Bytes::from_static(&[0, 0, 0, 1, 0, 0, 0, 0, 0, 3, 0, 4, 255, 255, 255, 33]),
        };
        assert!(client.update(&mut image).await.unwrap());
        assert_eq!(image.dimensions(), (3, 4));
        client.chunk = Bytes::from_static(&[0, 0, 0, 1, 0, 2, 0, 0, 0, 2, 0, 1, 0, 0, 0, 0]);
        assert!(client.update(&mut image).await.is_err()); // destination spills
        client.chunk =
            Bytes::from_static(&[0, 0, 0, 1, 0, 0, 0, 0, 0, 2, 0, 1, 0, 0, 0, 1, 0, 2, 0, 0]);
        assert!(client.update(&mut image).await.is_err()); // source spills
    }
}
