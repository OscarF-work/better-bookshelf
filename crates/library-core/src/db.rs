//! The library: a folder holding `library.db`, `books/` and `covers/`.

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::formats::Format;
use crate::model::{
    Annotation, AnnotationInput, AudioChapter, AudioInfo, AudioTrack, Book, BookMetadata,
    ReadingProgress,
};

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

/// Highlights, notes and bookmarks. `location` is an EPUB CFI (opaque to the
/// core); rows go with their book.
const MIGRATION_2: &str = r#"
CREATE TABLE annotations (
    id          INTEGER PRIMARY KEY,
    book_id     INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    kind        TEXT NOT NULL CHECK (kind IN ('highlight', 'bookmark')),
    location    TEXT NOT NULL,
    color       TEXT,
    style       TEXT,
    text        TEXT NOT NULL DEFAULT '',
    note        TEXT NOT NULL DEFAULT '',
    chapter     TEXT NOT NULL DEFAULT '',
    fraction    REAL,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL
);
CREATE INDEX idx_annotations_book ON annotations(book_id);
"#;

/// User shelves (a book can be on any number of them), hidden books and an
/// explicit "finished" mark.
const MIGRATION_3: &str = r#"
CREATE TABLE shelves (
    id          INTEGER PRIMARY KEY,
    name        TEXT NOT NULL,
    color       TEXT,
    position    INTEGER NOT NULL,
    created_at  TEXT NOT NULL
);
CREATE TABLE shelf_books (
    shelf_id    INTEGER NOT NULL REFERENCES shelves(id) ON DELETE CASCADE,
    book_id     INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    added_at    TEXT NOT NULL,
    PRIMARY KEY (shelf_id, book_id)
);
CREATE INDEX idx_shelf_books_book ON shelf_books(book_id);
ALTER TABLE books ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
ALTER TABLE books ADD COLUMN finished_at TEXT;
"#;

/// Shelves inside shelves (0.4.1). Deleting a shelf moves its sub-shelves up
/// in code; SET NULL is only the backstop. Plus an index for series grouping.
const MIGRATION_4: &str = r#"
ALTER TABLE shelves ADD COLUMN parent_id INTEGER REFERENCES shelves(id) ON DELETE SET NULL;
CREATE INDEX idx_shelves_parent ON shelves(parent_id);
CREATE INDEX idx_books_series ON books(series COLLATE NOCASE);
"#;

/// Cross-device sync (0.5). Shelves and annotations get IDs that are unique
/// across devices (local integer ids differ per device); triggers fill them
/// in so no insert path has to know. `sync_state` is the merged view of every
/// synced value with the time it last changed; `sync_meta` holds this
/// device's id, name and clock.
const MIGRATION_5: &str = r#"
ALTER TABLE shelves ADD COLUMN uid TEXT;
ALTER TABLE annotations ADD COLUMN uid TEXT;
UPDATE shelves SET uid = lower(hex(randomblob(16))) WHERE uid IS NULL;
UPDATE annotations SET uid = lower(hex(randomblob(16))) WHERE uid IS NULL;
CREATE UNIQUE INDEX idx_shelves_uid ON shelves(uid);
CREATE UNIQUE INDEX idx_annotations_uid ON annotations(uid);
CREATE TRIGGER shelves_uid AFTER INSERT ON shelves WHEN NEW.uid IS NULL
BEGIN UPDATE shelves SET uid = lower(hex(randomblob(16))) WHERE id = NEW.id; END;
CREATE TRIGGER annotations_uid AFTER INSERT ON annotations WHEN NEW.uid IS NULL
BEGIN UPDATE annotations SET uid = lower(hex(randomblob(16))) WHERE id = NEW.id; END;
CREATE TABLE sync_state (
    key      TEXT PRIMARY KEY,
    value    TEXT,
    deleted  INTEGER NOT NULL DEFAULT 0,
    stamp    TEXT NOT NULL,
    applied  INTEGER NOT NULL DEFAULT 1
) WITHOUT ROWID;
CREATE TABLE sync_meta (
    key    TEXT PRIMARY KEY,
    value  TEXT NOT NULL
) WITHOUT ROWID;
"#;

