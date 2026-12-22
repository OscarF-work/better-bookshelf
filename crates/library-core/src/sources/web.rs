//! "web" sources: sites that have an ordinary HTML search page but no OPDS
//! feed. The extension says, with CSS selectors, where each result and its
//! title, authors, cover and links sit on the page. The app fetches the page
//! and reads those parts out. Like the rest of the manifest this is data, not
//! code: selectors can only pick text and attributes out of a page.
//!
//! ```json
//! "kind": "web",
//! "search": "https://example.org/search?q={searchTerms}",
//! "results": {
//!   "item": "li.book",
//!   "title": ".title",
//!   "authors": ".author",
//!   "cover": "img",
//!   "link": "a.details",
//!   "next": "a[rel=next]"
//! },
//! "book": {
//!   "downloads": "a.download"
//! }
//! ```
//!
//! A rule is a CSS selector, optionally followed by `@attribute`. Without an
//! attribute, text fields take the element's text, `cover` takes `src`, and
//! links take `href`. A rule that is only `@attribute` reads the item element
//! itself. `@text` reads the element's text, for XML feeds that hold an address
//! as text (`<guid>https://…</guid>`) instead of in an attribute.
//!
//! Search pages are read with `results`. A result's `link` opens its book
//! page, which is read with `book`. The app marks book page addresses with a
//! `#bookshelf-book` fragment so it knows which rules to use; the fragment is
//! removed before the page is fetched.

use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};

use super::opds::{format_for_mime, preference, Acquisition, Feed, FeedEntry};
use crate::error::{Error, Result};
use crate::formats::audio::AUDIO_EXTENSIONS;
use crate::formats::Format;

/// Rules for a page that lists books (search results or a catalog page).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ResultsRules {
    /// Each element this matches is one result. The other rules (except
    /// `next`) are looked up inside it.
    pub item: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authors: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    /// The result's own page, read with the `book` rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// Download links right on the results page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloads: Option<String>,
    /// The next page of results, looked up in the whole page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// Rules for one book's page. All are looked up in the whole page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct BookRules {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authors: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    pub downloads: String,
}

/// Fragment that marks an address as a book page.
pub const BOOK_MARK: &str = "bookshelf-book";

const MAX_ITEMS: usize = 200;
const MAX_DOWNLOADS: usize = 30;
const MAX_AUTHORS: usize = 20;
const MAX_SUMMARY: usize = 2000;
const MAX_RULE: usize = 500;

#[derive(Clone, Copy)]
enum Reads {
    Text,
    Src,
    Href,
}

/// A parsed rule: a selector (none means the scope element itself) and what
/// to read from the matched element.
struct Rule {
    sel: Option<Selector>,
    attr: Option<String>,
}

impl Rule {
    fn parse(field: &str, text: &str, default: Reads) -> Result<Rule> {
        let bad = |why: String| Error::Invalid(format!("source manifest: {field}: {why}"));
        let text = text.trim();
        if text.is_empty() {
            return Err(bad("the rule is empty".into()));
        }
        if text.len() > MAX_RULE {
            return Err(bad("the rule is too long".into()));
        }
        let (sel_text, attr) = match split_attr(text) {
            Some((s, a)) => (s.trim(), Some(a.to_ascii_lowercase())),
            None => (text, None),
        };
        let attr = match attr {
            Some(a) if a == "text" => None,
            Some(a) => Some(a),
            None => match default {
                Reads::Text => None,
                Reads::Src => Some("src".into()),
                Reads::Href => Some("href".into()),
            },
        };
        let sel =
            if sel_text.is_empty() {
                None
            } else {
                Some(Selector::parse(sel_text).map_err(|e| {
                    bad(format!("\"{sel_text}\" is not a valid CSS selector ({e})"))
                })?)
            };
        Ok(Rule { sel, attr })
    }

    fn opt(field: &str, text: &Option<String>, default: Reads) -> Result<Option<Rule>> {
        text.as_deref()
            .map(|t| Rule::parse(field, t, default))
            .transpose()
    }

