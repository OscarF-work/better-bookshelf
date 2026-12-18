//! Google Drive storage, in the app's hidden "app data" folder (scope
//! `drive.appdata`): only Better Bookshelf can see these files, and Google
//! classes that permission as non-sensitive, so the app needs only basic
//! verification. Files count against the reader's Drive storage.
//!
//! Sign-in uses OAuth with PKCE and a loopback redirect
//! (`http://127.0.0.1:<port>`), Google's recommended flow for installed
//! apps. The app's client id (and the "Desktop app" client secret, which
//! Google says isn't treated as secret for installed apps) are compiled in
//! from `BB_GOOGLE_CLIENT_ID` and `BB_GOOGLE_CLIENT_SECRET`; without them the
//! Google Drive option isn't offered.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::transport::{check_rel, RemoteFile, Transport};
use crate::error::{Error, Result};

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const API: &str = "https://www.googleapis.com/drive/v3";
const UPLOAD: &str = "https://www.googleapis.com/upload/drive/v3";
pub const SCOPE: &str = "https://www.googleapis.com/auth/drive.appdata";
/// Drive allows two folders with the same name, so two devices creating
/// `devices/` at once could each make one and never see the other's files.
/// The app data folder is kept flat instead: `devices/x` is stored as
/// `devices__x`.
const SEP: &str = "__";

fn flat(path: &str) -> String {
    path.replace('/', SEP)
}
const USER_AGENT: &str = concat!("BetterBookshelf/", env!("CARGO_PKG_VERSION"));
const MAX_GET: u64 = 512 * 1024 * 1024;

/// The app's OAuth client, if this build has one.
#[derive(Debug, Clone)]
pub struct Client {
    pub id: String,
    pub secret: String,
}

impl Client {
    pub fn built_in() -> Option<Client> {
        let id = option_env!("BB_GOOGLE_CLIENT_ID")?.trim();
        if id.is_empty() {
            return None;
        }
        Some(Client {
            id: id.to_string(),
            secret: option_env!("BB_GOOGLE_CLIENT_SECRET")
                .unwrap_or("")
                .trim()
                .to_string(),
        })
    }
}

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn random(n: usize) -> Result<String> {
    let mut buf = vec![0u8; n];
    getrandom::getrandom(&mut buf).map_err(|e| Error::Invalid(e.to_string()))?;
    Ok(b64url(&buf))
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout(Duration::from_secs(10 * 60))
        .user_agent(USER_AGENT)
        .build()
}

fn net_err(e: ureq::Error) -> Error {
    match e {
        ureq::Error::Status(code, r) => {
            let body = r.into_string().unwrap_or_default();
            let msg = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| {
                    v.pointer("/error/message")
                        .or_else(|| v.get("error_description"))
                        .or_else(|| v.get("error"))
                        .and_then(Value::as_str)
                        .map(String::from)
                })
                .unwrap_or_default();
            match code {
                400 if msg.contains("invalid_grant") || body.contains("invalid_grant") => {
                    Error::Network("Google sign-in expired. Connect Google Drive again.".into())
                }
                401 => Error::Network("Google sign-in expired. Connect Google Drive again.".into()),
                403 if body.contains("storageQuotaExceeded") => {
                    Error::Network("your Google storage is full".into())
                }
                _ => Error::Network(format!("Google Drive answered {code} {msg}")),
            }
        }
        ureq::Error::Transport(t) => Error::Network(t.to_string()),
    }
}

