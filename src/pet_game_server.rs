//! A pet game in the default browser, for systems without a web view Lite
//! can embed (Linux, or Windows without WebView2). A tiny HTTP server on
//! 127.0.0.1 serves the page with its bridge under a random path; the page
//! posts its messages back and long-polls for replies. Only std.

use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Messages the page sent (JSON text), drained by the UI.
pub type Inbox = Arc<Mutex<VecDeque<String>>>;

struct Shared {
    page: String,
    token: String,
    inbox: Inbox,
    outbox: Mutex<VecDeque<String>>,
    ready: Condvar,
    stop: AtomicBool,
    /// Last time the page polled: a closed tab stops polling.
    seen: Mutex<Instant>,
}

pub struct Server {
    shared: Arc<Shared>,
    port: u16,
    pub url: String,
}

impl Server {
    /// Serve `page` (with its bridge already inlined by the caller once the
    /// base address is known).
    pub fn start(page: impl FnOnce(&str) -> String, inbox: Inbox) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let token = uuid::Uuid::new_v4().simple().to_string();
        let base = format!("http://127.0.0.1:{port}/{token}");
        let shared = Arc::new(Shared {
            page: page(&base),
            token,
            inbox,
            outbox: Mutex::new(VecDeque::new()),
            ready: Condvar::new(),
            stop: AtomicBool::new(false),
            seen: Mutex::new(Instant::now()),
        });
        let accept = shared.clone();
        std::thread::Builder::new().name("pet-game-http".into()).spawn(move || {
            for stream in listener.incoming() {
                if accept.stop.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let shared = accept.clone();
                let _ = std::thread::Builder::new().name("pet-game-conn".into()).spawn(move || serve(stream, &shared));
            }
        })?;
        Ok(Self { shared, port, url: format!("{base}/") })
    }

    /// Send a message to the page (delivered on its next poll).
    pub fn send(&self, message: String) {
        self.shared.outbox.lock().map(|mut outbox| outbox.push_back(message)).ok();
        self.shared.ready.notify_all();
    }

    /// The tab hasn't polled for a while: it was closed.
    pub fn abandoned(&self) -> bool {
        self.shared.seen.lock().map(|seen| seen.elapsed() > Duration::from_secs(45)).unwrap_or(true)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.ready.notify_all();
        // Wake the accept loop so it sees the stop flag.
        let _ = TcpStream::connect_timeout(&([127, 0, 0, 1], self.port).into(), Duration::from_millis(200));
    }
}

fn serve(stream: TcpStream, shared: &Shared) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut reader = BufReader::new(&stream);
    let mut request = String::new();
    if reader.read_line(&mut request).is_err() {
        return;
    }
    let mut parts = request.split_whitespace();
    let (method, path) = (parts.next().unwrap_or_default().to_owned(), parts.next().unwrap_or_default().to_owned());
    let mut length = 0usize;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    let prefix = format!("/{}", shared.token);
    let Some(route) = path.strip_prefix(&prefix) else {
        return respond(&stream, "404 Not Found", "text/plain", b"not found");
    };
    match (method.as_str(), route) {
        ("GET", "/" | "" | "/index.html") => respond(&stream, "200 OK", "text/html; charset=utf-8", shared.page.as_bytes()),
        ("POST", "/ipc") if length <= 64 * 1024 => {
            let mut body = vec![0; length];
            if reader.read_exact(&mut body).is_ok()
                && let Ok(text) = String::from_utf8(body)
            {
                shared.inbox.lock().map(|mut inbox| inbox.push_back(text)).ok();
            }
            respond(&stream, "204 No Content", "text/plain", b"");
        }
        ("GET", "/poll") => {
            shared.seen.lock().map(|mut seen| *seen = Instant::now()).ok();
            let Ok(mut outbox) = shared.outbox.lock() else { return };
            let deadline = Instant::now() + Duration::from_secs(20);
            while outbox.is_empty() && !shared.stop.load(Ordering::Relaxed) {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                match shared.ready.wait_timeout(outbox, left) {
                    Ok((guard, _)) => outbox = guard,
                    Err(_) => return,
                }
            }
            let list: Vec<serde_json::Value> = outbox.drain(..).filter_map(|text| serde_json::from_str(&text).ok()).collect();
            drop(outbox);
            shared.seen.lock().map(|mut seen| *seen = Instant::now()).ok();
            respond(&stream, "200 OK", "application/json", serde_json::Value::from(list).to_string().as_bytes());
        }
        _ => respond(&stream, "404 Not Found", "text/plain", b"not found"),
    }
}

fn respond(mut stream: &TcpStream, status: &str, kind: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nContent-Security-Policy: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len(),
        crate::pet_games::CSP
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}