    fn matches<'a>(
        &'a self,
        scope: ElementRef<'a>,
    ) -> Box<dyn Iterator<Item = ElementRef<'a>> + 'a> {
        match &self.sel {
            Some(s) => Box::new(scope.select(s)),
            None => Box::new(std::iter::once(scope)),
        }
    }

    fn value(&self, el: ElementRef) -> Option<String> {
        let v = match &self.attr {
            Some(a) if a == "srcset" || a.ends_with("-srcset") => el
                .value()
                .attr(a)
                .and_then(|s| s.split(',').next())
                .and_then(|s| s.split_whitespace().next())
                .map(str::to_string),
            Some(a) => el.value().attr(a).map(|s| s.trim().to_string()),
            None => Some(text_of(el)),
        }?;
        (!v.is_empty()).then_some(v)
    }

    fn first(&self, scope: ElementRef) -> Option<String> {
        self.matches(scope).find_map(|e| self.value(e))
    }

    fn all(&self, scope: ElementRef, limit: usize) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for v in self.matches(scope).filter_map(|e| self.value(e)) {
            if !out.contains(&v) {
                out.push(v);
                if out.len() >= limit {
                    break;
                }
            }
        }
        out
    }
}

/// Split `"a.link @href"` into the selector and attribute. An `@` inside
/// brackets or quotes belongs to the selector.
fn split_attr(text: &str) -> Option<(&str, &str)> {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut at = None;
    for (i, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '[' | '(') => depth += 1,
            (None, ']' | ')') => depth -= 1,
            (None, '@') if depth == 0 => at = Some(i),
            _ => {}
        }
    }
    let i = at?;
    let name = &text[i + 1..];
    let ok = !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'));
    ok.then(|| (&text[..i], name))
}

/// A summary as plain text. Feeds often hold escaped HTML ("Read by&lt;br&gt;…").
fn summary_text(s: String) -> String {
    if s.contains('<') && s.contains('>') {
        text_of(Html::parse_fragment(&s).root_element())
    } else {
        s
    }
}

