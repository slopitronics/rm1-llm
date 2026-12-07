//! Minimal HTTP/1.1 client on the LAN (plain HTTP only): a streaming POST for the model, and a
//! small GET for the Wikipedia server (C4).
//! Written on std so we control every timeout and can cancel a blocked read
//! (specs/llm-client.md LLM-11..14).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub host: String,
    pub port: u16,
    pub path: String,
}

impl Url {
    /// Parse `http://host[:port][/path]`. LLM-2: callers join paths with `join`.
    pub fn parse(s: &str) -> Result<Url, String> {
        let rest = s
            .strip_prefix("http://")
            .ok_or_else(|| format!("only http:// URLs are supported: {s}"))?;
        let (hostport, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let (host, port) = match hostport.rsplit_once(':') {
            Some((h, p)) => (h, p.parse::<u16>().map_err(|_| format!("bad port in {s}"))?),
            None => (hostport, 80),
        };
        if host.is_empty() {
            return Err(format!("no host in {s}"));
        }
        Ok(Url { host: host.to_string(), port, path: path.to_string() })
    }

    /// Append a path segment with exactly one slash between.
    pub fn join(&self, tail: &str) -> Url {
        let mut u = self.clone();
        u.path = format!("{}/{}", self.path.trim_end_matches('/'), tail.trim_start_matches('/'));
        u
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    pub connect: Duration,
    /// Until the first byte of the response body.
    pub first_byte: Duration,
    /// Max gap between bytes after that.
    pub stall: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    Connect(String),
    FirstByteTimeout,
    StallTimeout,
    /// Non-2xx status, with the start of the body.
    Status(u16, String),
    Protocol(String),
    Io(String),
    Cancelled,
    /// A 3xx answer and its `Location` (followed by `get`).
    Redirect(String),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HttpError::Connect(e) => write!(f, "Can't reach model server ({e})"),
            HttpError::FirstByteTimeout => write!(f, "Model server didn't answer in time"),
            HttpError::StallTimeout => write!(f, "Model server stopped responding"),
            HttpError::Status(code, body) => write!(f, "Server error {code}: {body}"),
            HttpError::Protocol(e) => write!(f, "Bad response from server ({e})"),
            HttpError::Io(e) => write!(f, "Connection lost ({e})"),
            HttpError::Cancelled => write!(f, "Cancelled"),
            HttpError::Redirect(to) => write!(f, "Redirected to {to}"),
        }
    }
}

/// LLM-14: lets another thread abort a request, including one blocked in `read`.
#[derive(Clone, Default)]
pub struct Cancel {
    flag: Arc<AtomicBool>,
    stream: Arc<Mutex<Option<TcpStream>>>,
}

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        if let Some(s) = self.stream.lock().unwrap().as_ref() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
    fn attach(&self, s: &TcpStream) {
        *self.stream.lock().unwrap() = s.try_clone().ok();
        if self.is_cancelled() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

/// POST `body` and call `on_bytes` with each piece of the (de-chunked) response body as it
/// arrives. `on_bytes` returns false to stop early.
pub fn post_streaming(
    url: &Url,
    headers: &[(&str, &str)],
    body: &[u8],
    t: Timeouts,
    cancel: &Cancel,
    on_bytes: impl FnMut(&[u8]) -> bool,
) -> Result<(), HttpError> {
    send(url, headers, Some(body), t, cancel, on_bytes)
}

/// GET a whole body, keeping at most `max` bytes (the rest isn't read), following up to two
/// redirects on the same server or to another `http://` URL.
pub fn get(url: &Url, t: Timeouts, cancel: &Cancel, max: usize) -> Result<Vec<u8>, HttpError> {
    let mut u = url.clone();
    for _ in 0..3 {
        let mut out = Vec::new();
        match send(&u, &[], None, t, cancel, |b| {
            out.extend_from_slice(&b[..b.len().min(max - out.len())]);
            out.len() < max
        }) {
            Ok(()) => return Ok(out),
            Err(HttpError::Redirect(to)) if to.starts_with('/') => u.path = to,
            Err(HttpError::Redirect(to)) => u = Url::parse(&to).map_err(HttpError::Protocol)?,
            Err(e) => return Err(e),
        }
    }
    Err(HttpError::Protocol("too many redirects".into()))
}

/// One request: POST (with a JSON body) or GET (without).
fn send(
    url: &Url,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    t: Timeouts,
    cancel: &Cancel,
    mut on_bytes: impl FnMut(&[u8]) -> bool,
) -> Result<(), HttpError> {
    let stream = connect(url, t.connect)?;
    cancel.attach(&stream);

    let mut req = match body {
        Some(b) => format!(
            "POST {} HTTP/1.1\r\nHost: {}:{}\r\nContent-Type: application/json\r\n\
             Accept: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n",
            url.path, url.host, url.port, b.len()
        ),
        None => format!("GET {} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\n", url.path, url.host, url.port),
    };
    let body = body.unwrap_or_default();
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    stream.set_write_timeout(Some(t.stall)).ok();
    (&stream)
        .write_all(req.as_bytes())
        .and_then(|_| (&stream).write_all(body))
        .map_err(|e| if cancel.is_cancelled() { HttpError::Cancelled } else { HttpError::Io(e.to_string()) })?;

    stream.set_read_timeout(Some(t.first_byte)).ok();
    let mut br = BodyReader { r: BufReader::with_capacity(8192, &stream), stream: &stream, first: true, t, cancel };

    // Status line + headers (still under the first-byte timeout).
    let line = br.line()?;
    let status: u16 = line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| br.fail(HttpError::Protocol(format!("bad status line {:?}", line.trim()))))?;
    let mut chunked = false;
    let mut content_length: Option<usize> = None;
    let mut location: Option<String> = None;
    loop {
        let line = br.line()?;
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
            if k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked") {
                chunked = true;
            } else if k == "content-length" {
                content_length = v.parse().ok();
            } else if k == "location" {
                location = Some(v.to_string());
            }
        }
    }

    if let (300..400, Some(to)) = (status, location) {
        return Err(HttpError::Redirect(to));
    }
    if !(200..300).contains(&status) {
        let mut snippet = Vec::new();
        let _ = br.body(chunked, content_length, &mut |b: &[u8]| {
            snippet.extend_from_slice(b);
            snippet.len() < 4096
        });
        let text = String::from_utf8_lossy(&snippet);
        let msg = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| {
                v.pointer("/error/message")
                    .or_else(|| v.pointer("/message"))
                    .and_then(|m| m.as_str().map(str::to_string))
            })
            .unwrap_or_else(|| text.trim().to_string());
        return Err(HttpError::Status(status, msg.chars().take(200).collect()));
    }
    br.body(chunked, content_length, &mut on_bytes)
}

