//! Pluggable book sources: where books can be discovered and fetched from.
//!
//! The library itself only knows how to import local files. A [`Source`]
//! lists or searches some catalogue and hands back [`SourceEntry`]s; the app
//! downloads the chosen entry to a temp file and imports it like any other
//! file. Planned implementations: watched local folders (below), OPDS
//! catalogues (Calibre content server, Kavita, Komga, public OPDS feeds),
//! Project Gutenberg and Standard Ebooks.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::formats::{detect_format, Format};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceEntry {
    /// Identifier unique within the source (a path, an OPDS entry id, ...).
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub format: Option<Format>,
    /// Where to fetch the file: a local path or an http(s) URL.
    pub location: String,
    pub cover_url: Option<String>,
}

pub trait Source: Send + Sync {
    /// Stable machine name, e.g. "local-folder".
    fn kind(&self) -> &'static str;
    /// Human-readable label for the UI.
    fn label(&self) -> String;
    /// List entries, optionally filtered by a search string.
    fn search(&self, query: Option<&str>) -> Result<Vec<SourceEntry>>;
}

/// A folder on disk whose supported files can be imported in bulk.
pub struct LocalFolder {
    pub path: PathBuf,
}

impl Source for LocalFolder {
    fn kind(&self) -> &'static str {
        "local-folder"
    }

    fn label(&self) -> String {
        self.path.display().to_string()
    }

    fn search(&self, query: Option<&str>) -> Result<Vec<SourceEntry>> {
        let q = query.map(str::to_lowercase);
        Ok(crate::import::scan_folder(&self.path)
            .into_iter()
            .filter_map(|p| {
                let format = detect_format(&p).ok()?;
                let title = crate::formats::title_from_filename(&p);
                if let Some(q) = &q {
                    if !title.to_lowercase().contains(q) {
                        return None;
                    }
                }
                Some(SourceEntry {
                    id: p.to_string_lossy().into_owned(),
                    title,
                    authors: Vec::new(),
                    format: Some(format),
                    location: p.to_string_lossy().into_owned(),
                    cover_url: None,
                })
            })
            .collect())
    }
}
