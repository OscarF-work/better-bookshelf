//! Minimal HTTP client for catalogs and downloads.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use crate::error::{Error, Result};

const USER_AGENT: &str = concat!("BetterBookshelf/", env!("CARGO_PKG_VERSION"));
/// Catalog pages are small; refuse anything absurd.
pub const MAX_FEED_BYTES: u64 = 8 * 1024 * 1024;
/// Largest book we will download.
pub const MAX_BOOK_BYTES: u64 = 512 * 1024 * 1024;

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .user_agent(USER_AGENT)
        .redirects(0)
        .build()
}

pub struct Response {
    pub final_url: String,
    pub content_type: String,
    pub content_disposition: Option<String>,
    pub body: Vec<u8>,
}

/// Same scheme, host and port: credentials are only sent back to the catalog's own server.
pub fn same_origin(a: &str, b: &str) -> bool {
    match (url::Url::parse(a), url::Url::parse(b)) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => false,
    }
}

fn request(url: &str, auth: Option<&(String, String)>, accept: &str) -> Result<ureq::Response> {
    let mut current =
        url::Url::parse(url).map_err(|e| Error::Network(format!("bad address: {e}")))?;
    let origin = current.origin();
    for _ in 0..=5 {
        if !matches!(current.scheme(), "http" | "https") {
            return Err(Error::Network(
                "only http and https addresses are allowed".into(),
            ));
        }
        let mut req = agent().get(current.as_str()).set("Accept", accept);
        // Credentials only ever go to the catalog's own server.
        if let Some((k, v)) = auth {
            if current.origin() == origin {
                req = req.set(k, v);
            }
        }
        match req.call() {
            Ok(r) if (300..400).contains(&r.status()) => {
                let Some(loc) = r.header("location") else {
                    return Err(Error::Network("redirect without a location".into()));
                };
                current = current
                    .join(loc)
                    .map_err(|e| Error::Network(format!("bad redirect: {e}")))?;
            }
            Ok(r) => return Ok(r),
            Err(ureq::Error::Status(401, _)) | Err(ureq::Error::Status(403, _)) => {
                return Err(Error::Network(
                    "the catalog refused access. Check the login in this source's settings.".into(),
                ))
            }
            Err(ureq::Error::Status(code, _)) => {
                return Err(Error::Network(format!(
                    "the server answered with error {code}"
                )))
            }
            Err(e) => return Err(Error::Network(e.to_string())),
        }
    }
    Err(Error::Network("too many redirects".into()))
}

fn read_limited(resp: ureq::Response, limit: u64) -> Result<Response> {
    let final_url = resp.get_url().to_string();
    let content_type = resp.content_type().to_string();
    let content_disposition = resp.header("content-disposition").map(str::to_string);
    let mut body = Vec::new();
    resp.into_reader().take(limit + 1).read_to_end(&mut body)?;
    if body.len() as u64 > limit {
        return Err(Error::Network(format!(
            "response is larger than {} MB",
            limit / 1024 / 1024
        )));
    }
    Ok(Response {
        final_url,
        content_type,
        content_disposition,
        body,
    })
}

pub fn get_feed(url: &str, auth: Option<&(String, String)>) -> Result<Response> {
    let resp = request(
        url,
        auth,
        "application/atom+xml;profile=opds-catalog, application/atom+xml, application/opensearchdescription+xml, application/xml;q=0.9, */*;q=0.5",
    )?;
    read_limited(resp, MAX_FEED_BYTES)
}

/// Download a file to `dest`, streaming, with a size cap.
pub fn download(url: &str, auth: Option<&(String, String)>, dest: &Path) -> Result<Response> {
    let resp = request(url, auth, "*/*")?;
    let final_url = resp.get_url().to_string();
    let content_type = resp.content_type().to_string();
    let content_disposition = resp.header("content-disposition").map(str::to_string);
    let mut file = std::fs::File::create(dest)?;
    let copied = std::io::copy(&mut resp.into_reader().take(MAX_BOOK_BYTES + 1), &mut file)?;
    if copied > MAX_BOOK_BYTES {
        drop(file);
        let _ = std::fs::remove_file(dest);
        return Err(Error::Network("the book is larger than 512 MB".into()));
    }
    Ok(Response {
        final_url,
        content_type,
        content_disposition,
        body: Vec::new(),
    })
}

/// File name from a Content-Disposition header, if any.
pub fn disposition_filename(h: &str) -> Option<String> {
    for part in h.split(';').map(str::trim) {
        if let Some(v) = part.strip_prefix("filename*=") {
            let v = v.rsplit("''").next().unwrap_or(v);
            let decoded: String = url::form_urlencoded::parse(format!("x={v}").as_bytes())
                .next()
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default();
            if !decoded.is_empty() {
                return Some(decoded);
            }
        }
    }
    for part in h.split(';').map(str::trim) {
        if let Some(v) = part.strip_prefix("filename=") {
            let v = v.trim_matches('"');
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins() {
        assert!(same_origin("https://a.org/x", "https://a.org/y?z"));
        assert!(!same_origin("https://a.org/x", "https://b.org/x"));
        assert!(!same_origin("https://a.org/x", "http://a.org/x"));
    }

    #[test]
    fn dispositions() {
        assert_eq!(
            disposition_filename(r#"attachment; filename="a b.epub""#).as_deref(),
            Some("a b.epub")
        );
        assert_eq!(
            disposition_filename("attachment; filename*=UTF-8''caf%C3%A9.epub").as_deref(),
            Some("café.epub")
        );
    }

    /// Serve one canned response, returning the raw request it received.
    fn one_shot(reply: String) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{BufRead, BufReader, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut r = BufReader::new(c.try_clone().unwrap());
            let mut req = String::new();
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                req.push_str(&line);
            }
            c.write_all(reply.as_bytes()).unwrap();
            req
        });
        (addr, h)
    }

    #[test]
    fn redirect_to_other_server_drops_credentials() {
        let (b, hb) =
            one_shot("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".into());
        let (a, ha) = one_shot(format!(
            "HTTP/1.1 302 Found\r\nLocation: {b}/feed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ));
        let auth = ("X-Api-Key".to_string(), "secret".to_string());
        let resp = get_feed(&format!("{a}/start"), Some(&auth)).unwrap();
        assert_eq!(resp.body, b"ok");
        assert!(ha
            .join()
            .unwrap()
            .to_lowercase()
            .contains("x-api-key: secret"));
        assert!(!hb.join().unwrap().to_lowercase().contains("x-api-key"));
    }
}
