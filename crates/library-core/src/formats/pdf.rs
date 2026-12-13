//! PDF metadata from the trailer's Info dictionary.

use std::path::Path;

use lopdf::{Dictionary, Document, Object};

use crate::error::{Error, Result};
use crate::model::BookMetadata;

fn decode_pdf_string(obj: &Object) -> Option<String> {
    let Object::String(bytes, _) = obj else {
        return None;
    };
    let s = if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        // PDFDocEncoding is close enough to Latin-1 for metadata.
        bytes.iter().map(|&b| b as char).collect()
    };
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn info_dict(doc: &Document) -> Option<&Dictionary> {
    let info = doc.trailer.get(b"Info").ok()?;
    let (_, obj) = doc.dereference(info).ok()?;
    obj.as_dict().ok()
}

pub fn metadata(path: &Path) -> Result<BookMetadata> {
    let doc = Document::load(path).map_err(|e| Error::Malformed {
        format: "PDF",
        reason: e.to_string(),
    })?;
    let mut meta = BookMetadata::default();
    if let Some(info) = info_dict(&doc) {
        let get = |k: &[u8]| {
            info.get(k)
                .ok()
                .and_then(|o| doc.dereference(o).ok())
                .and_then(|(_, o)| decode_pdf_string(o))
        };
        meta.title = get(b"Title");
        meta.authors = get(b"Author")
            .map(|a| split_authors(&a))
            .unwrap_or_default();
        meta.description = get(b"Subject");
    }
    Ok(meta)
}

pub(crate) fn split_authors(s: &str) -> Vec<String> {
    s.split([';', '&'])
        .flat_map(|p| p.split(" and "))
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_authors() {
        assert_eq!(split_authors("A; B and C & D"), vec!["A", "B", "C", "D"]);
    }

    #[test]
    fn decodes_utf16() {
        let o = Object::string_literal(vec![0xFE, 0xFF, 0, b'H', 0, b'i']);
        assert_eq!(decode_pdf_string(&o).as_deref(), Some("Hi"));
    }
}
