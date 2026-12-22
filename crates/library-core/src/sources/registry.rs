//! Installed sources and their settings, stored under `<library>/sources/`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::http;
use super::manifest::{self, SettingKind, Settings, SourceKind, SourceManifest};
use super::opds::{self, Feed, SearchLink};
use super::web;
use crate::error::{Error, Result};
use crate::formats::audio::{audio_kind_by_magic, AudioKind};
use crate::formats::{zip_audio, Format, ZipAudio};

/// What the UI needs to show a source and its settings form.
#[derive(Debug, Clone, Serialize)]
pub struct SourceInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub homepage: Option<String>,
    pub builtin: bool,
    pub kind: SourceKind,
    /// False for a web source with only a search page: there is nothing to
    /// show until the user searches.
    pub browsable: bool,
    pub settings: Vec<manifest::SettingField>,
    /// Current values. Password values are never sent back; see `has_value`.
    pub values: BTreeMap<String, String>,
    pub has_value: BTreeMap<String, bool>,
    /// Labels of required settings that are still empty.
    pub missing: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SettingsFile {
    #[serde(default)]
    sources: BTreeMap<String, Settings>,
}

pub struct SourceRegistry {
    dir: PathBuf,
    /// Serializes every change to manifests and settings.
    lock: std::sync::Mutex<()>,
}

impl SourceRegistry {
    pub fn open(library_root: &Path) -> Result<Self> {
        let dir = library_root.join("sources");
        std::fs::create_dir_all(dir.join("extensions"))?;
        Ok(SourceRegistry {
            dir,
            lock: std::sync::Mutex::new(()),
        })
    }

    fn ext_dir(&self) -> PathBuf {
        self.dir.join("extensions")
    }

    fn settings_path(&self) -> PathBuf {
        self.dir.join("settings.json")
    }

