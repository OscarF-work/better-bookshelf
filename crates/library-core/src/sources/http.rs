//! Minimal HTTP client for catalogs and downloads.

use std::io::Read;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::error::{Error, Result};

const USER_AGENT: &str = concat!("BetterBookshelf/", env!("CARGO_PKG_VERSION"));
/// Catalog pages are small; refuse anything absurd.
pub const MAX_FEED_BYTES: u64 = 8 * 1024 * 1024;
/// Largest book we will download.
pub const MAX_BOOK_BYTES: u64 = 512 * 1024 * 1024;
/// Largest audiobook (or zip of one) we will download.
pub const MAX_AUDIO_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Whole-request deadlines, across all redirects, including reading the body.
const FEED_DEADLINE: Duration = Duration::from_secs(120);
const BOOK_DEADLINE: Duration = Duration::from_secs(30 * 60);
/// Largest cover thumbnail we will fetch.
pub const MAX_THUMB_BYTES: u64 = 2 * 1024 * 1024;

/// An agent whose DNS resolver drops non-public addresses unless the policy
/// allows them. The connection uses exactly the addresses that were checked,
/// so a hostname can't pass the check and then resolve somewhere else.
fn agent(policy: Policy, local_only: bool, deadline: Instant) -> Result<ureq::Agent> {
    let left = deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| Error::Network("the server took too long to answer".into()))?;
    Ok(ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout(left)
        .user_agent(USER_AGENT)
        .redirects(0)
        .resolver(move |netloc: &str| vet(netloc, policy, local_only))
        .build())
}

/// Resolve a host:port and keep only the addresses the policy allows.
/// With `local_only`, keep only local addresses (used when a login is about
/// to be sent over plain HTTP).
fn vet(netloc: &str, policy: Policy, local_only: bool) -> std::io::Result<Vec<SocketAddr>> {
    let addrs: Vec<SocketAddr> = netloc.to_socket_addrs()?.collect();
    if local_only {
        let local: Vec<SocketAddr> = addrs
            .into_iter()
            .filter(|a| is_cleartext_ok(a.ip()))
            .collect();
        if local.is_empty() {
            return Err(std::io::Error::other(CLEARTEXT_BLOCKED));
        }
        return Ok(local);
    }
    if policy.allow_private {
        return Ok(addrs);
    }
    let public: Vec<SocketAddr> = addrs
        .into_iter()
        .filter(|a| !is_private_ip(a.ip()))
        .collect();
    if public.is_empty() {
        return Err(std::io::Error::other(LOCAL_BLOCKED));
    }
    Ok(public)
}

const CLEARTEXT_BLOCKED: &str =
    "this source needs a login but uses http://. Use its https:// address.";

const LOCAL_BLOCKED: &str =
    "this link points into your local network, which this source isn't allowed to reach";

#[derive(Debug)]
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

/// Where a request may go.
#[derive(Debug, Clone, Copy)]
pub struct Policy {
    /// Allow loopback and private-network addresses. Only true when the
    /// source's own catalog address is literally on the local network.
    pub allow_private: bool,
}

/// Anything that isn't a normal public unicast address.
pub fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || v.is_multicast()
                || v.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xc0) == 64) // 100.64/10 shared
                || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0/24
                || (o[0] == 198 && (o[1] & 0xfe) == 18) // 198.18/15 benchmarking
                || o[0] >= 240 // reserved
        }
        IpAddr::V6(v) => {
            let s = v.segments();
            // Addresses that embed an IPv4 address: judge by the IPv4 part.
            if let Some(v4) = v.to_ipv4_mapped() {
                return is_private_ip(IpAddr::V4(v4));
            }
            if s[0] == 0x64 && s[1] == 0xff9b {
                // Well-known NAT64 prefix 64:ff9b::/96 embeds the IPv4 address
                // in the last 32 bits. Anything else under 64:ff9b (including
                // the local-use 64:ff9b:1::/48) is refused outright.
                if s[2..6] != [0; 4] {
                    return true;
                }
                let o = v.octets();
                return is_private_ip(IpAddr::V4([o[12], o[13], o[14], o[15]].into()));
            }
            if s[0] == 0x2002 {
                // 6to4
                let o = v.octets();
                return is_private_ip(IpAddr::V4([o[2], o[3], o[4], o[5]].into()));
            }
            if s[..6] == [0; 6] {
                // ::/96 IPv4-compatible, ::1 and ::
                return true;
            }
            v.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // unique local
                || (s[0] & 0xffc0) == 0xfe80 // link local
                || (s[0] & 0xffc0) == 0xfec0 // site local
                || (s[0] == 0x2001 && s[1] < 0x200) // Teredo, ORCHID, benchmarking
                || (s[0] == 0x2001 && s[1] == 0xdb8) // documentation
                || s[0] == 0x100 && s[1..4] == [0; 3] // discard
        }
    }
}

