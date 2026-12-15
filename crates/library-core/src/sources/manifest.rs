//! The source manifest: the extension format.
//!
//! ```json
//! {
//!   "id": "my-catalog",
//!   "name": "My Catalog",
//!   "description": "Books from my home server",
//!   "version": "1",
//!   "kind": "opds",
//!   "catalog": "{settings.url}",
//!   "search": "https://example.org/opds/search?q={searchTerms}",
//!   "settings": [
//!     { "key": "url", "label": "Catalog address", "type": "url", "required": true },
//!     { "key": "user", "label": "Username", "type": "text" },
//!     { "key": "pass", "label": "Password", "type": "password" }
//!   ],
//!   "auth": { "type": "basic", "username": "{settings.user}", "password": "{settings.pass}" }
//! }
//! ```
//!
//! `{searchTerms}` and `{settings.KEY}` are substituted (URL-encoded inside URLs).
//! `search` is optional: without it the catalog's own OpenSearch link is used.
//!
//! `"kind": "web"` describes an ordinary website instead of an OPDS catalog:
//! `results` and `book` say where books sit on its pages (see [`super::web`]).
//! For web sources `catalog` is optional and `search` is usually given.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::web::{self, BookRules, ResultsRules};
use crate::error::{Error, Result};

pub type Settings = BTreeMap<String, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SettingKind {
    #[default]
    Text,
    Password,
    Url,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingField {
    pub key: String,
    pub label: String,
    #[serde(rename = "type", default)]
    pub kind: SettingKind,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Auth {
    #[default]
    None,
    Basic {
        username: String,
        #[serde(default)]
        password: String,
    },
    Header {
        name: String,
        value: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    #[default]
    Opds,
    /// An ordinary website read with CSS selectors.
    Web,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceManifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    #[serde(default)]
    pub kind: SourceKind,
    /// Root catalog feed URL template. Optional for web sources.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub catalog: String,
    /// Optional search URL template containing `{searchTerms}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    #[serde(default)]
    pub settings: Vec<SettingField>,
    #[serde(default)]
    pub auth: Auth,
    /// Web sources: how to read a page of results.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub results: Option<ResultsRules>,
    /// Web sources: how to read a book's own page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub book: Option<BookRules>,
}

fn default_version() -> String {
    "1".into()
}

const MAX_MANIFEST_BYTES: usize = 64 * 1024;

impl SourceManifest {
    pub fn from_json(text: &str) -> Result<Self> {
        if text.len() > MAX_MANIFEST_BYTES {
            return Err(Error::Invalid("source manifest is too large".into()));
        }
        let m: SourceManifest = serde_json::from_str(text)
            .map_err(|e| Error::Invalid(format!("not a valid source manifest: {e}")))?;
        m.validate()?;
        Ok(m)
    }

    pub fn validate(&self) -> Result<()> {
        let bad = |msg: &str| Err(Error::Invalid(format!("source manifest: {msg}")));
        if self.id.is_empty()
            || self.id.len() > 64
            || !self
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        {
            return bad("id must be 1-64 characters of a-z, 0-9, - or _");
        }
        if self.name.trim().is_empty() || self.name.len() > 100 {
            return bad("name must be 1-100 characters");
        }
        match self.kind {
            SourceKind::Opds => {
                if self.catalog.trim().is_empty() {
                    return bad("catalog is required");
                }
                if self.results.is_some() || self.book.is_some() {
                    return bad("results and book rules are only for \"kind\": \"web\" sources");
                }
            }
            SourceKind::Web => {
                if self.catalog.trim().is_empty() && self.search.is_none() {
                    return bad("a web source needs a search address, a catalog address, or both");
                }
                let Some(results) = &self.results else {
                    return bad("a web source needs results rules");
                };
                web::validate(results, self.book.as_ref())?;
            }
        }
        let addresses = Some(&self.catalog)
            .filter(|c| !c.is_empty())
            .into_iter()
            .chain(self.search.iter());
        for t in addresses {
            let starts_ok = t.starts_with("https://")
                || t.starts_with("http://")
                || t.starts_with("{settings.");
            if !starts_ok {
                return bad("catalog and search must be http(s) URLs");
            }
        }
        let mut seen = std::collections::HashSet::new();
        for f in &self.settings {
            if f.key.is_empty() || !f.key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return bad("setting keys must be letters, digits or _");
            }
            if !seen.insert(&f.key) {
                return bad("duplicate setting key");
            }
        }
        for f in self
            .settings
            .iter()
            .filter(|f| f.kind == SettingKind::Password)
        {
            let ph = format!("{{settings.{}}}", f.key);
            if self.catalog.contains(&ph) || self.search.as_ref().is_some_and(|s| s.contains(&ph)) {
                return bad("password settings can only be used in auth, not in addresses");
            }
        }
        if let Auth::Header { name, .. } = &self.auth {
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return bad("auth header name is invalid");
            }
        }
        Ok(())
    }

    /// Settings marked required that have no value yet.
    pub fn missing_settings(&self, values: &Settings) -> Vec<String> {
        self.settings
            .iter()
            .filter(|f| f.required && values.get(&f.key).is_none_or(|v| v.trim().is_empty()))
            .map(|f| f.label.clone())
            .collect()
    }

    pub fn catalog_url(&self, values: &Settings) -> Result<String> {
        let u = fill(&self.catalog, values, None, true);
        check_url(&u)?;
        Ok(u)
    }

    /// The address the source's network rules are based on: the catalog,
    /// or for a search-only web source, its search address.
    pub fn root_url(&self, values: &Settings) -> Result<String> {
        if self.catalog.is_empty() {
            if let Some(u) = self.search_url(values, "") {
                return u;
            }
        }
        self.catalog_url(values)
    }

    pub fn search_url(&self, values: &Settings, query: &str) -> Option<Result<String>> {
        self.search.as_ref().map(|t| {
            let u = fill(t, values, Some(query), true);
            check_url(&u).map(|_| u)
        })
    }

    /// Credentials to send, as (header name, header value).
    pub fn auth_header(&self, values: &Settings) -> Option<(String, String)> {
        match &self.auth {
            Auth::None => None,
            Auth::Basic { username, password } => {
                let user = fill(username, values, None, false);
                let pass = fill(password, values, None, false);
                if user.is_empty() && pass.is_empty() {
                    return None;
                }
                Some((
                    "Authorization".into(),
                    format!(
                        "Basic {}",
                        base64_encode(format!("{user}:{pass}").as_bytes())
                    ),
                ))
            }
            Auth::Header { name, value } => {
                let v = fill(value, values, None, false);
                (!v.trim().is_empty()).then(|| (name.clone(), v))
            }
        }
    }
}

fn check_url(u: &str) -> Result<()> {
    let parsed =
        url::Url::parse(u).map_err(|_| Error::Invalid(format!("not a valid address: {u}")))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(Error::Invalid(
            "put the login in the source's settings, not in the address".into(),
        ));
    }
    match parsed.scheme() {
        "http" | "https" => Ok(()),
        _ => Err(Error::Invalid(
            "only http and https addresses are allowed".into(),
        )),
    }
}

