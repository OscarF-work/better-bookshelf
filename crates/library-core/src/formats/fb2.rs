//! FictionBook 2 (.fb2 and zipped .fbz / .fb2.zip).

use std::fs::File;
use std::path::Path;

use zip::ZipArchive;

use super::xml::{self, Element};
use crate::error::{Error, Result};
use crate::model::BookMetadata;

/// Decode an FB2 document. A BOM wins; otherwise the encoding named in the
/// XML declaration (FB2 files are often windows-1251 or koi8-r) is used, and
/// anything else falls back to UTF-8.
fn decode(bytes: &[u8]) -> String {
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        return enc
            .decode_without_bom_handling(&bytes[bom_len..])
            .0
            .into_owned();
    }
    if let Some(enc) = declared_encoding(bytes) {
        // A declaration readable as ASCII can't really be UTF-16.
        if enc != encoding_rs::UTF_16LE && enc != encoding_rs::UTF_16BE {
            return enc.decode_without_bom_handling(bytes).0.into_owned();
        }
    }
    xml::decode(bytes)
}

/// The `encoding="..."` value of the XML declaration, if any.
fn declared_encoding(bytes: &[u8]) -> Option<&'static encoding_rs::Encoding> {
    let head = &bytes[..bytes.len().min(512)];
    if !head.starts_with(b"<?xml") {
        return None;
    }
    let decl_end = head.windows(2).position(|w| w == b"?>")?;
    let decl = std::str::from_utf8(&head[..decl_end]).ok()?;
    let rest = &decl[decl.find("encoding")? + "encoding".len()..];
    let rest = rest.trim_start().strip_prefix('=')?.trim_start();
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let value = rest[1..].split(quote).next()?;
    encoding_rs::Encoding::for_label(value.trim().as_bytes())
}

fn person(e: &Element) -> Option<String> {
    let parts: Vec<String> = ["first-name", "middle-name", "last-name"]
        .iter()
        .filter_map(|n| e.child(n).and_then(Element::trimmed_text))
        .collect();
    if parts.is_empty() {
        e.child("nickname").and_then(Element::trimmed_text)
    } else {
        Some(parts.join(" "))
    }
}

pub fn metadata_from_bytes(bytes: &[u8]) -> Result<BookMetadata> {
    let root = xml::parse(&decode(bytes))?;
    let mut meta = BookMetadata::default();
    let Some(ti) = root
        .child("description")
        .and_then(|d| d.child("title-info"))
    else {
        return Ok(meta);
    };
    meta.title = ti.child("book-title").and_then(Element::trimmed_text);
    meta.authors = ti.children_named("author").filter_map(person).collect();
    meta.language = ti.child("lang").and_then(Element::trimmed_text);
    meta.description = ti
        .child("annotation")
        .map(Element::deep_text)
        .filter(|s| !s.is_empty());
    if let Some(seq) = ti.child("sequence") {
        meta.series = seq.attr("name").map(str::to_string);
        meta.series_index = seq.attr("number").and_then(|n| n.parse().ok());
    }
    if let Some(pi) = root
        .child("description")
        .and_then(|d| d.child("publish-info"))
    {
        meta.publisher = pi.child("publisher").and_then(Element::trimmed_text);
    }
    // Cover: <coverpage><image l:href="#id"/></coverpage> -> <binary id="id">base64</binary>
    let cover_id = ti
        .child("coverpage")
        .and_then(|c| c.child("image"))
        .and_then(|i| i.attr("href"))
        .map(|h| h.trim_start_matches('#').to_string());
    if let Some(id) = cover_id {
        if let Some(bin) = root
            .children_named("binary")
            .find(|b| b.attr("id") == Some(id.as_str()))
        {
            if let Some(bytes) = base64_decode(&bin.text) {
                let ext = bin
                    .attr("content-type")
                    .map(super::ext_from_mime)
                    .unwrap_or_else(|| super::sniff_image(&bytes));
                meta.cover = Some((bytes, ext.to_string()));
            }
        }
    }
    Ok(meta)
}