/// Reads the response, switching from the first-byte timeout to the stall timeout once the
/// body starts, and turning errors into `Cancelled` when the request was cancelled.
struct BodyReader<'a> {
    r: BufReader<&'a TcpStream>,
    stream: &'a TcpStream,
    first: bool,
    t: Timeouts,
    cancel: &'a Cancel,
}

impl BodyReader<'_> {
    fn fail(&self, e: HttpError) -> HttpError {
        if self.cancel.is_cancelled() { HttpError::Cancelled } else { e }
    }

    fn io(&self, e: std::io::Error) -> HttpError {
        self.fail(match e.kind() {
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                if self.first { HttpError::FirstByteTimeout } else { HttpError::StallTimeout }
            }
            std::io::ErrorKind::UnexpectedEof => HttpError::Io("connection closed".into()),
            _ => HttpError::Io(e.to_string()),
        })
    }

    fn body_started(&mut self) {
        if self.first {
            self.first = false;
            self.stream.set_read_timeout(Some(self.t.stall)).ok();
        }
    }

    fn line(&mut self) -> Result<String, HttpError> {
        let mut s = String::new();
        read_line(&mut self.r, &mut s).map_err(|e| self.io(e))?;
        Ok(s)
    }

    /// Pass `n` bytes (or everything until EOF when `None`) to `sink` as they arrive.
    /// Returns Ok(false) if the sink asked to stop.
    fn exact(&mut self, n: Option<usize>, sink: &mut dyn FnMut(&[u8]) -> bool) -> Result<bool, HttpError> {
        let mut left = n;
        let mut buf = [0u8; 4096];
        loop {
            let want = left.map_or(buf.len(), |l| l.min(buf.len()));
            if want == 0 {
                return Ok(true);
            }
            let got = self.r.read(&mut buf[..want]).map_err(|e| self.io(e))?;
            if got == 0 {
                return if left.is_some() {
                    Err(self.fail(HttpError::Io("connection closed".into())))
                } else {
                    Ok(true)
                };
            }
            self.body_started();
            if let Some(l) = left.as_mut() {
                *l -= got;
            }
            if !sink(&buf[..got]) {
                return Ok(false);
            }
        }
    }

    fn body(&mut self, chunked: bool, len: Option<usize>, sink: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), HttpError> {
        if !chunked {
            return self.exact(len, sink).map(|_| ());
        }
        loop {
            let line = self.line()?;
            self.body_started();
            let size_str = line.trim().split(';').next().unwrap_or("").to_string();
            if size_str.is_empty() {
                continue; // tolerate stray blank lines
            }
            let size = usize::from_str_radix(&size_str, 16)
                .map_err(|_| self.fail(HttpError::Protocol(format!("bad chunk size {size_str:?}"))))?;
            if size == 0 {
                return Ok(());
            }
            if !self.exact(Some(size), sink)? {
                return Ok(());
            }
            self.line()?; // CRLF after chunk data
        }
    }
}

fn read_line(r: &mut impl BufRead, line: &mut String) -> std::io::Result<usize> {
    let n = r.read_line(line)?;
    if n == 0 {
        return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "connection closed"));
    }
    Ok(n)
}

fn connect(url: &Url, timeout: Duration) -> Result<TcpStream, HttpError> {
    let addrs = (url.host.as_str(), url.port)
        .to_socket_addrs()
        .map_err(|e| HttpError::Connect(e.to_string()))?;
    let mut last = String::from("no address");
    for a in addrs {
        match TcpStream::connect_timeout(&a, timeout) {
            Ok(s) => {
                s.set_nodelay(true).ok();
                return Ok(s);
            }
            Err(e) => last = e.to_string(),
        }
    }
    Err(HttpError::Connect(last))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn llm2_url_parse_and_join() {
        let u = Url::parse("http://192.168.1.5:8000/v1").unwrap();
        assert_eq!((u.host.as_str(), u.port, u.path.as_str()), ("192.168.1.5", 8000, "/v1"));
        assert_eq!(u.join("chat/completions").path, "/v1/chat/completions");
        let u2 = Url::parse("http://h:1/v1/").unwrap();
        assert_eq!(u2.join("/chat/completions").path, "/v1/chat/completions");
        assert_eq!(Url::parse("http://h").unwrap().path, "/");
        assert_eq!(Url::parse("http://h").unwrap().port, 80);
        assert!(Url::parse("https://h").is_err());
        assert!(Url::parse("http://:80/").is_err());
    }
}
