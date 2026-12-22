//! Importing files into the library: hash, dedupe, extract metadata, copy.
//!
//! The slow parts run without holding the library, on files staged in
//! `incoming/` (see [`crate::staging`]); it is only locked to look up
//! duplicates and to add the finished book.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::audiobook::{self, AudioFile, Planned, Source};
use crate::db::{sanitize_filename, Library, NewAudio, NewBook};
use crate::error::{Error, Result};
use crate::formats::audio::{audio_kind_by_magic, audio_kind_by_name, AudioKind};
use crate::formats::{detect_format, extract_metadata, title_from_filename, Format};
use crate::formats::{zip_audio, ZipAudio};
use crate::model::Book;
use crate::staging::Staging;

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ImportOutcome {
    Added { book: Box<Book> },
    Duplicate { path: String, existing_id: i64 },
    Failed { path: String, error: String },
}

/// How far an import is.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImportProgress {
    /// Books finished, out of `total` (an audiobook of 40 files is one).
    pub done: usize,
    pub total: usize,
    /// The book just added, or the one being worked on.
    pub title: Option<String>,
    /// How far along the current book is, 0.0..=1.0.
    pub fraction: Option<f64>,
}

/// What may be done with the files handed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The reader's own files: copy them.
    User,
    /// Temporary copies made for this import: they may be moved, and the name
    /// of the folder they're in means nothing.
    Temporary,
}

pub fn hash_file(path: &Path) -> Result<(String, i64)> {
    hash_with(path, |_| {})
}

fn hash_with(path: &Path, mut on_bytes: impl FnMut(u64)) -> Result<(String, i64)> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut size = 0i64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as i64;
        hasher.update(&buf[..n]);
        on_bytes(n as u64);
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
        .filter(|p| looks_like_book(p))
        .collect();
    v.sort();
    v
}

fn looks_like_book(p: &Path) -> bool {
    let name = p.to_string_lossy().to_ascii_lowercase();
    // A zip in a folder can be anything: only take audiobooks.
    if name.ends_with(".zip") && !name.ends_with(".fb2.zip") {
        return zip_audio(p) != ZipAudio::None;
    }
    // Audible files are listed so the reader hears why they don't work.
    audio_kind_by_name(p).is_some()
        || Format::import_extensions()
            .iter()
            .any(|e| name.ends_with(&format!(".{e}")))
}

/// Most bytes accepted for a file copied from another app, judged by its
/// first bytes: audiobooks run to several GB, ebooks don't.
pub fn max_incoming_size(head: &[u8]) -> u64 {
    if head.starts_with(b"PK\x03\x04") || audio_kind_by_magic(head).is_some() {
        16 << 30
    } else {
        1 << 30
    }
}

/// The library, however the caller holds it.
enum Access<'a> {
    Shared(&'a Mutex<Library>),
    Own(&'a mut Library),
}

impl Access<'_> {
    fn with<T>(&mut self, f: impl FnOnce(&mut Library) -> Result<T>) -> Result<T> {
        match self {
            Access::Shared(m) => f(&mut *m
                .lock()
                .map_err(|_| Error::Invalid("library is busy".into()))?),
            Access::Own(l) => f(l),
        }
    }
}

/// One thing to import: an ebook, a zip, or audio files from one folder.
enum Unit {
    Ebook(PathBuf),
    Zip(PathBuf),
    Audio {
        files: Vec<PathBuf>,
        scanned: bool,
    },
    /// Refused without looking further, with the reason.
    Refused(PathBuf, Error),
}

impl Unit {
    /// What to call it in messages: for tracks, the folder they're in.
    fn path(&self) -> PathBuf {
        match self {
            Unit::Ebook(p) | Unit::Zip(p) | Unit::Refused(p, _) => p.clone(),
            Unit::Audio { files, .. } => match files.as_slice() {
                [one] => one.clone(),
                many => many[0].parent().unwrap_or(&many[0]).to_path_buf(),
            },
        }
    }
}

