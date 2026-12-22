//! Streams audiobook tracks to the webview over HTTP (Linux only, where
//! WebKitGTK can't play media from the app's own URL scheme).
//!
//! It listens on 127.0.0.1 on a random port. Other programs on the computer,
//! and web pages in the reader's browser, can reach that too, so:
//! - every address holds a random token made for this run,
//! - the Host header must be ours, so a web page can't get in by pointing its
//!   own domain name at 127.0.0.1,
//! - an address names a book id and a track number, never a path.

use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A player opens a new connection for every seek; more than this at once is
/// not a player.
const MAX_CONNECTIONS: usize = 32;
const MAX_HEAD: usize = 16 * 1024;
/// Time to send the whole request.
const HEAD_DEADLINE: Duration = Duration::from_secs(5);
/// A paused player stops reading. After this it has to ask again.
const WRITE_TIMEOUT: Duration = Duration::from_secs(120);

/// Finds the file of (book id, track index).
type Resolve = dyn Fn(i64, i64) -> Option<PathBuf> + Send + Sync;

pub struct AudioServer {
    port: u16,
    token: String,
}

impl AudioServer {
    pub fn start(
        resolve: impl Fn(i64, i64) -> Option<PathBuf> + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let mut secret = [0u8; 32];
        getrandom::getrandom(&mut secret).map_err(|e| io::Error::other(e.to_string()))?;
        let token: String = secret.iter().map(|b| format!("{b:02x}")).collect();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let ctx = Arc::new(Ctx {
            host: format!("127.0.0.1:{port}"),
            token: token.clone(),
            resolve: Box::new(resolve),
        });
        std::thread::Builder::new()
            .name("audio-server".into())
            .spawn(move || accept(listener, ctx))?;
        Ok(AudioServer { port, token })
    }

    pub fn url(&self, book: i64, index: i64) -> String {
        format!(
            "http://127.0.0.1:{}/{}/{book}/{index}",
            self.port, self.token
        )
    }
}

struct Ctx {
    host: String,
    token: String,
    resolve: Box<Resolve>,
}

/// Counts a connection for as long as it is open.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// One thread per connection, so a slow one only holds up itself.
fn accept(listener: TcpListener, ctx: Arc<Ctx>) {
    let open = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            // Out of file handles, for instance: don't spin.
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        open.fetch_add(1, Ordering::AcqRel);
        let slot = Slot(open.clone());
        if open.load(Ordering::Acquire) > MAX_CONNECTIONS {
            continue;
        }
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new()
            .name("audio-stream".into())
            .spawn(move || {
                let _slot = slot;
                // Errors here mean the player went away, which it does often.
                let _ = serve(&stream, &ctx);
                let _ = stream.shutdown(Shutdown::Both);
            });
    }
}

struct Request {
    head_only: bool,
    path: String,
    host: Vec<String>,
    range: Option<String>,
}

fn serve(stream: &TcpStream, ctx: &Ctx) -> io::Result<()> {
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let head = read_head(stream)?;
    let req = match parse(&head) {
        Ok(r) => r,
        Err(status) => return refuse(stream, status),
    };
    if !matches!(req.host.as_slice(), [h] if *h == ctx.host) {
        return refuse(stream, "403 Forbidden");
    }
    let Some(path) = lookup(&req.path, ctx) else {
        return refuse(stream, "404 Not Found");
    };
    let mut file = match File::open(&path) {
        Ok(f) if f.metadata()?.is_file() => f,
        _ => return refuse(stream, "404 Not Found"),
    };
    let len = file.metadata()?.len();

    let mut w = BufWriter::with_capacity(64 * 1024, stream);
    let (status, start, count) = match req.range.as_deref().map(|r| parse_range(r, len)) {
        None | Some(Range::Whole) => ("200 OK", 0, len),
        Some(Range::Part(start, end)) => ("206 Partial Content", start, end - start + 1),
        Some(Range::Outside) => {
            write!(
                w,
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n"
            )?;
            return w.flush();
        }
    };
    write!(
        w,
        "HTTP/1.1 {status}\r\nContent-Type: {}\r\nContent-Length: {count}\r\n\
         Accept-Ranges: bytes\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nConnection: close\r\n",
        mime(&path)
    )?;
    if status.starts_with("206") {
        write!(
            w,
            "Content-Range: bytes {start}-{}/{len}\r\n",
            start + count - 1
        )?;
    }
    write!(w, "\r\n")?;
    if !req.head_only {
        file.seek(SeekFrom::Start(start))?;
        io::copy(&mut file.take(count), &mut w)?;
    }
    w.flush()
}

