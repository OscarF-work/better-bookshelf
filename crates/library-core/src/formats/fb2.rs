//! FictionBook 2 (.fb2 and zipped .fbz / .fb2.zip).

use std::fs::File;
use std::io::Read;
use std::path::Path;

use zip::ZipArchive;

use super::xml::{self, Element};
use crate::error::{Error, Result};
use crate::model::BookMetadata;

/// FB2 files are often windows-1251; we only handle UTF-8 / UTF-16 here and
/// fall back to lossy UTF-8.
fn decode(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        let le = bytes[0] == 0xFF;
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                if le {
                    u16::from_le_bytes(*c)
                } else {
                    u16::from_be_bytes(*c)
                }
            })
            .collect();
        return String::from_utf16_lossy(&units);
    }
    xml::decode(bytes)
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
    let mut buf = Vec::new();
    zip.by_name(&name)?.read_to_end(&mut buf)?;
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
}