fn json(resp: ureq::Response) -> Result<Value> {
    let mut s = String::new();
    resp.into_reader()
        .take(16 * 1024 * 1024)
        .read_to_string(&mut s)?;
    serde_json::from_str(&s)
        .map_err(|e| Error::Network(format!("unexpected answer from Google: {e}")))
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

// ---------- sign-in ----------

/// One sign-in attempt: open `url` in the browser, then call
/// [`SignIn::finish`], which waits for Google to redirect back.
pub struct SignIn {
    pub url: String,
    listener: TcpListener,
    redirect: String,
    state: String,
    verifier: String,
    client: Client,
}

impl SignIn {
    pub fn start(client: Client) -> Result<SignIn> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let redirect = format!("http://127.0.0.1:{port}");
        let state = random(16)?;
        let verifier = random(48)?;
        let challenge = b64url(&Sha256::digest(verifier.as_bytes()));
        let url = format!(
            "{AUTH_URL}?client_id={}&redirect_uri={}&response_type=code&scope={}&state={}&code_challenge={}&code_challenge_method=S256&access_type=offline&prompt=consent",
            enc(&client.id),
            enc(&redirect),
            enc(SCOPE),
            enc(&state),
            enc(&challenge)
        );
        Ok(SignIn {
            url,
            listener,
            redirect,
            state,
            verifier,
            client,
        })
    }

    /// Wait (up to `timeout`) for the browser to come back, then trade the
    /// code for a refresh token.
    #[allow(clippy::result_large_err)] // the token request closure returns ureq's error
    pub fn finish(self, timeout: Duration) -> Result<String> {
        let code = wait_for_code(&self.listener, &self.state, timeout)?;
        let body = format!(
            "code={}&client_id={}&client_secret={}&redirect_uri={}&grant_type=authorization_code&code_verifier={}",
            enc(&code),
            enc(&self.client.id),
            enc(&self.client.secret),
            enc(&self.redirect),
            enc(&self.verifier)
        );
        // On Android the browser is in front when Google redirects back, so
        // the app is in the background and the system cuts its network off:
        // lookups fail with "No address associated with hostname" until the
        // reader switches back. Keep trying until then (well inside the
        // code's ten-minute life). A failed lookup or connect sent nothing,
        // so the one-use code is still good.
        let agent = agent();
        let v = json(
            until_online(Instant::now() + Duration::from_secs(9 * 60), || {
                agent
                    .post(TOKEN_URL)
                    .set("Content-Type", "application/x-www-form-urlencoded")
                    .send_string(&body)
            })
            .map_err(net_err)?,
        )?;
        v.get("refresh_token")
            .and_then(Value::as_str)
            .map(String::from)
            .ok_or_else(|| Error::Network("Google didn't grant offline access; try again".into()))
    }
}

/// Run `send` until it gets past the lookup and connect, or `deadline`
/// passes. Only retries errors that mean the request never left the device.
#[allow(clippy::result_large_err)] // ureq's own error, passed through
fn until_online<T>(
    deadline: Instant,
    mut send: impl FnMut() -> std::result::Result<T, ureq::Error>,
) -> std::result::Result<T, ureq::Error> {
    loop {
        match send() {
            Err(ureq::Error::Transport(t))
                if matches!(
                    t.kind(),
                    ureq::ErrorKind::Dns | ureq::ErrorKind::ConnectionFailed
                ) && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_secs(1));
            }
            r => return r,
        }
    }
}

/// Accept connections on the loopback listener until one carries the
/// redirect with our `state`, and answer it with a short page.
pub fn wait_for_code(listener: &TcpListener, state: &str, timeout: Duration) -> Result<String> {
    let deadline = Instant::now() + timeout;
    listener.set_nonblocking(true)?;
    loop {
        if Instant::now() > deadline {
            return Err(Error::Network("sign-in timed out".into()));
        }
        let (mut stream, _) = match listener.accept() {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(150));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut line = String::new();
        BufReader::new(&stream).take(8192).read_line(&mut line)?;
        // "GET /?state=..&code=.. HTTP/1.1"
        let target = line.split_whitespace().nth(1).unwrap_or("");
        let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
        let params: HashMap<String, String> = url::form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect();
        if params.get("state").map(String::as_str) != Some(state) {
            // Favicon requests and strays.
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            continue;
        }
        let (ok, page) = match (params.get("code"), params.get("error")) {
            (Some(_), _) => (
                true,
                "Signed in. Go back to Better Bookshelf to finish connecting.",
            ),
            _ => (false, "Sign-in was cancelled. You can close this tab."),
        };
        let html = format!(
            "<!doctype html><meta charset=utf-8><title>Better Bookshelf</title><body style=\"font:16px system-ui;margin:3em\">{page}</body>"
        );
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
            html.len()
        );
        return match (ok, params.get("code")) {
            (true, Some(c)) => Ok(c.clone()),
            _ => Err(Error::Invalid(format!(
                "Google sign-in didn't finish ({})",
                params
                    .get("error")
                    .map(String::as_str)
                    .unwrap_or("cancelled")
            ))),
        };
    }
}

// ---------- the transport ----------

pub struct GDriveTransport {
    client: Client,
    /// Endpoints, changeable for tests against a stand-in server.
    api: String,
    upload: String,
    token_url: String,
    refresh: String,
    agent: ureq::Agent,
    /// Access token and when it stops working.
    token: Mutex<Option<(String, Instant)>>,
    /// File path -> Drive file id, from the latest listing.
    files: Mutex<HashMap<String, String>>,
}