/// Read up to the empty line. The deadline covers all of it, so sending a
/// byte now and then doesn't keep a connection open.
fn read_head(mut stream: &TcpStream) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + HEAD_DEADLINE;
    let mut head = Vec::new();
    let mut buf = [0u8; 2048];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(io::ErrorKind::TimedOut)?;
        stream.set_read_timeout(Some(left))?;
        let n = stream.read(&mut buf)?;
        if n == 0 || head.len() + n > MAX_HEAD {
            return Err(io::ErrorKind::InvalidData.into());
        }
        head.extend_from_slice(&buf[..n]);
    }
    Ok(head)
}

fn parse(head: &[u8]) -> Result<Request, &'static str> {
    const BAD: &str = "400 Bad Request";
    let text = std::str::from_utf8(head).map_err(|_| BAD)?;
    let mut lines = text.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (method, path, version) = (first.next(), first.next(), first.next());
    if !version.is_some_and(|v| v.starts_with("HTTP/1.")) || first.next().is_some() {
        return Err(BAD);
    }
    let head_only = match method {
        Some("GET") => false,
        Some("HEAD") => true,
        _ => return Err("405 Method Not Allowed"),
    };
    let mut req = Request {
        head_only,
        path: path.unwrap_or_default().to_string(),
        host: Vec::new(),
        range: None,
    };
    let mut conditional = false;
    for line in lines.take_while(|l| !l.is_empty()) {
        let (name, value) = line.split_once(':').ok_or(BAD)?;
        let value = value.trim().to_string();
        match name.to_ascii_lowercase().as_str() {
            "host" => req.host.push(value),
            "range" => req.range = Some(value),
            "if-range" => conditional = true,
            _ => {}
        }
    }
    // We hand out no version tags, so a range that depends on one can't
    // match: the whole file is the right answer.
    if conditional {
        req.range = None;
    }
    Ok(req)
}

/// "/<token>/<book>/<index>" to the track's file.
fn lookup(path: &str, ctx: &Ctx) -> Option<PathBuf> {
    let mut parts = path.strip_prefix('/')?.split('/');
    let (token, book, index) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || !same(token, &ctx.token) {
        return None;
    }
    let digits = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| s.parse::<i64>().ok())
            .flatten()
    };
    (ctx.resolve)(digits(book)?, digits(index)?)
}

/// Compare without stopping at the first difference, which would let the
/// time taken give the token away bit by bit.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

#[derive(Debug, PartialEq)]
enum Range {
    Whole,
    /// First and last byte, both included.
    Part(u64, u64),
    Outside,
}

/// A range we don't understand, or several at once, gets the whole file, as
/// the HTTP standard allows.
fn parse_range(value: &str, len: u64) -> Range {
    let parts = value
        .strip_prefix("bytes=")
        .filter(|v| !v.contains(','))
        .and_then(|v| v.split_once('-'));
    let Some((from, to)) = parts.map(|(a, b)| (a.trim(), b.trim())) else {
        return Range::Whole;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    // A number too big for u64 is past the end of any file.
    let num = |s: &str| s.parse::<u64>().unwrap_or(u64::MAX);
    match (digits(from), digits(to)) {
        (true, _) if to.is_empty() || digits(to) => {
            let start = num(from);
            let end = if to.is_empty() { u64::MAX } else { num(to) };
            if end < start {
                Range::Whole
            } else if start >= len {
                Range::Outside
            } else {
                Range::Part(start, end.min(len - 1))
            }
        }
        // The last n bytes.
        (false, true) if from.is_empty() => match num(to) {
            n if n == 0 || len == 0 => Range::Outside,
            n => Range::Part(len.saturating_sub(n), len - 1),
        },
        _ => Range::Whole,
    }
}

fn refuse(mut stream: &TcpStream, status: &str) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
}