fn text_of(el: ElementRef) -> String {
    el.text()
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

struct Results {
    item: Selector,
    title: Option<Rule>,
    authors: Option<Rule>,
    summary: Option<Rule>,
    cover: Option<Rule>,
    link: Option<Rule>,
    downloads: Option<Rule>,
    next: Option<Rule>,
}

impl Results {
    fn compile(r: &ResultsRules) -> Result<Results> {
        let item = match Rule::parse("results.item", &r.item, Reads::Text)? {
            Rule {
                sel: Some(s),
                attr: None,
            } => s,
            _ => {
                return Err(Error::Invalid(
                    "source manifest: results.item must be a CSS selector without @attribute"
                        .into(),
                ))
            }
        };
        Ok(Results {
            item,
            title: Rule::opt("results.title", &r.title, Reads::Text)?,
            authors: Rule::opt("results.authors", &r.authors, Reads::Text)?,
            summary: Rule::opt("results.summary", &r.summary, Reads::Text)?,
            cover: Rule::opt("results.cover", &r.cover, Reads::Src)?,
            link: Rule::opt("results.link", &r.link, Reads::Href)?,
            downloads: Rule::opt("results.downloads", &r.downloads, Reads::Href)?,
            next: Rule::opt("results.next", &r.next, Reads::Href)?,
        })
    }
}

struct Book {
    title: Option<Rule>,
    authors: Option<Rule>,
    summary: Option<Rule>,
    cover: Option<Rule>,
    downloads: Rule,
}

impl Book {
    fn compile(b: &BookRules) -> Result<Book> {
        Ok(Book {
            title: Rule::opt("book.title", &b.title, Reads::Text)?,
            authors: Rule::opt("book.authors", &b.authors, Reads::Text)?,
            summary: Rule::opt("book.summary", &b.summary, Reads::Text)?,
            cover: Rule::opt("book.cover", &b.cover, Reads::Src)?,
            downloads: Rule::parse("book.downloads", &b.downloads, Reads::Href)?,
        })
    }
}

/// Check the rules when an extension is installed.
pub fn validate(results: &ResultsRules, book: Option<&BookRules>) -> Result<()> {
    let r = Results::compile(results)?;
    if let Some(b) = book {
        Book::compile(b)?;
    }
    if r.downloads.is_none() && !(r.link.is_some() && book.is_some()) {
        return Err(Error::Invalid(
            "source manifest: a web source needs results.downloads, or results.link together with book rules"
                .into(),
        ));
    }
    Ok(())
}

/// The address to fetch, and whether it is a book page.
pub fn split_target(url: &str) -> (String, bool) {
    match url::Url::parse(url) {
        Ok(mut u) => {
            let book = u.fragment() == Some(BOOK_MARK);
            u.set_fragment(None);
            (u.to_string(), book)
        }
        Err(_) => (url.to_string(), false),
    }
}

/// Decode a page to text: the charset from the header, else a byte order
/// mark, else a `<meta charset>` near the top, else UTF-8.
pub fn decode(body: &[u8], content_type: &str) -> String {
    let label = charset_param(content_type).or_else(|| sniff_meta_charset(body));
    let enc = label
        .and_then(|l| encoding_rs::Encoding::for_label(l.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    let (text, _, _) = enc.decode(body);
    let text = text.into_owned();
    if is_xml(&text) {
        close_empty_tags(&text)
    } else {
        text
    }
}

/// An XML feed or API answer, as opposed to a web page (XHTML included).
fn is_xml(text: &str) -> bool {
    let start = text.trim_start_matches('\u{feff}').trim_start();
    let head: String = start.chars().take(1000).collect::<String>().to_lowercase();
    head.starts_with("<?xml") && !head.contains("<html")
}

/// Write `<x/>` as `<x></x>`. The HTML reader ignores the slash, so an empty
/// XML element would swallow everything after it.
fn close_empty_tags(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len() + xml.len() / 16);
    let mut rest = xml;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let named = rest[1..].starts_with(|c: char| c.is_alphabetic() || c == '_');
        if !named {
            // An end tag, comment or declaration: step over the bracket.
            out.push('<');
            rest = &rest[1..];
            continue;
        }
        let name_len = rest[1..]
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '>' | '<'))
            .unwrap_or(0);
        let mut quote = None;
        let end = rest.char_indices().skip(1).find_map(|(i, c)| {
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (None, '"' | '\'') => quote = Some(c),
                (None, '>') => return Some(i),
                _ => {}
            }
            None
        });
        let Some(end) = end else { break };
        if rest[..end].ends_with('/') {
            let name = &rest[1..1 + name_len];
            out.push_str(&rest[..end - 1]);
            out.push_str("></");
            out.push_str(name);
            out.push('>');
        } else {
            out.push_str(&rest[..=end]);
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

fn charset_param(ct: &str) -> Option<String> {
    ct.split(';').skip(1).find_map(|p| {
        let (k, v) = p.split_once('=')?;
        k.trim()
            .eq_ignore_ascii_case("charset")
            .then(|| v.trim().trim_matches(['"', '\'']).to_string())
    })
}

fn sniff_meta_charset(body: &[u8]) -> Option<String> {
    let head = String::from_utf8_lossy(&body[..body.len().min(2048)]).to_ascii_lowercase();
    let i = head.find("charset=")? + "charset=".len();
    let rest = head[i..].trim_start_matches(['"', '\'']);
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .unwrap_or(rest.len());
    (end > 0).then(|| rest[..end].to_string())
}

/// Refuse things that are clearly not web pages, with a useful message.
fn check_page(body: &[u8], content_type: &str) -> Result<()> {
    let ct = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if body.iter().all(u8::is_ascii_whitespace) {
        return Err(Error::Invalid("the address returned an empty page".into()));
    }
    if ct.is_empty() || ct.contains("html") || ct.contains("xml") || ct == "text/plain" {
        return Ok(());
    }
    Err(Error::Invalid(format!(
        "the address returned \"{ct}\", not a web page. Check the source's addresses."
    )))
}

fn base_url(doc: &Html, page_url: &str) -> url::Url {
    let page =
        url::Url::parse(page_url).unwrap_or_else(|_| url::Url::parse("about:blank").unwrap());
    let sel = Selector::parse("base[href]").unwrap();
    doc.select(&sel)
        .next()
        .and_then(|b| b.value().attr("href"))
        .and_then(|h| page.join(h.trim()).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .unwrap_or(page)
}

/// Resolve a link from the page. Only http(s) results are kept.
fn resolve(base: &url::Url, href: &str) -> Option<url::Url> {
    let u = base.join(href.trim()).ok()?;
    matches!(u.scheme(), "http" | "https").then_some(u)
}

fn resolve_plain(base: &url::Url, href: &str) -> Option<String> {
    resolve(base, href).map(|mut u| {
        u.set_fragment(None);
        u.to_string()
    })
}

fn book_link(base: &url::Url, href: &str) -> Option<String> {
    resolve(base, href).map(|mut u| {
        u.set_fragment(Some(BOOK_MARK));
        u.to_string()
    })
}

fn clip(s: String, max: usize) -> String {
    if s.chars().count() <= max {
        return s;
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// Format of a download link: from its `type` attribute, else from the
/// address (`book.epub`, `1342.epub3.images`, `x.fb2.zip`), else from the
/// link text ("EPUB (older e-readers)").
fn guess_format(type_attr: Option<&str>, url: &str, text: &str) -> (String, Option<Format>) {
    if let Some(t) = type_attr.filter(|t| t.contains('/')) {
        if let Some(f) = format_for_mime(t) {
            return (t.trim().to_string(), Some(f));
        }
    }
    let name = url::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.path_segments()
                .and_then(|mut s| s.next_back().map(str::to_string))
        })
        .unwrap_or_default()
        .to_ascii_lowercase();
    if let Some(m) = type_attr.and_then(audio_type) {
        return (m.to_string(), Some(Format::Audio));
    }
    let from_token = |t: &str| -> Option<Format> {
        Some(match t {
            "epub" | "epub3" => Format::Epub,
            "pdf" => Format::Pdf,
            "mobi" | "prc" | "azw" => Format::Mobi,
            "azw3" | "kf8" => Format::Azw3,
            "fb2" => Format::Fb2,
            "fbz" => Format::Fbz,
            "cbz" => Format::Cbz,
            "cbr" => Format::Cbr,
            "txt" => Format::Txt,
            _ if AUDIO_EXTENSIONS.contains(&t) => Format::Audio,
            _ => return None,
        })
    };
    let f = if name.ends_with(".fb2.zip") {
        Some(Format::Fbz)
    } else {
        name.split('.')
            .skip(1)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .find_map(from_token)
    }
    .or_else(|| {
        text.to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .find_map(from_token)
    });
    // An audiobook as a zip of its chapters. The importer checks what's inside.
    let zip = name.ends_with(".zip") && f.is_none_or(|f| f == Format::Audio);
    match f {
        _ if zip => (AUDIO_ZIP.to_string(), Some(Format::Audio)),
        Some(Format::Audio) => (audio_mime(&name, text).to_string(), f),
        Some(f) => (mime_for(f).to_string(), Some(f)),
        None => (
            type_attr
                .filter(|t| t.contains('/'))
                .unwrap_or("application/octet-stream")
                .trim()
                .to_string(),
            None,
        ),
    }
}

const AUDIO_ZIP: &str = "application/zip";
const M4B: &str = "audio/mp4";

/// The type of a single audio file, from its name, else the link's text.
fn audio_mime(name: &str, text: &str) -> &'static str {
    let text = text.to_ascii_lowercase();
    let mp4 = |s: &str| {
        s.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|t| t == "m4b" || t == "m4a")
    };
    let named = name
        .rsplit('.')
        .next()
        .is_some_and(|e| AUDIO_EXTENSIONS.contains(&e));
    if mp4(if named { name } else { &text }) {
        M4B
    } else {
        "audio/mpeg"
    }
}

