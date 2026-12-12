//! Importing files into the library: hash, dedupe, extract metadata, copy.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::db::{sanitize_filename, Library};
use crate::error::Result;
use crate::formats::{detect_format, extract_metadata, Format};
use crate::model::Book;

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ImportOutcome {
    Added { book: Box<Book> },
    Duplicate { path: String, existing_id: i64 },
    Failed { path: String, error: String },
}

pub fn hash_file(path: &Path) -> Result<(String, i64)> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut size = 0i64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as i64;
        hasher.update(&buf[..n]);
    }
    let hex: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((hex, size))
}

/// All files under `dir` (recursively) that look like supported books.
pub fn scan_folder(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = WalkDir::new(dir)
        .follow_links(true)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.into_path())
        .filter(|p| has_book_extension(p))
        .collect();
    v.sort();
    v
}

fn has_book_extension(p: &Path) -> bool {
    let name = p.to_string_lossy().to_ascii_lowercase();
    Format::import_extensions()
        .iter()
        .any(|e| name.ends_with(&format!(".{e}")))
}

/// Import one file: it is copied into `books/<id>/<title>.<ext>`.
pub fn import_file(lib: &mut Library, src: &Path) -> ImportOutcome {
    match import_inner(lib, src) {
        Ok(o) => o,
        Err(e) => ImportOutcome::Failed {
            path: src.to_string_lossy().into_owned(),
            error: e.to_string(),
        },
    }
}

fn import_inner(lib: &mut Library, src: &Path) -> Result<ImportOutcome> {
    let format = detect_format(src)?;
    let (hash, size) = hash_file(src)?;
    if let Some(existing_id) = lib.find_by_hash(&hash)? {
        return Ok(ImportOutcome::Duplicate {
            path: src.to_string_lossy().into_owned(),
            existing_id,
        });
    }
    let meta = match extract_metadata(src, format) {
        Ok(m) => m,
        Err(e) => {
            tracing::warn!("metadata extraction failed for {}: {e}", src.display());
            crate::model::BookMetadata {
                title: Some(crate::formats::title_from_filename(src)),
                ..Default::default()
            }
        }
    };
    // Insert first to get an id, then copy the file into place.
    let mut book = lib.insert_book(&meta, format, src, &hash, size)?;
    let dir = lib.books_dir().join(book.id.to_string());
    let copy = || -> Result<PathBuf> {
        std::fs::create_dir_all(&dir)?;
        let dest = dir.join(format!(
            "{}.{}",
            sanitize_filename(&book.title),
            format.extension()
        ));
        std::fs::copy(src, &dest)?;
        Ok(dest)
    };
    match copy() {
        Ok(dest) => {
            lib.set_path(book.id, &dest)?;
            book.path = dest.to_string_lossy().into_owned();
            Ok(ImportOutcome::Added {
                book: Box::new(book),
            })
        }
        Err(e) => {
            let _ = lib.delete_book(book.id);
            Err(e)
        }
    }
}

/// Import many files, reporting each outcome through `on_progress`.
pub fn import_many(
    lib: &mut Library,
    files: &[PathBuf],
    mut on_progress: impl FnMut(usize, usize, &ImportOutcome),
) -> Vec<ImportOutcome> {
    let total = files.len();
    files
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let o = import_file(lib, f);
            on_progress(i + 1, total, &o);
            o
        })
        .collect()
}
