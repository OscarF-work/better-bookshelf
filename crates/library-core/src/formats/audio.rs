//! Audio files: what they are, and what their tags say.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use lofty::config::{apply_global_options, GlobalOptions, ParseOptions};
use lofty::file::{AudioFile, FileType, TaggedFile, TaggedFileExt};
use lofty::id3::v2::Frame;
use lofty::mp4::{AtomData, AtomIdent, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::picture::PictureType;
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, Tag};

use super::xml::collapse_ws;
use crate::error::{Error, Result};
use crate::model::BookMetadata;

/// Extensions of audio files the app plays.
pub const AUDIO_EXTENSIONS: [&str; 8] = ["m4b", "m4a", "mp3", "ogg", "opus", "flac", "aac", "wav"];

/// Largest single tag item (in practice: cover image) read into memory.
const MAX_TAG_ITEM: usize = 32 << 20;
const MAX_TEXT: usize = 500;
const MAX_DESCRIPTION: usize = 20_000;

/// What kind of audio file something is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioKind {
    /// Playable; holds the usual extension for it.
    Open(&'static str),
    /// An Audible download (.aax, .aa): encrypted.
    Audible,
}

/// Judge by the extension alone.
pub fn audio_kind_by_name(path: &Path) -> Option<AudioKind> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    if matches!(ext.as_str(), "aax" | "aaxc" | "aa") {
        return Some(AudioKind::Audible);
    }
    AUDIO_EXTENSIONS
        .into_iter()
        .find(|e| *e == ext)
        .map(AudioKind::Open)
}

/// Judge by a file's first bytes (at least 12). Android's file picker often
/// gives names without an extension.
pub fn audio_kind_by_magic(head: &[u8]) -> Option<AudioKind> {
    if head.len() < 12 {
        return None;
    }
    if &head[4..8] == b"ftyp" {
        return match &head[8..12] {
            b"aax " | b"aaxc" => Some(AudioKind::Audible),
            b"M4B " => Some(AudioKind::Open("m4b")),
            b"M4A " | b"M4P " | b"isom" | b"mp41" | b"mp42" => Some(AudioKind::Open("m4a")),
            _ => None,
        };
    }
    if head[4..8] == [0x57, 0x90, 0x75, 0x36] {
        return Some(AudioKind::Audible);
    }
    Some(AudioKind::Open(if head.starts_with(b"ID3") {
        "mp3"
    } else if head.starts_with(b"OggS") {
        "ogg"
    } else if head.starts_with(b"fLaC") {
        "flac"
    } else if head.starts_with(b"RIFF") && &head[8..12] == b"WAVE" {
        "wav"
    } else if head[0] == 0xFF && matches!(head[1], 0xFB | 0xFA | 0xF3 | 0xF2) {
        "mp3"
    } else if head[0] == 0xFF && matches!(head[1], 0xF1 | 0xF9) {
        "aac"
    } else {
        return None;
    }))
}

/// What the app says about files it can't open because they're encrypted.
pub(crate) fn protected_error() -> Error {
    Error::Invalid(
        "this audiobook is copy protected (Audible and some store downloads are), \
         so Better Bookshelf can't play it. Audiobooks without protection work, \
         for example MP3 or M4B files."
            .into(),
    )
}

/// Everything read from one audio file, except its cover.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioProbe {
    pub duration_ms: i64,
    pub title: Option<String>,
    pub album: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub narrator: Option<String>,
    pub track: Option<u32>,
    pub disc: Option<u32>,
    pub description: Option<String>,
    pub publisher: Option<String>,
    pub language: Option<String>,
    pub year: Option<i32>,
    /// Embedded chapters: (title, start in ms), sorted, inside the file.
    pub chapters: Vec<(String, i64)>,
}

/// Run a parser on an untrusted file: a panic becomes an error, and no single
/// allocation in the tag library can be huge.
fn guarded<T>(f: impl FnOnce() -> Result<T> + std::panic::UnwindSafe) -> Result<T> {
    // The limit is per thread, so set it wherever a parser runs.
    apply_global_options(GlobalOptions::new().allocation_limit(MAX_TAG_ITEM));
    std::panic::catch_unwind(f).unwrap_or_else(|_| Err(malformed("parser panicked")))
}

fn malformed(reason: impl std::fmt::Display) -> Error {
    Error::Malformed {
        format: "audio",
        reason: reason.to_string(),
    }
}

fn file_type(path: &Path) -> Result<FileType> {
    let named = FileType::from_path(path);
    let sniffed = Probe::new(BufReader::new(File::open(path)?))
        .guess_file_type()?
        .file_type();
    // The content is right more often than the name.
    sniffed
        .or(named)
        .ok_or_else(|| malformed("not an audio file"))
}

