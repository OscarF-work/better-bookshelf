//! WebDAV storage: Nextcloud, ownCloud, Koofr, Synology, Apache, nginx and
//! many others.

use std::io::Read;
use std::net::{SocketAddr, ToSocketAddrs};
use std::time::Duration;

use quick_xml::events::Event;
use url::Url;

use super::transport::{check_rel, RemoteFile, Transport};
use crate::error::{Error, Result};
use crate::sources::http::is_cleartext_ok;

const USER_AGENT: &str = concat!("BetterBookshelf/", env!("CARGO_PKG_VERSION"));
/// Largest file we will download from the sync folder (book files included).
const MAX_GET: u64 = 512 * 1024 * 1024;

const PROPFIND_BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:getetag/><d:getlastmodified/><d:getcontentlength/><d:resourcetype/></d:prop></d:propfind>"#;

pub struct WebDavTransport {
    /// Folder that holds all of Better Bookshelf's sync files; ends with '/'.
    base: Url,
    auth: String,
    agent: ureq::Agent,
}

fn basic_auth(user: &str, pass: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let input = format!("{user}:{pass}");
    let b = input.as_bytes();
    let mut out = String::from("Basic ");
    for chunk in b.chunks(3) {
        let n = match chunk.len() {
            3 => (chunk[0] as u32) << 16 | (chunk[1] as u32) << 8 | chunk[2] as u32,
            2 => (chunk[0] as u32) << 16 | (chunk[1] as u32) << 8,
            _ => (chunk[0] as u32) << 16,
        };
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

impl WebDavTransport {
    /// `url` is the folder to sync into, for example
    /// `https://cloud.example.com/remote.php/dav/files/me/Better Bookshelf/`.
    /// Plain `http://` is only allowed to addresses on the local network,
    /// because the password goes with every request.
    pub fn new(url: &str, user: &str, password: &str) -> Result<Self> {
        let mut base = Url::parse(url.trim())
            .map_err(|_| Error::Invalid("that doesn't look like a web address".into()))?;
        let cleartext = match base.scheme() {
            "https" => false,
            "http" => true,
            _ => {
                return Err(Error::Invalid(
                    "the address must start with https://".into(),
                ))
            }
        };
        if !base.path().ends_with('/') {
            let p = format!("{}/", base.path());
            base.set_path(&p);
        }
        base.set_query(None);
        base.set_fragment(None);
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout(Duration::from_secs(10 * 60))
            .user_agent(USER_AGENT)
            .redirects(0)
            .resolver(move |netloc: &str| -> std::io::Result<Vec<SocketAddr>> {
                let addrs: Vec<SocketAddr> = netloc.to_socket_addrs()?.collect();
                if !cleartext {
                    return Ok(addrs);
                }
                let local: Vec<SocketAddr> =
                    addrs.into_iter().filter(|a| is_cleartext_ok(a.ip())).collect();
                if local.is_empty() {
                    return Err(std::io::Error::other(
                        "this server uses http://, which would send your password unprotected. Use its https:// address.",
                    ));
                }
                Ok(local)
            })
            .build();
        Ok(WebDavTransport {
            base,
            auth: basic_auth(user, password),
            agent,
        })
    }

    fn url(&self, rel: &str) -> Result<Url> {
        // Each segment is percent-encoded by `join` via the path setter.
        let mut u = self.base.clone();
        {
            let mut segs = u
                .path_segments_mut()
                .map_err(|_| Error::Invalid("bad WebDAV address".into()))?;
            segs.pop_if_empty();
            for s in rel.split('/').filter(|s| !s.is_empty()) {
                segs.push(s);
            }
        }
        Ok(u)
    }

    fn call(&self, method: &str, url: &Url) -> ureq::Request {
        self.agent
            .request_url(method, url)
            .set("Authorization", &self.auth)
    }

    /// Create each folder of `rel` that's missing, starting from the base.
    fn mkcols(&self, rel: &str) -> Result<()> {
        let mut path = String::new();
        // The base folder itself first.
        self.mkcol(&self.base.clone())?;
        for seg in rel.split('/').filter(|s| !s.is_empty()) {
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(seg);
            let mut u = self.url(&path)?;
            let p = format!("{}/", u.path());
            u.set_path(&p);
            self.mkcol(&u)?;
        }
        Ok(())
    }

    fn mkcol(&self, url: &Url) -> Result<()> {
        match self.call("MKCOL", url).call() {
            Ok(_) => Ok(()),
            // 405: already exists.
            Err(ureq::Error::Status(405, _)) => Ok(()),
            Err(e) => Err(net_err(e)),
        }
    }

    /// Check the address and login work, creating the folder if needed.
    pub fn check(&self) -> Result<()> {
        self.mkcols("")?;
        self.list("devices").map(|_| ())
    }
}

fn net_err(e: ureq::Error) -> Error {
    match e {
        ureq::Error::Status(401, _) | ureq::Error::Status(403, _) => {
            Error::Network("the server didn't accept that user name and password".into())
        }
        ureq::Error::Status(507, _) => {
            Error::Network("the storage is full".into())
        }
        ureq::Error::Status(code @ 300..=399, _) => Error::Network(format!(
            "the server redirected the request ({code}). Check the folder address; it may need a different path or https://."
        )),
        ureq::Error::Status(code, _) => Error::Network(format!("the server answered {code}")),
        ureq::Error::Transport(t) => Error::Network(t.to_string()),
    }
}

/// Pull (href, etag, is_collection) out of a PROPFIND multistatus answer.
fn parse_multistatus(xml: &str) -> Result<Vec<(String, Option<String>, bool)>> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut out = Vec::new();
    let mut href = None;
    let mut etag = None;
    let mut coll = false;
    let mut field: Option<&'static str> = None;
    loop {
        match reader.read_event()? {
            Event::Start(e) => match e.local_name().as_ref() {
                b"response" => {
                    href = None;
                    etag = None;
                    coll = false;
                }
                b"href" => field = Some("href"),
                b"getetag" => field = Some("etag"),
                b"collection" => coll = true,
                _ => {}
            },
            Event::Empty(e) => {
                if e.local_name().as_ref() == b"collection" {
                    coll = true;
                }
            }
            Event::Text(t) => {
                let s = t.unescape()?.trim().to_string();
                match field {
                    Some("href") => href = Some(s),
                    Some("etag") if !s.is_empty() => etag = Some(s),
                    _ => {}
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                b"response" => {
                    if let Some(h) = href.take() {
                        out.push((h, etag.take(), coll));
                    }
                }
                b"href" | b"getetag" => field = None,
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}

impl Transport for WebDavTransport {
    fn list(&self, dir: &str) -> Result<Vec<RemoteFile>> {
        check_rel(dir)?;
        let mut url = self.url(dir)?;
        let p = format!("{}/", url.path());
        url.set_path(&p);
        let resp = match self
            .call("PROPFIND", &url)
            .set("Depth", "1")
            .set("Content-Type", "application/xml; charset=utf-8")
            .send_string(PROPFIND_BODY)
        {
            Ok(r) => r,
            Err(ureq::Error::Status(404, _)) => return Ok(Vec::new()),
            Err(e) => return Err(net_err(e)),
        };
        let mut body = String::new();
        resp.into_reader()
            .take(16 * 1024 * 1024)
            .read_to_string(&mut body)?;
        let mut out = Vec::new();
        for (href, etag, coll) in parse_multistatus(&body)? {
            if coll {
                continue;
            }
            let path = href
                .split("://")
                .nth(1)
                .and_then(|rest| rest.find('/').map(|i| rest[i..].to_string()))
                .unwrap_or(href);
            let Some(last) = path.trim_end_matches('/').rsplit('/').next() else {
                continue;
            };
            let name = percent_decode(last);
            if name.is_empty() || name.starts_with('.') {
                continue;
            }
            out.push(RemoteFile { name, etag });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    fn get(&self, path: &str) -> Result<Vec<u8>> {
        check_rel(path)?;
        let resp = self.call("GET", &self.url(path)?).call().map_err(net_err)?;
        let mut out = Vec::new();
        resp.into_reader().take(MAX_GET + 1).read_to_end(&mut out)?;
        if out.len() as u64 > MAX_GET {
            return Err(Error::Network("that file is too large".into()));
        }
        Ok(out)
    }

    fn put(&self, path: &str, data: &[u8]) -> Result<()> {
        check_rel(path)?;
        let url = self.url(path)?;
        // WebDAV servers write a PUT completely or not at all.
        match self.call("PUT", &url).send_bytes(data) {
            Ok(_) => Ok(()),
            Err(ureq::Error::Status(404 | 409, _)) => {
                let parent = path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
                self.mkcols(parent)?;
                self.call("PUT", &url).send_bytes(data).map_err(net_err)?;
                Ok(())
            }
            Err(e) => Err(net_err(e)),
        }
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_auth_encodes() {
        assert_eq!(
            basic_auth("Aladdin", "open sesame"),
            "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
        assert_eq!(basic_auth("a", "b"), "Basic YTpi");
        assert_eq!(basic_auth("ab", "c"), "Basic YWI6Yw==");
    }

    #[test]
    fn parses_nextcloud_listing() {
        let xml = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:s="http://sabredav.org/ns">
 <d:response><d:href>/remote.php/dav/files/me/BB/devices/</d:href>
  <d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><d:getetag>"abc"</d:getetag></d:prop></d:propstat></d:response>
 <d:response><d:href>/remote.php/dav/files/me/BB/devices/a1b2.json.gz</d:href>
  <d:propstat><d:prop><d:resourcetype/><d:getetag>&quot;e1&quot;</d:getetag></d:prop></d:propstat></d:response>
 <d:response><d:href>https://x.example/remote.php/dav/files/me/BB/devices/My%20Phone.json.gz</d:href>
  <d:propstat><d:prop><d:resourcetype/></d:prop></d:propstat></d:response>
</d:multistatus>"#;
        let v = parse_multistatus(xml).unwrap();
        assert_eq!(v.len(), 3);
        assert!(v[0].2);
        assert_eq!(v[1].1.as_deref(), Some("\"e1\""));
        assert_eq!(percent_decode("My%20Phone.json.gz"), "My Phone.json.gz");
    }

    #[test]
    fn refuses_other_schemes_and_bad_paths() {
        assert!(WebDavTransport::new("ftp://x/", "a", "b").is_err());
        let t = WebDavTransport::new("https://example.com/dav", "a", "b").unwrap();
        assert_eq!(
            t.url("devices/x.json.gz").unwrap().as_str(),
            "https://example.com/dav/devices/x.json.gz"
        );
        assert!(t.get("../etc").is_err());
    }
}
