//! Look up a word or phrase: a Wiktionary definition and a Wikipedia summary.
//!
//! The reader's web view may not talk to the internet (its CSP only allows the
//! app itself), so lookups go through here, to two fixed public hosts.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::sources::http;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Lookup {
    pub query: String,
    pub definitions: Vec<Definition>,
    pub wikipedia: Option<WikiSummary>,
    /// Set when a source could not be reached (both failing is an error).
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Definition {
    pub part_of_speech: String,
    pub language: String,
    pub senses: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WikiSummary {
    pub title: String,
    pub extract: String,
    pub url: Option<String>,
}

/// Longest text we look up; anything longer isn't a word or a title.
const MAX_QUERY_CHARS: usize = 80;
const MAX_SENSES: usize = 4;
const MAX_ENTRIES: usize = 4;

/// `lang` is the book's language (e.g. "en-GB"); only its primary subtag is
/// used, and anything odd falls back to English.
pub fn lookup(query: &str, lang: Option<&str>) -> Result<Lookup> {
    let query = query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_string();
    if query.is_empty() || query.chars().count() > MAX_QUERY_CHARS {
        return Err(Error::Invalid(
            "select a word or a short phrase to look up".into(),
        ));
    }
    let lang = primary_lang(lang);

    let (dict, wiki) = std::thread::scope(|s| {
        let d = s.spawn(|| wiktionary(&query, &lang));
        let w = s.spawn(|| wikipedia(&query, &lang));
        (d.join(), w.join())
    });
    let dict = dict.unwrap_or_else(|_| Err(Error::Network("lookup failed".into())));
    let wiki = wiki.unwrap_or_else(|_| Err(Error::Network("lookup failed".into())));

    let mut out = Lookup {
        query,
        ..Default::default()
    };
    match (dict, wiki) {
        (Err(e), Err(_)) => return Err(e),
        (d, w) => {
            if d.is_err() || w.is_err() {
                out.warning = Some("One of the sources could not be reached.".into());
            }
            out.definitions = d.unwrap_or_default();
            out.wikipedia = w.unwrap_or_default();
        }
    }
    Ok(out)
}

fn primary_lang(lang: Option<&str>) -> String {
    let p = lang
        .unwrap_or("en")
        .split(['-', '_'])
        .next()
        .unwrap_or("en")
        .to_ascii_lowercase();
    if (2..=3).contains(&p.len()) && p.chars().all(|c| c.is_ascii_lowercase()) {
        p
    } else {
        "en".into()
    }
}

fn endpoint(host: &str, path: &str, term: &str) -> Result<String> {
    let mut u =
        url::Url::parse(&format!("https://{host}/")).map_err(|e| Error::Network(e.to_string()))?;
    u.path_segments_mut()
        .map_err(|_| Error::Network("bad address".into()))?
        .extend(path.split('/'))
        .push(term);
    Ok(u.into())
}

#[derive(Deserialize)]
struct WiktEntry {
    #[serde(rename = "partOfSpeech", default)]
    part_of_speech: String,
    #[serde(default)]
    language: String,
    #[serde(default)]
    definitions: Vec<WiktSense>,
}

#[derive(Deserialize)]
struct WiktSense {
    #[serde(default)]
    definition: String,
}

/// English Wiktionary describes words of every language; entries in the
/// book's language come first.
fn wiktionary(query: &str, lang: &str) -> Result<Vec<Definition>> {
    let mut tried = vec![query.to_string()];
    let lower = query.to_lowercase();
    if lower != query {
        tried.push(lower);
    }
    for term in tried {
        let url = endpoint("en.wiktionary.org", "api/rest_v1/page/definition", &term)?;
        let Some(body) = http::get_json(&url)? else {
            continue;
        };
        let map: std::collections::BTreeMap<String, Vec<WiktEntry>> =
            serde_json::from_slice(&body).map_err(|e| Error::Network(e.to_string()))?;
        let mut keys: Vec<&String> = map.keys().collect();
        keys.sort_by_key(|k| (k.as_str() != lang, k.as_str() != "en"));
        let mut out = Vec::new();
        for k in keys {
            for e in &map[k] {
                let senses: Vec<String> = e
                    .definitions
                    .iter()
                    .map(|d| html_to_text(&d.definition))
                    .filter(|s| !s.is_empty())
                    .take(MAX_SENSES)
                    .collect();
                if !senses.is_empty() {
                    out.push(Definition {
                        part_of_speech: e.part_of_speech.clone(),
                        language: e.language.clone(),
                        senses,
                    });
                }
            }
        }
        out.truncate(MAX_ENTRIES);
        if !out.is_empty() {
            return Ok(out);
        }
    }
    Ok(Vec::new())
}

#[derive(Deserialize)]
struct WikiRaw {
    #[serde(default)]
    title: String,
    #[serde(default)]
    extract: String,
    #[serde(rename = "type", default)]
    kind: String,
    content_urls: Option<WikiUrls>,
}
#[derive(Deserialize)]
struct WikiUrls {
    desktop: Option<WikiPage>,
}
#[derive(Deserialize)]
struct WikiPage {
    page: Option<String>,
}

fn wikipedia(query: &str, lang: &str) -> Result<Option<WikiSummary>> {
    let host = format!("{lang}.wikipedia.org");
    let url = endpoint(&host, "api/rest_v1/page/summary", &query.replace(' ', "_"))?;
    let Some(body) = http::get_json(&url)? else {
        return Ok(None);
    };
    let raw: WikiRaw = serde_json::from_slice(&body).map_err(|e| Error::Network(e.to_string()))?;
    if raw.extract.trim().is_empty() {
        return Ok(None);
    }
    let url = raw
        .content_urls
        .and_then(|c| c.desktop)
        .and_then(|d| d.page)
        .filter(|u| u.starts_with(&format!("https://{host}/")));
    let mut extract = raw.extract.trim().to_string();
    if raw.kind == "disambiguation" {
        extract = format!("{extract} (This title has several meanings.)");
    }
    Ok(Some(WikiSummary {
        title: raw.title,
        extract,
        url,
    }))
}

/// Strip tags and decode the few entities Wiktionary uses.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_html() {
        assert_eq!(
            html_to_text(r#"A <a href="/wiki/x">large</a>&nbsp;<b>cat</b> &amp; co."#),
            "A large cat & co."
        );
    }

    #[test]
    fn languages() {
        assert_eq!(primary_lang(Some("en-GB")), "en");
        assert_eq!(primary_lang(Some("FR")), "fr");
        assert_eq!(primary_lang(Some("x.evil.com/")), "en");
        assert_eq!(primary_lang(None), "en");
    }

    #[test]
    fn encodes_terms() {
        let u = endpoint("en.wiktionary.org", "api/rest_v1/page/definition", "a/b c?").unwrap();
        assert_eq!(
            u,
            "https://en.wiktionary.org/api/rest_v1/page/definition/a%2Fb%20c%3F"
        );
    }

    #[test]
    fn rejects_long_or_empty() {
        assert!(lookup("  ...  ", None).is_err());
        assert!(lookup(&"word ".repeat(40), None).is_err());
    }
}
