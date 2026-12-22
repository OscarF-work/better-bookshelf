//! Core of the ebook library: format detection, metadata extraction,
//! the SQLite-backed library database and book import.

pub mod audiobook;
pub mod db;
pub mod error;
pub mod formats;
pub mod import;
pub mod lookup;
pub mod model;
pub mod shelves;
pub mod sources;
pub mod staging;
pub mod sync;

pub use db::Library;
pub use error::{Error, Result};
pub use formats::{detect_format, extract_metadata, Format};
pub use model::{
    Annotation, AnnotationInput, AudioChapter, AudioInfo, AudioTrack, Book, BookMetadata,
    ReadingProgress, SeriesAssign, Shelf,
};