/// A link's `type` attribute, if it names audio.
fn audio_type(t: &str) -> Option<&'static str> {
    let t = t.split(';').next()?.trim().to_ascii_lowercase();
    match t.as_str() {
        "audio/mp4" | "audio/x-m4b" | "audio/x-m4a" | "audio/m4b" | "audio/m4a" => Some(M4B),
        t if t.starts_with("audio/") => Some("audio/mpeg"),
        _ => None,
    }
}

fn mime_for(f: Format) -> &'static str {
    match f {
        Format::Epub => "application/epub+zip",
        Format::Pdf => "application/pdf",
        Format::Mobi => "application/x-mobipocket-ebook",
        Format::Azw3 => "application/vnd.amazon.ebook",
        Format::Fb2 => "application/x-fictionbook+xml",
        Format::Fbz => "application/fb2+zip",
        Format::Cbz => "application/vnd.comicbook+zip",
        Format::Cbr => "application/vnd.comicbook-rar",
        Format::Txt => "text/plain",
        Format::Audio => "audio/mpeg",
    }
}

fn downloads(rule: &Rule, scope: ElementRef, base: &url::Url) -> Vec<Acquisition> {
    let mut out: Vec<Acquisition> = Vec::new();
    for el in rule.matches(scope) {
        let Some(href) = rule.value(el) else { continue };
        let Some(url) = resolve_plain(base, &href) else {
            continue;
        };
        if out.iter().any(|a| a.url == url) {
            continue;
        }
        let (mime, format) = guess_format(el.value().attr("type"), &url, &text_of(el));
        out.push(Acquisition {
            url,
            mime,
            format,
            open: true,
        });
        if out.len() >= MAX_DOWNLOADS {
            break;
        }
    }
    // One M4B is the whole book with its chapters, so it goes first. Several
    // are parts of a long book, and then the zip is the only complete one.
    let one_m4b = out.iter().filter(|a| a.mime == M4B).count() == 1;
    let audio_rank = |a: &Acquisition| match a.mime.as_str() {
        M4B if one_m4b => 0,
        AUDIO_ZIP => 1,
        _ => 2,
    };
    // Stable: the page's own order wins among equally good formats.
    out.sort_by_key(|a| (preference(a.format), audio_rank(a)));
    out
}

