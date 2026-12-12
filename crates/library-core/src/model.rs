use serde::{Deserialize, Serialize};

use crate::formats::Format;

/// Metadata pulled out of a book file at import time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BookMetadata {
    pub title: Option<String>,
    pub authors: Vec<String>,
    pub language: Option<String>,
    pub publisher: Option<String>,
    pub description: Option<String>,
    pub series: Option<String>,
    pub series_index: Option<f64>,
    pub identifiers: Vec<String>,
    /// Raw cover image bytes and their file extension (e.g. "jpg").
    #[serde(skip)]
    pub cover: Option<(Vec<u8>, String)>,
}

/// A book row in the library.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Book {
    pub id: i64,
    pub title: String,
    pub authors: Vec<String>,
    pub format: Format,
    pub language: Option<String>,
    pub publisher: Option<String>,
    pub description: Option<String>,
    pub series: Option<String>,
    pub series_index: Option<f64>,
    /// Absolute path of the book file inside the library folder.
    pub path: String,
    /// Absolute path of the extracted cover, if any.
    pub cover_path: Option<String>,
    pub file_hash: String,
    pub file_size: i64,
    pub added_at: String,
    pub last_opened_at: Option<String>,
    pub progress: Option<ReadingProgress>,
    pub tags: Vec<String>,
}

/// Where the reader left off. `location` is opaque to the core
/// (an EPUB CFI, a page number, ...); `fraction` is 0.0..=1.0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadingProgress {
    pub location: String,
    pub fraction: f64,
}