impl GDriveTransport {
    pub fn new(client: Client, refresh_token: &str) -> Self {
        GDriveTransport {
            client,
            api: API.into(),
            upload: UPLOAD.into(),
            token_url: TOKEN_URL.into(),
            refresh: refresh_token.to_string(),
            agent: agent(),
            token: Mutex::new(None),
            files: Mutex::new(HashMap::new()),
        }
    }

    /// Point at a stand-in for Google's servers (tests only).
    #[doc(hidden)]
    pub fn with_base(mut self, base: &str) -> Self {
        self.api = format!("{base}/drive/v3");
        self.upload = format!("{base}/upload/drive/v3");
        self.token_url = format!("{base}/token");
        self
    }

    fn lock<'a, T>(m: &'a Mutex<T>) -> Result<std::sync::MutexGuard<'a, T>> {
        m.lock()
            .map_err(|_| Error::Invalid("Google Drive state is busy".into()))
    }

    fn access(&self) -> Result<String> {
        let mut t = Self::lock(&self.token)?;
        if let Some((tok, until)) = &*t {
            if Instant::now() + Duration::from_secs(60) < *until {
                return Ok(tok.clone());
            }
        }
        let body = format!(
            "client_id={}&client_secret={}&refresh_token={}&grant_type=refresh_token",
            enc(&self.client.id),
            enc(&self.client.secret),
            enc(&self.refresh)
        );
        let v = json(
            self.agent
                .post(&self.token_url)
                .set("Content-Type", "application/x-www-form-urlencoded")
                .send_string(&body)
                .map_err(net_err)?,
        )?;
        let tok = v
            .get("access_token")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::Network("Google didn't send an access token".into()))?
            .to_string();
        let secs = v.get("expires_in").and_then(Value::as_u64).unwrap_or(3600);
        *t = Some((tok.clone(), Instant::now() + Duration::from_secs(secs)));
        Ok(tok)
    }

    fn auth(&self, r: ureq::Request) -> Result<ureq::Request> {
        Ok(r.set("Authorization", &format!("Bearer {}", self.access()?)))
    }

    /// Children of `parent` (a Drive id, or "appDataFolder").
    fn children(&self, parent: &str) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let mut page: Option<String> = None;
        loop {
            let q = format!("'{parent}' in parents and trashed = false");
            let mut url = format!(
                "{}/files?spaces=appDataFolder&pageSize=1000&fields={}&q={}",
                self.api,
                enc("nextPageToken,files(id,name,md5Checksum,version)"),
                enc(&q)
            );
            if let Some(p) = &page {
                url.push_str(&format!("&pageToken={}", enc(p)));
            }
            let v = json(self.auth(self.agent.get(&url))?.call().map_err(net_err)?)?;
            if let Some(files) = v.get("files").and_then(Value::as_array) {
                out.extend(files.iter().cloned());
            }
            match v.get("nextPageToken").and_then(Value::as_str) {
                Some(p) => page = Some(p.to_string()),
                None => return Ok(out),
            }
        }
    }

    fn file_id(&self, path: &str) -> Result<Option<String>> {
        if let Some(id) = Self::lock(&self.files)?.get(path) {
            return Ok(Some(id.clone()));
        }
        let dir = path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        self.list(dir)?;
        Ok(Self::lock(&self.files)?.get(path).cloned())
    }
}