/// Read an audio file's length, tags and chapters. Only headers and tags are
/// read, except for an MP3 that doesn't say how long it is: that one is gone
/// through once.
pub fn probe(path: &Path) -> Result<AudioProbe> {
    if audio_kind_by_name(path) == Some(AudioKind::Audible) {
        return Err(protected_error());
    }
    let mut head = [0u8; 12];
    let mut n = 0;
    let mut f = File::open(path)?;
    while n < head.len() {
        match f.read(&mut head[n..])? {
            0 => break,
            k => n += k,
        }
    }
    if audio_kind_by_magic(&head[..n]) == Some(AudioKind::Audible) {
        return Err(protected_error());
    }
    let p = path.to_path_buf();
    guarded(move || probe_inner(&p))
}

fn probe_inner(path: &Path) -> Result<AudioProbe> {
    let opts = ParseOptions::new().read_cover_art(false);
    let kind = file_type(path)?;
    let mut r = BufReader::new(File::open(path)?);
    r.seek(SeekFrom::Start(0))?;
    let mut chapters = Vec::new();
    let mut narrator = None;
    let mut counted_ms = None;
    let tagged: TaggedFile = match kind {
        FileType::Mp4 => {
            let info = super::mp4::read(path)?;
            if info.protected {
                return Err(protected_error());
            }
            chapters = info.chapters;
            let f = Mp4File::read_from(&mut r, opts).map_err(malformed)?;
            narrator = f.ilst().and_then(|t| {
                [
                    AtomIdent::Fourcc(*b"\xa9nrt"),
                    freeform("com.apple.iTunes", "NARRATOR"),
                    freeform("com.pilabor.tone", "NARRATOR"),
                ]
                .iter()
                .find_map(|id| {
                    t.get(id)?.data().find_map(|d| match d {
                        AtomData::UTF8(s) | AtomData::UTF16(s) => Some(s.clone()),
                        _ => None,
                    })
                })
            });
            f.into()
        }
        FileType::Mpeg => {
            let f = MpegFile::read_from(&mut r, opts).map_err(malformed)?;
            counted_ms = super::mp3::counted_length_ms(path)?;
            if let Some(t) = f.id3v2() {
                for frame in t {
                    match frame {
                        Frame::Chapter(c) => chapters.push((
                            c.title().unwrap_or_default().to_string(),
                            c.times.start as i64,
                        )),
                        Frame::UserText(x)
                            if x.description.eq_ignore_ascii_case("narrator")
                                || x.description.eq_ignore_ascii_case("narratedby") =>
                        {
                            narrator = Some(x.content.to_string())
                        }
                        _ => {}
                    }
                }
            }
            f.into()
        }
        _ => Probe::with_file_type(r, kind)
            .options(opts)
            .read()
            .map_err(malformed)?,
    };

    let duration_ms =
        counted_ms.unwrap_or_else(|| tagged.properties().duration().as_millis() as i64);
    if duration_ms <= 0 {
        return Err(malformed("no audio in it"));
    }
    // ID3v1 and other extra tags are often cut short: the main tag goes first.
    let main = tagged.primary_tag_type();
    let mut tags: Vec<&Tag> = tagged.tags().iter().collect();
    tags.sort_by_key(|t| t.tag_type() != main);
    let get = |keys: &[ItemKey]| -> Option<String> {
        tags.iter()
            .find_map(|t| keys.iter().find_map(|k| clean(t.get_string(*k)?, MAX_TEXT)))
    };

    let composer = get(&[ItemKey::Composer]);
    let artist = get(&[ItemKey::TrackArtist]);
    let album_artist = get(&[ItemKey::AlbumArtist]);
    let author = album_artist.as_ref().or(artist.as_ref());
    let description = tags.iter().find_map(|t| {
        [ItemKey::PodcastDescription, ItemKey::Description]
            .into_iter()
            .filter_map(|k| t.get_string(k))
            .max_by_key(|s| s.len())
            // Comments are often a rip note or a link; a long one is a blurb.
            .or_else(|| {
                t.get_items(ItemKey::Comment)
                    .filter_map(|i| i.value().text())
                    .find(|s| s.len() > 80)
            })
            .and_then(|s| clean(&super::epub_strip_tags(s), MAX_DESCRIPTION))
    });

    Ok(AudioProbe {
        duration_ms,
        title: get(&[ItemKey::TrackTitle]),
        album: get(&[ItemKey::AlbumTitle]),
        // Audiobook taggers put the narrator in the composer field.
        narrator: narrator
            .and_then(|n| clean(&n, MAX_TEXT))
            .or_else(|| get(&[ItemKey::Performer]))
            .or(composer)
            .filter(|n| author.is_none_or(|a| !a.eq_ignore_ascii_case(n))),
        artist,
        album_artist,
        track: tags.iter().find_map(|t| t.track()).filter(|n| *n > 0),
        disc: tags.iter().find_map(|t| t.disk()).filter(|n| *n > 0),
        description,
        publisher: get(&[ItemKey::Publisher, ItemKey::Label]),
        language: get(&[ItemKey::Language]).filter(|l| !l.eq_ignore_ascii_case("und")),
        year: tags
            .iter()
            .find_map(|t| t.date())
            .map(|d| d.year as i32)
            .filter(|y| *y > 0),
        chapters: tidy_chapters(chapters, duration_ms),
    })
}

