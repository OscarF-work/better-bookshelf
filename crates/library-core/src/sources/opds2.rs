//! OPDS 2.0 (JSON) catalog parsing.
//!
//! An OPDS 2 feed is a JSON object with `metadata`, `links`, and any of
//! `navigation`, `publications` and `groups` (each group holding its own
//! navigation and publications). A single publication document
//! (`application/opds-publication+json`) is read as a one-entry feed.
//! Everything is mapped onto the same [`Feed`] the OPDS 1 parser returns, so
//! the rest of the app doesn't care which version a catalog speaks.

use serde_json::{Map, Value};

use super::opds::{
    finish_entry, format_for_mime, resolve, Acquisition, Feed, FeedEntry, FeedGroup, SearchLink,
};
use crate::error::{Error, Result};

const ACQUISITION: &str = "http://opds-spec.org/acquisition";

pub fn parse_feed(body: &[u8], url: &str) -> Result<Feed> {
    let body = body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(body);
    let v: Value = serde_json::from_slice(body).map_err(|e| {
        Error::Invalid(format!("the catalog sent JSON that couldn't be read ({e})"))
    })?;
    let Some(root) = v.as_object() else {
        return Err(not_opds2());
    };
    let known = ["metadata", "links", "navigation", "publications", "groups"];
    if !known.iter().any(|k| root.contains_key(*k)) {
        return Err(not_opds2());
    }

    let mut feed = Feed {
        url: url.to_string(),
        title: root
            .get("metadata")
            .and_then(|m| m.get("title"))
            .and_then(text)
            .unwrap_or_default(),
        ..Default::default()
    };

    let is_feed = ["navigation", "publications", "groups"]
        .iter()
        .any(|k| root.contains_key(*k));
    if !is_feed
        && root
            .get("metadata")
            .is_some_and(|m| m.get("title").is_some())
    {
        // A single publication document: show it as a feed with one entry.
        let entry = publication(root, url, None);
        if feed.title.is_empty() {
            feed.title = entry.title.clone();
        }
        // Its own "self" link points back here; don't offer it as navigation.
        let mut entry = entry;
        if entry.navigation.as_deref() == Some(url) {
            entry.navigation = None;
        }
        feed.entries.push(entry);
        return Ok(feed);
    }

    for l in links(root) {
        let Some(href) = l.href() else { continue };
        if l.has_rel("next") {
            feed.next = feed.next.or(resolve(url, href));
        } else if l.has_rel("previous") || l.has_rel("prev") {
            feed.previous = feed.previous.or(resolve(url, href));
        } else if l.has_rel("search") && feed.search_link.is_none() {
            feed.search_link = search_link(&l, url, href);
        }
    }

    collect(root, url, None, &mut feed.entries);
    for g in root
        .get("groups")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(g) = g.as_object() else { continue };
        let meta = g.get("metadata");
        let more = links(g)
            .find(|l| l.has_rel("self") || l.has_rel("alternate") || l.rels.is_empty())
            .and_then(|l| l.href().and_then(|h| resolve(url, h)));
        let index = feed.groups.len();
        feed.groups.push(FeedGroup {
            title: meta
                .and_then(|m| m.get("title"))
                .and_then(text)
                .unwrap_or_default(),
            count: meta
                .and_then(|m| m.get("numberOfItems"))
                .and_then(Value::as_u64),
            more,
        });
        collect(g, url, Some(index), &mut feed.entries);
    }
    Ok(feed)
}

fn not_opds2() -> Error {
    Error::Invalid(
        "the address returned JSON, but not an OPDS 2 catalog feed. Check the catalog address."
            .into(),
    )
}

