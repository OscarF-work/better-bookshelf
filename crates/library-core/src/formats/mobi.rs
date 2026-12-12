//! MOBI / AZW3 (KF8) metadata. DRM-protected files are not supported.

use std::path::Path;

use crate::error::{Error, Result};
use crate::model::BookMetadata;

pub fn metadata(path: &Path) -> Result<BookMetadata> {
    let m = ::mobi::Mobi::from_path(path).map_err(|e| Error::Malformed {
        format: "MOBI",
        reason: e.to_string(),
    })?;
    let clean = |s: Option<String>| s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let mut meta = BookMetadata {
        title: clean(Some(m.title())),
        authors: clean(m.author())
            .map(|a| super::pdf::split_authors(&a))
            .unwrap_or_default(),
        publisher: clean(m.publisher()),
        description: clean(m.description()).map(|d| super::epub::strip_tags(&d)),
        identifiers: clean(m.isbn()).into_iter().collect(),
        ..Default::default()
    };
    // The first image record is the cover in the vast majority of files.
    if let Some(rec) = m.image_records().into_iter().next() {
        let bytes = rec.content.to_vec();
        if !bytes.is_empty() {
            let ext = super::sniff_image(&bytes);
            meta.cover = Some((bytes, ext.to_string()));
        }
    }
    Ok(meta)
}