/// Sort files and folders into things to import.
fn plan(paths: &[PathBuf]) -> Vec<Unit> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    // Audio is grouped once everything is known, in place of its first file.
    let mut audio: [Vec<AudioFile>; 2] = Default::default();
    for p in paths {
        let scanned = p.is_dir();
        let files = if scanned {
            scan_folder(p)
        } else {
            vec![p.clone()]
        };
        for f in files {
            if !seen.insert(f.clone()) {
                continue;
            }
            match detect_format(&f) {
                Ok(Format::Audio)
                    if audio_kind_by_name(&f).is_none() && zip_audio(&f) == ZipAudio::Playable =>
                {
                    out.push(Unit::Zip(f))
                }
                Ok(Format::Audio) => audio[scanned as usize].push(AudioFile {
                    disk: f.clone(),
                    origin: f,
                }),
                Ok(_) => out.push(Unit::Ebook(f)),
                Err(e) => out.push(Unit::Refused(f, e)),
            }
        }
    }
    for (scanned, files) in [(false, 0), (true, 1)].map(|(s, i)| (s, std::mem::take(&mut audio[i])))
    {
        for g in audiobook::group_by_folder(files) {
            out.push(Unit::Audio {
                files: g.into_iter().map(|f| f.disk).collect(),
                scanned,
            });
        }
    }
    out
}

/// Import files and folders. Audio files are grouped into audiobooks, so
/// there can be fewer outcomes than files (or more, from a zip of several
/// books). `library` is only locked briefly, never while files are read or
/// copied.
pub fn import_paths(
    library: &Mutex<Library>,
    paths: &[PathBuf],
    origin: Origin,
    mut on_progress: impl FnMut(&ImportProgress),
) -> Vec<ImportOutcome> {
    run(
        &mut Access::Shared(library),
        paths,
        origin,
        &mut on_progress,
    )
}

/// Import one file into a library nobody else is using. For a zip of several
/// audiobooks this returns the first one added.
pub fn import_file(lib: &mut Library, src: &Path) -> ImportOutcome {
    let mut v = run(
        &mut Access::Own(lib),
        &[src.to_path_buf()],
        Origin::User,
        &mut |_| {},
    );
    let best = v
        .iter()
        .position(|o| matches!(o, ImportOutcome::Added { .. }))
        .unwrap_or(0);
    if v.is_empty() {
        return failed(src, &Error::Unsupported(src.to_path_buf()));
    }
    v.swap_remove(best)
}

fn failed(path: &Path, e: &Error) -> ImportOutcome {
    ImportOutcome::Failed {
        path: path.to_string_lossy().into_owned(),
        error: e.to_string(),
    }
}

/// Turns bytes handled into progress events, at most a hundred per book.
struct Meter<'a> {
    report: &'a mut dyn FnMut(&ImportProgress),
    now: ImportProgress,
    done: u64,
    total: u64,
}

impl Meter<'_> {
    fn start(&mut self, title: String, total: u64) {
        self.done = 0;
        self.total = total.max(1);
        self.now.title = Some(title);
        self.now.fraction = Some(0.0);
        (self.report)(&self.now);
    }

    fn add(&mut self, bytes: u64) {
        self.done += bytes;
        let f = (self.done as f64 / self.total as f64).min(1.0);
        if f - self.now.fraction.unwrap_or(0.0) >= 0.01 {
            self.now.fraction = Some(f);
            (self.report)(&self.now);
        }
    }

    fn finish(&mut self, title: Option<String>) {
        self.now.done += 1;
        self.now.title = title;
        self.now.fraction = None;
        (self.report)(&self.now);
    }
}

fn run(
    lib: &mut Access,
    paths: &[PathBuf],
    origin: Origin,
    on_progress: &mut dyn FnMut(&ImportProgress),
) -> Vec<ImportOutcome> {
    let units = plan(paths);
    let mut meter = Meter {
        report: on_progress,
        now: ImportProgress {
            done: 0,
            total: units.len(),
            title: None,
            fraction: None,
        },
        done: 0,
        total: 1,
    };
    let mut out = Vec::new();
    for unit in units {
        let path = unit.path();
        let outcomes =
            import_unit(lib, unit, origin, &mut meter).unwrap_or_else(|e| vec![failed(&path, &e)]);
        meter.finish(outcomes.iter().find_map(|o| match o {
            ImportOutcome::Added { book } => Some(book.title.clone()),
            _ => None,
        }));
        out.extend(outcomes);
    }
    out
}