fn meta(doc: &Html, selector: &str) -> Option<String> {
    let sel = Selector::parse(selector).ok()?;
    doc.select(&sel)
        .find_map(|m| m.value().attr("content"))
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())
}

fn page_title(doc: &Html) -> Option<String> {
    let sel = Selector::parse("title").unwrap();
    doc.select(&sel)
        .next()
        .map(text_of)
        .filter(|s| !s.is_empty())
}

/// Read a page of results.
pub fn parse_results(
    body: &[u8],
    content_type: &str,
    page_url: &str,
    rules: &ResultsRules,
    has_book_rules: bool,
) -> Result<Feed> {
    check_page(body, content_type)?;
    let r = Results::compile(rules)?;
    let doc = Html::parse_document(&decode(body, content_type));
    let base = base_url(&doc, page_url);
    let root = doc.root_element();
    let mut entries = Vec::new();
    for (i, item) in root.select(&r.item).enumerate() {
        if entries.len() >= MAX_ITEMS {
            break;
        }
        let title = r.title.as_ref().and_then(|t| t.first(item));
        let link = if has_book_rules {
            r.link
                .as_ref()
                .and_then(|l| l.first(item))
                .and_then(|h| book_link(&base, &h))
        } else {
            None
        };
        let acquisitions = r
            .downloads
            .as_ref()
            .map(|d| downloads(d, item, &base))
            .unwrap_or_default();
        if title.is_none() && link.is_none() && acquisitions.is_empty() {
            continue;
        }
        entries.push(FeedEntry {
            id: link
                .clone()
                .or_else(|| acquisitions.first().map(|a| a.url.clone()))
                .unwrap_or_else(|| format!("{page_url}#{i}")),
            title: title.unwrap_or_default(),
            authors: r
                .authors
                .as_ref()
                .map(|a| a.all(item, MAX_AUTHORS))
                .unwrap_or_default(),
            summary: r
                .summary
                .as_ref()
                .and_then(|s| s.first(item))
                .map(|s| clip(summary_text(s), MAX_SUMMARY)),
            thumbnail: r
                .cover
                .as_ref()
                .and_then(|c| c.first(item))
                .and_then(|c| resolve_plain(&base, &c)),
            navigation: link,
            acquisitions,
            group: None,
        });
    }
    let next = r
        .next
        .as_ref()
        .and_then(|n| n.first(root))
        .and_then(|h| resolve_plain(&base, &h))
        .filter(|n| n.as_str() != page_url);
    Ok(Feed {
        url: page_url.to_string(),
        title: page_title(&doc).unwrap_or_default(),
        entries,
        next,
        ..Default::default()
    })
}