impl Transport for GDriveTransport {
    fn list(&self, dir: &str) -> Result<Vec<RemoteFile>> {
        check_rel(dir)?;
        let prefix = flat(dir) + SEP;
        let all = self.children("appDataFolder")?;
        let mut out = Vec::new();
        let mut ids = Self::lock(&self.files)?;
        for f in all {
            let (Some(full), Some(id)) = (
                f.get("name").and_then(Value::as_str),
                f.get("id").and_then(Value::as_str),
            ) else {
                continue;
            };
            let Some(name) = full.strip_prefix(&prefix).filter(|n| !n.contains(SEP)) else {
                continue;
            };
            ids.insert(format!("{dir}/{name}"), id.to_string());
            let etag = f
                .get("md5Checksum")
                .or_else(|| f.get("version"))
                .and_then(Value::as_str)
                .map(String::from);
            out.push(RemoteFile {
                name: name.to_string(),
                etag,
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    fn get(&self, path: &str) -> Result<Vec<u8>> {
        check_rel(path)?;
        let id = self
            .file_id(path)?
            .ok_or_else(|| Error::Network(format!("{path} is missing from Google Drive")))?;
        let resp = self
            .auth(
                self.agent
                    .get(&format!("{}/files/{id}?alt=media", self.api)),
            )?
            .call()
            .map_err(net_err)?;
        let mut out = Vec::new();
        resp.into_reader().take(MAX_GET + 1).read_to_end(&mut out)?;
        if out.len() as u64 > MAX_GET {
            return Err(Error::Network("that file is too large".into()));
        }
        Ok(out)
    }

    fn put(&self, path: &str, data: &[u8]) -> Result<()> {
        check_rel(path)?;
        let existing = self.file_id(path)?;
        // A resumable session: one request for the metadata, one for the
        // bytes. Drive swaps the content in only once the upload completes.
        let start = match &existing {
            Some(id) => self
                .auth(self.agent.request(
                    "PATCH",
                    &format!("{}/files/{id}?uploadType=resumable", self.upload),
                ))?
                .set("Content-Type", "application/json")
                .send_string("{}"),
            None => {
                let meta = serde_json::json!({ "name": flat(path), "parents": ["appDataFolder"] });
                self.auth(self.agent.post(&format!(
                    "{}/files?uploadType=resumable&fields=id",
                    self.upload
                )))?
                .set("Content-Type", "application/json")
                .send_string(&meta.to_string())
            }
        }
        .map_err(net_err)?;
        let session = start
            .header("Location")
            .ok_or_else(|| Error::Network("Google Drive didn't start the upload".into()))?
            .to_string();
        let v = json(self.agent.put(&session).send_bytes(data).map_err(net_err)?)?;
        if let Some(id) = v.get("id").and_then(Value::as_str) {
            Self::lock(&self.files)?.insert(path.to_string(), id.to_string());
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::result_large_err)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_url_has_pkce_and_loopback() {
        let s = SignIn::start(Client {
            id: "abc.apps.googleusercontent.com".into(),
            secret: String::new(),
        })
        .unwrap();
        assert!(s.url.starts_with(AUTH_URL));
        assert!(s.url.contains("code_challenge_method=S256"));
        assert!(s.url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A"));
        assert!(s.url.contains("drive.appdata"));
        assert_eq!(b64url(&Sha256::digest(b"x")).len(), 43);
    }

    #[test]
    fn loopback_takes_the_code_with_the_right_state() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            use std::net::TcpStream;
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.write_all(b"GET /favicon.ico HTTP/1.1\r\n\r\n").unwrap();
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.write_all(b"GET /?state=wrong&code=evil HTTP/1.1\r\n\r\n")
                .unwrap();
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.write_all(b"GET /?state=st8&code=4%2Fgood HTTP/1.1\r\nHost: x\r\n\r\n")
                .unwrap();
            let mut page = String::new();
            s.read_to_string(&mut page).unwrap();
            page
        });
        let code = wait_for_code(&l, "st8", Duration::from_secs(10)).unwrap();
        assert_eq!(code, "4/good");
        assert!(h.join().unwrap().contains("Signed in"));
    }

    #[test]
    fn token_exchange_waits_for_the_network_to_come_back() {
        // A port nobody listens on yet, like a host that doesn't resolve
        // while the app is in the background.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let server = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(2500));
            let l = TcpListener::bind(("127.0.0.1", port)).unwrap();
            let (mut s, _) = l.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).unwrap();
            s.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 24\r\nConnection: close\r\n\r\n{\"refresh_token\":\"rt-1\"}",
            )
            .unwrap();
        });
        let url = format!("http://127.0.0.1:{port}/token");
        let a = agent();
        let mut tries = 0;
        let resp = until_online(Instant::now() + Duration::from_secs(30), || {
            tries += 1;
            a.post(&url).send_string("code=x")
        })
        .unwrap();
        assert!(tries > 1);
        assert_eq!(json(resp).unwrap()["refresh_token"], "rt-1");
        server.join().unwrap();
    }

    #[test]
    fn token_exchange_gives_up_after_the_deadline() {
        let a = agent();
        let r = until_online(Instant::now(), || a.get("http://127.0.0.1:1/").call());
        assert!(matches!(r, Err(ureq::Error::Transport(_))));
    }
}