fn freeform(mean: &'static str, name: &'static str) -> AtomIdent<'static> {
    AtomIdent::Freeform {
        mean: mean.into(),
        name: name.into(),
    }
}

fn clean(s: &str, max: usize) -> Option<String> {
    let s: String = collapse_ws(&s.replace('\0', " "))
        .chars()
        .take(max)
        .collect();
    (!s.is_empty()).then_some(s)
}

/// Sorted, inside the file, no two at the same moment, none without a name,
/// and the first one at the very start.
fn tidy_chapters(mut v: Vec<(String, i64)>, duration_ms: i64) -> Vec<(String, i64)> {
    v.truncate(super::mp4::MAX_CHAPTERS);
    v.retain(|(_, s)| *s >= 0 && *s < duration_ms);
    v.sort_by_key(|(_, s)| *s);
    v.dedup_by_key(|(_, s)| *s);
    for (i, (title, start)) in v.iter_mut().enumerate() {
        *title = clean(title, MAX_TEXT).unwrap_or_else(|| format!("Chapter {}", i + 1));
        if i == 0 {
            *start = 0;
        }
    }
    v
}

/// The cover picture embedded in an audio file.
pub fn embedded_cover(path: &Path) -> Option<(Vec<u8>, String)> {
    let p = path.to_path_buf();
    guarded(move || {
        let kind = file_type(&p)?;
        let tagged = Probe::with_file_type(BufReader::new(File::open(&p)?), kind)
            .options(ParseOptions::new().read_properties(false))
            .read()
            .map_err(malformed)?;
        let pictures = || tagged.tags().iter().flat_map(|t| t.pictures());
        let bytes = pictures()
            .find(|p| p.pic_type() == PictureType::CoverFront)
            .or_else(|| pictures().next())
            .map(|p| p.data().to_vec());
        Ok(bytes)
    })
    .ok()
    .flatten()
    .and_then(cover_from_bytes)
}

/// Keep image bytes only if they are an image the app shows.
pub(crate) fn cover_from_bytes(bytes: Vec<u8>) -> Option<(Vec<u8>, String)> {
    let known = bytes.starts_with(b"\x89PNG")
        || bytes.starts_with(b"\xFF\xD8\xFF")
        || bytes.starts_with(b"GIF8")
        || (bytes.len() > 12 && &bytes[8..12] == b"WEBP");
    known.then(|| {
        let ext = super::sniff_image(&bytes).to_string();
        (bytes, ext)
    })
}

/// Metadata of one audio file on its own.
pub(super) fn metadata(path: &Path) -> Result<BookMetadata> {
    let p = probe(path)?;
    Ok(BookMetadata {
        title: p.title.or(p.album),
        authors: p
            .album_artist
            .or(p.artist)
            .map(|a| super::split_authors(&a))
            .unwrap_or_default(),
        language: p.language,
        publisher: p.publisher,
        description: p.description,
        cover: embedded_cover(path),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        let open = |e| Some(AudioKind::Open(e));
        assert_eq!(audio_kind_by_name(Path::new("a.M4B")), open("m4b"));
        assert_eq!(
            audio_kind_by_name(Path::new("a.aax")),
            Some(AudioKind::Audible)
        );
        assert_eq!(audio_kind_by_name(Path::new("a.epub")), None);
        assert_eq!(
            audio_kind_by_magic(b"\0\0\0\x20ftypaax \0\0"),
            Some(AudioKind::Audible)
        );
        assert_eq!(audio_kind_by_magic(b"\0\0\0\x20ftypM4B \0\0"), open("m4b"));
        assert_eq!(audio_kind_by_magic(b"ID3\x03\0\0\0\0\0\0\0\0"), open("mp3"));
        // UTF-16 text starts with bytes close to an MPEG frame's.
        assert_eq!(audio_kind_by_magic(b"\xFF\xFEH\0e\0l\0l\0o\0"), None);
    }

    #[test]
    fn chapters_are_tidied() {
        let v = vec![
            ("B".into(), 500),
            ("".into(), 20),
            ("dup".into(), 500),
            ("late".into(), 5000),
        ];
        assert_eq!(
            tidy_chapters(v, 1000),
            vec![("Chapter 1".to_string(), 0), ("B".to_string(), 500)]
        );
    }
}
