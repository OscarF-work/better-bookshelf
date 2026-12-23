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
    /// Absolute path of the book file inside the library folder. For an
    /// audiobook of several tracks, the folder that holds them.
    pub path: String,
    /// Absolute path of the cover to show, if any: the one the reader picked,
    /// else the one extracted from the book.
    pub cover_path: Option<String>,
    /// Whether that cover is one the reader picked.
    pub custom_cover: bool,
    pub file_hash: String,
    pub file_size: i64,
    pub added_at: String,
    pub last_opened_at: Option<String>,
    pub progress: Option<ReadingProgress>,
    pub tags: Vec<String>,
    /// Hidden books stay in the library but out of every view but "Hidden".
    pub hidden: bool,
    /// When the reader marked it finished.
    pub finished_at: Option<String>,
    /// Ids of the user shelves the book is on.
    pub shelves: Vec<i64>,
    /// Audiobooks only: total length, who reads it, number of files.
    pub duration_ms: Option<i64>,
    pub narrator: Option<String>,
    pub track_count: Option<i64>,
}

/// What the player needs to know about an audiobook. All times are in
/// milliseconds from the start of the whole book, tracks laid end to end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioInfo {
    pub id: i64,
    pub duration_ms: i64,
    pub tracks: Vec<AudioTrack>,
    /// Never empty: embedded chapters, else one per track.
    pub chapters: Vec<AudioChapter>,
}

/// One audio file of an audiobook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioTrack {
    pub index: i64,
    pub path: String,
    pub title: String,
    pub duration_ms: i64,
    pub start_ms: i64,
    /// Where to stream it from, when the platform can't play `path` itself.
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioChapter {
    pub index: i64,
    pub title: String,
    pub start_ms: i64,
    pub end_ms: i64,
}

/// A user-made shelf (a collection: books can be on several). Shelves can
/// sit inside other shelves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shelf {
    pub id: i64,
    pub name: String,
    /// One of the UI's bookcloth colours, as a CSS colour.
    pub color: Option<String>,
    /// Order among its sibling shelves.
    pub position: i64,
    /// The shelf this one sits in, or None at the top level.
    pub parent_id: Option<i64>,
    /// 0 at the top level, 1 for a sub-shelf, ...
    pub depth: i64,
    /// Books on the shelf itself that aren't hidden.
    pub count: i64,
    /// Books on it or any of its sub-shelves that aren't hidden, each once.
    pub total: i64,
}

/// Put a book in a series (or take it out with `series: None`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeriesAssign {
    pub id: i64,
    pub series: Option<String>,
    pub index: Option<f64>,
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
