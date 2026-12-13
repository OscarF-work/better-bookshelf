//! EPUB 2/3 metadata from the OPF package document.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use zip::ZipArchive;

use super::xml::{self, Element};
use crate::error::{Error, Result};
use crate::model::BookMetadata;

fn read_entry(zip: &mut ZipArchive<File>, name: &str) -> Result<Vec<u8>> {
    let mut f = zip.by_name(name)?;
    // `size()` comes from the archive header; don't trust it for allocation.
    let mut buf = Vec::with_capacity(f.size().min(16 << 20) as usize);
    f.read_to_end(&mut buf)?;
    Ok(buf)
}

fn malformed(reason: impl Into<String>) -> Error {
    Error::Malformed {
        format: "EPUB",
        reason: reason.into(),
    }
}

/// Resolve `href` relative to the directory of `base` (both zip paths).
pub(crate) fn resolve(base: &str, href: &str) -> String {
    let href = href.split('#').next().unwrap_or(href);
    let href = percent_decode(href);
    let mut parts: Vec<&str> = match base.rsplit_once('/') {
        Some((dir, _)) => dir.split('/').collect(),
        None => Vec::new(),
    };
    for seg in href.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(b) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn metadata(path: &Path) -> Result<BookMetadata> {
    let mut zip = ZipArchive::new(File::open(path)?)?;
    let container = xml::parse(&xml::decode(&read_entry(
        &mut zip,
        "META-INF/container.xml",
    )?))?;
    let opf_path = container
        .descendants("rootfile")
        .into_iter()
        .find_map(|r| r.attr("full-path").map(str::to_string))
        .ok_or_else(|| malformed("container.xml has no rootfile"))?;
    let opf = xml::parse(&xml::decode(&read_entry(&mut zip, &opf_path)?))?;
    let mut meta = from_opf(&opf);
    if let Some(href) = cover_href(&opf) {
        let full = resolve(&opf_path, &href);
        if let Ok(bytes) = read_entry(&mut zip, &full) {
            let ext = super::image_ext(&full).unwrap_or_else(|| super::sniff_image(&bytes));
            meta.cover = Some((bytes, ext.to_string()));
        }
    }
    Ok(meta)
}

pub(crate) fn from_opf(opf: &Element) -> BookMetadata {
    let mut meta = BookMetadata::default();
    let Some(md) = opf.child("metadata") else {
        return meta;
    };
    let text = |name: &str| md.child(name).and_then(Element::trimmed_text);
    meta.title = text("title");
    meta.language = text("language");
    meta.publisher = text("publisher");
    meta.description = text("description").map(|d| strip_tags(&d));
    meta.authors = md
        .children_named("creator")
        .filter(|c| {
            // EPUB2 uses opf:role; EPUB3 uses a refining <meta property="role">.
            let role = c.attr("role").map(str::to_string).or_else(|| {
                let id = c.attr("id")?;
                md.children_named("meta")
                    .find(|m| {
                        m.attr("property") == Some("role")
                            && m.attr("refines") == Some(&format!("#{id}"))
                    })
                    .and_then(Element::trimmed_text)
            });
            role.is_none_or(|r| r == "aut")
        })
        .filter_map(Element::trimmed_text)
        .collect();
    meta.identifiers = md
        .children_named("identifier")
        .filter_map(Element::trimmed_text)
        .collect();
    for m in md.children_named("meta") {
        match (m.attr("name"), m.attr("property")) {
            (Some("calibre:series"), _) => meta.series = m.attr("content").map(str::to_string),
            (Some("calibre:series_index"), _) => {
                meta.series_index = m.attr("content").and_then(|v| v.parse().ok())
            }
            (_, Some("belongs-to-collection")) if meta.series.is_none() => {
                meta.series = m.trimmed_text()
            }
            (_, Some("group-position")) if meta.series_index.is_none() => {
                meta.series_index = m.trimmed_text().and_then(|v| v.parse().ok())
            }
            _ => {}
        }
    }
    meta
}

fn cover_href(opf: &Element) -> Option<String> {
    let manifest = opf.child("manifest")?;
    let items: Vec<&Element> = manifest.children_named("item").collect();
    // EPUB3: properties="cover-image"
    if let Some(i) = items.iter().find(|i| {
        i.attr("properties")
            .is_some_and(|p| p.split_whitespace().any(|p| p == "cover-image"))
    }) {
        return i.attr("href").map(str::to_string);
    }
    // EPUB2: <meta name="cover" content="item-id"/>
    let cover_id = opf
        .child("metadata")?
        .children_named("meta")
        .find(|m| m.attr("name") == Some("cover"))
        .and_then(|m| m.attr("content"));
    if let Some(id) = cover_id {
        if let Some(i) = items.iter().find(|i| i.attr("id") == Some(id)) {
            return i.attr("href").map(str::to_string);
        }
    }
    // Heuristic: an image item with "cover" in its id or href.
    items
        .iter()
        .find(|i| {
            i.attr("media-type")
                .is_some_and(|m| m.starts_with("image/"))
                && (i.attr("id").unwrap_or("").to_lowercase().contains("cover")
                    || i.attr("href")
                        .unwrap_or("")
                        .to_lowercase()
                        .contains("cover"))
        })
        .and_then(|i| i.attr("href").map(str::to_string))
}

/// Descriptions are often HTML; keep plain text for the library view.
pub(crate) fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    xml::collapse_ws(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_relative_paths() {
        assert_eq!(
            resolve("OEBPS/content.opf", "images/c.jpg"),
            "OEBPS/images/c.jpg"
        );
        assert_eq!(resolve("OEBPS/content.opf", "../c%20d.jpg"), "c d.jpg");
        assert_eq!(resolve("content.opf", "c.jpg#x"), "c.jpg");
    }

    #[test]
    fn parses_epub3_opf() {
        let opf = r##"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
 <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:title> A  Title </dc:title>
  <dc:creator id="c1">Jane Doe</dc:creator>
  <meta refines="#c1" property="role">aut</meta>
  <dc:creator id="c2">Ed Itor</dc:creator>
  <meta refines="#c2" property="role">edt</meta>
  <dc:language>en</dc:language>
  <dc:description>&lt;p&gt;Hello &lt;b&gt;world&lt;/b&gt;&lt;/p&gt;</dc:description>
  <meta property="belongs-to-collection" id="s">Saga</meta>
  <meta refines="#s" property="group-position">2</meta>
 </metadata>
 <manifest><item id="x" href="img/c.png" media-type="image/png" properties="cover-image"/></manifest>
</package>"##;
        let el = xml::parse(opf).unwrap();
        let m = from_opf(&el);
        assert_eq!(m.title.as_deref(), Some("A Title"));
        assert_eq!(m.authors, vec!["Jane Doe"]);
        assert_eq!(m.language.as_deref(), Some("en"));
        assert_eq!(m.description.as_deref(), Some("Hello world"));
        assert_eq!(m.series.as_deref(), Some("Saga"));
        assert_eq!(m.series_index, Some(2.0));
        assert_eq!(cover_href(&el).as_deref(), Some("img/c.png"));
    }
}