/// Navigation items and publications of a feed or group.
fn collect(obj: &Map<String, Value>, base: &str, group: Option<usize>, out: &mut Vec<FeedEntry>) {
    for n in obj
        .get("navigation")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(n) = n.as_object() else { continue };
        let l = Link::from(n);
        if l.templated {
            continue;
        }
        let Some(href) = l.href().and_then(|h| resolve(base, h)) else {
            continue;
        };
        out.push(FeedEntry {
            id: href.clone(),
            title: n.get("title").and_then(text).unwrap_or_default(),
            authors: Vec::new(),
            summary: n
                .get("properties")
                .and_then(|p| p.get("description"))
                .and_then(text),
            thumbnail: None,
            navigation: Some(href),
            acquisitions: Vec::new(),
            group,
        });
    }
    for p in obj
        .get("publications")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(p) = p.as_object() {
            out.push(publication(p, base, group));
        }
    }
}

fn publication(p: &Map<String, Value>, base: &str, group: Option<usize>) -> FeedEntry {
    let meta = p.get("metadata");
    let field = |k: &str| meta.and_then(|m| m.get(k));
    let mut entry = FeedEntry {
        id: field("identifier").and_then(text).unwrap_or_default(),
        title: field("title").and_then(text).unwrap_or_default(),
        authors: contributors(field("author")),
        summary: field("description")
            .and_then(text)
            .map(|s| crate::formats::epub_strip_tags(&s))
            .filter(|s| !s.is_empty()),
        thumbnail: None,
        navigation: None,
        acquisitions: Vec::new(),
        group,
    };
    for l in links(p) {
        if l.templated {
            continue;
        }
        let Some(href) = l.href().and_then(|h| resolve(base, h)) else {
            continue;
        };
        if let Some(rel) = l.rels.iter().find(|r| r.starts_with(ACQUISITION)) {
            let rel = rel.as_str();
            entry.acquisitions.push(Acquisition {
                url: href,
                mime: l.ty.clone(),
                format: format_for_mime(&l.ty),
                open: rel == ACQUISITION || rel.ends_with("/open-access"),
            });
        } else if (l.has_rel("self") || l.has_rel("alternate")) && is_opds_json(&l.ty) {
            entry.navigation.get_or_insert(href);
        }
    }
    entry.thumbnail = thumbnail(p.get("images"), base);
    if entry.id.is_empty() {
        entry.id = entry
            .navigation
            .clone()
            .or_else(|| entry.acquisitions.first().map(|a| a.url.clone()))
            .unwrap_or_default();
    }
    finish_entry(&mut entry);
    entry
}

/// The smallest image that's still big enough for a list thumbnail,
/// or the first one (the cover) when sizes aren't given.
fn thumbnail(images: Option<&Value>, base: &str) -> Option<String> {
    let imgs: Vec<(&str, Option<u64>)> = images
        .and_then(Value::as_array)?
        .iter()
        .filter_map(|i| {
            let href = i.get("href")?.as_str()?;
            let w = i.get("width").and_then(Value::as_u64);
            Some((href, w))
        })
        .collect();
    let pick = imgs
        .iter()
        .filter(|(_, w)| w.is_some_and(|w| w >= 120))
        .min_by_key(|(_, w)| *w)
        .or(imgs.first())?;
    resolve(base, pick.0)
}

/// `author` may be a name, an object with a `name`, or a list of either.
fn contributors(v: Option<&Value>) -> Vec<String> {
    let one = |c: &Value| match c {
        Value::Object(o) => o.get("name").and_then(text),
        other => text(other),
    };
    match v {
        Some(Value::Array(a)) => a.iter().filter_map(one).collect(),
        Some(c) => one(c).into_iter().collect(),
        None => Vec::new(),
    }
    .into_iter()
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty())
    .collect()
}

/// A plain string, or a language map such as `{"en": "Title", "fr": "Titre"}`
/// (English preferred, else the first entry).
fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Object(m) => m
            .get("en")
            .or_else(|| m.iter().find(|(k, _)| k.starts_with("en")).map(|(_, v)| v))
            .or_else(|| m.values().next())
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string()),
        _ => None,
    }
    .filter(|s| !s.is_empty())
}

fn is_opds_json(ty: &str) -> bool {
    let t = ty.to_ascii_lowercase();
    t.starts_with("application/opds+json") || t.starts_with("application/opds-publication+json")
}