fn import_unit(
    lib: &mut Access,
    unit: Unit,
    origin: Origin,
    meter: &mut Meter,
) -> Result<Vec<ImportOutcome>> {
    let path = unit.path();
    let name = title_from_filename(&path);
    let root = lib.with(|l| Ok(l.root().to_path_buf()))?;
    match unit {
        Unit::Refused(_, e) => Err(e),
        Unit::Ebook(p) => {
            // Read once for the fingerprint and once to copy.
            meter.start(name, std::fs::metadata(&p)?.len() * 2);
            Ok(vec![import_ebook(lib, &root, &p, origin, meter)?])
        }
        Unit::Audio { files, scanned } => {
            let mut bytes = 0;
            for f in &files {
                bytes += std::fs::metadata(f)?.len();
            }
            meter.start(name, bytes * 2);
            let source = match (origin, scanned) {
                (Origin::Temporary, _) => Source::Scratch,
                (_, true) => Source::Folder,
                (_, false) => Source::Loose,
            };
            let files = files
                .into_iter()
                .map(|f| AudioFile {
                    disk: f.clone(),
                    origin: f,
                })
                .collect();
            Ok(add_group(lib, &root, files, source, origin, &path, meter))
        }
        Unit::Zip(p) => {
            let staging = Staging::new(&root)?;
            let stem = title_from_filename(&p);
            meter.start(name.clone(), 1);
            let mut last = 0;
            let mut expected = 0;
            let files = audiobook::unzip(&p, staging.path(), |done, total| {
                // Unzipping is the first half, reading the files the second.
                expected = total;
                meter.total = total.saturating_mul(2).max(1);
                meter.add(done - last);
                last = done;
            })?;
            meter.total = expected.saturating_mul(2).max(1);
            let source = Source::Zip {
                stem: &stem,
                files: &files,
            };
            let tracks: Vec<AudioFile> = files
                .iter()
                .filter(|f| audio_kind_by_name(&f.origin).is_some())
                .cloned()
                .collect();
            let mut out = Vec::new();
            for g in audiobook::group_by_folder(tracks) {
                out.extend(add_group(
                    lib,
                    &root,
                    g,
                    source,
                    Origin::Temporary,
                    &path,
                    meter,
                ));
            }
            Ok(out)
        }
    }
}

/// Add the audiobooks found among one folder's files.
fn add_group(
    lib: &mut Access,
    root: &Path,
    files: Vec<AudioFile>,
    source: Source,
    origin: Origin,
    path: &Path,
    meter: &mut Meter,
) -> Vec<ImportOutcome> {
    audiobook::plan(files, source)
        .into_iter()
        .map(|p| {
            p.and_then(|p| add_audiobook(lib, root, p, origin, path, meter))
                .unwrap_or_else(|e| failed(path, &e))
        })
        .collect()
}

fn add_audiobook(
    lib: &mut Access,
    root: &Path,
    p: Planned,
    origin: Origin,
    path: &Path,
    meter: &mut Meter,
) -> Result<ImportOutcome> {
    let mut hashes = Vec::new();
    let mut sizes = Vec::new();
    for f in &p.files {
        let (h, size) = hash_with(&f.disk, |n| meter.add(n))?;
        hashes.push(h);
        sizes.push(size);
    }
    let hash = audiobook::combined_hash(&hashes);
    if let Some(d) = duplicate(lib, &hash, path)? {
        return Ok(d);
    }

    let staging = Staging::new(root)?;
    let title = p.meta.title.as_deref().unwrap_or("Audiobook");
    let single = p.files.len() == 1;
    let mut files = Vec::new();
    for (i, (f, size)) in p.files.iter().zip(&sizes).enumerate() {
        let staged = staging.path().join(i.to_string());
        take(&f.disk, &staged, origin, *size, meter)?;
        let ext = extension(f)?;
        let name = if single {
            format!("{}.{ext}", sanitize_filename(title))
        } else {
            // Numbered, so the names are unique and sort in playing order.
            format!("{:03} {}.{ext}", i + 1, sanitize_filename(&p.titles[i]))
        };
        files.push((staged, name));
    }
    let new = NewBook {
        hash,
        size: sizes.iter().sum(),
        format: Format::Audio,
        files,
        audio: Some(NewAudio {
            narrator: p.narrator,
            tracks: p
                .titles
                .into_iter()
                .zip(&p.probes)
                .zip(&sizes)
                .map(|((t, p), s)| (t, p.duration_ms, *s))
                .collect(),
            chapters: p.chapters,
        }),
        meta: p.meta,
    };
    commit(lib, &new, path)
}