/// Audiobooks (0.7). A book with format "audio" has one `audio_tracks` row per
/// file, in playing order. `audio_chapters` holds embedded chapters only,
/// timed from the start of the whole book.
const MIGRATION_6: &str = r#"
ALTER TABLE books ADD COLUMN duration_ms INTEGER;
ALTER TABLE books ADD COLUMN narrator TEXT;
ALTER TABLE books ADD COLUMN track_count INTEGER;
CREATE TABLE audio_tracks (
    book_id      INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    idx          INTEGER NOT NULL,
    path         TEXT NOT NULL,
    title        TEXT NOT NULL,
    duration_ms  INTEGER NOT NULL,
    size         INTEGER NOT NULL,
    PRIMARY KEY (book_id, idx)
) WITHOUT ROWID;
CREATE TABLE audio_chapters (
    book_id      INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    idx          INTEGER NOT NULL,
    title        TEXT NOT NULL,
    start_ms     INTEGER NOT NULL,
    PRIMARY KEY (book_id, idx)
) WITHOUT ROWID;
"#;

/// Covers the reader picked (0.7.2). They're shown instead of `cover_path`,
/// which stays, so the book's own cover can come back.
const MIGRATION_7: &str = r#"
ALTER TABLE books ADD COLUMN custom_cover_path TEXT;
"#;

/// Largest picture accepted as a custom cover.
pub const MAX_CUSTOM_COVER_BYTES: u64 = 20 << 20;

/// A book ready to be added: its files wait in a staging folder.
pub(crate) struct NewBook {
    pub meta: BookMetadata,
    pub format: Format,
    pub hash: String,
    pub size: i64,
    /// (where it is now, its name in the book's folder), in order.
    pub files: Vec<(PathBuf, String)>,
    pub audio: Option<NewAudio>,
}

pub(crate) struct NewAudio {
    pub narrator: Option<String>,
    /// (title, duration in ms, size) of each file.
    pub tracks: Vec<(String, i64, i64)>,
    /// Embedded chapters: (title, start in ms).
    pub chapters: Vec<(String, i64)>,
}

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
    /// Free text matched against title, authors, narrator, series and tags.
    pub search: Option<String>,
    pub format: Option<Format>,
    pub tag: Option<String>,
    /// Only books on this user shelf.
    #[serde(default)]
    pub shelf: Option<i64>,
    /// With `shelf`: also books on its sub-shelves, at any depth.
    #[serde(default)]
    pub shelf_deep: bool,
    /// Only books in this series (matched ignoring case).
    #[serde(default)]
    pub series: Option<String>,
    /// Hidden books are left out unless asked for.
    #[serde(default)]
    pub visibility: Visibility,
    /// Only finished (`Some(true)`) or unfinished (`Some(false)`) books.
    #[serde(default)]
    pub finished: Option<bool>,
    #[serde(default)]
    pub sort: SortBy,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// Books that aren't hidden (the normal library view).
    #[default]
    Visible,
    /// Only hidden books.
    Hidden,
    /// Everything.
    All,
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
    pub(crate) conn: Connection,
}

pub(crate) fn now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

pub(crate) fn rfc3339_ms(s: &str) -> Option<i64> {
    time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339)
        .ok()
        .map(|t| (t.unix_timestamp_nanos() / 1_000_000) as i64)
}

pub(crate) fn ms_to_rfc3339(ms: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp_nanos(ms as i128 * 1_000_000)
        .ok()
        .and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_default()
}

