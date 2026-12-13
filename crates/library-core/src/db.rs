//! The library: a folder holding `library.db`, `books/` and `covers/`.

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::formats::Format;
use crate::model::{Book, BookMetadata, ReadingProgress};

const SCHEMA_VERSION: i64 = 1;

const MIGRATION_1: &str = r#"
CREATE TABLE books (
    id              INTEGER PRIMARY KEY,
    title           TEXT NOT NULL,
    sort_title      TEXT NOT NULL,
    authors         TEXT NOT NULL DEFAULT '',
    sort_author     TEXT NOT NULL DEFAULT '',
    format          TEXT NOT NULL,
    language        TEXT,
    publisher       TEXT,
    description     TEXT,
    series          TEXT,
    series_index    REAL,
    identifiers     TEXT NOT NULL DEFAULT '',
    path            TEXT NOT NULL,
    cover_path      TEXT,
    file_hash       TEXT NOT NULL UNIQUE,
    file_size       INTEGER NOT NULL,
    added_at        TEXT NOT NULL,
    last_opened_at  TEXT,
    progress_loc    TEXT,
    progress_frac   REAL
);
CREATE TABLE book_tags (
    book_id INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    tag     TEXT NOT NULL,
    PRIMARY KEY (book_id, tag)
);
CREATE INDEX idx_books_sort_title ON books(sort_title);
CREATE INDEX idx_books_sort_author ON books(sort_author);
CREATE INDEX idx_books_last_opened ON books(last_opened_at);
"#;

/// Authors are stored as one text column, separated by this character.
const SEP: char = '\u{1f}';

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    #[default]
    RecentlyAdded,
    RecentlyOpened,
    Title,
    Author,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BookQuery {
    /// Free text matched against title, authors, series and tags.
    pub search: Option<String>,
    pub format: Option<Format>,
    pub tag: Option<String>,
    #[serde(default)]
    pub sort: SortBy,
}

/// Fields a user can edit. `None` leaves a field unchanged.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MetadataPatch {
    pub title: Option<String>,
    pub authors: Option<Vec<String>>,
    pub language: Option<String>,
    pub publisher: Option<String>,
    pub description: Option<String>,
    pub series: Option<String>,
    pub series_index: Option<f64>,
    /// Set `series_index` to NULL. Needed because `None` means "unchanged".
    #[serde(default)]
    pub clear_series_index: bool,
    pub tags: Option<Vec<String>>,
}

pub struct Library {
    root: PathBuf,
    conn: Connection,
}

fn now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

/// Lowercase, drop a leading article, for sorting.
pub fn sort_key(title: &str) -> String {
    let t = title.trim().to_lowercase();
    for article in ["the ", "a ", "an "] {
        if let Some(rest) = t.strip_prefix(article) {
            return rest.to_string();
        }
    }
    t
}

/// "Jane Q. Doe" -> "doe, jane q."
pub fn author_sort_key(author: &str) -> String {
    let a = author.trim().to_lowercase();
    if a.contains(',') {
        return a;
    }
    match a.rsplit_once(' ') {
        Some((first, last)) => format!("{last}, {first}"),
        None => a,
    }
}

/// Make a string safe to use as a file name on Windows, macOS, Linux and Android.
pub fn sanitize_filename(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    // Limit by bytes, not chars: most file systems cap a name at 255 bytes,
    // and CJK titles take 3 bytes per char in UTF-8.
    let mut out = String::new();
    for c in cleaned.trim().chars() {
        if out.len() + c.len_utf8() > 150 {
            break;
        }
        out.push(c);
    }
    let mut out = out.trim().trim_end_matches('.').trim().to_string();
    if out.is_empty() {
        out = "book".into();
    }
    // Windows refuses device names as file names, with or without an extension.
    let stem = out
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        out.insert(0, '_');
    }
    out
}