fn mime(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    match ext.as_deref() {
        Some("m4b" | "m4a") => "audio/mp4",
        Some("mp3") => "audio/mpeg",
        Some("ogg" | "opus") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("aac") => "audio/aac",
        Some("wav") => "audio/wav",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &[u8] = b"0123456789";

    fn server() -> (tempfile::TempDir, AudioServer) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.mp3");
        std::fs::write(&file, BODY).unwrap();
        std::fs::write(dir.path().join("empty.mp3"), "").unwrap();
        let empty = dir.path().join("empty.mp3");
        let folder = dir.path().to_path_buf();
        let s = AudioServer::start(move |book, index| match (book, index) {
            (7, 0) => Some(file.clone()),
            (7, 1) => Some(empty.clone()),
            (7, 2) => Some(folder.clone()),
            (7, 3) => Some(folder.join("gone.mp3")),
            _ => None,
        })
        .unwrap();
        (dir, s)
    }

    fn raw(port: u16, request: &str) -> (String, Vec<u8>) {
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        c.write_all(request.as_bytes()).unwrap();
        let mut out = Vec::new();
        c.read_to_end(&mut out).unwrap();
        let at = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let body = out.split_off(at + 4);
        (String::from_utf8(out).unwrap(), body)
    }

    fn send(s: &AudioServer, method: &str, url: &str, extra: &str) -> (String, Vec<u8>) {
        let path = url.split_once("127.0.0.1:").unwrap().1;
        let path = &path[path.find('/').unwrap()..];
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{extra}\r\n",
            s.port
        );
        raw(s.port, &req)
    }

    #[test]
    fn whole_file_head_and_ranges() {
        let (_d, s) = server();
        let url = s.url(7, 0);
        let (h, b) = send(&s, "GET", &url, "");
        assert!(h.starts_with("HTTP/1.1 200 OK\r\n"), "{h}");
        assert!(h.contains("Content-Type: audio/mpeg\r\n"));
        assert!(h.contains("Accept-Ranges: bytes\r\n"));
        assert!(h.contains("Content-Length: 10\r\n"));
        assert_eq!(b, BODY);

        let (h, b) = send(&s, "HEAD", &url, "Range: bytes=2-4\r\n");
        assert!(h.starts_with("HTTP/1.1 206"), "{h}");
        assert!(h.contains("Content-Length: 3\r\n") && b.is_empty());

        for (range, content_range, body) in [
            ("bytes=0-", "bytes 0-9/10", BODY),
            ("bytes=2-4", "bytes 2-4/10", b"234".as_slice()),
            ("bytes=8-99", "bytes 8-9/10", b"89".as_slice()),
            ("bytes=-3", "bytes 7-9/10", b"789".as_slice()),
            ("bytes=-99", "bytes 0-9/10", BODY),
        ] {
            let (h, b) = send(&s, "GET", &url, &format!("Range: {range}\r\n"));
            assert!(h.starts_with("HTTP/1.1 206 "), "{range}: {h}");
            assert!(h.contains(&format!("Content-Range: {content_range}\r\n")));
            assert_eq!(b, body, "{range}");
        }
        for range in ["bytes=10-", "bytes=99999999999999999999-", "bytes=-0"] {
            let (h, b) = send(&s, "GET", &url, &format!("Range: {range}\r\n"));
            assert!(h.starts_with("HTTP/1.1 416 "), "{range}: {h}");
            assert!(h.contains("Content-Range: bytes */10\r\n") && b.is_empty());
        }
        for range in [
            "bytes=5-2",
            "bytes=0-1,4-5",
            "lines=1-2",
            "bytes=x-",
            "bytes=-",
        ] {
            let (h, b) = send(&s, "GET", &url, &format!("Range: {range}\r\n"));
            assert!(h.starts_with("HTTP/1.1 200 "), "{range}: {h}");
            assert_eq!(b, BODY);
        }
        let (h, _) = send(&s, "GET", &url, "Range: bytes=1-\r\nIf-Range: \"x\"\r\n");
        assert!(h.starts_with("HTTP/1.1 200 "));
        // An empty file.
        let (h, b) = send(&s, "GET", &s.url(7, 1), "");
        assert!(h.starts_with("HTTP/1.1 200 ") && b.is_empty());
        let (h, _) = send(&s, "GET", &s.url(7, 1), "Range: bytes=0-\r\n");
        assert!(h.starts_with("HTTP/1.1 416 "));
    }

    #[test]
    fn refuses_everything_else() {
        let (_d, s) = server();
        let base = format!("http://127.0.0.1:{}", s.port);
        let good = s.url(7, 0);
        let mut wrong = s.token.clone();
        wrong.replace_range(63.., if wrong.ends_with('0') { "1" } else { "0" });
        for url in [
            s.url(8, 0),
            s.url(7, 9),
            s.url(7, 2),
            s.url(7, 3),
            format!("{base}/"),
            format!("{base}/7/0"),
            format!("{base}/{wrong}/7/0"),
            format!("{base}/{}/7", s.token),
            format!("{base}/{}/7/../../../etc/passwd", s.token),
            format!("{base}/{}/7/-0", s.token),
            format!("{base}/{}/7/+0", s.token),
            format!("{good}/"),
            format!("{good}?x"),
        ] {
            let (h, b) = send(&s, "GET", &url, "");
            assert!(h.starts_with("HTTP/1.1 404 "), "{url}: {h}");
            assert!(b.is_empty());
        }
        let (h, _) = send(&s, "POST", &good, "");
        assert!(h.starts_with("HTTP/1.1 405 "));

        let path = format!("/{}/7/0", s.token);
        for host in [
            "Host: evil.example\r\n".to_string(),
            "Host: 127.0.0.1\r\n".to_string(),
            format!("Host: evil.example:{}\r\n", s.port),
            format!("Host: 127.0.0.1:{}\r\nHost: evil.example\r\n", s.port),
            String::new(),
        ] {
            let (h, _) = raw(s.port, &format!("GET {path} HTTP/1.1\r\n{host}\r\n"));
            assert!(h.starts_with("HTTP/1.1 403 "), "{host}: {h}");
        }
        let (h, _) = raw(s.port, "nonsense\r\n\r\n");
        assert!(h.starts_with("HTTP/1.1 400 "));
    }

    #[test]
    fn stalled_clients_block_nobody() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("big.wav");
        std::fs::write(&file, vec![7u8; 24 << 20]).unwrap();
        let s = AudioServer::start(move |_, _| Some(file.clone())).unwrap();
        let mut stalled = Vec::new();
        for i in 0..8 {
            let mut c = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
            if i % 2 == 0 {
                // Asks for the file, then never reads it.
                write!(
                    c,
                    "GET /{}/1/0 HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
                    s.token, s.port
                )
                .unwrap();
            } else {
                // Never finishes asking.
                c.write_all(b"GET /").unwrap();
            }
            stalled.push(c);
        }
        std::thread::sleep(Duration::from_millis(100));
        let start = Instant::now();
        let (h, b) = send(&s, "GET", &s.url(1, 0), "Range: bytes=0-3\r\n");
        assert!(h.starts_with("HTTP/1.1 206 "));
        assert_eq!(b, [7; 4]);
        assert!(start.elapsed() < Duration::from_secs(2));

        // Full up: new connections are closed, and room comes back.
        for _ in 0..40 {
            stalled.push(TcpStream::connect(("127.0.0.1", s.port)).unwrap());
        }
        drop(stalled);
        std::thread::sleep(Duration::from_millis(300));
        let (h, _) = send(&s, "HEAD", &s.url(1, 0), "");
        assert!(h.starts_with("HTTP/1.1 200 "));
    }
}
