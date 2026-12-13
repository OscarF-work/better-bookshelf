//! OPDS 1.x (Atom) catalog parsing.

use serde::Serialize;

use crate::error::Result;
use crate::formats::xml::{self, Element};
use crate::formats::Format;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Acquisition {
    pub url: String,
    pub mime: String,
    /// The library format this file would be imported as, if supported.
    pub format: Option<Format>,
    /// True for open-access or free links; false for "buy"/"borrow"/"sample".
    pub open: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FeedEntry {
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub summary: Option<String>,
    pub thumbnail: Option<String>,
    /// A sub-catalog to open (navigation entries, or a book's own detail feed).
    pub navigation: Option<String>,
    pub acquisitions: Vec<Acquisition>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct Feed {
    pub url: String,
    pub title: String,
    pub entries: Vec<FeedEntry>,
    pub next: Option<String>,
    pub previous: Option<String>,
    /// Search link: either an OpenSearch description URL or a template.
    #[serde(skip)]
    pub search_link: Option<SearchLink>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SearchLink {
    /// An Atom URL template containing `{searchTerms}`.
    Template(String),
    /// An OpenSearch description document to fetch.
    Description(String),
}

pub fn format_for_mime(mime: &str) -> Option<Format> {
    let m = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    Some(match m.as_str() {
        "application/epub+zip" => Format::Epub,
        "application/pdf" => Format::Pdf,
        "application/x-mobipocket-ebook" | "application/x-mobi8-ebook" => Format::Mobi,
        "application/vnd.amazon.ebook" | "application/x-mobi8" | "application/azw3" => Format::Azw3,
        "application/x-fictionbook+xml" | "application/fb2" | "text/fb2+xml" => Format::Fb2,
        "application/x-zip-compressed-fb2" | "application/fb2+zip" => Format::Fbz,
        "application/x-cbz" | "application/vnd.comicbook+zip" => Format::Cbz,
        "application/x-cbr" | "application/vnd.comicbook-rar" => Format::Cbr,
        "text/plain" => Format::Txt,
        _ => return None,
    })
}

/// Rank of a format when several are offered: lower is better.
pub fn preference(f: Option<Format>) -> u8 {
    match f {
        Some(Format::Epub) => 0,
        Some(Format::Azw3) => 1,
        Some(Format::Mobi) => 2,
        Some(Format::Fb2) | Some(Format::Fbz) => 3,
        Some(Format::Cbz) => 4,
        Some(Format::Pdf) => 5,
        Some(Format::Txt) => 6,
        Some(Format::Cbr) => 7,
        None => 9,
    }
}

fn resolve(base: &str, href: &str) -> Option<String> {
    if href.starts_with("data:") {
        return Some(href.to_string());
    }
    let u = url::Url::parse(base).ok()?.join(href).ok()?;
    matches!(u.scheme(), "http" | "https").then(|| u.to_string())
}

fn is_feed_type(t: &str) -> bool {
    t.contains("atom+xml") || t.contains("opds")
}

pub fn parse_feed(body: &[u8], url: &str) -> Result<Feed> {
    let root = xml::parse(&xml::decode(body))?;
    let mut feed = Feed {
        url: url.to_string(),
        title: root
            .child("title")
            .map(Element::deep_text)
            .unwrap_or_default(),
        ..Default::default()
    };
    for l in root.children_named("link") {
        let rel = l.attr("rel").unwrap_or("");
        let ty = l.attr("type").unwrap_or("");
        let Some(href) = l.attr("href").and_then(|h| resolve(url, h)) else {
            continue;
        };
        match rel {
            "next" => feed.next = Some(href),
            "previous" | "prev" => feed.previous = Some(href),
            "search" => {
                if ty.contains("opensearchdescription") {
                    feed.search_link
                        .get_or_insert(SearchLink::Description(href));
                } else if is_feed_type(ty) && href.contains("%7BsearchTerms%7D")
                    || href.contains("{searchTerms}")
                {
                    feed.search_link = Some(SearchLink::Template(
                        href.replace("%7BsearchTerms%7D", "{searchTerms}"),
                    ));
                }
            }
            _ => {}
        }
    }
    for e in root.children_named("entry") {
        let mut entry = FeedEntry {
            id: e.child("id").map(Element::deep_text).unwrap_or_default(),
            title: e.child("title").map(Element::deep_text).unwrap_or_default(),
            authors: e
                .children_named("author")
                .filter_map(|a| a.child("name").map(Element::deep_text))
                .filter(|s| !s.is_empty())
                .collect(),
            summary: e
                .child("summary")
                .or_else(|| e.child("content"))
                .map(|c| crate::formats::epub_strip_tags(&c.deep_text()))
                .filter(|s| !s.is_empty()),
            thumbnail: None,
            navigation: None,
            acquisitions: Vec::new(),
        };
        let mut image = None;
        for l in e.children_named("link") {
            let rel = l.attr("rel").unwrap_or("");
            let ty = l.attr("type").unwrap_or("");
            let Some(href) = l.attr("href").and_then(|h| resolve(url, h)) else {
                continue;
            };
            if rel.starts_with("http://opds-spec.org/acquisition") {
                let format = format_for_mime(ty);
                let open =
                    rel == "http://opds-spec.org/acquisition" || rel.ends_with("/open-access");
                entry.acquisitions.push(Acquisition {
                    url: href,
                    mime: ty.to_string(),
                    format,
                    open,
                });
            } else if rel == "http://opds-spec.org/image/thumbnail"
                || rel == "http://opds-spec.org/thumbnail"
            {
                entry.thumbnail = Some(href);
            } else if rel == "http://opds-spec.org/image" || rel == "http://opds-spec.org/cover" {
                image = Some(href);
            } else if is_feed_type(ty)
                && (rel.is_empty()
                    || rel == "subsection"
                    || rel == "alternate"
                    || rel.starts_with("http://opds-spec.org/sort")
                    || rel == "related"
                    || rel.starts_with("http://opds-spec.org/featured")
                    || rel.starts_with("http://opds-spec.org/recommended")
                    || rel.starts_with("http://opds-spec.org/popular")
                    || rel.starts_with("http://opds-spec.org/new"))
            {
                entry.navigation.get_or_insert(href);
            }
        }
        if entry.thumbnail.is_none() {
            entry.thumbnail = image;
        }
        // Prefer the formats we read best and drop paid links when free ones exist.
        entry
            .acquisitions
            .sort_by_key(|a| (!a.open, preference(a.format)));
        if entry
            .acquisitions
            .iter()
            .any(|a| a.open && a.format.is_some())
        {
            entry.acquisitions.retain(|a| a.open);
        }
        if !entry.acquisitions.is_empty() {
            entry.navigation = entry.navigation.filter(|_| false);
        }
        feed.entries.push(entry);
    }
    Ok(feed)
}

/// Extract an Atom search template from an OpenSearch description document.
pub fn parse_opensearch(body: &[u8], base: &str) -> Option<String> {
    let root = xml::parse(&xml::decode(body)).ok()?;
    let urls: Vec<&Element> = root.children_named("Url").collect();
    let pick = urls
        .iter()
        .find(|u| u.attr("type").is_some_and(|t| t.contains("opds")))
        .or_else(|| {
            urls.iter()
                .find(|u| u.attr("type").is_some_and(|t| t.contains("atom")))
        })?;
    let t = pick.attr("template")?;
    let abs = if t.starts_with("http") {
        t.to_string()
    } else {
        url::Url::parse(base)
            .ok()?
            .join(t)
            .ok()?
            .to_string()
            .replace("%7BsearchTerms%7D", "{searchTerms}")
    };
    abs.contains("{searchTerms}").then_some(abs)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEED: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
<title>Books: test</title>
<link rel="search" type="application/opensearchdescription+xml" href="https://ex.org/osd.xml"/>
<link rel="next" type="application/atom+xml;profile=opds-catalog" href="/s?start=26"/>
<entry><id>urn:a</id><title>Navigation Only</title>
 <link type="application/atom+xml;profile=opds-catalog" rel="subsection" href="/books/1.opds"/></entry>
<entry><id>urn:b</id><title>A Book</title><author><name>Some Writer</name></author>
 <summary>&lt;p&gt;Nice &lt;b&gt;book&lt;/b&gt;&lt;/p&gt;</summary>
 <link rel="http://opds-spec.org/acquisition" type="application/pdf" href="/b.pdf"/>
 <link rel="http://opds-spec.org/acquisition/open-access" type="application/epub+zip" href="/b.epub"/>
 <link rel="http://opds-spec.org/acquisition/buy" type="application/epub+zip" href="/buy"/>
 <link rel="http://opds-spec.org/image/thumbnail" type="image/jpeg" href="/t.jpg"/>
 <link rel="alternate" type="application/atom+xml" href="/books/2.opds"/></entry>
</feed>"#;

    #[test]
    fn parses_feed() {
        let f = parse_feed(FEED.as_bytes(), "https://ex.org/s?q=test").unwrap();
        assert_eq!(f.title, "Books: test");
        assert_eq!(f.next.as_deref(), Some("https://ex.org/s?start=26"));
        assert_eq!(
            f.search_link,
            Some(SearchLink::Description("https://ex.org/osd.xml".into()))
        );
        assert_eq!(
            f.entries[0].navigation.as_deref(),
            Some("https://ex.org/books/1.opds")
        );
        assert!(f.entries[0].acquisitions.is_empty());
        let b = &f.entries[1];
        assert_eq!(b.authors, vec!["Some Writer"]);
        assert_eq!(b.summary.as_deref(), Some("Nice book"));
        assert_eq!(b.thumbnail.as_deref(), Some("https://ex.org/t.jpg"));
        assert_eq!(b.navigation, None);
        let urls: Vec<_> = b.acquisitions.iter().map(|a| a.url.as_str()).collect();
        assert_eq!(urls, vec!["https://ex.org/b.epub", "https://ex.org/b.pdf"]);
        assert_eq!(b.acquisitions[0].format, Some(Format::Epub));
    }

    #[test]
    fn parses_opensearch() {
        let osd = r#"<OpenSearchDescription xmlns="http://a9.com/-/spec/opensearch/1.1/">
          <Url type="text/html" template="https://ex.org/html?q={searchTerms}"/>
          <Url type="application/atom+xml;profile=opds-catalog" template="/opds/search?q={searchTerms}&amp;p={startPage?}"/>
        </OpenSearchDescription>"#;
        assert_eq!(
            parse_opensearch(osd.as_bytes(), "https://ex.org/osd.xml").as_deref(),
            Some("https://ex.org/opds/search?q={searchTerms}&p={startPage?}")
        );
    }
}