/// Addresses that a login may be sent to over plain HTTP: only ones that
/// certainly stay on this machine or the local network. Translation and
/// tunnelling prefixes (NAT64, 6to4, Teredo, IPv4-compatible) are refused,
/// because where they end up can't be checked.
pub fn is_cleartext_ok(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return is_cleartext_ok(IpAddr::V4(v4));
            }
            let s = v.segments();
            v.is_loopback()
                || (s[0] & 0xfe00) == 0xfc00 // unique local
                || (s[0] & 0xffc0) == 0xfe80 // link local
        }
    }
}

/// Host names that only exist on a local network.
fn local_name(d: &str) -> bool {
    let d = d.trim_end_matches('.').to_ascii_lowercase();
    d == "localhost"
        || [".localhost", ".local", ".lan", ".home.arpa", ".internal"]
            .iter()
            .any(|s| d.ends_with(s))
}

/// True when the address is written as a local-network host: a private IP
/// literal or a local-only name. No DNS lookup, so the answer can't be steered
/// by whoever controls a public domain.
pub fn is_private_literal(u: &str) -> bool {
    let Ok(u) = url::Url::parse(u) else {
        return true;
    };
    match u.host() {
        Some(url::Host::Ipv4(ip)) => is_private_ip(ip.into()),
        Some(url::Host::Ipv6(ip)) => is_private_ip(ip.into()),
        Some(url::Host::Domain(d)) => local_name(d),
        None => true,
    }
}