impl Library {
    /// Open (creating if needed) a library rooted at `root`.
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        std::fs::create_dir_all(root.join("books"))?;
        std::fs::create_dir_all(root.join("covers"))?;
        let conn = Connection::open(root.join("library.db"))?;
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;")?;
        let lib = Library { root, conn };
        lib.migrate()?;
        Ok(lib)
    }

    fn migrate(&self) -> Result<()> {
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < 1 {
            // One transaction, so a crash mid-migration cannot leave half a schema.
            self.conn.execute_batch(&format!(
                "BEGIN; {MIGRATION_1} PRAGMA user_version = {SCHEMA_VERSION}; COMMIT;"
            ))?;
        }
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn books_dir(&self) -> PathBuf {
        self.root.join("books")
    }

    pub fn covers_dir(&self) -> PathBuf {
        self.root.join("covers")
    }

    pub fn find_by_hash(&self, hash: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row("SELECT id FROM books WHERE file_hash = ?1", [hash], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// Insert a book whose file already sits at `path` (inside the library).
    /// The cover in `meta`, if any, is written to `covers/`.
    pub fn insert_book(
        &mut self,
        meta: &BookMetadata,
        format: Format,
        path: &Path,
        file_hash: &str,
        file_size: i64,
    ) -> Result<Book> {
        let title = meta.title.clone().unwrap_or_else(|| "Untitled".into());
        let authors = meta.authors.join(&SEP.to_string());
        let sort_author = meta
            .authors
            .first()
            .map(|a| author_sort_key(a))
            .unwrap_or_default();
        self.conn.execute(
            "INSERT INTO books (title, sort_title, authors, sort_author, format, language,
                publisher, description, series, series_index, identifiers, path,
                file_hash, file_size, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                title,
                sort_key(&title),
                authors,
                sort_author,
                format.as_str(),
                meta.language,
                meta.publisher,
                meta.description,
                meta.series,
                meta.series_index,
                meta.identifiers.join(&SEP.to_string()),
                path.to_string_lossy(),
                file_hash,
                file_size,
                now(),
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        if let Some((bytes, ext)) = &meta.cover {
            let cover = self.covers_dir().join(format!("{id}.{ext}"));
            // A missing cover is not worth failing the import (and leaving an
            // orphan row whose hash blocks re-importing the file).
            match std::fs::write(&cover, bytes) {
                Ok(()) => {
                    self.conn.execute(
                        "UPDATE books SET cover_path = ?1 WHERE id = ?2",
                        params![cover.to_string_lossy(), id],
                    )?;
                }
                Err(e) => tracing::warn!("could not write cover {}: {e}", cover.display()),
            }
        }
        self.get_book(id)
    }

    /// Point a book at a new file path (used after moving it into place).
    pub fn set_path(&self, id: i64, path: &Path) -> Result<()> {
        self.conn.execute(
            "UPDATE books SET path = ?1 WHERE id = ?2",
            params![path.to_string_lossy(), id],
        )?;
        Ok(())
    }

    pub fn get_book(&self, id: i64) -> Result<Book> {
        let mut book = self
            .conn
            .query_row("SELECT * FROM books WHERE id = ?1", [id], row_to_book)
            .optional()?
            .ok_or(Error::NotFound(id))?;
        book.tags = self.tags_for(id)?;
        Ok(book)
    }

    fn tags_for(&self, id: i64) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT tag FROM book_tags WHERE book_id = ?1 ORDER BY tag")?;
        let tags = stmt
            .query_map([id], |r| r.get(0))?
            .collect::<std::result::Result<Vec<String>, _>>()?;
        Ok(tags)
    }

    pub fn list_books(&self, q: &BookQuery) -> Result<Vec<Book>> {
        let mut sql = String::from("SELECT * FROM books b WHERE 1=1");
        let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        if let Some(s) = q.search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            for word in s.split_whitespace() {
                let like = format!(
                    "%{}%",
                    word.replace('\\', "\\\\")
                        .replace('%', "\\%")
                        .replace('_', "\\_")
                );
                sql.push_str(&format!(
                    " AND (b.title LIKE ?{n} ESCAPE '\\' OR b.authors LIKE ?{n} ESCAPE '\\' \
                     OR b.series LIKE ?{n} ESCAPE '\\' \
                     OR EXISTS (SELECT 1 FROM book_tags t WHERE t.book_id = b.id AND t.tag LIKE ?{n} ESCAPE '\\'))",
                    n = args.len() + 1
                ));
                args.push(Box::new(like));
            }
        }
        if let Some(f) = q.format {
            sql.push_str(&format!(" AND b.format = ?{}", args.len() + 1));
            args.push(Box::new(f.as_str()));
        }
        if let Some(tag) = &q.tag {
            sql.push_str(&format!(
                " AND EXISTS (SELECT 1 FROM book_tags t WHERE t.book_id = b.id AND t.tag = ?{})",
                args.len() + 1
            ));
            args.push(Box::new(tag.clone()));
        }
        sql.push_str(match q.sort {
            SortBy::RecentlyAdded => " ORDER BY b.added_at DESC, b.id DESC",
            SortBy::RecentlyOpened => {
                " ORDER BY b.last_opened_at IS NULL, b.last_opened_at DESC, b.added_at DESC"
            }
            SortBy::Title => " ORDER BY b.sort_title, b.id",
            SortBy::Author => " ORDER BY b.sort_author = '', b.sort_author, b.series, b.series_index, b.sort_title",
        });
        let mut stmt = self.conn.prepare(&sql)?;
        let params: Vec<&dyn rusqlite::ToSql> = args.iter().map(|b| b.as_ref()).collect();
        let mut books = stmt
            .query_map(params.as_slice(), row_to_book)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for b in &mut books {
            b.tags = self.tags_for(b.id)?;
        }
        Ok(books)
    }

    pub fn update_metadata(&mut self, id: i64, p: &MetadataPatch) -> Result<Book> {
        let tx = self.conn.transaction()?;
        if let Some(t) = &p.title {
            tx.execute(
                "UPDATE books SET title = ?1, sort_title = ?2 WHERE id = ?3",
                params![t, sort_key(t), id],
            )?;
        }
        if let Some(a) = &p.authors {
            let a: Vec<&str> = a
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            tx.execute(
                "UPDATE books SET authors = ?1, sort_author = ?2 WHERE id = ?3",
                params![
                    a.join(&SEP.to_string()),
                    a.first().map(|x| author_sort_key(x)).unwrap_or_default(),
                    id
                ],
            )?;
        }
        let opt = |s: &Option<String>| s.as_ref().map(|v| v.trim().to_string());
        for (col, val) in [
            ("language", opt(&p.language)),
            ("publisher", opt(&p.publisher)),
            ("description", opt(&p.description)),
            ("series", opt(&p.series)),
        ] {
            if let Some(v) = val {
                let v = (!v.is_empty()).then_some(v);
                tx.execute(
                    &format!("UPDATE books SET {col} = ?1 WHERE id = ?2"),
                    params![v, id],
                )?;
            }
        }
        if p.clear_series_index {
            tx.execute("UPDATE books SET series_index = NULL WHERE id = ?1", [id])?;
        } else if let Some(i) = p.series_index {
            tx.execute(
                "UPDATE books SET series_index = ?1 WHERE id = ?2",
                params![i, id],
            )?;
        }
        if let Some(tags) = &p.tags {
            tx.execute("DELETE FROM book_tags WHERE book_id = ?1", [id])?;
            for t in tags.iter().map(|t| t.trim()).filter(|t| !t.is_empty()) {
                tx.execute(
                    "INSERT OR IGNORE INTO book_tags (book_id, tag) VALUES (?1, ?2)",
                    params![id, t],
                )?;
            }
        }
        tx.commit()?;
        self.get_book(id)
    }

    pub fn set_progress(&self, id: i64, p: &ReadingProgress) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE books SET progress_loc = ?1, progress_frac = ?2, last_opened_at = ?3 WHERE id = ?4",
            params![p.location, p.fraction.clamp(0.0, 1.0), now(), id],
        )?;
        if n == 0 {
            return Err(Error::NotFound(id));
        }
        Ok(())
    }

    pub fn mark_opened(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE books SET last_opened_at = ?1 WHERE id = ?2",
            params![now(), id],
        )?;
        Ok(())
    }

    pub fn all_tags(&self) -> Result<Vec<(String, i64)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT tag, COUNT(*) FROM book_tags GROUP BY tag ORDER BY tag")?;
        let v = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(v)
    }

    /// Remove a book from the library, deleting its file and cover if they
    /// live inside the library folder.
    pub fn delete_book(&self, id: i64) -> Result<()> {
        let book = self.get_book(id)?;
        if self.conn.execute("DELETE FROM books WHERE id = ?1", [id])? == 0 {
            return Err(Error::NotFound(id));
        }
        // The row is gone; failing to clean up files shouldn't undo that, so
        // file errors are logged rather than returned.
        let inside = |p: &Path| p.starts_with(&self.root);
        let file = PathBuf::from(&book.path);
        if inside(&file) {
            remove_file_logged(&file);
            if let Some(dir) = file.parent() {
                if dir != self.books_dir() {
                    // Only succeeds if empty; anything else is left alone.
                    match std::fs::remove_dir(dir) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => {
                            tracing::warn!("could not remove book folder {}: {e}", dir.display())
                        }
                    }
                }
            }
        }
        if let Some(c) = book.cover_path.map(PathBuf::from) {
            if inside(&c) {
                remove_file_logged(&c);
            }
        }
        Ok(())
    }
}

