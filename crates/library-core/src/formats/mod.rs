//! Format detection and per-format metadata extraction.

pub mod audio;
pub(crate) mod comic;
mod epub;
mod fb2;
mod mobi;
mod mp3;
mod mp4;
mod pdf;
pub(crate) mod xml;

use std::fs::File;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};

use audio::AudioKind;

use crate::error::{Error, Result};
use crate::model::BookMetadata;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Epub,
    Pdf,
    Mobi,
    Azw3,
    Fb2,
    Fbz,
    Cbz,
    Cbr,
    Txt,
    /// An audiobook: one audio file, or a folder of tracks.
    Audio,
}

impl Format {
    pub const ALL: [Format; 10] = [
        Format::Epub,
        Format::Pdf,
        Format::Mobi,
        Format::Azw3,
        Format::Fb2,
        Format::Fbz,
        Format::Cbz,
        Format::Cbr,
        Format::Txt,
        Format::Audio,
    ];

    pub fn extension(self) -> &'static str {
        match self {
            Format::Epub => "epub",
            Format::Pdf => "pdf",
            Format::Mobi => "mobi",
            Format::Azw3 => "azw3",
            Format::Fb2 => "fb2",
            Format::Fbz => "fbz",
            Format::Cbz => "cbz",
            Format::Cbr => "cbr",
            Format::Txt => "txt",
            // Not a real extension: audio files keep their own.
            Format::Audio => "audio",
        }
    }

    pub fn as_str(self) -> &'static str {
        self.extension()
    }

    pub fn parse(s: &str) -> Option<Format> {
        Format::ALL
            .into_iter()
            .find(|f| f.as_str().eq_ignore_ascii_case(s))
    }

    /// Extensions accepted by the import dialog.
    pub fn import_extensions() -> Vec<&'static str> {
        let mut v: Vec<_> = Format::ALL
            .iter()
            .filter(|f| **f != Format::Audio)
            .map(|f| f.extension())
            .collect();
        v.extend(["azw", "prc", "fb2.zip", "text"]);
        v.extend(audio::AUDIO_EXTENSIONS);
        // A zipped audiobook.
        v.push("zip");
        v
    }
}

/// Work out a file's format from its name and, where ambiguous, its magic bytes.
pub fn detect_format(path: &Path) -> Result<Format> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let by_ext = if name.ends_with(".fb2.zip") {
        Some(Format::Fbz)
    } else {
        match path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .as_deref()
        {
            Some("epub") => Some(Format::Epub),
            Some("pdf") => Some(Format::Pdf),
            Some("mobi") | Some("prc") => Some(Format::Mobi),
            Some("azw3") | Some("azw") => Some(Format::Azw3),
            Some("fb2") => Some(Format::Fb2),
            Some("fbz") => Some(Format::Fbz),
            Some("cbz") => Some(Format::Cbz),
            Some("cbr") => Some(Format::Cbr),
            Some("txt") | Some("text") => Some(Format::Txt),
            _ => match audio::audio_kind_by_name(path) {
                Some(AudioKind::Open(_)) => Some(Format::Audio),
                Some(AudioKind::Audible) => return Err(audio::protected_error()),
                None => None,
            },
        }
    };
    if let Some(f) = by_ext {
        return Ok(f);
    }
    sniff(path)?.ok_or_else(|| Error::Unsupported(path.to_path_buf()))
}

fn sniff(path: &Path) -> Result<Option<Format>> {
    let mut head = [0u8; 68];
    let n = File::open(path)?.read(&mut head)?;
    let head = &head[..n];
    if head.starts_with(b"%PDF") {
        return Ok(Some(Format::Pdf));
    }
    if head.len() >= 68 && (&head[60..68] == b"BOOKMOBI" || &head[60..68] == b"TEXtREAd") {
        return Ok(Some(Format::Mobi));
    }
    if head.starts_with(b"Rar!") {
        return Ok(Some(Format::Cbr));
    }
    if head.starts_with(b"PK\x03\x04") {
        if head.len() >= 58 && &head[30..58] == b"mimetypeapplication/epub+zip" {
            return Ok(Some(Format::Epub));
        }
        return Ok(Some(match zip_audio(path) {
            ZipAudio::None => Format::Cbz,
            ZipAudio::Playable => Format::Audio,
            ZipAudio::Protected => return Err(audio::protected_error()),
        }));
    }
    // A name with some other extension isn't second-guessed: an .mp4 is a
    // video, even though its first bytes look like an audiobook's.
    if path.extension().is_none_or(|e| {
        e.len() > 5
            || !e
                .to_string_lossy()
                .chars()
                .all(|c| c.is_ascii_alphanumeric())
    }) {
        return match audio::audio_kind_by_magic(head) {
            Some(AudioKind::Open(_)) => Ok(Some(Format::Audio)),
            Some(AudioKind::Audible) => Err(audio::protected_error()),
            None => Ok(None),
        };
    }
    Ok(None)
}

/// The audio inside a zip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZipAudio {
    None,
    Playable,
    /// Only copy-protected files.
    Protected,
}

/// Look for audio files in a zip by name. Reads only the zip's index.
pub(crate) fn zip_audio(path: &Path) -> ZipAudio {
    let Ok(zip) = File::open(path)
        .map_err(zip::result::ZipError::from)
        .and_then(|f| zip::ZipArchive::new(std::io::BufReader::new(f)))
    else {
        return ZipAudio::None;
    };
    let mut found = ZipAudio::None;
    for name in zip.file_names() {
        // An ebook with sound in it.
        if name.eq_ignore_ascii_case("META-INF/container.xml") {
            return ZipAudio::None;
        }
        if name.ends_with('/') || is_junk_entry(name) {
            continue;
        }
        match audio::audio_kind_by_name(Path::new(name)) {
            Some(AudioKind::Open(_)) => found = ZipAudio::Playable,
            Some(AudioKind::Audible) if found == ZipAudio::None => found = ZipAudio::Protected,
            _ => {}
        }
    }
    found
}