fn request(
    url: &str,
    auth: Option<&(String, String)>,
    accept: &str,
    policy: Policy,
    budget: Duration,
) -> Result<ureq::Response> {
    let deadline = Instant::now() + budget;
    let mut current =
        url::Url::parse(url).map_err(|e| Error::Network(format!("bad address: {e}")))?;
    let origin = current.origin();
    for _ in 0..=5 {
        if !matches!(current.scheme(), "http" | "https") {
            return Err(Error::Network(
                "only http and https addresses are allowed".into(),
            ));
        }
        if !current.username().is_empty() || current.password().is_some() {
            return Err(Error::Network(
                "addresses with a login inside them aren't allowed".into(),
            ));
        }
        let private = is_private_literal(current.as_str());
        if private && !policy.allow_private {
            return Err(Error::Network(LOCAL_BLOCKED.into()));
        }
        // Credentials only ever go to the catalog's own server, and never in
        // the clear over the internet: over plain HTTP they're sent only if
        // the address actually connected to is a local one.
        let creds = auth.filter(|_| current.origin() == origin);
        let cleartext = creds.is_some() && current.scheme() == "http";
        if cleartext && !private {
            return Err(Error::Network(CLEARTEXT_BLOCKED.into()));
        }
        let mut req = agent(policy, cleartext, deadline)?
            .get(current.as_str())
            .set("Accept", accept);
        if let Some((k, v)) = creds {
            req = req.set(k, v);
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
            Err(e) => {
                let text = e.to_string();
                for known in [LOCAL_BLOCKED, CLEARTEXT_BLOCKED] {
                    if text.contains(known) {
                        return Err(Error::Network(known.into()));
                    }
                }
                return Err(Error::Network(text));
            }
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

pub fn get_feed(url: &str, auth: Option<&(String, String)>, policy: Policy) -> Result<Response> {
    let resp = request(
        url,
        auth,
        "application/atom+xml;profile=opds-catalog, application/opds+json, application/atom+xml, application/opds-publication+json, application/opensearchdescription+xml, application/xml;q=0.9, application/json;q=0.9, */*;q=0.5",
        policy,
        FEED_DEADLINE,
    )?;
    read_limited(resp, MAX_FEED_BYTES)
}

/// Fetch an ordinary web page (for "web" sources), with the same limits as
/// a catalog page.
pub fn get_page(url: &str, auth: Option<&(String, String)>, policy: Policy) -> Result<Response> {
    let resp = request(
        url,
        auth,
        "text/html,application/xhtml+xml;q=0.9,*/*;q=0.5",
        policy,
        FEED_DEADLINE,
    )?;
    read_limited(resp, MAX_FEED_BYTES)
}

/// Fetch a small JSON document from a public address. Returns None for 404.
pub fn get_json(url: &str) -> Result<Option<Vec<u8>>> {
    match request(
        url,
        None,
        "application/json",
        Policy {
            allow_private: false,
        },
        Duration::from_secs(20),
    ) {
        Ok(resp) => Ok(Some(read_limited(resp, 2 * 1024 * 1024)?.body)),
        Err(Error::Network(m)) if m.contains("error 404") => Ok(None),
        Err(e) => Err(e),
    }
}

/// Fetch a small image. Returns (content type, bytes).
pub fn get_image(
    url: &str,
    auth: Option<&(String, String)>,
    policy: Policy,
) -> Result<(String, Vec<u8>)> {
    let resp = request(url, auth, "image/*", policy, Duration::from_secs(30))?;
    let r = read_limited(resp, MAX_THUMB_BYTES)?;
    let ct = r.content_type.to_ascii_lowercase();
    if !matches!(
        ct.as_str(),
        "image/jpeg" | "image/png" | "image/gif" | "image/webp" | "image/avif"
    ) {
        return Err(Error::Network("not an image".into()));
    }
    Ok((ct, r.body))
}

/// Does a file starting like this hold audio, or is it a zip that may? EPUBs
/// are zips too, but say so up front.
fn is_audio(head: &[u8]) -> bool {
    let epub = head.get(30..58) == Some(b"mimetypeapplication/epub+zip".as_slice());
    crate::formats::audio::audio_kind_by_magic(head).is_some()
        || (head.starts_with(b"PK\x03\x04") && !epub)
}

/// Download a file to `dest`, streaming, with a size cap.
pub fn download(
    url: &str,
    auth: Option<&(String, String)>,
    dest: &Path,
    policy: Policy,
) -> Result<Response> {
    let resp = request(url, auth, "*/*", policy, BOOK_DEADLINE)?;
    let final_url = resp.get_url().to_string();
    let content_type = resp.content_type().to_string();
    let content_disposition = resp.header("content-disposition").map(str::to_string);
    let mut file = std::fs::File::create(dest)?;
    let mut body = resp.into_reader();
    let mut head = Vec::new();
    (&mut body).take(68).read_to_end(&mut head)?;
    let limit = if is_audio(&head) {
        MAX_AUDIO_BYTES
    } else {
        MAX_BOOK_BYTES
    };
    let mut body = head.as_slice().chain(body);
    let copied = std::io::copy(&mut (&mut body).take(limit + 1), &mut file)?;
    if copied > limit {
        drop(file);
        let _ = std::fs::remove_file(dest);
        return Err(Error::Network(format!(
            "the book is larger than {} MB",
            limit >> 20
        )));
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
        let lan = Policy {
            allow_private: true,
        };
        let resp = get_feed(&format!("{a}/start"), Some(&auth), lan).unwrap();
        assert_eq!(resp.body, b"ok");
        assert!(ha
            .join()
            .unwrap()
            .to_lowercase()
            .contains("x-api-key: secret"));
        assert!(!hb.join().unwrap().to_lowercase().contains("x-api-key"));
    }

    #[test]
    fn blocks_private_hosts_and_userinfo() {
        let net = Policy {
            allow_private: false,
        };
        for u in [
            "http://127.0.0.1:9/x",
            "http://localhost:9/x",
            "http://192.168.0.2/x",
            "http://[::1]/x",
            "http://169.254.169.254/latest",
        ] {
            let e = get_feed(u, None, net).unwrap_err().to_string();
            assert!(e.contains("local network"), "{u}: {e}");
        }
        let e = get_feed("https://me:pw@example.org/", None, net)
            .unwrap_err()
            .to_string();
        assert!(e.contains("login inside"), "{e}");
        // Whatever a name resolves to is checked on the addresses actually
        // used for the connection (localhost resolves via the hosts file).
        let lan = Policy {
            allow_private: true,
        };
        assert!(vet("localhost:9", net, false).is_err());
        assert!(vet("127.0.0.1:9", net, false).is_err());
        assert!(vet("127.0.0.1:9", lan, false).is_ok());
        // Cleartext logins only to addresses that really are local.
        assert!(vet("127.0.0.1:9", lan, true).is_ok());
        assert!(vet("93.184.215.14:80", lan, true).is_err());
        for ip in [
            "64:ff9b:1::a00:1",
            "64:ff9b::a00:1",
            "2002:a00:1::1",
            "::a00:1",
            "2001::1",
        ] {
            assert!(!is_cleartext_ok(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["192.168.1.2", "::1", "fd00::1", "::ffff:10.0.0.1"] {
            assert!(is_cleartext_ok(ip.parse().unwrap()), "{ip}");
        }
        assert!(is_private_ip("64:ff9b:1::5db8:d70e".parse().unwrap()));
        assert!(!is_private_ip("64:ff9b::5db8:d70e".parse().unwrap()));
        for ip in [
            "::ffff:127.0.0.1",
            "64:ff9b::a00:1",
            "2002:c0a8:1::1",
            "fec0::1",
            "::7f00:1",
            "0.1.2.3",
            "198.18.0.1",
        ] {
            assert!(is_private_ip(ip.parse().unwrap()), "{ip}");
        }
        assert!(!is_private_ip("93.184.215.14".parse().unwrap()));
        assert!(!is_private_ip("2606:4700::1".parse().unwrap()));
        assert!(is_private_literal("http://nas.home.arpa/opds"));
        assert!(is_private_literal("http://10.1.2.3/t.jpg"));
        assert!(!is_private_literal("https://example.org/t.jpg"));
    }
}