/// Remove a file; a missing file is fine, other failures are logged.
fn remove_file_logged(path: &Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!("could not remove {}: {e}", path.display()),
    }
}

fn split(s: String) -> Vec<String> {
    if s.is_empty() {
        Vec::new()
    } else {
        s.split(SEP).map(str::to_string).collect()
    }
}

fn row_to_book(r: &Row) -> rusqlite::Result<Book> {
    let fmt: String = r.get("format")?;
    let loc: Option<String> = r.get("progress_loc")?;
    let frac: Option<f64> = r.get("progress_frac")?;
    Ok(Book {
        id: r.get("id")?,
        title: r.get("title")?,
        authors: split(r.get("authors")?),
        format: Format::parse(&fmt).unwrap_or(Format::Txt),
        language: r.get("language")?,
        publisher: r.get("publisher")?,
        description: r.get("description")?,
        series: r.get("series")?,
        series_index: r.get("series_index")?,
        path: r.get("path")?,
        cover_path: r.get("cover_path")?,
        file_hash: r.get("file_hash")?,
        file_size: r.get("file_size")?,
        added_at: r.get("added_at")?,
        last_opened_at: r.get("last_opened_at")?,
        progress: loc.map(|location| ReadingProgress {
            location,
            fraction: frac.unwrap_or(0.0),
        }),
        tags: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_keys() {
        assert_eq!(sort_key("The Hobbit"), "hobbit");
        assert_eq!(author_sort_key("Ursula K. Le Guin"), "guin, ursula k. le");
        assert_eq!(author_sort_key("Doe, Jane"), "doe, jane");
    }

    #[test]
    fn clears_series_index() {
        let tmp = tempfile::tempdir().unwrap();
        let mut lib = Library::open(tmp.path()).unwrap();
        let meta = BookMetadata {
            title: Some("T".into()),
            series: Some("S".into()),
            series_index: Some(2.0),
            ..Default::default()
        };
        let book = lib
            .insert_book(&meta, Format::Epub, Path::new("/x/t.epub"), "h", 1)
            .unwrap();
        assert_eq!(book.series_index, Some(2.0));

        // Absent flag leaves the index alone.
        let b = lib
            .update_metadata(book.id, &MetadataPatch::default())
            .unwrap();
        assert_eq!(b.series_index, Some(2.0));

        // The flag clears the index even if a value is also sent.
        let patch = MetadataPatch {
            clear_series_index: true,
            series_index: Some(5.0),
            ..Default::default()
        };
        let b = lib.update_metadata(book.id, &patch).unwrap();
        assert_eq!(b.series_index, None);
        assert_eq!(b.series.as_deref(), Some("S"));
    }

    #[test]
    fn sanitizes() {
        assert_eq!(sanitize_filename("a/b:c?. "), "a_b_c_");
        assert_eq!(sanitize_filename("   "), "book");
        assert_eq!(sanitize_filename("con"), "_con");
        assert_eq!(sanitize_filename("Com1.tar"), "_Com1.tar");
        assert_eq!(sanitize_filename("Console"), "Console");
        let long = sanitize_filename(&"字".repeat(200));
        assert!(long.len() <= 150 && long.chars().all(|c| c == '字'));
    }
}