pub fn metadata_from_zip(path: &Path) -> Result<BookMetadata> {
    let mut zip = ZipArchive::new(File::open(path)?)?;
    let name = (0..zip.len())
        .filter_map(|i| zip.by_index(i).ok().map(|f| f.name().to_string()))
        .find(|n| n.to_ascii_lowercase().ends_with(".fb2"))
        .ok_or_else(|| Error::Malformed {
            format: "FBZ",
            reason: "archive contains no .fb2 file".into(),
        })?;
    let buf = super::read_zip_entry(&mut zip, &name, super::MAX_IMAGE_ENTRY)?;
    metadata_from_bytes(&buf)
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut lut = [255u8; 256];
    for (i, c) in T.iter().enumerate() {
        lut[*c as usize] = i as u8;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        if c == b'=' {
            break;
        }
        let v = lut[c as usize];
        if v == 255 {
            if c.is_ascii_whitespace() {
                continue;
            }
            return None;
        }
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64() {
        assert_eq!(base64_decode("aGVs\nbG8=").unwrap(), b"hello");
    }

    #[test]
    fn parses_fb2() {
        let doc = r##"<?xml version="1.0" encoding="utf-8"?>
<FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0" xmlns:l="http://www.w3.org/1999/xlink">
<description><title-info>
 <author><first-name>Ivan</first-name><last-name>Petrov</last-name></author>
 <book-title>Test Book</book-title>
 <annotation><p>Short</p><p>blurb</p></annotation>
 <lang>ru</lang>
 <sequence name="Cycle" number="3"/>
 <coverpage><image l:href="#cov"/></coverpage>
</title-info></description>
<body><p>text</p></body>
<binary id="cov" content-type="image/png">iVBORw==</binary>
</FictionBook>"##;
        let m = metadata_from_bytes(doc.as_bytes()).unwrap();
        assert_eq!(m.title.as_deref(), Some("Test Book"));
        assert_eq!(m.authors, vec!["Ivan Petrov"]);
        assert_eq!(m.description.as_deref(), Some("Short blurb"));
        assert_eq!(m.series_index, Some(3.0));
        let (bytes, ext) = m.cover.unwrap();
        assert_eq!(ext, "png");
        assert!(bytes.starts_with(b"\x89PNG"));
    }

    #[test]
    fn decodes_declared_windows_1251() {
        let doc = "<?xml version=\"1.0\" encoding=\"windows-1251\"?>\n\
<FictionBook><description><title-info>\
<book-title>Война и мир</book-title>\
<author><first-name>Лев</first-name><last-name>Толстой</last-name></author>\
</title-info></description></FictionBook>";
        let (bytes, _, had_errors) = encoding_rs::WINDOWS_1251.encode(doc);
        assert!(!had_errors);
        assert!(std::str::from_utf8(&bytes).is_err());
        let m = metadata_from_bytes(&bytes).unwrap();
        assert_eq!(m.title.as_deref(), Some("Война и мир"));
        assert_eq!(m.authors, vec!["Лев Толстой"]);
    }

    #[test]
    fn decodes_koi8r_and_utf16_bom() {
        let doc = "<?xml version='1.0' encoding='KOI8-R'?><FictionBook><description>\
<title-info><book-title>Тест</book-title></title-info></description></FictionBook>";
        let (bytes, _, _) = encoding_rs::KOI8_R.encode(doc);
        let m = metadata_from_bytes(&bytes).unwrap();
        assert_eq!(m.title.as_deref(), Some("Тест"));

        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain(
                doc.replace("KOI8-R", "UTF-16")
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes),
            )
            .collect();
        let m = metadata_from_bytes(&utf16).unwrap();
        assert_eq!(m.title.as_deref(), Some("Тест"));
    }
}