/// Substitute `{searchTerms}` and `{settings.KEY}`. OpenSearch's optional
/// parameters like `{startPage?}` are dropped.
pub fn fill(template: &str, values: &Settings, query: Option<&str>, in_url: bool) -> String {
    let enc = |s: &str| {
        if in_url {
            url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>()
        } else {
            s.to_string()
        }
    };
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let name = &after[..end];
        if name == "searchTerms" {
            out.push_str(&enc(query.unwrap_or("")));
        } else if let Some(key) = name.strip_prefix("settings.") {
            let v = values.get(key).map(String::as_str).unwrap_or("").trim();
            // A setting that starts the URL is a base address
            // (e.g. "{settings.url}/search?q=…") and must not be encoded.
            if in_url && start == 0 && out.is_empty() && rest.len() == template.len() {
                out.push_str(v);
            } else {
                out.push_str(&enc(v));
            }
        } else if name.ends_with('?') {
            // optional OpenSearch parameter: leave empty
        } else {
            out.push('{');
            out.push_str(name);
            out.push('}');
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

pub fn base64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Manifests that ship with the app.
pub fn builtin() -> Vec<SourceManifest> {
    vec![
        SourceManifest {
            id: "gutenberg".into(),
            name: "Project Gutenberg".into(),
            description: "Over 70,000 free public-domain ebooks.".into(),
            version: "1".into(),
            homepage: Some("https://www.gutenberg.org".into()),
            kind: SourceKind::Opds,
            catalog: "https://www.gutenberg.org/ebooks.opds/".into(),
            search: Some("https://www.gutenberg.org/ebooks/search.opds/?query={searchTerms}".into()),
            settings: Vec::new(),
            auth: Auth::None,
            results: None,
            book: None,
        },
        SourceManifest {
            id: "standard-ebooks".into(),
            name: "Standard Ebooks".into(),
            description: "Carefully produced public-domain ebooks. The catalog feed is a benefit of their Patrons Circle.".into(),
            version: "1".into(),
            homepage: Some("https://standardebooks.org".into()),
            kind: SourceKind::Opds,
            catalog: "https://standardebooks.org/feeds/opds".into(),
            search: None,
            settings: vec![SettingField {
                key: "email".into(),
                label: "Patrons Circle email".into(),
                kind: SettingKind::Text,
                required: true,
                help: Some("Standard Ebooks gives catalog access to Patrons Circle members. Enter the email address you joined with.".into()),
            }],
            auth: Auth::Basic { username: "{settings.email}".into(), password: String::new() },
            results: None,
            book: None,
        },
    ]
}

/// Manifest for a plain OPDS catalog the user adds by address.
pub fn for_catalog(id: String, name: String, url: String, with_login: bool) -> SourceManifest {
    let mut settings = Vec::new();
    let mut auth = Auth::None;
    if with_login {
        settings.push(SettingField {
            key: "username".into(),
            label: "Username".into(),
            kind: SettingKind::Text,
            required: false,
            help: None,
        });
        settings.push(SettingField {
            key: "password".into(),
            label: "Password".into(),
            kind: SettingKind::Password,
            required: false,
            help: None,
        });
        auth = Auth::Basic {
            username: "{settings.username}".into(),
            password: "{settings.password}".into(),
        };
    }
    SourceManifest {
        id,
        name,
        description: url.clone(),
        version: "1".into(),
        homepage: None,
        kind: SourceKind::Opds,
        catalog: url,
        search: None,
        settings,
        auth,
        results: None,
        book: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_templates() {
        let mut s = Settings::new();
        s.insert("url".into(), "https://lib.example/opds".into());
        s.insert("user".into(), "a b".into());
        assert_eq!(
            fill("{settings.url}", &s, None, true),
            "https://lib.example/opds"
        );
        assert_eq!(
            fill(
                "{settings.url}/search?q={searchTerms}&u={settings.user}",
                &s,
                Some("x y"),
                true
            ),
            "https://lib.example/opds/search?q=x+y&u=a+b"
        );
        assert_eq!(
            fill(
                "https://x/s?q={searchTerms}&p={startPage?}&u={settings.user}",
                &s,
                Some("war & peace"),
                true
            ),
            "https://x/s?q=war+%26+peace&p=&u=a+b"
        );
    }

    #[test]
    fn basic_auth() {
        let m = builtin()
            .into_iter()
            .find(|m| m.id == "standard-ebooks")
            .unwrap();
        let mut s = Settings::new();
        assert!(m.auth_header(&s).is_none());
        assert_eq!(m.missing_settings(&s), vec!["Patrons Circle email"]);
        s.insert("email".into(), "me@example.com".into());
        let (k, v) = m.auth_header(&s).unwrap();
        assert_eq!(k, "Authorization");
        assert_eq!(v, format!("Basic {}", base64_encode(b"me@example.com:")));
        assert_eq!(base64_encode(b"hi"), "aGk=");
    }

    #[test]
    fn validates() {
        assert!(
            SourceManifest::from_json(r#"{"id":"Bad Id","name":"x","catalog":"https://a"}"#)
                .is_err()
        );
        assert!(
            SourceManifest::from_json(r#"{"id":"ok","name":"x","catalog":"file:///etc"}"#).is_err()
        );
        let m = SourceManifest::from_json(r#"{"id":"ok","name":"X","catalog":"https://a/opds"}"#)
            .unwrap();
        assert_eq!(m.catalog_url(&Settings::new()).unwrap(), "https://a/opds");
    }

    #[test]
    fn secrets_stay_out_of_urls() {
        let bad = r#"{"id":"x","name":"X","catalog":"https://a.example/?k={settings.key}",
          "settings":[{"key":"key","label":"Key","type":"password"}]}"#;
        assert!(SourceManifest::from_json(bad).is_err());
        let m = SourceManifest::from_json(
            r#"{"id":"x","name":"X","catalog":"{settings.url}",
          "settings":[{"key":"url","label":"Url","type":"url"}]}"#,
        )
        .unwrap();
        let mut s = Settings::new();
        s.insert("url".into(), "https://me:pw@a.example/".into());
        assert!(m.catalog_url(&s).is_err());
    }
}