pub(crate) fn wall_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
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
        crate::staging::clean(lib.root());
        Ok(lib)
    }

    fn migrate(&self) -> Result<()> {
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        // Each step is one transaction, so a crash mid-migration cannot leave
        // half a schema.
        for (target, sql) in [
            (1, MIGRATION_1),
            (2, MIGRATION_2),
            (3, MIGRATION_3),
            (4, MIGRATION_4),
            (5, MIGRATION_5),
            (6, MIGRATION_6),
            (7, MIGRATION_7),
        ] {
            if version < target {
                self.conn.execute_batch(&format!(
                    "BEGIN; {sql} PRAGMA user_version = {target}; COMMIT;"
                ))?;
            }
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

    /// Add a book whose files wait in a staging folder: the rows and the files
    /// appear together, or not at all.
    pub(crate) fn insert_staged(&mut self, new: &NewBook) -> Result<Book> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let mut placed = Vec::new();
        let result = self.insert_staged_inner(new, &mut placed).and_then(|b| {
            self.conn.execute_batch("COMMIT")?;
            Ok(b)
        });
        if result.is_err() {
            let _ = self.conn.execute_batch("ROLLBACK");
            for p in &placed {
                remove_file_logged(p);
            }
            if let Some(dir) = placed.last().and_then(|p| p.parent()) {
                if dir != self.covers_dir() {
                    let _ = std::fs::remove_dir(dir);
                }
            }
        }
        result
    }

    fn insert_staged_inner(&mut self, new: &NewBook, placed: &mut Vec<PathBuf>) -> Result<Book> {
        let book = self.insert_book(&new.meta, new.format, Path::new(""), &new.hash, new.size)?;
        let id = book.id;
        placed.extend(book.cover_path.map(PathBuf::from));
        let dir = self.books_dir().join(id.to_string());
        std::fs::create_dir_all(&dir)?;
        for (from, name) in &new.files {
            let to = dir.join(name);
            placed.push(to.clone());
            std::fs::rename(from, &to)?;
        }
        let path = match new.files.as_slice() {
            [(_, name)] => dir.join(name),
            _ => dir.clone(),
        };
        self.set_path(id, &path)?;
        if let Some(a) = &new.audio {
            let total: i64 = a.tracks.iter().map(|t| t.1).sum();
            self.conn.execute(
                "UPDATE books SET duration_ms = ?1, narrator = ?2, track_count = ?3 WHERE id = ?4",
                params![total, a.narrator, a.tracks.len() as i64, id],
            )?;
            let mut stmt = self
                .conn
                .prepare("INSERT INTO audio_tracks VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
            for (i, ((title, ms, size), (_, name))) in a.tracks.iter().zip(&new.files).enumerate() {
                let path = dir.join(name);
                stmt.execute(params![
                    id,
                    i as i64,
                    path.to_string_lossy(),
                    title,
                    ms,
                    size
                ])?;
            }
            let mut stmt = self
                .conn
                .prepare("INSERT INTO audio_chapters VALUES (?1, ?2, ?3, ?4)")?;
            for (i, (title, start)) in a.chapters.iter().enumerate() {
                stmt.execute(params![id, i as i64, title, start])?;
            }
        }
        self.get_book(id)
    }

    fn audio_tracks(&self, id: i64) -> Result<Vec<AudioTrack>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT idx, path, title, duration_ms FROM audio_tracks WHERE book_id = ?1 ORDER BY idx",
        )?;
        let mut start_ms = 0;
        let v = stmt
            .query_map([id], |r| {
                let t = AudioTrack {
                    index: r.get(0)?,
                    path: r.get(1)?,
                    title: r.get(2)?,
                    duration_ms: r.get(3)?,
                    start_ms,
                    url: None,
                };
                start_ms += t.duration_ms;
                Ok(t)
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(v)
    }

    /// Tracks and chapters of an audiobook.
    pub fn audio_info(&self, id: i64) -> Result<AudioInfo> {
        if self.get_book(id)?.format != Format::Audio {
            return Err(Error::Invalid("this book isn't an audiobook".into()));
        }
        let tracks = self.audio_tracks(id)?;
        let duration_ms = tracks.iter().map(|t| t.duration_ms).sum();
        let mut stmt = self.conn.prepare_cached(
            "SELECT title, start_ms FROM audio_chapters WHERE book_id = ?1 ORDER BY idx",
        )?;
        let mut starts = stmt
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<(String, i64)>, _>>()?;
        if starts.is_empty() {
            starts = tracks
                .iter()
                .map(|t| (t.title.clone(), t.start_ms))
                .collect();
        }
        let ends: Vec<i64> = starts
            .iter()
            .skip(1)
            .map(|c| c.1)
            .chain([duration_ms])
            .collect();
        let chapters = starts
            .into_iter()
            .zip(ends)
            .enumerate()
            .map(|(i, ((title, start_ms), end_ms))| AudioChapter {
                index: i as i64,
                title,
                start_ms,
                end_ms,
            })
            .collect();
        Ok(AudioInfo {
            id,
            duration_ms,
            tracks,
            chapters,
        })
    }

    /// Where one track of an audiobook is, if the book has it and it is
    /// inside the library's `books/` folder.
    pub fn audio_track_path(&self, book_id: i64, index: i64) -> Result<Option<PathBuf>> {
        let path: Option<String> = self
            .conn
            .query_row(
                "SELECT path FROM audio_tracks WHERE book_id = ?1 AND idx = ?2",
                params![book_id, index],
                |r| r.get(0),
            )
            .optional()?;
        Ok(path
            .map(PathBuf::from)
            .filter(|p| is_inside(p, &self.books_dir())))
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
        book.shelves = self.shelves_for(id)?;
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
                     OR b.narrator LIKE ?{n} ESCAPE '\\' \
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
        if let Some(shelf) = q.shelf {
            if q.shelf_deep {
                sql.push_str(&format!(
                    " AND EXISTS (WITH RECURSIVE sub(id) AS (SELECT ?{n} UNION \
                     SELECT c.id FROM shelves c JOIN sub ON c.parent_id = sub.id) \
                     SELECT 1 FROM shelf_books s JOIN sub ON sub.id = s.shelf_id WHERE s.book_id = b.id)",
                    n = args.len() + 1
                ));
            } else {
                sql.push_str(&format!(
                    " AND EXISTS (SELECT 1 FROM shelf_books s WHERE s.book_id = b.id AND s.shelf_id = ?{})",
                    args.len() + 1
                ));
            }
            args.push(Box::new(shelf));
        }
        if let Some(series) = q.series.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            sql.push_str(&format!(
                " AND lower(trim(b.series)) = lower(?{})",
                args.len() + 1
            ));
            args.push(Box::new(series.to_string()));
        }
        match q.visibility {
            Visibility::Visible => sql.push_str(" AND b.hidden = 0"),
            Visibility::Hidden => sql.push_str(" AND b.hidden = 1"),
            Visibility::All => {}
        }
        match q.finished {
            Some(true) => sql.push_str(" AND b.finished_at IS NOT NULL"),
            Some(false) => sql.push_str(" AND b.finished_at IS NULL"),
            None => {}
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
            b.shelves = self.shelves_for(b.id)?;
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

    /// Show this PNG or JPEG as the book's cover. The book's own cover, if it
    /// has one, is kept for [`Self::clear_custom_cover`].
    pub fn set_custom_cover(&self, id: i64, image: &[u8]) -> Result<Book> {
        let ext = if image.starts_with(b"\x89PNG\r\n\x1a\n") {
            "png"
        } else if image.starts_with(b"\xFF\xD8\xFF") {
            "jpg"
        } else {
            return Err(Error::Invalid("a cover must be a PNG or JPEG image".into()));
        };
        if image.len() as u64 > MAX_CUSTOM_COVER_BYTES {
            return Err(Error::Invalid(format!(
                "the image is larger than {} MB",
                MAX_CUSTOM_COVER_BYTES >> 20
            )));
        }
        let old = self.custom_cover_path(id)?;
        // Named after its contents: the UI keeps pictures by their address, so
        // a new picture needs a new one.
        let digest: String = Sha256::digest(image)[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let path = self.covers_dir().join(format!("{id}-{digest}.{ext}"));
        let saved = std::fs::write(&path, image)
            .map_err(Error::from)
            .and_then(|()| self.store_custom_cover(id, Some(&path)));
        // Whichever of the two isn't used now goes, unless they're the same.
        let unused = if saved.is_ok() {
            old.filter(|p| *p != path)
        } else {
            Some(path).filter(|p| old.as_ref() != Some(p))
        };
        if let Some(p) = unused {
            self.remove_cover(&p);
        }
        saved?;
        self.get_book(id)
    }

    /// Go back to the cover the book came with, or to none.
    pub fn clear_custom_cover(&self, id: i64) -> Result<Book> {
        let old = self.custom_cover_path(id)?;
        self.store_custom_cover(id, None)?;
        if let Some(p) = old {
            self.remove_cover(&p);
        }
        self.get_book(id)
    }

    fn custom_cover_path(&self, id: i64) -> Result<Option<PathBuf>> {
        self.conn
            .query_row(
                "SELECT custom_cover_path FROM books WHERE id = ?1",
                [id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .map(|p| p.map(PathBuf::from))
            .ok_or(Error::NotFound(id))
    }

    fn store_custom_cover(&self, id: i64, path: Option<&Path>) -> Result<()> {
        self.conn.execute(
            "UPDATE books SET custom_cover_path = ?1 WHERE id = ?2",
            params![path.map(|p| p.to_string_lossy()), id],
        )?;
        Ok(())
    }

    fn remove_cover(&self, path: &Path) {
        if is_inside(path, &self.root) {
            remove_file_logged(path);
        }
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

    /// Record a place that was reached at `at_ms` (since 1970), which can be a
    /// while ago: the audiobook player saves places while the app is closed.
    /// Stamping those as new would let them beat later listening on another
    /// device. `finished` also marks the book finished, at that time.
    ///
    /// Changes nothing and returns false when the book has a newer place.
    pub fn set_progress_at(
        &self,
        id: i64,
        p: &ReadingProgress,
        at_ms: i64,
        finished: bool,
    ) -> Result<bool> {
        let opened = self.get_book(id)?.last_opened_at;
        // Compared as times: as text, "…05Z" sorts after "…05.1Z".
        if opened
            .as_deref()
            .and_then(rfc3339_ms)
            .is_some_and(|o| o > at_ms)
        {
            return Ok(false);
        }
        // A clock that was ahead mustn't make this place win for days.
        let at = ms_to_rfc3339(at_ms.min(wall_ms()));
        self.conn.execute(
            "UPDATE books SET progress_loc = ?1, progress_frac = ?2, last_opened_at = ?3,
                finished_at = CASE WHEN ?4 THEN COALESCE(finished_at, ?3) ELSE finished_at END
             WHERE id = ?5",
            params![p.location, p.fraction.clamp(0.0, 1.0), at, finished, id],
        )?;
        Ok(true)
    }

    pub fn mark_opened(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE books SET last_opened_at = ?1 WHERE id = ?2",
            params![now(), id],
        )?;
        Ok(())
    }

    pub fn annotations(&self, book_id: i64) -> Result<Vec<Annotation>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, book_id, kind, location, color, style, text, note, chapter, fraction, created_at, updated_at
             FROM annotations WHERE book_id = ?1 ORDER BY fraction IS NULL, fraction, id",
        )?;
        let v = stmt
            .query_map([book_id], row_to_annotation)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(v)
    }

    /// Add an annotation (`id` None) or update one of this book's annotations.
    pub fn save_annotation(&self, book_id: i64, a: &AnnotationInput) -> Result<Annotation> {
        if !matches!(a.kind.as_str(), "highlight" | "bookmark") {
            return Err(Error::Invalid(format!(
                "unknown annotation kind {:?}",
                a.kind
            )));
        }
        if a.location.trim().is_empty() {
            return Err(Error::Invalid("an annotation needs a location".into()));
        }
        let t = now();
        let fraction = a.fraction.map(|f| f.clamp(0.0, 1.0));
        let id = match a.id {
            None => {
                self.get_book(book_id)?;
                self.conn.execute(
                    "INSERT INTO annotations (book_id, kind, location, color, style, text, note, chapter, fraction, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                    params![book_id, a.kind, a.location, a.color, a.style, a.text, a.note, a.chapter, fraction, t],
                )?;
                self.conn.last_insert_rowid()
            }
            Some(id) => {
                let n = self.conn.execute(
                    "UPDATE annotations SET kind = ?1, location = ?2, color = ?3, style = ?4, text = ?5, note = ?6,
                     chapter = ?7, fraction = ?8, updated_at = ?9 WHERE id = ?10 AND book_id = ?11",
                    params![a.kind, a.location, a.color, a.style, a.text, a.note, a.chapter, fraction, t, id, book_id],
                )?;
                if n == 0 {
                    return Err(Error::Invalid(format!("annotation {id} not found")));
                }
                id
            }
        };
        Ok(self.conn.query_row(
            "SELECT id, book_id, kind, location, color, style, text, note, chapter, fraction, created_at, updated_at
             FROM annotations WHERE id = ?1",
            [id],
            row_to_annotation,
        )?)
    }

    pub fn delete_annotation(&self, book_id: i64, id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM annotations WHERE id = ?1 AND book_id = ?2",
            params![id, book_id],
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

    /// Remove a book from the library, deleting its file and covers if they
    /// live inside the library folder.
    pub fn delete_book(&self, id: i64) -> Result<()> {
        let book = self.get_book(id)?;
        // Read before the rows go with the book's.
        let files: Vec<PathBuf> = if book.format == Format::Audio {
            self.audio_tracks(id)?
                .into_iter()
                .map(|t| PathBuf::from(t.path))
                .collect()
        } else {
            vec![PathBuf::from(&book.path)]
        };
        let covers: [Option<String>; 2] = self.conn.query_row(
            "SELECT cover_path, custom_cover_path FROM books WHERE id = ?1",
            [id],
            |r| Ok([r.get(0)?, r.get(1)?]),
        )?;
        if self.conn.execute("DELETE FROM books WHERE id = ?1", [id])? == 0 {
            return Err(Error::NotFound(id));
        }
        // The row is gone; failing to clean up files shouldn't undo that, so
        // file errors are logged rather than returned.
        let inside = |p: &Path| is_inside(p, &self.root);
        let mut dirs: Vec<&Path> = Vec::new();
        for file in files.iter().filter(|f| inside(f)) {
            remove_file_logged(file);
            if let Some(dir) = file.parent() {
                if dir != self.books_dir() && !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
        }
        for dir in dirs {
            // Only succeeds if empty; anything else is left alone.
            match std::fs::remove_dir(dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    tracing::warn!("could not remove book folder {}: {e}", dir.display())
                }
            }
        }
        for c in covers.into_iter().flatten() {
            self.remove_cover(Path::new(&c));
        }
        Ok(())
    }
}

/// Is `path` under `dir`? A path that climbs with ".." never counts.
fn is_inside(path: &Path, dir: &Path) -> bool {
    path != dir
        && path.starts_with(dir)
        && !path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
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

fn row_to_annotation(r: &Row) -> rusqlite::Result<Annotation> {
    Ok(Annotation {
        id: r.get(0)?,
        book_id: r.get(1)?,
        kind: r.get(2)?,
        location: r.get(3)?,
        color: r.get(4)?,
        style: r.get(5)?,
        text: r.get(6)?,
        note: r.get(7)?,
        chapter: r.get(8)?,
        fraction: r.get(9)?,
        created_at: r.get(10)?,
        updated_at: r.get(11)?,
    })
}

fn row_to_book(r: &Row) -> rusqlite::Result<Book> {
    let fmt: String = r.get("format")?;
    let loc: Option<String> = r.get("progress_loc")?;
    let frac: Option<f64> = r.get("progress_frac")?;
    let custom_cover: Option<String> = r.get("custom_cover_path")?;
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
        custom_cover: custom_cover.is_some(),
        cover_path: custom_cover.or(r.get("cover_path")?),
        file_hash: r.get("file_hash")?,
        file_size: r.get("file_size")?,
        added_at: r.get("added_at")?,
        last_opened_at: r.get("last_opened_at")?,
        progress: loc.map(|location| ReadingProgress {
            location,
            fraction: frac.unwrap_or(0.0),
        }),
        tags: Vec::new(),
        hidden: r.get::<_, i64>("hidden")? != 0,
        finished_at: r.get("finished_at")?,
        shelves: Vec::new(),
        duration_ms: r.get("duration_ms")?,
        narrator: r.get("narrator")?,
        track_count: r.get("track_count")?,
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
    fn annotations_round_trip_and_cascade() {
        let tmp = tempfile::tempdir().unwrap();
        let mut lib = Library::open(tmp.path()).unwrap();
        let meta = BookMetadata {
            title: Some("T".into()),
            ..Default::default()
        };
        let book = lib
            .insert_book(&meta, Format::Epub, Path::new("/x/t.epub"), "h", 1)
            .unwrap();
        let input = AnnotationInput {
            kind: "highlight".into(),
            location: "epubcfi(/6/4!/4/2,/1:0,/1:5)".into(),
            color: Some("yellow".into()),
            text: "Hello".into(),
            fraction: Some(0.5),
            ..Default::default()
        };
        let a = lib.save_annotation(book.id, &input).unwrap();
        assert_eq!(a.text, "Hello");
        let b = lib
            .save_annotation(
                book.id,
                &AnnotationInput {
                    kind: "bookmark".into(),
                    location: "epubcfi(/6/2!/4/2)".into(),
                    fraction: Some(0.1),
                    ..Default::default()
                },
            )
            .unwrap();
        // Sorted by position in the book.
        let list = lib.annotations(book.id).unwrap();
        assert_eq!(list.iter().map(|x| x.id).collect::<Vec<_>>(), [b.id, a.id]);

        let edited = lib
            .save_annotation(
                book.id,
                &AnnotationInput {
                    id: Some(a.id),
                    note: "A note".into(),
                    ..input.clone()
                },
            )
            .unwrap();
        assert_eq!(edited.note, "A note");
        assert_eq!(edited.created_at, a.created_at);
        // Another book's id can't edit it.
        assert!(lib
            .save_annotation(
                book.id + 1,
                &AnnotationInput {
                    id: Some(a.id),
                    ..input.clone()
                }
            )
            .is_err());
        assert!(lib
            .save_annotation(
                book.id,
                &AnnotationInput {
                    kind: "x".into(),
                    ..input.clone()
                }
            )
            .is_err());

        lib.delete_annotation(book.id, b.id).unwrap();
        assert_eq!(lib.annotations(book.id).unwrap().len(), 1);
        lib.conn
            .execute("DELETE FROM books WHERE id = ?1", [book.id])
            .unwrap();
        let left: i64 = lib
            .conn
            .query_row("SELECT COUNT(*) FROM annotations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn migrates_version_1_database() {
        let tmp = tempfile::tempdir().unwrap();
        {
            let conn = Connection::open(tmp.path().join("library.db")).unwrap();
            conn.execute_batch(&format!("{MIGRATION_1} PRAGMA user_version = 1;"))
                .unwrap();
        }
        let lib = Library::open(tmp.path()).unwrap();
        let v: i64 = lib
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, 7);
        assert!(lib.annotations(1).unwrap().is_empty());
        assert!(lib.shelves().unwrap().is_empty());
    }

    /// A 0.3.x library (version 3, shelves with books) opens with every
    /// shelf at the top level, in its old order, books still on it.
    #[test]
    fn migrates_version_3_shelves() {
        let tmp = tempfile::tempdir().unwrap();
        {
            let conn = Connection::open(tmp.path().join("library.db")).unwrap();
            conn.execute_batch(&format!(
                "{MIGRATION_1} {MIGRATION_2} {MIGRATION_3}
                 INSERT INTO books (id, title, sort_title, format, path, file_hash, file_size, added_at, series)
                    VALUES (1, 'A', 'a', 'epub', '/x/a.epub', 'h1', 1, '2026-01-01T00:00:00Z', 'Saga');
                 INSERT INTO shelves (id, name, color, position, created_at) VALUES
                    (1, 'School', '#c9a063', 1, 'x'), (2, 'Fun', NULL, 0, 'x');
                 INSERT INTO shelf_books VALUES (1, 1, 'x');
                 PRAGMA user_version = 3;"
            ))
            .unwrap();
        }
        let lib = Library::open(tmp.path()).unwrap();
        let shelves = lib.shelves().unwrap();
        assert_eq!(
            shelves
                .iter()
                .map(|s| (s.name.as_str(), s.parent_id, s.depth, s.total))
                .collect::<Vec<_>>(),
            [("Fun", None, 0, 0), ("School", None, 0, 1)]
        );
        let q = BookQuery {
            series: Some("saga".into()),
            ..Default::default()
        };
        assert_eq!(lib.list_books(&q).unwrap().len(), 1);
    }

    /// A 0.6 library (version 5) keeps its books, which aren't audiobooks.
    #[test]
    fn migrates_version_5_database() {
        let tmp = tempfile::tempdir().unwrap();
        {
            let conn = Connection::open(tmp.path().join("library.db")).unwrap();
            conn.execute_batch(&format!(
                "{MIGRATION_1} {MIGRATION_2} {MIGRATION_3} {MIGRATION_4} {MIGRATION_5}
                 INSERT INTO books (id, title, sort_title, format, path, file_hash, file_size, added_at,
                    progress_loc, progress_frac)
                    VALUES (1, 'A', 'a', 'epub', '/x/a.epub', 'h1', 1, '2026-01-01T00:00:00Z', 'cfi', 0.5);
                 PRAGMA user_version = 5;"
            ))
            .unwrap();
        }
        let lib = Library::open(tmp.path()).unwrap();
        let b = lib.get_book(1).unwrap();
        assert_eq!(
            (b.format, b.progress.unwrap().fraction),
            (Format::Epub, 0.5)
        );
        assert_eq!(
            (b.duration_ms, b.narrator, b.track_count),
            (None, None, None)
        );
        assert!(lib.audio_info(1).is_err());
        assert_eq!(lib.audio_track_path(1, 0).unwrap(), None);
    }

    #[test]
    fn a_place_from_earlier_keeps_its_time_and_never_beats_a_newer_one() {
        let tmp = tempfile::tempdir().unwrap();
        let mut lib = Library::open(tmp.path()).unwrap();
        let id = lib
            .insert_book(
                &BookMetadata::default(),
                Format::Audio,
                Path::new("/x"),
                "h",
                1,
            )
            .unwrap()
            .id;
        let place = |ms: i64| ReadingProgress {
            location: format!("t:{ms}"),
            fraction: 0.5,
        };
        // Whole seconds and fractions compare as times, not as text.
        let at = 1_700_000_005_000;
        assert!(lib.set_progress_at(id, &place(1), at, false).unwrap());
        assert!(lib.set_progress_at(id, &place(2), at + 100, true).unwrap());
        assert!(!lib.set_progress_at(id, &place(3), at, true).unwrap());
        let b = lib.get_book(id).unwrap();
        assert_eq!(b.progress.unwrap().location, "t:2");
        assert_eq!(b.last_opened_at.as_deref(), Some("2023-11-14T22:13:25.1Z"));
        assert_eq!(b.finished_at, b.last_opened_at);

        // A time in the future counts as now.
        assert!(lib
            .set_progress_at(id, &place(4), wall_ms() + 9_000_000, false)
            .unwrap());
        lib.set_progress(id, &place(5)).unwrap();
        let opened = lib.get_book(id).unwrap().last_opened_at.unwrap();
        assert!(rfc3339_ms(&opened).unwrap() <= wall_ms());
        assert!(!lib.set_progress_at(id, &place(6), at, false).unwrap());
        assert!(lib.set_progress_at(id + 1, &place(6), at, false).is_err());
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfirst";
    const JPEG: &[u8] = b"\xFF\xD8\xFF\xE0second";

    /// A library with one book, and its own cover if `cover` is given.
    fn with_book(cover: Option<&[u8]>) -> (tempfile::TempDir, Library, Book) {
        let tmp = tempfile::tempdir().unwrap();
        let mut lib = Library::open(tmp.path()).unwrap();
        let meta = BookMetadata {
            cover: cover.map(|c| (c.to_vec(), "gif".into())),
            ..Default::default()
        };
        let path = tmp.path().join("books/1/t.epub");
        let book = lib.insert_book(&meta, Format::Epub, &path, "h", 1).unwrap();
        (tmp, lib, book)
    }

    fn covers(lib: &Library) -> usize {
        std::fs::read_dir(lib.covers_dir()).unwrap().count()
    }

    fn shown(b: &Book) -> Vec<u8> {
        std::fs::read(b.cover_path.as_ref().unwrap()).unwrap()
    }

    #[test]
    fn a_custom_cover_replaces_the_one_before_it() {
        let (_tmp, lib, book) = with_book(None);
        assert!(!book.custom_cover);

        let first = lib.set_custom_cover(book.id, PNG).unwrap();
        assert!(first.custom_cover);
        assert_eq!(shown(&first), PNG);
        assert!(first.cover_path.as_ref().unwrap().ends_with(".png"));

        // A new address each time: the webview keeps pictures by address.
        let second = lib.set_custom_cover(book.id, JPEG).unwrap();
        assert_eq!(shown(&second), JPEG);
        assert!(second.cover_path.as_ref().unwrap().ends_with(".jpg"));
        assert_ne!(first.cover_path, second.cover_path);
        assert_eq!(covers(&lib), 1);

        // The same picture again is still there afterwards.
        let again = lib.set_custom_cover(book.id, JPEG).unwrap();
        assert_eq!(shown(&again), JPEG);
    }

    #[test]
    fn the_books_own_cover_comes_back() {
        let (_tmp, lib, book) = with_book(Some(b"GIF89a"));
        lib.set_custom_cover(book.id, PNG).unwrap();
        let back = lib.clear_custom_cover(book.id).unwrap();
        assert_eq!(back.cover_path, book.cover_path);
        assert_eq!(shown(&back), b"GIF89a");
        assert!(!back.custom_cover);
        assert_eq!(covers(&lib), 1);

        // Without one of its own, the book has no cover again.
        let (_tmp, lib, book) = with_book(None);
        lib.set_custom_cover(book.id, PNG).unwrap();
        assert_eq!(lib.clear_custom_cover(book.id).unwrap().cover_path, None);
        assert_eq!(covers(&lib), 0);
    }

    #[test]
    fn only_png_and_jpeg_become_covers() {
        let (_tmp, lib, book) = with_book(Some(b"GIF89a"));
        for bad in [&b"GIF89a"[..], b"<svg/>", b"%PDF-1.7", b"\x89PNG", b""] {
            assert!(lib.set_custom_cover(book.id, bad).is_err(), "{bad:?}");
        }
        assert!(lib.set_custom_cover(book.id + 1, PNG).is_err());
        assert!(lib.clear_custom_cover(book.id + 1).is_err());
        let b = lib.get_book(book.id).unwrap();
        assert_eq!((b.cover_path, b.custom_cover), (book.cover_path, false));
        assert_eq!(covers(&lib), 1);
    }

    #[test]
    fn a_huge_image_is_refused() {
        let (_tmp, lib, book) = with_book(None);
        let mut image = PNG.to_vec();
        image.resize(MAX_CUSTOM_COVER_BYTES as usize, 0);
        lib.set_custom_cover(book.id, &image).unwrap();
        image.push(0);
        let e = lib.set_custom_cover(book.id, &image).unwrap_err();
        assert_eq!(e.to_string(), "the image is larger than 20 MB");
    }

    #[test]
    fn deleting_a_book_deletes_both_covers() {
        let (_tmp, lib, book) = with_book(Some(b"GIF89a"));
        lib.set_custom_cover(book.id, PNG).unwrap();
        lib.delete_book(book.id).unwrap();
        assert_eq!(covers(&lib), 0);
    }

    #[test]
    fn inside() {
        let root = Path::new("/lib");
        assert!(is_inside(Path::new("/lib/books/1/a"), root));
        assert!(!is_inside(Path::new("/lib/../etc/a"), root));
        assert!(!is_inside(Path::new("/library/a"), root));
        assert!(!is_inside(root, root));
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
