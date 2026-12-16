//! Where sync files are stored. Each storage (a local folder, WebDAV, a
//! cloud drive's API) implements [`Transport`]; the engine never needs more
//! than these three calls.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// A file in a remote folder.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteFile {
    pub name: String,
    /// Changes whenever the file's content does (an HTTP ETag, or size and
    /// modification time). `None` means "always download".
    pub etag: Option<String>,
}

pub trait Transport: Send + Sync {
    /// Files directly inside `dir` (relative to the sync root). A missing
    /// folder is an empty list, not an error.
    fn list(&self, dir: &str) -> Result<Vec<RemoteFile>>;
    /// The whole content of the file at `path`.
    fn get(&self, path: &str) -> Result<Vec<u8>>;
    /// Create or replace the file at `path`, creating folders as needed. Other
    /// devices must never see a half-written file.
    fn put(&self, path: &str, data: &[u8]) -> Result<()>;
}

/// Paths come from our own code, but check anyway: no climbing out of the
/// sync root.
pub(crate) fn check_rel(path: &str) -> Result<()> {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
    {
        return Err(Error::Invalid(format!("bad sync path {path:?}")));
    }
    Ok(())
}

/// A folder on this computer. Useful on its own when another program
/// (Dropbox, OneDrive, iCloud Drive, Syncthing) keeps that folder in sync
/// between computers, and used by the tests.
pub struct FolderTransport {
    root: PathBuf,
}

impl FolderTransport {
    pub fn new(root: impl AsRef<Path>) -> Self {
        FolderTransport {
            root: root.as_ref().to_path_buf(),
        }
    }
}

impl Transport for FolderTransport {
    fn list(&self, dir: &str) -> Result<Vec<RemoteFile>> {
        check_rel(dir)?;
        let rd = match std::fs::read_dir(self.root.join(dir)) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut out = Vec::new();
        for entry in rd {
            let entry = entry?;
            let meta = entry.metadata()?;
            if !meta.is_file() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(String::from) else {
                continue;
            };
            if name.starts_with('.') || name.ends_with(".tmp") {
                continue;
            }
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            out.push(RemoteFile {
                name,
                etag: Some(format!("{}-{mtime}", meta.len())),
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    fn get(&self, path: &str) -> Result<Vec<u8>> {
        check_rel(path)?;
        Ok(std::fs::read(self.root.join(path))?)
    }

    fn put(&self, path: &str, data: &[u8]) -> Result<()> {
        check_rel(path)?;
        let dest = self.root.join(path);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Write then rename, so a sync client never uploads half a file.
        let tmp = dest.with_extension("tmp");
        std::fs::write(&tmp, data)?;
        std::fs::rename(&tmp, &dest)?;
        Ok(())
    }
}