fn search_link(l: &Link, base: &str, href: &str) -> Option<SearchLink> {
    let ty = l.ty.to_ascii_lowercase();
    if ty.contains("opensearchdescription") {
        return resolve(base, href).map(SearchLink::Description);
    }
    if l.templated || href.contains('{') {
        if href.contains("{searchTerms}") {
            // An OpenSearch-style template inside an OPDS 2 feed.
            return resolve_template(base, href).map(SearchLink::Template);
        }
        return Some(SearchLink::UriTemplate {
            template: href.to_string(),
            base: base.to_string(),
        });
    }
    None
}

/// Make a `{searchTerms}` template absolute without mangling its braces.
fn resolve_template(base: &str, t: &str) -> Option<String> {
    let marker = "SEARCHTERMSPLACEHOLDER";
    resolve(base, &t.replace("{searchTerms}", marker)).map(|u| u.replace(marker, "{searchTerms}"))
}

struct Link<'a> {
    href: Option<&'a str>,
    rels: Vec<String>,
    ty: String,
    templated: bool,
}

impl<'a> Link<'a> {
    fn from(o: &'a Map<String, Value>) -> Self {
        let rels = match o.get("rel") {
            Some(Value::String(s)) => s.split_whitespace().map(str::to_string).collect(),
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            _ => Vec::new(),
        };
        Link {
            href: o.get("href").and_then(Value::as_str).map(str::trim),
            rels,
            ty: o
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            templated: o.get("templated").and_then(Value::as_bool).unwrap_or(false),
        }
    }

    fn href(&self) -> Option<&'a str> {
        self.href.filter(|h| !h.is_empty())
    }

    fn has_rel(&self, r: &str) -> bool {
        self.rels.iter().any(|x| x == r)
    }
}

fn links(o: &Map<String, Value>) -> impl Iterator<Item = Link<'_>> {
    o.get("links")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .map(Link::from)
}

