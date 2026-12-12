use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use std::time::Duration;
use tokio::{net::TcpStream, sync::mpsc, time::timeout};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};
use url::Url;

use crate::gateway::Gateway;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Size = (usize, usize);
const TIMEOUT: Duration = Duration::from_secs(30);
const META: &str = "\0HERMES_TERMINAL_META:";

pub(super) enum Command {
    Input(String),
    Resize(Size),
    Retry(Size),
}

pub(super) enum Event {
    Ready {
        shell: String,
        cwd: String,
        trimmed: bool,
    },
    Output(Vec<u8>, bool),
    Stopped(Status),
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Status {
    Connecting,
    Live,
    Disconnected,
    Exited,
    Busy,
    Denied,
    Superseded,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    terminal_id: String,
    shell: String,
    cwd: String,
    #[serde(default)]
    truncated: bool,
}

fn metadata(frame: &str, attach: Option<&str>) -> Option<Metadata> {
    let meta: Metadata = serde_json::from_str(frame.strip_prefix(META)?).ok()?;
    if meta.shell.trim().is_empty()
        || meta.terminal_id.is_empty()
        || attach.is_some_and(|id| id != meta.terminal_id)
    {
        return None;
    }
    Some(meta)
}

// A WebSocket route has no OPTIONS advertisement. The gateway checks its
// host_terminal surface policy before minting this short-lived, one-use ticket.
pub(super) async fn ticket(gateway: &Gateway) -> Option<String> {
    let reply = gateway
        .api(
            reqwest::Method::POST,
            "api/webapp/socket-ticket",
            &[("socket", "host-terminal".into())],
            None,
        )
        .await
        .ok()?;
    Some(reply["ticket"].as_str()?.trim())
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
}

fn url(mut url: Url, profile: &str, cwd: &str, size: Size, id: Option<&str>, close: bool) -> Url {
    url.set_scheme(if url.scheme() == "https" { "wss" } else { "ws" })
        .unwrap();
    url.set_query(None);
    {
        let mut query = url.query_pairs_mut();
        if !profile.is_empty() {
            query.append_pair("profile", profile);
        }
        if let Some(id) = id {
            query.append_pair("attach", id);
        } else if !cwd.is_empty() {
            query.append_pair("cwd", cwd);
        }
        if close {
            query.append_pair("action", "close");
        } else {
            query
                .append_pair("cols", &size.0.to_string())
                .append_pair("rows", &size.1.to_string());
        }
    }
    url
}

fn resize((cols, rows): Size) -> Message {
    Message::Text(format!("\x1b[RESIZE:{cols};{rows}]").into())
}

fn closed(frame: Option<tokio_tungstenite::tungstenite::protocol::CloseFrame>) -> Status {
    match frame.map(|frame| u16::from(frame.code)) {
        Some(4410) => Status::Exited,
        Some(4409) => Status::Superseded,
        Some(4401 | 4403 | 4404 | 4408) => Status::Denied,
        Some(1013) => Status::Busy,
        _ => Status::Disconnected,
    }
}

pub(super) struct Host {
    pub gateway: Gateway,
    pub profile: String,
    pub cwd: String,
}

impl Host {
    async fn dial(&self, size: Size, id: Option<&str>, close: bool) -> Option<Socket> {
        let ticket = ticket(&self.gateway).await?;
        let target = url(
            self.gateway.endpoint("api/host-terminal"),
            &self.profile,
            &self.cwd,
            size,
            id,
            close,
        );
        let mut request = target.as_str().into_client_request().ok()?;
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            format!("hermes-gateway-v1, hermes-gateway-ticket.{ticket}")
                .parse()
                .ok()?,
        );
        Some(connect_async(request).await.ok()?.0)
    }