/// Files macOS adds to zips, and hidden files.
pub(crate) fn is_junk_entry(name: &str) -> bool {
    name.split(['/', '\\'])
        .any(|p| p == "__MACOSX" || (p.starts_with('.') && p != "." && p != ".."))
}

/// Extract whatever metadata the file offers. Never fails on missing
/// fields; the title falls back to the file name.
pub fn extract_metadata(path: &Path, format: Format) -> Result<BookMetadata> {
    // Third-party parsers (mobi, lopdf) can panic on malformed input; a panic
    // here would otherwise poison the app's library mutex.
    let parsed = std::panic::catch_unwind(|| -> Result<BookMetadata> {
        Ok(match format {
            Format::Epub => epub::metadata(path)?,
            Format::Fb2 => fb2::metadata_from_bytes(&std::fs::read(path)?)?,
            Format::Fbz => fb2::metadata_from_zip(path)?,
            Format::Cbz => comic::metadata(path)?,
            Format::Pdf => pdf::metadata(path).unwrap_or_default(),
            Format::Mobi | Format::Azw3 => mobi::metadata(path).unwrap_or_default(),
            Format::Audio => audio::metadata(path)?,
            Format::Cbr | Format::Txt => BookMetadata::default(),
        })
    });
    let mut meta = parsed.map_err(|_| Error::Malformed {
        format: format.as_str(),
        reason: "parser panicked".into(),
    })??;
    if meta.title.as_deref().is_none_or(|t| t.trim().is_empty()) {
        meta.title = Some(title_from_filename(path));
    }
    meta.authors.retain(|a| !a.trim().is_empty());
    meta.authors.dedup();
    Ok(meta)
}

/// "Some_Book-Title.v2.epub" -> "Some Book-Title.v2"
pub fn title_from_filename(path: &Path) -> String {
    let stem = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = stem
        .strip_suffix(".fb2.zip")
        .map(str::to_string)
        .unwrap_or_else(|| {
            Path::new(&stem)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or(stem.clone())
        });
    xml::collapse_ws(&stem.replace('_', " "))
}

/// Largest decompressed size accepted for a metadata/XML archive entry.
pub(crate) const MAX_XML_ENTRY: u64 = 16 << 20;
/// Largest decompressed size accepted for a cover image archive entry.
pub(crate) const MAX_IMAGE_ENTRY: u64 = 32 << 20;

/// Read a zip entry, failing if its actual decompressed size exceeds `limit`.
/// The header's declared size is not trusted: the limit is enforced while
/// reading.
pub(crate) fn read_zip_entry<R: std::io::Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    limit: u64,
) -> Result<Vec<u8>> {
    let entry = zip.by_name(name)?;
    if entry.size() > limit {
        return Err(entry_too_large(name, limit));
    }
    let mut buf = Vec::with_capacity(entry.size().min(limit) as usize);
    // Read one byte past the limit so an oversized entry is detectable.
    entry.take(limit + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > limit {
        return Err(entry_too_large(name, limit));
    }
    Ok(buf)
}

fn entry_too_large(name: &str, limit: u64) -> Error {
    Error::Malformed {
        format: "archive",
        reason: format!("entry {name} exceeds {} MB", limit >> 20),
    }
}

pub(crate) fn image_ext(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    [
        ("jpg", "jpg"),
        ("jpeg", "jpg"),
        ("png", "png"),
        ("gif", "gif"),
        ("webp", "webp"),
        ("avif", "avif"),
    ]
    .into_iter()
    .find(|(e, _)| lower.ends_with(&format!(".{e}")))
    .map(|(_, out)| out)
}

pub(crate) fn ext_from_mime(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/avif" => "avif",
        _ => "jpg",
    }
}

/// Guess an image extension from magic bytes.
pub(crate) fn sniff_image(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG") {
        "png"
    } else if bytes.starts_with(b"GIF8") {
        "gif"
    } else if bytes.len() > 12 && &bytes[8..12] == b"WEBP" {
        "webp"
    } else {
        "jpg"
    }
}

pub(crate) use pdf::split_authors;

/// Strip HTML tags from a description, collapsing whitespace.
pub(crate) fn epub_strip_tags(s: &str) -> String {
    epub::strip_tags(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filename_titles() {
        assert_eq!(title_from_filename(Path::new("/a/My_Book.epub")), "My Book");
        assert_eq!(title_from_filename(Path::new("x.fb2.zip")), "x");
    }

    #[test]
    fn zip_entry_limit_enforced() {
        use std::io::{Cursor, Write};
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        w.start_file("big.xml", opts).unwrap();
        w.write_all(&vec![b'a'; 4096]).unwrap();
        let data = w.finish().unwrap().into_inner();
        let mut zip = zip::ZipArchive::new(Cursor::new(data)).unwrap();
        assert_eq!(
            read_zip_entry(&mut zip, "big.xml", 4096).unwrap().len(),
            4096
        );
        assert!(read_zip_entry(&mut zip, "big.xml", 4095).is_err());
    }

    #[test]
    fn detects_by_extension() {
        assert_eq!(detect_format(Path::new("a.AZW3")).unwrap(), Format::Azw3);
        assert_eq!(detect_format(Path::new("a.fb2.zip")).unwrap(), Format::Fbz);
    }
}