/// Expand an RFC 6570 URI template such as `search.json{?query}` or
/// `/search{?query,title,author}`. Only `query` (and the OpenSearch name
/// `searchTerms`) get a value; every other variable is left undefined, which
/// the RFC says to drop from the result.
pub fn expand_uri_template(template: &str, query: &str) -> String {
    let mut out = String::with_capacity(template.len() + query.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        expand_expr(&after[..end], query, &mut out);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn expand_expr(expr: &str, query: &str, out: &mut String) {
    let (op, vars) = match expr.chars().next() {
        Some(c @ ('+' | '#' | '.' | '/' | ';' | '?' | '&')) => (Some(c), &expr[1..]),
        _ => (None, expr),
    };
    let (first, sep, named, empty_eq, reserved) = match op {
        None => ("", ",", false, "", false),
        Some('+') => ("", ",", false, "", true),
        Some('#') => ("#", ",", false, "", true),
        Some('.') => (".", ".", false, "", false),
        Some('/') => ("/", "/", false, "", false),
        Some(';') => (";", ";", true, "", false),
        Some('?') => ("?", "&", true, "=", false),
        _ => ("&", "&", true, "=", false),
    };
    let mut parts = Vec::new();
    for var in vars.split(',') {
        // Prefix (`:3`) and explode (`*`) modifiers don't matter for a single
        // string value, apart from the prefix length.
        let (name, prefix) = match var.split_once(':') {
            Some((n, p)) => (n, p.parse::<usize>().ok()),
            None => (var.trim_end_matches('*'), None),
        };
        let name = name.trim();
        if name != "query" && name != "searchTerms" {
            continue;
        }
        let value: String = match prefix {
            Some(n) => query.chars().take(n).collect(),
            None => query.to_string(),
        };
        let enc = pct_encode(&value, reserved);
        parts.push(if named {
            if value.is_empty() {
                format!("{name}{empty_eq}")
            } else {
                format!("{name}={enc}")
            }
        } else {
            enc
        });
    }
    if !parts.is_empty() {
        out.push_str(first);
        out.push_str(&parts.join(sep));
    }
}

fn pct_encode(s: &str, reserved: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let keep = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'.' | b'_' | b'~')
            || (reserved && b":/?#[]@!$&'()*+,;=".contains(&b));
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::Format;

    const FEED: &str = r#"{
      "metadata": {"title": "My Catalog", "numberOfItems": 40, "itemsPerPage": 2},
      "links": [
        {"rel": "self", "href": "root.json", "type": "application/opds+json"},
        {"rel": "search", "href": "search.json{?query}", "type": "application/opds+json", "templated": true},
        {"rel": ["next"], "href": "root.json?page=2", "type": "application/opds+json"}
      ],
      "navigation": [
        {"href": "new.json", "title": "New books", "type": "application/opds+json", "rel": "current"},
        {"href": "{x}", "title": "Bad", "templated": true}
      ],
      "groups": [
        {"metadata": {"title": "Books", "numberOfItems": 3}, "publications": []},
        {"metadata": {"title": "Featured"},
         "links": [{"rel": "self", "href": "/featured.json", "type": "application/opds+json"}],
         "publications": [{
           "metadata": {"identifier": "urn:isbn:1", "title": {"fr": "Le Livre", "en": "The Book"},
                        "author": [{"name": "A. Writer"}, "B. Writer"],
                        "description": "<p>A <b>good</b> one</p>"},
           "links": [
             {"rel": "self", "href": "pubs/1.json", "type": "application/opds-publication+json"},
             {"rel": "http://opds-spec.org/acquisition/buy", "href": "buy", "type": "application/epub+zip"},
             {"rel": "http://opds-spec.org/acquisition/open-access", "href": "files/1.epub", "type": "application/epub+zip"},
             {"rel": "http://opds-spec.org/acquisition", "href": "files/1.pdf", "type": "application/pdf"},
             {"rel": "http://opds-spec.org/acquisition", "href": "javascript:alert(1)", "type": "application/pdf"}
           ],
           "images": [
             {"href": "covers/1-big.jpg", "type": "image/jpeg", "width": 1400},
             {"href": "covers/1-small.jpg", "type": "image/jpeg", "width": 200},
             {"href": "covers/1-tiny.jpg", "type": "image/jpeg", "width": 40}
           ]
         }]}
      ]
    }"#;

    #[test]
    fn parses_feed() {
        let f = parse_feed(FEED.as_bytes(), "https://ex.org/opds/root.json").unwrap();
        assert_eq!(f.title, "My Catalog");
        assert_eq!(
            f.next.as_deref(),
            Some("https://ex.org/opds/root.json?page=2")
        );
        assert_eq!(
            f.search_link,
            Some(SearchLink::UriTemplate {
                template: "search.json{?query}".into(),
                base: "https://ex.org/opds/root.json".into()
            })
        );
        assert_eq!(f.entries.len(), 2);
        let nav = &f.entries[0];
        assert_eq!(nav.title, "New books");
        assert_eq!(
            nav.navigation.as_deref(),
            Some("https://ex.org/opds/new.json")
        );
        assert_eq!(nav.group, None);

        assert_eq!(f.groups.len(), 2);
        assert_eq!(f.groups[0].title, "Books");
        assert_eq!(f.groups[0].count, Some(3));
        assert_eq!(f.groups[0].more, None);
        assert_eq!(
            f.groups[1].more.as_deref(),
            Some("https://ex.org/featured.json")
        );

        let b = &f.entries[1];
        assert_eq!(b.group, Some(1));
        assert_eq!(b.id, "urn:isbn:1");
        assert_eq!(b.title, "The Book");
        assert_eq!(b.authors, vec!["A. Writer", "B. Writer"]);
        assert_eq!(b.summary.as_deref(), Some("A good one"));
        assert_eq!(
            b.thumbnail.as_deref(),
            Some("https://ex.org/opds/covers/1-small.jpg")
        );
        // Free links only (paid ones dropped), EPUB first, and the details link
        // isn't offered once there's something to download.
        let urls: Vec<_> = b.acquisitions.iter().map(|a| a.url.as_str()).collect();
        assert_eq!(
            urls,
            vec![
                "https://ex.org/opds/files/1.epub",
                "https://ex.org/opds/files/1.pdf"
            ]
        );
        assert_eq!(b.acquisitions[0].format, Some(Format::Epub));
        assert_eq!(b.navigation, None);
    }

    #[test]
    fn single_publication_document() {
        let doc = r#"{"metadata": {"title": "Only Book", "author": "Someone"},
          "links": [
            {"rel": "self", "href": "https://ex.org/p/1.json", "type": "application/opds-publication+json"},
            {"rel": "http://opds-spec.org/acquisition/open-access", "href": "/f/1.epub", "type": "application/epub+zip"}
          ],
          "images": [{"href": "/c/1.jpg"}]}"#;
        let f = parse_feed(doc.as_bytes(), "https://ex.org/p/1.json").unwrap();
        assert_eq!(f.title, "Only Book");
        assert_eq!(f.entries.len(), 1);
        assert_eq!(f.entries[0].authors, vec!["Someone"]);
        assert_eq!(f.entries[0].acquisitions[0].url, "https://ex.org/f/1.epub");
        assert_eq!(
            f.entries[0].thumbnail.as_deref(),
            Some("https://ex.org/c/1.jpg")
        );
    }

    #[test]
    fn rejects_other_json() {
        let e = parse_feed(br#"{"md5": "abc", "download_url": "x"}"#, "https://ex.org/")
            .unwrap_err()
            .to_string();
        assert!(e.contains("not an OPDS 2 catalog"), "{e}");
        let e = parse_feed(b"[1,2]", "https://ex.org/")
            .unwrap_err()
            .to_string();
        assert!(e.contains("not an OPDS 2 catalog"), "{e}");
        let e = parse_feed(b"{oops", "https://ex.org/")
            .unwrap_err()
            .to_string();
        assert!(e.contains("couldn't be read"), "{e}");
    }

    #[test]
    fn search_links() {
        let osd = r#"{"metadata":{"title":"x"},"links":[
          {"rel":"search","href":"/osd.xml","type":"application/opensearchdescription+xml"}],
          "publications":[]}"#;
        let f = parse_feed(osd.as_bytes(), "https://ex.org/a/b.json").unwrap();
        assert_eq!(
            f.search_link,
            Some(SearchLink::Description("https://ex.org/osd.xml".into()))
        );
        let os = r#"{"metadata":{"title":"x"},"links":[
          {"rel":"search","href":"s?q={searchTerms}","type":"application/opds+json","templated":true}],
          "publications":[]}"#;
        let f = parse_feed(os.as_bytes(), "https://ex.org/a/b.json").unwrap();
        assert_eq!(
            f.search_link,
            Some(SearchLink::Template(
                "https://ex.org/a/s?q={searchTerms}".into()
            ))
        );
    }

    #[test]
    fn expands_uri_templates() {
        assert_eq!(
            expand_uri_template("search.json{?query}", "war & peace"),
            "search.json?query=war%20%26%20peace"
        );
        assert_eq!(
            expand_uri_template("/s{?query,title,author}", "dune"),
            "/s?query=dune"
        );
        assert_eq!(expand_uri_template("/s{?title,author}", "dune"), "/s");
        assert_eq!(
            expand_uri_template("/s?lang=en{&query}", "é"),
            "/s?lang=en&query=%C3%A9"
        );
        assert_eq!(
            expand_uri_template("/search/{query}/page", "a/b"),
            "/search/a%2Fb/page"
        );
        assert_eq!(expand_uri_template("/s{?query}", ""), "/s?query=");
        assert_eq!(
            expand_uri_template("/s{?query:3}", "abcdef"),
            "/s?query=abc"
        );
        assert_eq!(expand_uri_template("/x{/query}", "y"), "/x/y");
    }
}