    async fn connect(&self, size: Size, id: Option<&str>) -> Result<(Socket, Metadata), Status> {
        let mut ws = self
            .dial(size, id, false)
            .await
            .ok_or(Status::Disconnected)?;
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(text))) => {
                    let meta = metadata(&text, id).ok_or(Status::Disconnected)?;
                    return Ok((ws, meta));
                }
                Some(Ok(Message::Close(frame))) => return Err(closed(frame)),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                _ => return Err(Status::Disconnected),
            }
        }
    }

    pub async fn run(
        self,
        mut input: mpsc::UnboundedReceiver<Command>,
        events: mpsc::Sender<Event>,
    ) {
        let mut id = None;
        // Wait for actual cell dimensions before asking the gateway for a PTY.
        let Some(Command::Resize(mut size)) = input.recv().await else {
            return;
        };
        loop {
            if events.is_closed() {
                break;
            }
            let result = timeout(TIMEOUT, self.connect(size, id.as_deref())).await;
            let status = match result {
                Ok(Ok((mut ws, meta))) => {
                    let resume = id.is_some();
                    id = Some(meta.terminal_id);
                    if events
                        .send(Event::Ready {
                            shell: meta.shell,
                            cwd: meta.cwd,
                            trimmed: meta.truncated,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                    if resume {
                        // Attaching does not resize a retained PTY. A trimmed
                        // fullscreen replay may also need a real size change.
                        if meta.truncated {
                            let _ = ws.send(resize((size.0, size.1 + 1))).await;
                        }
                        let _ = ws.send(resize(size)).await;
                    }
                    tokio::select! {
                        _=events.closed()=>break,
                        status=pump(ws,&mut input,&events)=>status,
                    }
                }
                Ok(Err(status)) => status,
                Err(_) => Status::Disconnected,
            };
            if events.send(Event::Stopped(status)).await.is_err() {
                break;
            }
            if matches!(status, Status::Exited | Status::Superseded | Status::Denied) {
                return;
            }
            // Never replay queued keystrokes into a resumed session.
            loop {
                match input.recv().await {
                    Some(Command::Retry(current)) => {
                        size = current;
                        break;
                    }
                    None => break,
                    _ => {}
                }
            }
            if input.is_closed() {
                break;
            }
        }
        // Dropping a socket only detaches. Explicitly dispose the retained
        // process even if the user closed the tab during its handshake.
        if id.is_some() {
            let _ = timeout(TIMEOUT, async {
                if let Some(mut ws) = self.dial(size, id.as_deref(), true).await {
                    let _ = ws.next().await;
                }
            })
            .await;
        }
    }
}

async fn pump(
    mut ws: Socket,
    input: &mut mpsc::UnboundedReceiver<Command>,
    events: &mpsc::Sender<Event>,
) -> Status {
    // The snapshot is exactly one frame, even when it is empty. Answering
    // cursor queries from that frame would inject stale input into the PTY.
    let mut replay = true;
    loop {
        tokio::select! {
            command=input.recv()=>{
                let frame=match command {
                    Some(Command::Input(text))=>Message::Binary(text.into_bytes().into()),
                    Some(Command::Resize(size))=>resize(size),
                    Some(Command::Retry(_))=>continue,
                    None=>break,
                };
                if !matches!(timeout(TIMEOUT,ws.send(frame)).await,Ok(Ok(()))){break;}
            }
            frame=ws.next()=>{
                let bytes=match frame {
                    Some(Ok(Message::Binary(bytes)))=>bytes.to_vec(),
                    Some(Ok(Message::Text(text)))=>text.as_bytes().to_owned(),
                    Some(Ok(Message::Close(frame)))=>return closed(frame),
                    Some(Ok(_))=>continue,
                    _=>break,
                };
                if events.send(Event::Output(bytes,replay)).await.is_err(){break;}
                replay=false;
            }
        }
    }
    Status::Disconnected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_socket_and_dispose_preserve_prefix_without_credentials() {
        let base = Url::parse("https://host/hermes/api/host-terminal?token=secret").unwrap();
        let start = url(base.clone(), "dev", "/a b", (100, 30), None, false);
        assert_eq!(
            start.as_str(),
            "wss://host/hermes/api/host-terminal?profile=dev&cwd=%2Fa+b&cols=100&rows=30"
        );
        let close = url(base, "dev", "/a b", (100, 30), Some("abc"), true);
        assert_eq!(close.query(), Some("profile=dev&attach=abc&action=close"));
        assert_eq!(resize((90, 12)).to_text().unwrap(), "\x1b[RESIZE:90;12]");
    }

    #[test]
    fn require_gateway_metadata_and_correct_session_on_resume() {
        let data = format!(r#"{META}{{"terminalId":"a","cwd":"/","shell":"bash"}}"#);
        assert!(metadata(&data, Some("a")).is_some());
        assert!(metadata(&data, Some("b")).is_none());
        assert!(metadata("hello", None).is_none());
    }
}