/// An audio file's extension, from its name or else its first bytes.
fn extension(f: &AudioFile) -> Result<&'static str> {
    if let Some(AudioKind::Open(e)) = audio_kind_by_name(&f.origin) {
        return Ok(e);
    }
    let mut head = Vec::new();
    File::open(&f.disk)?.take(12).read_to_end(&mut head)?;
    match audio_kind_by_magic(&head) {
        Some(AudioKind::Open(e)) => Ok(e),
        _ => Err(Error::Unsupported(f.origin.clone())),
    }
}

fn import_ebook(
    lib: &mut Access,
    root: &Path,
    src: &Path,
    origin: Origin,
    meter: &mut Meter,
) -> Result<ImportOutcome> {
    let format = detect_format(src)?;
    let (hash, size) = hash_with(src, |n| meter.add(n))?;
    if let Some(d) = duplicate(lib, &hash, src)? {
        return Ok(d);
    }
    let meta = extract_metadata(src, format).unwrap_or_else(|e| {
        tracing::warn!("metadata extraction failed for {}: {e}", src.display());
        crate::model::BookMetadata {
            title: Some(title_from_filename(src)),
            ..Default::default()
        }
    });
    let staging = Staging::new(root)?;
    let staged = staging.path().join("book");
    take(src, &staged, origin, size, meter)?;
    let name = format!(
        "{}.{}",
        sanitize_filename(meta.title.as_deref().unwrap_or("Untitled")),
        format.extension()
    );
    let new = NewBook {
        meta,
        format,
        hash,
        size,
        files: vec![(staged, name)],
        audio: None,
    };
    commit(lib, &new, src)
}

fn duplicate(lib: &mut Access, hash: &str, path: &Path) -> Result<Option<ImportOutcome>> {
    Ok(lib
        .with(|l| l.find_by_hash(hash))?
        .map(|existing_id| ImportOutcome::Duplicate {
            path: path.to_string_lossy().into_owned(),
            existing_id,
        }))
}

fn commit(lib: &mut Access, new: &NewBook, path: &Path) -> Result<ImportOutcome> {
    lib.with(|l| {
        // Another import can have added the same book since the first look.
        if let Some(existing_id) = l.find_by_hash(&new.hash)? {
            return Ok(ImportOutcome::Duplicate {
                path: path.to_string_lossy().into_owned(),
                existing_id,
            });
        }
        Ok(ImportOutcome::Added {
            book: Box::new(l.insert_staged(new)?),
        })
    })
}

/// Bring a file into the staging folder: moved if it's temporary and on the
/// same disk, otherwise copied.
fn take(from: &Path, to: &Path, origin: Origin, size: i64, meter: &mut Meter) -> Result<()> {
    if origin == Origin::Temporary && std::fs::rename(from, to).is_ok() {
        meter.add(size as u64);
        return Ok(());
    }
    let mut r = File::open(from)?;
    let mut w = File::create(to)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut copied = 0i64;
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        w.write_all(&buf[..n])?;
        copied += n as i64;
        meter.add(n as u64);
    }
    if copied != size {
        return Err(Error::Invalid(
            "the file changed while it was being added. Try again.".into(),
        ));
    }
    Ok(())
}
