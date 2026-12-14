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

/// A highlight (with an optional note) or a bookmark in a book.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: i64,
    pub book_id: i64,
    /// "highlight" or "bookmark".
    pub kind: String,
    /// Where it is, as the reader understands it (an EPUB CFI).
    pub location: String,
    pub color: Option<String>,
    /// How a highlight is drawn: "highlight", "underline", ...
    pub style: Option<String>,
    /// The highlighted text, or a snippet at a bookmark.
    pub text: String,
    pub note: String,
    /// Chapter title at the annotation, for grouping and export.
    pub chapter: String,
    /// Position in the book, 0.0..=1.0, for sorting.
    pub fraction: Option<f64>,
    pub created_at: String,
    pub updated_at: String,
}

/// What the reader sends to add (`id` None) or change an annotation.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AnnotationInput {
    pub id: Option<i64>,
    pub kind: String,
    pub location: String,
    pub color: Option<String>,
    pub style: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub chapter: String,
    pub fraction: Option<f64>,
}
