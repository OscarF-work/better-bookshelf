//! Opt-in book file sync. Book files go to `books/<sha256>.<ext>` in the sync
//! folder, once each (the name is the content's fingerprint, so a file never
//! changes and never conflicts). A device downloads the books its other
//! devices have and it doesn't, except ones the reader removed from it.
//!
//! Audiobooks are left out: they are far larger than ebooks, and uploads are
//! sent whole from memory. Their place, bookmarks and details still sync.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::transport::Transport;
use crate::db::Library;
use crate::error::{Error, Result};
use crate::formats::audio::AUDIO_EXTENSIONS;
use crate::import::{import_paths, ImportOutcome, Origin};
use crate::Format;

pub const BOOKS_DIR: &str = "books";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FilesReport {
    pub uploaded: usize,
    pub downloaded: usize,
    /// Titles (or file names) that failed, with why.
    pub failed: Vec<String>,
}

/// What file sync is doing, for a progress line.
#[derive(Debug, Clone, Serialize)]
pub struct FilesProgress {
    pub action: &'static str,
    pub done: usize,
    pub total: usize,
    pub title: String,
}

/// (hash, path, title, format) of a book on this device.
type LocalBook = (String, String, String, String);

fn hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn safe_stem(title: &str) -> String {
    let s: String = title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(80)
        .collect();
    let s = s.trim().to_string();
    if s.is_empty() {
        "book".into()
    } else {
        s
    }
}

/// Upload this device's books that the sync folder lacks, and download the
/// ones other devices have that this one lacks. `tmp` is a scratch folder for
/// downloads. Holds the library lock only for short database steps.
pub fn sync_files(
    lib: &Mutex<Library>,
    t: &dyn Transport,
    tmp: &Path,
    mut progress: impl FnMut(FilesProgress),
) -> Result<FilesReport> {
    let busy = || Error::Invalid("library is busy".into());
    let mut report = FilesReport::default();

    let remote: HashMap<String, String> = t
        .list(BOOKS_DIR)?
        .into_iter()
        .filter_map(|f| {
            let (stem, ext) = f.name.split_once('.')?;
            let audio = Format::parse(ext) == Some(Format::Audio)
                || AUDIO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
                || ext.eq_ignore_ascii_case("zip");
            (hex64(stem) && !audio).then(|| (stem.to_ascii_lowercase(), f.name.clone()))
        })
        .collect();

    // (hash, path, title, extension) of local books, and hashes other
    // devices know that aren't here and weren't removed here.
    let (local, wanted): (Vec<LocalBook>, Vec<(String, String)>) = {
        let l = lib.lock().map_err(|_| busy())?;
        let mut stmt = l.conn.prepare(
            "SELECT file_hash, path, title, format FROM books WHERE format <> 'audio' ORDER BY id",
        )?;
        let local = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut stmt = l.conn.prepare(
            "SELECT substr(key, 3, length(key) - 8), value FROM sync_state
             WHERE key LIKE 'b/%/title' AND applied = 0 AND deleted = 0
             AND ('skip:' || substr(key, 3, length(key) - 8)) NOT IN (SELECT key FROM sync_meta)
             AND substr(key, 3, length(key) - 8) NOT IN (SELECT file_hash FROM books)",
        )?;
        let wanted = stmt
            .query_map([], |r| {
                let v: Option<String> = r.get(1)?;
                Ok((
                    r.get::<_, String>(0)?,
                    v.and_then(|v| serde_json::from_str::<String>(&v).ok())
                        .unwrap_or_default(),
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        (local, wanted)
    };

    // Upload.
    let to_upload: Vec<_> = local
        .iter()
        .filter(|(h, ..)| hex64(h) && !remote.contains_key(&h.to_ascii_lowercase()))
        .collect();
    for (i, (hash, path, title, format)) in to_upload.iter().enumerate() {
        progress(FilesProgress {
            action: "upload",
            done: i,
            total: to_upload.len(),
            title: title.clone(),
        });
        let ext = Format::parse(format)
            .map(|f| f.extension())
            .unwrap_or("bin");
        let res = std::fs::read(path)
            .map_err(Error::from)
            .and_then(|bytes| t.put(&format!("{BOOKS_DIR}/{hash}.{ext}"), &bytes));
        match res {
            Ok(()) => report.uploaded += 1,
            Err(e) => report.failed.push(format!("{title}: {e}")),
        }
    }

    // Download.
    let seen: HashSet<&str> = local.iter().map(|(h, ..)| h.as_str()).collect();
    let to_get: Vec<_> = wanted
        .iter()
        .filter(|(h, _)| !seen.contains(h.as_str()))
        .filter_map(|(h, title)| remote.get(h).map(|name| (h, title, name)))
        .collect();
    if !to_get.is_empty() {
        std::fs::create_dir_all(tmp)?;
    }
    for (i, (hash, title, name)) in to_get.iter().enumerate() {
        progress(FilesProgress {
            action: "download",
            done: i,
            total: to_get.len(),
            title: title.to_string(),
        });
        let ext = name.split_once('.').map(|(_, e)| e).unwrap_or("bin");
        let file = tmp.join(format!("{}.{ext}", safe_stem(title)));
        let res = (|| -> Result<()> {
            let bytes = t.get(&format!("{BOOKS_DIR}/{name}"))?;
            std::fs::write(&file, &bytes)?;
            let (got, _) = crate::import::hash_file(&file)?;
            if !got.eq_ignore_ascii_case(hash) {
                return Err(Error::Invalid("the downloaded file is damaged".into()));
            }
            match import_paths(lib, std::slice::from_ref(&file), Origin::Temporary, |_| {}).pop() {
                Some(ImportOutcome::Failed { error, .. }) => Err(Error::Invalid(error)),
                _ => Ok(()),
            }
        })();
        let _ = std::fs::remove_file(&file);
        match res {
            Ok(()) => report.downloaded += 1,
            Err(e) => report.failed.push(format!("{title}: {e}")),
        }
    }
    Ok(report)
}
