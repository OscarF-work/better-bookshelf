//! Scratch folders inside the library folder (`incoming/<name>`), where files
//! are copied or unzipped before the book exists. Being on the same file
//! system, they move into `books/` with a rename, so the library only has to
//! be locked for a moment.
//!
//! `books/` can be a link to another disk, where a rename from `incoming/`
//! fails. Then books are put together in `books/.incoming/` instead.
//!
//! Each folder has a lock file beside it, held while it's in use. After a
//! crash nothing holds it, so the next start can tell leftovers from an
//! import that another copy of the app is running right now.

use std::collections::HashSet;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::error::{Error, Result};

const DIR: &str = "incoming";
/// Used when `books/` is on another file system.
const DIR_IN_BOOKS: &str = "books/.incoming";
const LOCK_SUFFIX: &str = ".lock";

/// Lock files held by this process, for platforms without file locks (there
/// only one copy of the app runs anyway).
static HELD: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

fn held<T>(f: impl FnOnce(&mut HashSet<PathBuf>) -> T) -> T {
    let mut g = HELD.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_default())
}

/// A scratch folder; dropping it deletes whatever is still inside.
#[derive(Debug)]
pub struct Staging {
    dir: PathBuf,
    lock_path: PathBuf,
    lock: Option<File>,
}

impl Staging {
    pub fn new(library_root: &Path) -> Result<Self> {
        Self::in_dir(library_root.join(DIR))
    }

    /// A scratch folder whose files can be renamed into `books/`.
    pub(crate) fn for_books(library_root: &Path) -> Result<Self> {
        let s = Self::new(library_root)?;
        // Tried out rather than looked up: mounts can refuse a rename even
        // when both sides report the same device.
        let from = s.dir.join("probe");
        let name = s.dir.file_name().unwrap_or_default().to_string_lossy();
        let to = library_root.join("books").join(format!(".{name}"));
        File::create(&from)?;
        let moved = std::fs::rename(&from, &to);
        let _ = std::fs::remove_file(if moved.is_ok() { &to } else { &from });
        match moved {
            Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {
                Self::in_dir(library_root.join(DIR_IN_BOOKS))
            }
            // Any other problem will come up again, and be reported, when the
            // book is moved in.
            _ => Ok(s),
        }
    }

    fn in_dir(base: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&base)?;
        for _ in 0..8 {
            let mut id = [0u8; 8];
            getrandom::getrandom(&mut id).map_err(|e| Error::Invalid(e.to_string()))?;
            let name: String = id.iter().map(|b| format!("{b:02x}")).collect();
            let lock_path = base.join(format!("{name}{LOCK_SUFFIX}"));
            held(|h| h.insert(lock_path.clone()));
            let mut s = Staging {
                dir: base.join(name),
                lock_path,
                lock: None,
            };
            let file = File::create(&s.lock_path)?;
            // A cleanup in another process can catch the file before it is
            // locked, and delete it. Then start over with a new name.
            if matches!(file.try_lock(), Err(TryLockError::WouldBlock)) || !s.lock_path.exists() {
                continue;
            }
            s.lock = Some(file);
            std::fs::create_dir(&s.dir)?;
            return Ok(s);
        }
        Err(Error::Invalid("could not make a scratch folder".into()))
    }

    pub fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        remove_logged(&self.dir);
        let _ = std::fs::remove_file(&self.lock_path);
        self.lock = None;
        held(|h| h.remove(&self.lock_path));
    }
}

fn remove_logged(dir: &Path) {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!("could not remove {}: {e}", dir.display()),
    }
}

/// Delete what a crashed or killed import left behind.
pub(crate) fn clean(library_root: &Path) {
    for dir in [DIR, DIR_IN_BOOKS] {
        clean_dir(&library_root.join(dir));
    }
}

fn clean_dir(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for path in entries.filter_map(|e| Some(e.ok()?.path())) {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let (dir, lock_path) = match name.strip_suffix(LOCK_SUFFIX) {
            Some(n) => (path.with_file_name(n), path.clone()),
            None => (
                path.clone(),
                path.with_file_name(format!("{name}{LOCK_SUFFIX}")),
            ),
        };
        if held(|h| h.contains(&lock_path)) {
            continue;
        }
        // Keep the lock while deleting, so nobody else takes the name.
        let lock = match File::open(&lock_path) {
            Ok(f) => match f.try_lock() {
                Err(TryLockError::WouldBlock) => continue,
                _ => Some(f),
            },
            Err(_) => None,
        };
        remove_logged(&dir);
        let _ = std::fs::remove_file(&lock_path);
        drop(lock);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_leftovers_but_not_running_imports() {
        let root = tempfile::tempdir().unwrap();
        let running = Staging::new(root.path()).unwrap();
        std::fs::write(running.path().join("a"), "x").unwrap();
        // Another process's import: a held lock this process doesn't know of.
        let base = root.path().join(DIR);
        std::fs::create_dir(base.join("other")).unwrap();
        let other = File::create(base.join("other.lock")).unwrap();
        other.try_lock().unwrap();
        // Crashed ones, with and without their lock file.
        for n in ["dead", "dead2"] {
            std::fs::create_dir(base.join(n)).unwrap();
            std::fs::write(base.join(n).join("x"), "x").unwrap();
        }
        std::fs::write(base.join("dead.lock"), "").unwrap();

        clean(root.path());
        assert!(running.path().join("a").exists());
        assert!(base.join("other").exists());
        assert!(!base.join("dead").exists());
        assert!(!base.join("dead.lock").exists());
        assert!(!base.join("dead2").exists());

        drop(running);
        drop(other);
        clean(root.path());
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 0);
    }
}