/// Read one book's page into a feed with a single entry.
pub fn parse_book(
    body: &[u8],
    content_type: &str,
    page_url: &str,
    rules: &BookRules,
) -> Result<Feed> {
    check_page(body, content_type)?;
    let b = Book::compile(rules)?;
    let doc = Html::parse_document(&decode(body, content_type));
    let base = base_url(&doc, page_url);
    let root = doc.root_element();
    let acquisitions = downloads(&b.downloads, root, &base);
    if acquisitions.is_empty() {
        return Err(Error::Invalid(
            "no download links were found on this book's page".into(),
        ));
    }
    let title = b
        .title
        .as_ref()
        .and_then(|t| t.first(root))
        .or_else(|| meta(&doc, "meta[property='og:title']"))
        .or_else(|| page_title(&doc))
        .unwrap_or_default();
    let entry = FeedEntry {
        id: page_url.to_string(),
        title: title.clone(),
        authors: b
            .authors
            .as_ref()
            .map(|a| a.all(root, MAX_AUTHORS))
            .unwrap_or_default(),
        summary: b
            .summary
            .as_ref()
            .and_then(|s| s.first(root))
            .or_else(|| meta(&doc, "meta[property='og:description']"))
            .or_else(|| meta(&doc, "meta[name='description']"))
            .map(|s| clip(summary_text(s), MAX_SUMMARY)),
        thumbnail: b
            .cover
            .as_ref()
            .and_then(|c| c.first(root))
            .or_else(|| meta(&doc, "meta[property='og:image']"))
            .and_then(|c| resolve_plain(&base, &c)),
        navigation: None,
        acquisitions,
        group: None,
    };
    Ok(Feed {
        url: page_url.to_string(),
        title,
        entries: vec![entry],
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_attributes() {
        assert_eq!(split_attr("a.link @href"), Some(("a.link ", "href")));
        assert_eq!(split_attr("@href"), Some(("", "href")));
        assert_eq!(split_attr("img@data-src"), Some(("img", "data-src")));
        assert_eq!(split_attr("a[href*='@x']"), None);
        assert_eq!(
            split_attr("a[title=\"@\"] @title"),
            Some(("a[title=\"@\"] ", "title"))
        );
        assert_eq!(split_attr("a @ href"), None);
    }

    #[test]
    fn rejects_bad_rules() {
        let mut r = ResultsRules {
            item: "li".into(),
            downloads: Some("a".into()),
            ..Default::default()
        };
        assert!(validate(&r, None).is_ok());
        r.title = Some("p[".into());
        let e = validate(&r, None).unwrap_err().to_string();
        assert!(e.contains("results.title"), "{e}");
        r.title = None;
        r.item = "li @href".into();
        assert!(validate(&r, None).is_err());
        // Needs somewhere to find downloads.
        let r = ResultsRules {
            item: "li".into(),
            link: Some("a".into()),
            ..Default::default()
        };
        assert!(validate(&r, None).is_err());
        let b = BookRules {
            downloads: "a.epub".into(),
            ..Default::default()
        };
        assert!(validate(&r, Some(&b)).is_ok());
    }

    #[test]
    fn guesses_formats() {
        let g = |t: Option<&str>, u: &str, x: &str| guess_format(t, u, x).1;
        assert_eq!(g(None, "https://a/b/book.epub", ""), Some(Format::Epub));
        assert_eq!(
            g(None, "https://a/ebooks/1342.epub3.images", ""),
            Some(Format::Epub)
        );
        assert_eq!(g(None, "https://a/x.kepub.epub", ""), Some(Format::Epub));
        assert_eq!(g(None, "https://a/x.fb2.zip", ""), Some(Format::Fbz));
        assert_eq!(g(None, "https://a/1342.txt.utf-8", ""), Some(Format::Txt));
        assert_eq!(
            g(None, "https://a/get?id=7", "Download PDF"),
            Some(Format::Pdf)
        );
        assert_eq!(
            g(Some("application/epub+zip"), "https://a/get?id=7", ""),
            Some(Format::Epub)
        );
        assert_eq!(g(None, "https://a/get?id=7", "Download"), None);
    }

    #[test]
    fn guesses_audio() {
        let g = |t: Option<&str>, u: &str, x: &str| guess_format(t, u, x);
        let audio = |m: &str| (m.to_string(), Some(Format::Audio));
        assert_eq!(g(None, "https://a/b/book.m4b", ""), audio("audio/mp4"));
        assert_eq!(g(None, "https://a/b/01.mp3", ""), audio("audio/mpeg"));
        assert_eq!(
            g(None, "https://a/b/x_64kb_mp3.zip", ""),
            audio("application/zip")
        );
        assert_eq!(
            g(
                None,
                "https://a/c/formats=64KBPS%20MP3&file=/a.poem.zip",
                "MP3"
            ),
            audio("application/zip")
        );
        assert_eq!(
            g(None, "https://a/get?id=7", "Download M4B (89MB)"),
            audio("audio/mp4")
        );
        assert_eq!(
            g(Some("audio/mpeg"), "https://a/get?id=7", ""),
            audio("audio/mpeg")
        );
        // A zipped ebook is still that ebook's format.
        assert_eq!(g(None, "https://a/x.fb2.zip", "").1, Some(Format::Fbz));
        assert_eq!(g(None, "https://a/x.epub.zip", "").1, Some(Format::Epub));
    }

    #[test]
    fn orders_audio_downloads() {
        let first = |links: &str| {
            let rules = BookRules {
                downloads: "a".into(),
                ..Default::default()
            };
            parse_book(links.as_bytes(), "text/html", "https://a.example/", &rules)
                .unwrap()
                .entries[0]
                .acquisitions[0]
                .url
                .clone()
        };
        assert_eq!(
            first("<a href=b.zip>zip</a><a href=b.m4b>m4b</a>"),
            "https://a.example/b.m4b"
        );
        assert_eq!(
            first("<a href=b1.m4b>1</a><a href=b2.m4b>2</a><a href=b.zip>zip</a>"),
            "https://a.example/b.zip",
            "a long book split into M4B parts"
        );
    }

    #[test]
    fn closes_empty_xml_tags() {
        assert_eq!(
            close_empty_tags("<a><b/><c d=\"x>/\" />t</a><!-- it's --><e/>"),
            "<a><b></b><c d=\"x>/\" ></c>t</a><!-- it's --><e></e>"
        );
        assert_eq!(close_empty_tags("1 < 2 <b"), "1 < 2 <b");
        let page = "<!doctype html><p>a<br/>b";
        assert_eq!(decode(page.as_bytes(), "text/html"), page);
    }

    #[test]
    fn reads_links_and_summaries_from_xml_text() {
        let xml = "<?xml version=\"1.0\"?><rss><channel><item><title>Emma</title>\
            <description>Read by&lt;br&gt; &lt;b&gt;someone&lt;/b&gt;</description>\
            <guid>https://a.example/emma</guid></item></channel></rss>";
        let rules = ResultsRules {
            item: "item".into(),
            title: Some("title".into()),
            summary: Some("description".into()),
            link: Some("guid @text".into()),
            ..Default::default()
        };
        let f = parse_results(
            xml.as_bytes(),
            "text/xml",
            "https://a.example/rss",
            &rules,
            true,
        )
        .unwrap();
        let e = &f.entries[0];
        assert_eq!(e.title, "Emma");
        assert_eq!(e.summary.as_deref(), Some("Read by someone"));
        assert_eq!(
            e.navigation.as_deref(),
            Some("https://a.example/emma#bookshelf-book")
        );
    }

    #[test]
    fn decodes_charsets() {
        let latin1 = b"<html><head><meta charset=\"iso-8859-1\"></head><body>Caf\xe9</body></html>";
        assert!(decode(latin1, "text/html").contains("Café"));
        assert!(decode(b"Caf\xe9", "text/html; charset=windows-1252").contains("Café"));
        assert!(decode("Café".as_bytes(), "text/html").contains("Café"));
    }

    #[test]
    fn book_marks() {
        assert_eq!(
            split_target("https://a.example/b/1#bookshelf-book"),
            ("https://a.example/b/1".to_string(), true)
        );
        assert_eq!(
            split_target("https://a.example/s?q=x"),
            ("https://a.example/s?q=x".to_string(), false)
        );
    }

    const SEARCH: &str = r#"<!doctype html><html><head><title>Results</title></head><body>
      <ol class="list">
        <li class="book">
          <a class="cover" href="/books/emma"><img src="/covers/emma.jpg" srcset="/covers/emma@2x.jpg 2x"></a>
          <p class="t"><a href="/books/emma">Emma</a></p>
          <p class="by"><a>Jane   Austen</a></p>
        </li>
        <li class="book">
          <p class="t"><a href="https://other.example/books/persuasion">Persuasion</a></p>
          <p class="by"><a>Jane Austen</a><a>Jane Austen</a><a>An Editor</a></p>
          <a class="dl" href="/files/persuasion.epub">EPUB</a>
          <a class="dl" href="/files/persuasion.pdf">PDF</a>
        </li>
        <li class="book"><span>advert</span></li>
        <li class="book"><p class="t"><a href="javascript:alert(1)">Bad link</a></p></li>
      </ol>
      <nav><a rel="next" href="?q=austen&amp;page=2">Next</a></nav>
    </body></html>"#;

    #[test]
    fn reads_results() {
        let rules = ResultsRules {
            item: "li.book".into(),
            title: Some(".t".into()),
            authors: Some(".by a".into()),
            cover: Some("img".into()),
            link: Some(".t a".into()),
            downloads: Some("a.dl".into()),
            next: Some("a[rel=next]".into()),
            ..Default::default()
        };
        let f = parse_results(
            SEARCH.as_bytes(),
            "text/html; charset=utf-8",
            "https://books.example/search?q=austen",
            &rules,
            true,
        )
        .unwrap();
        assert_eq!(f.title, "Results");
        assert_eq!(f.entries.len(), 3, "the advert is skipped");
        let emma = &f.entries[0];
        assert_eq!(emma.title, "Emma");
        assert_eq!(emma.authors, vec!["Jane Austen"]);
        assert_eq!(
            emma.thumbnail.as_deref(),
            Some("https://books.example/covers/emma.jpg")
        );
        assert_eq!(
            emma.navigation.as_deref(),
            Some("https://books.example/books/emma#bookshelf-book")
        );
        let p = &f.entries[1];
        assert_eq!(p.authors, vec!["Jane Austen", "An Editor"]);
        assert_eq!(p.acquisitions.len(), 2);
        assert_eq!(p.acquisitions[0].format, Some(Format::Epub));
        assert_eq!(
            p.acquisitions[0].url,
            "https://books.example/files/persuasion.epub"
        );
        assert_eq!(p.acquisitions[1].mime, "application/pdf");
        // A javascript: link is dropped, but the title still shows.
        assert_eq!(f.entries[2].title, "Bad link");
        assert_eq!(f.entries[2].navigation, None);
        assert_eq!(
            f.next.as_deref(),
            Some("https://books.example/search?q=austen&page=2")
        );

        // Without book rules, links aren't offered.
        let f = parse_results(
            SEARCH.as_bytes(),
            "text/html",
            "https://books.example/s",
            &rules,
            false,
        )
        .unwrap();
        assert!(f.entries.iter().all(|e| e.navigation.is_none()));

        // srcset takes the first address.
        let rules = ResultsRules {
            cover: Some("img @srcset".into()),
            ..rules
        };
        let f = parse_results(
            SEARCH.as_bytes(),
            "text/html",
            "https://books.example/s",
            &rules,
            true,
        )
        .unwrap();
        assert_eq!(
            f.entries[0].thumbnail.as_deref(),
            Some("https://books.example/covers/emma@2x.jpg")
        );
    }

    #[test]
    fn reads_a_book_page() {
        let page = r#"<html><head>
          <title>Emma - Books</title>
          <base href="https://cdn.example/emma/">
          <meta property="og:image" content="cover.jpg">
          <meta property="og:description" content="A comedy   of manners.">
        </head><body>
          <h1>Emma</h1>
          <a class="dl" href="emma.azw3">Kindle</a>
          <a class="dl" href="emma.epub" type="application/epub+zip">Download</a>
          <a class="dl" href="emma.epub">Same file again</a>
        </body></html>"#;
        let rules = BookRules {
            title: Some("h1".into()),
            downloads: "a.dl".into(),
            ..Default::default()
        };
        let f = parse_book(
            page.as_bytes(),
            "text/html",
            "https://books.example/books/emma",
            &rules,
        )
        .unwrap();
        assert_eq!(f.title, "Emma");
        let e = &f.entries[0];
        assert_eq!(e.summary.as_deref(), Some("A comedy of manners."));
        assert_eq!(
            e.thumbnail.as_deref(),
            Some("https://cdn.example/emma/cover.jpg")
        );
        assert_eq!(e.acquisitions.len(), 2);
        assert_eq!(
            e.acquisitions[0].url, "https://cdn.example/emma/emma.epub",
            "epub first"
        );
        assert_eq!(e.acquisitions[1].format, Some(Format::Azw3));

        let rules = BookRules {
            downloads: "a.missing".into(),
            ..Default::default()
        };
        assert!(parse_book(page.as_bytes(), "text/html", "https://b.example/", &rules).is_err());
        assert!(
            parse_book(b"{}", "application/json", "https://b.example/", &rules)
                .unwrap_err()
                .to_string()
                .contains("not a web page")
        );
    }
}