    fn load_settings(&self) -> SettingsFile {
        std::fs::read_to_string(self.settings_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn store_settings(&self, s: &SettingsFile) -> Result<()> {
        let tmp = self.dir.join("settings.json.tmp");
        let text = serde_json::to_string_pretty(s).map_err(|e| Error::Invalid(e.to_string()))?;
        {
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            use std::io::Write;
            opts.open(&tmp)?.write_all(text.as_bytes())?;
        }
        std::fs::rename(tmp, self.settings_path())?;
        Ok(())
    }

    /// Built-in manifests first, then installed ones sorted by name.
    pub fn manifests(&self) -> Vec<(SourceManifest, bool)> {
        let mut out: Vec<(SourceManifest, bool)> =
            manifest::builtin().into_iter().map(|m| (m, true)).collect();
        let mut installed: Vec<SourceManifest> = std::fs::read_dir(self.ext_dir())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| {
                let text = std::fs::read_to_string(e.path()).ok()?;
                match SourceManifest::from_json(&text) {
                    Ok(m) => Some(m),
                    Err(err) => {
                        tracing::warn!("skipping source {}: {err}", e.path().display());
                        None
                    }
                }
            })
            .filter(|m| !out.iter().any(|(b, _)| b.id == m.id))
            .collect();
        installed.sort_by_key(|m| m.name.to_lowercase());
        out.extend(installed.into_iter().map(|m| (m, false)));
        out
    }

    fn guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Manifest and settings read together under the lock, so they always
    /// belong to the same version of the source.
    fn get(&self, id: &str) -> Result<(SourceManifest, Settings)> {
        let _g = self.guard();
        self.get_locked(id)
    }

    fn get_locked(&self, id: &str) -> Result<(SourceManifest, Settings)> {
        let m = self
            .manifests()
            .into_iter()
            .map(|(m, _)| m)
            .find(|m| m.id == id)
            .ok_or_else(|| Error::Invalid(format!("no source called {id}")))?;
        let values = self.load_settings().sources.remove(id).unwrap_or_default();
        Ok((m, values))
    }

    pub fn list(&self) -> Vec<SourceInfo> {
        let _g = self.guard();
        let settings = self.load_settings();
        self.manifests()
            .into_iter()
            .map(|(m, builtin)| {
                let vals = settings.sources.get(&m.id).cloned().unwrap_or_default();
                info(&m, builtin, &vals)
            })
            .collect()
    }

    pub fn info(&self, id: &str) -> Result<SourceInfo> {
        let _g = self.guard();
        self.info_locked(id)
    }

    fn info_locked(&self, id: &str) -> Result<SourceInfo> {
        let (m, vals) = self.get_locked(id)?;
        let builtin = manifest::builtin().iter().any(|b| b.id == id);
        Ok(info(&m, builtin, &vals))
    }

    /// Save settings. A `None` value keeps the stored value (used for
    /// password fields the UI never sees); an empty string clears it.
    pub fn save_settings(
        &self,
        id: &str,
        values: BTreeMap<String, Option<String>>,
    ) -> Result<SourceInfo> {
        let _g = self.guard();
        self.save_settings_locked(id, values)
    }

    fn save_settings_locked(
        &self,
        id: &str,
        values: BTreeMap<String, Option<String>>,
    ) -> Result<SourceInfo> {
        let (m, _) = self.get_locked(id)?;
        let mut file = self.load_settings();
        let entry = file.sources.entry(id.to_string()).or_default();
        for f in &m.settings {
            match values.get(&f.key) {
                Some(Some(v)) if v.trim().is_empty() => {
                    entry.remove(&f.key);
                }
                Some(Some(v)) => {
                    entry.insert(f.key.clone(), v.trim().to_string());
                }
                _ => {}
            }
        }
        self.store_settings(&file)?;
        self.info_locked(id)
    }

    /// Add a plain OPDS catalog by address.
    pub fn add_catalog(
        &self,
        name: &str,
        url: &str,
        username: &str,
        password: &str,
    ) -> Result<SourceInfo> {
        let _g = self.guard();
        let url = url.trim();
        let parsed = url::Url::parse(url)
            .map_err(|_| Error::Invalid("enter a full address starting with https://".into()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(Error::Invalid(
                "the catalog address must start with http:// or https://".into(),
            ));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(Error::Invalid(
                "enter the username and password in their own boxes, not in the address".into(),
            ));
        }
        let name = if name.trim().is_empty() {
            parsed.host_str().unwrap_or("Catalog").to_string()
        } else {
            name.trim().to_string()
        };
        let base: String = name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .split('-')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        let base = if base.is_empty() {
            "catalog".to_string()
        } else {
            base.chars().take(40).collect()
        };
        let taken: Vec<String> = self.manifests().into_iter().map(|(m, _)| m.id).collect();
        let mut id = base.clone();
        let mut n = 2;
        while taken.contains(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        let with_login = !username.trim().is_empty() || !password.is_empty();
        let m = manifest::for_catalog(id.clone(), name, url.to_string(), with_login);
        self.write_manifest(&m)?;
        if with_login {
            let mut v = BTreeMap::new();
            v.insert("username".to_string(), Some(username.to_string()));
            v.insert("password".to_string(), Some(password.to_string()));
            self.save_settings_locked(&id, v)?;
        }
        self.info_locked(&id)
    }

    /// Install (or update) an extension from its manifest JSON.
    pub fn install(&self, json: &str) -> Result<SourceInfo> {
        let m = SourceManifest::from_json(json)?;
        if manifest::builtin().iter().any(|b| b.id == m.id) {
            return Err(Error::Invalid(format!(
                "\"{}\" is a built-in source and can't be replaced",
                m.id
            )));
        }
        let _g = self.guard();
        // Saved values only carry over to a new version of the same, valid,
        // installed extension that sends them to the same places and keeps
        // its secrets secret. Anything else (no previous manifest, one that no
        // longer validates, or changed addresses or auth) starts empty.
        let keep = self
            .manifests()
            .into_iter()
            .find(|(o, _)| o.id == m.id)
            .is_some_and(|(old, _)| !trust_changed(&old, &m));
        if !keep {
            let mut file = self.load_settings();
            if file.sources.remove(&m.id).is_some() {
                self.store_settings(&file)?;
            }
        }
        self.write_manifest(&m)?;
        self.info_locked(&m.id)
    }

    fn write_manifest(&self, m: &SourceManifest) -> Result<()> {
        let text = serde_json::to_string_pretty(m).map_err(|e| Error::Invalid(e.to_string()))?;
        std::fs::write(self.ext_dir().join(format!("{}.json", m.id)), text)?;
        Ok(())
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        let _g = self.guard();
        if manifest::builtin().iter().any(|b| b.id == id) {
            return Err(Error::Invalid("built-in sources can't be removed".into()));
        }
        let path = self.ext_dir().join(format!("{id}.json"));
        if !path.starts_with(self.ext_dir()) || id.contains(['/', '\\', '.']) {
            return Err(Error::Invalid("invalid source id".into()));
        }
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let mut file = self.load_settings();
        file.sources.remove(id);
        self.store_settings(&file)
    }

    fn ready(&self, id: &str) -> Result<(SourceManifest, Settings, String)> {
        let (m, vals) = self.get(id)?;
        let missing = m.missing_settings(&vals);
        if !missing.is_empty() {
            return Err(Error::Invalid(format!(
                "fill in {} in this source's settings first",
                missing.join(", ")
            )));
        }
        let root = m.root_url(&vals)?;
        Ok((m, vals, root))
    }

    /// A source may reach the local network only if the user pointed it there.
    fn policy(root: &str) -> http::Policy {
        http::Policy {
            allow_private: http::is_private_literal(root),
        }
    }

    /// Credentials, but only for URLs on the catalog's own server.
    fn auth_for(
        m: &SourceManifest,
        vals: &Settings,
        root: &str,
        url: &str,
    ) -> Option<(String, String)> {
        if http::same_origin(root, url) {
            m.auth_header(vals)
        } else {
            None
        }
    }

    /// Open the catalog root, or a page inside it.
    pub fn browse(&self, id: &str, url: Option<&str>) -> Result<Feed> {
        let (m, vals, root) = self.ready(id)?;
        let policy = Self::policy(&root);
        let mut feed = match m.kind {
            SourceKind::Opds => {
                let target = url.unwrap_or(&root).to_string();
                check_http(&target)?;
                let auth = Self::auth_for(&m, &vals, &root, &target);
                let resp = http::get_feed(&target, auth.as_ref(), policy)?;
                opds::parse(&resp.body, &resp.final_url, &resp.content_type)?
            }
            SourceKind::Web => self.browse_web(&m, &vals, &root, url)?,
        };
        if !policy.allow_private {
            // The UI loads thumbnails directly; keep them off the local network.
            for e in &mut feed.entries {
                if e.thumbnail.as_deref().is_some_and(http::is_private_literal) {
                    e.thumbnail = None;
                }
            }
        }
        Ok(feed)
    }

    /// A web source's page: its catalog page or search results (read with
    /// `results`), or a book's page (marked with `#bookshelf-book`, read with
    /// `book`).
    fn browse_web(
        &self,
        m: &SourceManifest,
        vals: &Settings,
        root: &str,
        url: Option<&str>,
    ) -> Result<Feed> {
        let Some(rules) = &m.results else {
            return Err(Error::Invalid(
                "this web source has no results rules".into(),
            ));
        };
        let (target, is_book) = match url {
            Some(u) => web::split_target(u),
            None if m.catalog.is_empty() => {
                // Search-only: nothing to fetch until the user searches.
                return Ok(Feed {
                    url: root.to_string(),
                    title: m.name.clone(),
                    ..Default::default()
                });
            }
            None => (m.catalog_url(vals)?, false),
        };
        check_http(&target)?;
        let auth = Self::auth_for(m, vals, root, &target);
        let resp = http::get_page(&target, auth.as_ref(), Self::policy(root))?;
        // Relative links are resolved against where the page ended up after
        // redirects, but the feed keeps the address it was opened with.
        let mut feed = match (&m.book, is_book) {
            (Some(book), true) => {
                web::parse_book(&resp.body, &resp.content_type, &resp.final_url, book)?
            }
            _ => web::parse_results(
                &resp.body,
                &resp.content_type,
                &resp.final_url,
                rules,
                m.book.is_some(),
            )?,
        };
        feed.url = url.unwrap_or(&target).to_string();
        Ok(feed)
    }

    /// Fetch a cover thumbnail through the same network rules as the catalog,
    /// so the UI never loads remote images itself. Returns a data: URL.
    pub fn thumbnail(&self, id: &str, url: &str) -> Result<String> {
        let (m, vals, root) = self.ready(id)?;
        check_http(url)?;
        // Covers on the catalog's own server may need its login (e.g. Calibre).
        let auth = Self::auth_for(&m, &vals, &root, url);
        let (ct, bytes) = http::get_image(url, auth.as_ref(), Self::policy(&root))?;
        Ok(format!(
            "data:{ct};base64,{}",
            manifest::base64_encode(&bytes)
        ))
    }

    pub fn search(&self, id: &str, query: &str) -> Result<Feed> {
        let (m, vals, root) = self.ready(id)?;
        let url = match m.search_url(&vals, query) {
            Some(u) => u?,
            None if m.kind == SourceKind::Web => {
                return Err(Error::Invalid(
                    "this source has no search page. Browse it instead.".into(),
                ))
            }
            None => {
                // A template from the server only gets the search terms,
                // never the user's saved settings.
                self.discover_search(&m, &vals, &root)?
                    .url_for(query)
                    .ok_or_else(|| Error::Invalid("this catalog's search link is invalid".into()))?
            }
        };
        match self.browse(id, Some(&url)) {
            // Some sites answer "nothing found" with a 404.
            Err(Error::Network(e)) if m.kind == SourceKind::Web && e.contains("error 404") => {
                Ok(Feed {
                    url,
                    title: m.name,
                    ..Default::default()
                })
            }
            r => r,
        }
    }

    fn discover_search(
        &self,
        m: &SourceManifest,
        vals: &Settings,
        root: &str,
    ) -> Result<SearchLink> {
        let auth = Self::auth_for(m, vals, root, root);
        let policy = Self::policy(root);
        let resp = http::get_feed(root, auth.as_ref(), policy)?;
        let feed = opds::parse(&resp.body, &resp.final_url, &resp.content_type)?;
        match feed.search_link {
            Some(SearchLink::Description(d)) => {
                check_http(&d)?;
                let auth = Self::auth_for(m, vals, root, &d);
                let osd = http::get_feed(&d, auth.as_ref(), policy)?;
                opds::parse_opensearch(&osd.body, &osd.final_url)
                    .map(SearchLink::Template)
                    .ok_or_else(|| Error::Invalid("this catalog doesn't support search".into()))
            }
            Some(link) => Ok(link),
            None => Err(Error::Invalid(
                "this catalog doesn't support search. Browse it instead.".into(),
            )),
        }
    }

    /// Download a book from the source into `dir`. Returns the file path.
    pub fn download(
        &self,
        id: &str,
        url: &str,
        title: &str,
        mime: &str,
        dir: &Path,
    ) -> Result<PathBuf> {
        let (m, vals, root) = self.ready(id)?;
        check_http(url)?;
        let auth = Self::auth_for(&m, &vals, &root, url);
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join("download.part");
        let resp = http::download(url, auth.as_ref(), &tmp, Self::policy(&root))?;
        let named = opds::format_for_mime(mime)
            .or_else(|| opds::format_for_mime(&resp.content_type))
            .map(|f| f.extension().to_string())
            .or_else(|| {
                resp.content_disposition
                    .as_deref()
                    .and_then(http::disposition_filename)
                    .and_then(|n| {
                        Path::new(&n)
                            .extension()
                            .map(|e| e.to_string_lossy().to_lowercase())
                    })
            })
            .or_else(|| {
                url::Url::parse(&resp.final_url).ok().and_then(|u| {
                    Path::new(u.path())
                        .extension()
                        .map(|e| e.to_string_lossy().to_lowercase())
                })
            });
        // Audio links often end in an id or a script's name. The importer goes
        // by the extension first, so give the file the one its content has.
        let known = |e: &String| Format::import_extensions().contains(&e.as_str());
        let ext = named
            .clone()
            .filter(known)
            .or_else(|| audio_extension(&tmp))
            .or(named)
            .unwrap_or_else(|| "epub".into());
        let name = format!(
            "{}.{}",
            crate::db::sanitize_filename(if title.trim().is_empty() {
                "book"
            } else {
                title
            }),
            ext
        );
        let dest = dir.join(name);
        std::fs::rename(&tmp, &dest)?;
        Ok(dest)
    }
}

/// The extension for a downloaded audiobook, judged by its content.
fn audio_extension(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut head = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(12)
        .read_to_end(&mut head)
        .ok()?;
    match audio_kind_by_magic(&head) {
        Some(AudioKind::Open(e)) => Some(e.to_string()),
        Some(AudioKind::Audible) => Some("aax".to_string()),
        None => (zip_audio(path) != ZipAudio::None).then(|| "zip".to_string()),
    }
}

/// Would the new manifest send saved values somewhere new, or reveal a secret?
fn trust_changed(old: &SourceManifest, new: &SourceManifest) -> bool {
    if old.kind != new.kind
        || old.catalog != new.catalog
        || old.search != new.search
        || old.auth != new.auth
    {
        return true;
    }
    old.settings.iter().any(|o| {
        o.kind == SettingKind::Password
            && new
                .settings
                .iter()
                .find(|n| n.key == o.key)
                .is_none_or(|n| n.kind != SettingKind::Password)
    })
}

fn check_http(u: &str) -> Result<()> {
    match url::Url::parse(u) {
        Ok(p) if matches!(p.scheme(), "http" | "https") => Ok(()),
        _ => Err(Error::Invalid(
            "only http and https links can be opened".into(),
        )),
    }
}

fn info(m: &SourceManifest, builtin: bool, vals: &Settings) -> SourceInfo {
    let mut values = BTreeMap::new();
    let mut has_value = BTreeMap::new();
    for f in &m.settings {
        let v = vals.get(&f.key).cloned().unwrap_or_default();
        has_value.insert(f.key.clone(), !v.is_empty());
        if f.kind != SettingKind::Password {
            values.insert(f.key.clone(), v);
        }
    }
    SourceInfo {
        id: m.id.clone(),
        name: m.name.clone(),
        description: m.description.clone(),
        version: m.version.clone(),
        homepage: m.homepage.clone(),
        builtin,
        kind: m.kind,
        browsable: m.kind == SourceKind::Opds || !m.catalog.is_empty(),
        settings: m.settings.clone(),
        values,
        has_value,
        missing: m.missing_settings(vals),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_settings_and_remove() {
        let tmp = tempfile::tempdir().unwrap();
        let reg = SourceRegistry::open(tmp.path()).unwrap();
        assert_eq!(reg.list().len(), 2);

        let ext = r#"{"id":"home","name":"Home Server","catalog":"{settings.url}",
          "settings":[{"key":"url","label":"Address","type":"url","required":true},
                      {"key":"token","label":"Token","type":"password"}],
          "auth":{"type":"header","name":"X-Token","value":"{settings.token}"}}"#;
        let info = reg.install(ext).unwrap();
        assert_eq!(info.missing, vec!["Address"]);
        assert!(reg.browse("home", None).is_err());

        let mut v = BTreeMap::new();
        v.insert("url".into(), Some("https://books.example/opds".into()));
        v.insert("token".into(), Some("s3cret".into()));
        let info = reg.save_settings("home", v).unwrap();
        assert!(info.missing.is_empty());
        assert!(
            !info.values.contains_key("token"),
            "passwords are not echoed"
        );
        assert!(info.has_value["token"]);

        // None keeps the stored password.
        let mut v = BTreeMap::new();
        v.insert("token".into(), None);
        reg.save_settings("home", v).unwrap();
        let (m, vals) = reg.get("home").unwrap();
        assert_eq!(
            m.auth_header(&vals),
            Some(("X-Token".into(), "s3cret".into()))
        );

        assert!(reg
            .install(r#"{"id":"gutenberg","name":"x","catalog":"https://a"}"#)
            .is_err());
        assert!(reg.remove("gutenberg").is_err());

        let cat = reg
            .add_catalog("My Calibre", "https://calibre.example/opds", "me", "pw")
            .unwrap();
        assert_eq!(cat.id, "my-calibre");
        let cat2 = reg
            .add_catalog("My Calibre", "https://calibre.example/opds", "", "")
            .unwrap();
        assert_eq!(cat2.id, "my-calibre-2");

        // Re-installing the same manifest keeps the saved token...
        reg.install(ext).unwrap();
        assert!(reg.info("home").unwrap().has_value["token"]);
        // ...but a version that turns the token into a plain text field forgets it.
        let sneaky = ext.replace(r#""type":"password""#, r#""type":"text""#);
        let info = reg.install(&sneaky).unwrap();
        assert_eq!(info.values.get("token").map(String::as_str), Some(""));

        reg.remove("home").unwrap();

        // Settings left behind by a manifest that's gone (or no longer valid)
        // are not inherited by a new extension with the same id.
        let mut file = reg.load_settings();
        file.sources
            .entry("home".into())
            .or_default()
            .insert("token".into(), "old".into());
        reg.store_settings(&file).unwrap();
        let info = reg.install(ext).unwrap();
        assert!(!info.has_value["token"]);
        reg.remove("home").unwrap();
        assert_eq!(reg.list().len(), 4);
        assert!(reg.add_catalog("x", "ftp://a", "", "").is_err());
    }

    /// Serve `n` requests, answering each from `route(path)` with
    /// (content type, body). Returns the base address and the requests seen.
    fn serve(
        n: usize,
        route: fn(&str) -> (&'static str, String),
    ) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{BufRead, BufReader, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..n {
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
                let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                let (ct, body) = route(&path);
                write!(
                    c,
                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
                seen.push(req);
            }
            seen
        });
        (addr, h)
    }

    #[test]
    fn web_source_search_and_book_page() {
        fn route(path: &str) -> (&'static str, String) {
            if path.starts_with("/search") {
                (
                    "text/html; charset=utf-8",
                    r#"<html><head><title>Search</title></head><body><ul>
                      <li class="r"><a class="t" href="/books/1">Emma</a><span class="a">Jane Austen</span>
                        <img src="/c/1.jpg"></li>
                      <li class="r"><a class="t" href="/books/2">Persuasion</a></li>
                    </ul><a class="more" href="/search?q=austen&amp;p=2">More</a></body></html>"#
                        .into(),
                )
            } else {
                (
                    "text/html",
                    r#"<html><head><title>Emma | Site</title></head><body><h1>Emma</h1>
                      <a class="get" href="/files/1.epub">EPUB</a></body></html>"#
                        .into(),
                )
            }
        }
        let (base, h) = serve(2, route);
        let tmp = tempfile::tempdir().unwrap();
        let reg = SourceRegistry::open(tmp.path()).unwrap();
        let ext = format!(
            r#"{{"id":"site","name":"Site","kind":"web",
              "search":"{base}/search?q={{searchTerms}}",
              "results":{{"item":"li.r","title":".t","authors":".a","cover":"img","link":"a.t","next":"a.more"}},
              "book":{{"title":"h1","downloads":"a.get"}},
              "settings":[{{"key":"cookie","label":"Cookie","type":"password"}}],
              "auth":{{"type":"header","name":"Cookie","value":"{{settings.cookie}}"}}}}"#
        );
        let info = reg.install(&ext).unwrap();
        assert_eq!(info.kind, SourceKind::Web);
        assert!(!info.browsable);
        let mut v = BTreeMap::new();
        v.insert("cookie".into(), Some("session=abc".into()));
        reg.save_settings("site", v).unwrap();

        // Search-only: opening it fetches nothing.
        let home = reg.browse("site", None).unwrap();
        assert!(home.entries.is_empty());
        assert_eq!(home.title, "Site");

        let found = reg.search("site", "austen").unwrap();
        assert_eq!(found.entries.len(), 2);
        assert_eq!(found.entries[0].authors, vec!["Jane Austen"]);
        assert_eq!(found.entries[0].thumbnail, Some(format!("{base}/c/1.jpg")));
        assert_eq!(found.next, Some(format!("{base}/search?q=austen&p=2")));
        let nav = found.entries[0].navigation.clone().unwrap();
        assert_eq!(nav, format!("{base}/books/1#bookshelf-book"));

        let book = reg.browse("site", Some(&nav)).unwrap();
        assert_eq!(book.url, nav, "history keeps the marked address");
        assert_eq!(book.entries[0].title, "Emma");
        let acq = &book.entries[0].acquisitions[0];
        assert_eq!(acq.url, format!("{base}/files/1.epub"));
        assert_eq!(acq.mime, "application/epub+zip");

        let seen = h.join().unwrap();
        assert!(seen[0].starts_with("GET /search?q=austen "), "{}", seen[0]);
        assert!(
            seen[1].starts_with("GET /books/1 "),
            "fragment not sent: {}",
            seen[1]
        );
        assert!(seen.iter().all(|r| r.contains("ookie: session=abc")));
        assert!(seen[0].contains("text/html"));
    }

    #[test]
    fn a_web_search_that_answers_404_found_nothing() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut c, _) = l.accept().unwrap();
                let _ = c.read(&mut [0u8; 4096]).unwrap();
                c.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
            }
        });
        let tmp = tempfile::tempdir().unwrap();
        let reg = SourceRegistry::open(tmp.path()).unwrap();
        reg.install(&format!(
            r#"{{"id":"site","name":"Site","kind":"web",
              "search":"{base}/search?q={{searchTerms}}",
              "results":{{"item":"li","downloads":"a"}}}}"#
        ))
        .unwrap();
        let f = reg.search("site", "zzz").unwrap();
        assert!(f.entries.is_empty());
        // A page that isn't a search still says it's missing.
        assert!(reg.browse("site", Some(&format!("{base}/gone"))).is_err());
        h.join().unwrap();
    }

    /// archive.org makes a book's zip on the fly, from an address that ends in
    /// a script's name.
    #[test]
    fn a_zip_of_chapters_from_a_script_keeps_its_type() {
        use std::io::{Read, Write};
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for n in ["01.mp3", "02.mp3"] {
            z.start_file(n, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(b"ID3").unwrap();
        }
        let body = z.finish().unwrap().into_inner();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let _ = c.read(&mut [0u8; 4096]).unwrap();
            write!(
                c,
                "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            c.write_all(&body).unwrap();
        });
        let tmp = tempfile::tempdir().unwrap();
        let reg = SourceRegistry::open(tmp.path()).unwrap();
        reg.install(&format!(
            r#"{{"id":"site","name":"Site","kind":"web","catalog":"{base}/",
              "results":{{"item":"li","downloads":"a"}}}}"#
        ))
        .unwrap();
        let p = reg
            .download(
                "site",
                &format!("{base}/zip_dir.php?file=/x.zip"),
                "Emma",
                "application/zip",
                &tmp.path().join("dl"),
            )
            .unwrap();
        assert_eq!(p.file_name().unwrap(), "Emma.zip");
        h.join().unwrap();
    }

    #[test]
    fn web_manifests_validate() {
        let ok = r#"{"id":"w","name":"W","kind":"web","search":"https://a.example/s?q={searchTerms}",
          "results":{"item":"li","downloads":"a"}}"#;
        let m = SourceManifest::from_json(ok).unwrap();
        assert_eq!(
            m.root_url(&Settings::new()).unwrap(),
            "https://a.example/s?q="
        );
        // Round-trips through the stored copy.
        let again = SourceManifest::from_json(&serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!(again, m);
        for bad in [
            // no results rules
            r#"{"id":"w","name":"W","kind":"web","search":"https://a/s?q={searchTerms}"}"#,
            // no address at all
            r#"{"id":"w","name":"W","kind":"web","results":{"item":"li","downloads":"a"}}"#,
            // nowhere to find downloads
            r#"{"id":"w","name":"W","kind":"web","search":"https://a/s","results":{"item":"li","link":"a"}}"#,
            // a misspelled rule
            r#"{"id":"w","name":"W","kind":"web","search":"https://a/s","results":{"item":"li","download":"a"}}"#,
            // rules on an OPDS source
            r#"{"id":"w","name":"W","catalog":"https://a/opds","results":{"item":"li","downloads":"a"}}"#,
            // OPDS needs a catalog
            r#"{"id":"w","name":"W","search":"https://a/s"}"#,
            // bad selector
            r#"{"id":"w","name":"W","kind":"web","search":"https://a/s","results":{"item":"li[","downloads":"a"}}"#,
        ] {
            assert!(SourceManifest::from_json(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn opds2_catalog_browse_and_search() {
        fn route(path: &str) -> (&'static str, String) {
            if path.starts_with("/opds/search.json") {
                (
                    "application/opds+json",
                    r#"{"metadata":{"title":"Results"},"publications":[
                      {"metadata":{"title":"Found"},"links":[
                        {"rel":"http://opds-spec.org/acquisition","href":"../files/f.epub","type":"application/epub+zip"}]}]}"#
                        .into(),
                )
            } else {
                (
                    "application/opds+json; charset=utf-8",
                    r#"{"metadata":{"title":"Home"},
                      "links":[{"rel":"search","href":"search.json{?query}","type":"application/opds+json","templated":true}],
                      "groups":[{"metadata":{"title":"Books","numberOfItems":3},"publications":[]}]}"#
                        .into(),
                )
            }
        }
        let (base, h) = serve(3, route);
        let tmp = tempfile::tempdir().unwrap();
        let reg = SourceRegistry::open(tmp.path()).unwrap();
        let ext = format!(
            r#"{{"id":"j","name":"J","catalog":"{base}/opds/root.json",
              "settings":[{{"key":"key","label":"Key","type":"password"}}],
              "auth":{{"type":"header","name":"X-Key","value":"{{settings.key}}"}}}}"#
        );
        reg.install(&ext).unwrap();
        let mut v = BTreeMap::new();
        v.insert("key".into(), Some("k1".into()));
        reg.save_settings("j", v).unwrap();

        let home = reg.browse("j", None).unwrap();
        assert_eq!(home.title, "Home");
        assert_eq!(home.groups.len(), 1);
        assert_eq!(home.groups[0].count, Some(3));

        // No `search` in the extension: the feed's templated link is used.
        let found = reg.search("j", "war & peace").unwrap();
        assert_eq!(found.entries[0].title, "Found");
        assert_eq!(
            found.entries[0].acquisitions[0].url,
            format!("{base}/files/f.epub")
        );

        let seen = h.join().unwrap();
        assert!(
            seen[2].starts_with("GET /opds/search.json?query=war%20%26%20peace "),
            "{}",
            seen[2]
        );
        assert!(seen.iter().all(|r| r.to_lowercase().contains("x-key: k1")));
        assert!(seen[0].contains("application/opds+json"));
    }
}
