//! Turning audio files into audiobooks: which files belong together, in what
//! order, and what the book is called.
//!
//! Everything here works on [`AudioFile`]s, which carry the path the file had
//! where it came from (a folder or a zip), so both group the same way.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::formats::audio::{self, AudioKind, AudioProbe};
use crate::formats::{comic::natural_cmp, image_ext, is_junk_entry, split_authors};
use crate::model::BookMetadata;

/// Limits for an unzipped audiobook. The longest ones are a few GB.
const MAX_ZIP_ENTRIES: usize = 20_000;
const MAX_ZIP_FILES: usize = 5_000;
const MAX_ZIP_BYTES: u64 = 16 << 30;
const MAX_COVER_BYTES: u64 = 32 << 20;

/// An audio file on its way into the library.
#[derive(Debug, Clone)]
pub(crate) struct AudioFile {
    /// Where the bytes are.
    pub disk: PathBuf,
    /// Its path where it came from, for grouping, sorting and naming.
    pub origin: PathBuf,
}

impl AudioFile {
    /// What it is, by its name or else its first bytes: Android's picker often
    /// hides the extension.
    pub fn kind(&self) -> Option<AudioKind> {
        audio::audio_kind_by_name(&self.origin).or_else(|| {
            let mut head = Vec::new();
            File::open(&self.disk)
                .ok()?
                .take(12)
                .read_to_end(&mut head)
                .ok()?;
            audio::audio_kind_by_magic(&head)
        })
    }
}

/// Where a set of files came from.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Source<'a> {
    /// Found by looking through a folder, whose name is likely the title.
    Folder,
    /// Picked by hand: the folder may be anything, like "Downloads".
    Loose,
    /// In a scratch folder: its name means nothing.
    Scratch,
    /// Out of a zip with this name and these other files (for covers).
    Zip {
        stem: &'a str,
        files: &'a [AudioFile],
    },
}

/// One audiobook, worked out but not copied yet.
pub(crate) struct Planned {
    pub files: Vec<AudioFile>,
    pub probes: Vec<AudioProbe>,
    pub titles: Vec<String>,
    pub meta: BookMetadata,
    pub narrator: Option<String>,
    pub chapters: Vec<(String, i64)>,
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn parent(p: &Path) -> PathBuf {
    p.parent().map(Path::to_path_buf).unwrap_or_default()
}

const SEPARATORS: [char; 12] = [
    ' ', '_', '-', '.', ',', ':', '#', '(', ')', '[', ']', '\u{2013}',
];

/// "Dune CD2" -> ("Dune", 2), "Disc 1 of 3" -> ("", 1). Also "CD1 - Arrakis"
/// and "Part 2", but only when nothing comes before them.
fn split_disc(name: &str) -> Option<(String, u32)> {
    let trimmed = name.trim_matches(SEPARATORS);
    // Same length as the original, so positions in one fit the other.
    let lower = trimmed.to_ascii_lowercase();
    let digits_end = |s: &str| s.len() - s.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let number = |s: &str| s.parse::<u32>().ok().filter(|n| (1..1000).contains(n));

    // "... disc 1 of 3": drop the total.
    let mut end = lower.len();
    let n = digits_end(&lower);
    if n > 0 {
        let before = lower[..lower.len() - n].trim_end_matches(SEPARATORS);
        if let Some(b) = before.strip_suffix(" of") {
            if digits_end(b) > 0 {
                end = b.len();
            }
        }
    }
    let n = digits_end(&lower[..end]);
    if n > 0 {
        if let Some(disc) = number(&lower[end - n..end]) {
            let head = lower[..end - n].trim_end_matches(SEPARATORS);
            for word in ["cd", "disc", "disk", "part"] {
                let Some(prefix) = head.strip_suffix(word) else {
                    continue;
                };
                if prefix
                    .chars()
                    .next_back()
                    .is_some_and(char::is_alphanumeric)
                {
                    continue;
                }
                let prefix = trimmed[..prefix.len()].trim_matches(SEPARATORS);
                // "Faust Part 2" is a book, not a disc.
                if word == "part" && !prefix.is_empty() {
                    continue;
                }
                return Some((prefix.to_string(), disc));
            }
        }
    }
    for word in ["cd", "disc", "disk"] {
        let Some(rest) = lower.strip_prefix(word) else {
            continue;
        };
        let rest = rest.trim_start_matches(SEPARATORS);
        let n = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let ends = !rest[n..].chars().next().is_some_and(char::is_alphanumeric);
        if let (true, Some(disc)) = (ends, number(&rest[..n])) {
            return Some((String::new(), disc));
        }
    }
    None
}

/// The folder a file's book sits in, any name before "CD 1" (so "Dune CD1"
/// and "Emma CD1" side by side stay apart), and the disc number.
fn book_folder(origin: &Path) -> (PathBuf, String, Option<u32>) {
    let dir = parent(origin);
    match split_disc(&file_name(&dir)) {
        Some((prefix, disc)) => (parent(&dir), prefix, Some(disc)),
        None => (dir, String::new(), None),
    }
}

/// Put files that share a folder together. Each m4b stays on its own.
pub(crate) fn group_by_folder(files: Vec<AudioFile>) -> Vec<Vec<AudioFile>> {
    let mut groups: Vec<Vec<AudioFile>> = Vec::new();
    let mut index: HashMap<(PathBuf, String), usize> = HashMap::new();
    for f in files {
        if f.kind() == Some(AudioKind::Open("m4b")) {
            groups.push(vec![f]);
            continue;
        }
        let (dir, prefix, _) = book_folder(&f.origin);
        let i = *index
            .entry((dir, prefix.to_lowercase()))
            .or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
        groups[i].push(f);
    }
    groups
}

/// Album name for comparing: no case, no "(Disc 2)".
fn album_key(p: &AudioProbe) -> String {
    let album = p.album.as_deref().unwrap_or_default();
    match split_disc(album) {
        Some((title, _)) => title.to_lowercase(),
        None => album.to_lowercase(),
    }
}

type Probed = (AudioFile, AudioProbe);

/// Split a folder's files when their album tags say it holds several books.
fn split_albums(files: Vec<Probed>) -> Vec<Vec<Probed>> {
    let albums: HashSet<String> = files
        .iter()
        .map(|(_, p)| album_key(p))
        .filter(|a| !a.is_empty())
        .collect();
    // Some rips put the chapter's name in the album field. A different album
    // on every short file is that, not a pile of tiny books.
    let chapter_names = albums.len() >= 3
        && albums.len() == files.len()
        && files.iter().all(|(_, p)| p.duration_ms < 20 * 60 * 1000);
    if albums.len() < 2 || chapter_names {
        return vec![files];
    }
    let mut out: Vec<(String, Vec<Probed>)> = Vec::new();
    for f in files {
        let key = album_key(&f.1);
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(f),
            None => out.push((key, vec![f])),
        }
    }
    out.into_iter().map(|(_, v)| v).collect()
}

fn by_name(a: &AudioFile, b: &AudioFile) -> Ordering {
    let (x, y) = (a.origin.to_string_lossy(), b.origin.to_string_lossy());
    natural_cmp(&x, &y).then_with(|| x.cmp(&y))
}

/// Playing order: disc, then track number, then file name with 2 before 10.
/// Numbers only count when every file has one and none repeats.
fn sort_tracks(files: &mut [Probed]) {
    let folder_discs: Vec<Option<u32>> = files
        .iter()
        .map(|(f, _)| book_folder(&f.origin).2)
        .collect();
    let discs: Vec<u32> = if folder_discs.iter().any(Option::is_some) {
        folder_discs.into_iter().map(|d| d.unwrap_or(0)).collect()
    } else if files.iter().all(|(_, p)| p.disc.is_some()) {
        files.iter().map(|(_, p)| p.disc.unwrap_or(0)).collect()
    } else {
        vec![0; files.len()]
    };
    let mut seen = HashSet::new();
    let numbered = files
        .iter()
        .zip(&discs)
        .all(|((_, p), d)| p.track.is_some_and(|t| seen.insert((*d, t))));
    let mut order: Vec<usize> = (0..files.len()).collect();
    order.sort_by(|&a, &b| {
        let track = |i: usize| if numbered { files[i].1.track } else { None };
        discs[a]
            .cmp(&discs[b])
            .then_with(|| track(a).cmp(&track(b)))
            .then_with(|| by_name(&files[a].0, &files[b].0))
    });
    let sorted: Vec<Probed> = order.iter().map(|&i| files[i].clone()).collect();
    files.clone_from_slice(&sorted);
}

/// The value more than half of the tracks agree on.
fn most(files: &[Probed], get: impl Fn(&AudioProbe) -> Option<&String>) -> Option<String> {
    let mut count: HashMap<String, usize> = HashMap::new();
    for (_, p) in files {
        if let Some(v) = get(p) {
            *count.entry(v.to_lowercase()).or_default() += 1;
        }
    }
    let (key, _) = count.into_iter().find(|(_, n)| n * 2 > files.len())?;
    files
        .iter()
        .filter_map(|(_, p)| get(p))
        .find(|v| v.to_lowercase() == key)
        .cloned()
}

/// Is this name only a counter ("01", "Track 3", "chapter_12")?
fn is_generic(name: &str) -> bool {
    name.to_lowercase()
        .split(|c: char| SEPARATORS.contains(&c) || c.is_ascii_digit())
        .all(|w| {
            matches!(
                w,
                "" | "track"
                    | "chapter"
                    | "part"
                    | "audio"
                    | "cd"
                    | "disc"
                    | "disk"
                    | "mp3"
                    | "file"
            )
        })
}

/// What a set of file names has in common: "Emma 01", "Emma 02" -> "Emma".
fn common_name(files: &[Probed]) -> Option<String> {
    let names: Vec<Vec<char>> = files
        .iter()
        .map(|(f, _)| stem(&f.origin).chars().collect())
        .collect();
    let first = names.first()?;
    let shared = names
        .iter()
        .map(|n| first.iter().zip(n).take_while(|(a, b)| a == b).count())
        .min()?;
    let mut s: String = first[..shared].iter().collect();
    if names.len() > 1 {
        // "Emma 1" + "Emma 10" share a digit that is part of the counter.
        s = s.trim_end_matches(|c: char| c.is_ascii_digit()).to_string();
        let mut t = s.trim_end_matches(SEPARATORS);
        for word in ["track", "chapter", "part", "cd", "disc", "disk"] {
            let l = t.to_ascii_lowercase();
            if let Some(rest) = l.strip_suffix(word) {
                if rest.ends_with(SEPARATORS) {
                    t = t[..rest.len()].trim_end_matches(SEPARATORS);
                }
            }
        }
        s = t.to_string();
    }
    let s = s.replace('_', " ").trim().to_string();
    (s.chars().count() >= 3 && !is_generic(&s)).then_some(s)
}

/// The nearest folder with a telling name.
fn folder_name(origin: &Path) -> Option<String> {
    let (dir, prefix, _) = book_folder(origin);
    if !prefix.is_empty() {
        return Some(prefix);
    }
    let mut dir = Some(dir.as_path());
    while let Some(d) = dir {
        let name = file_name(d);
        if !name.is_empty() && !is_generic(&name) {
            return Some(name.replace('_', " "));
        }
        dir = d.parent();
    }
    None
}

fn book_title(files: &[Probed], source: Source) -> String {
    let (first, probe) = &files[0];
    let album = || {
        most(files, |p| p.album.as_ref()).and_then(|a| match split_disc(&a) {
            Some((title, _)) => (!title.is_empty()).then_some(title),
            None => Some(a),
        })
    };
    let zip_stem = || match source {
        Source::Zip { stem, .. } => Some(stem.replace('_', " ").trim().to_string()),
        _ => None,
    };
    let folder = || folder_name(&first.origin).or_else(zip_stem);
    let own_name = || common_name(files);
    let title = if files.len() == 1 {
        let is_m4b = first.kind() == Some(AudioKind::Open("m4b"));
        // An m4b is a whole book; another single file may be one chapter.
        let tags = if is_m4b {
            probe.title.clone().or_else(album)
        } else {
            album().or_else(|| probe.title.clone())
        };
        tags.or_else(own_name)
    } else {
        album()
    };
    title
        .or_else(|| match source {
            Source::Folder | Source::Zip { .. } => folder().or_else(own_name),
            Source::Loose => own_name().or_else(folder),
            Source::Scratch => own_name(),
        })
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "Audiobook".into())
}

/// A track's name: its title tag, unless all tracks carry the same one (then
/// it's the book's title) or it has none.
fn track_titles(files: &[Probed]) -> Vec<String> {
    let distinct: HashSet<&String> = files.iter().filter_map(|(_, p)| p.title.as_ref()).collect();
    let useful = files.len() == 1 || distinct.len() * 2 > files.len();
    files
        .iter()
        .enumerate()
        .map(|(i, (f, p))| {
            p.title
                .clone()
                .filter(|_| useful)
                .or_else(|| {
                    let s = stem(&f.origin).replace('_', " ").trim().to_string();
                    (!s.is_empty()).then_some(s)
                })
                .unwrap_or_else(|| format!("Track {}", i + 1))
        })
        .collect()
}

/// Embedded chapters of all tracks, end to end. Tracks without any count as
/// one chapter. Empty when no track has chapters.
fn join_chapters(files: &[Probed], titles: &[String]) -> Vec<(String, i64)> {
    if files.iter().all(|(_, p)| p.chapters.is_empty()) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut start = 0;
    for ((_, p), title) in files.iter().zip(titles) {
        if p.chapters.is_empty() {
            out.push((title.clone(), start));
        }
        out.extend(p.chapters.iter().map(|(t, s)| (t.clone(), start + s)));
        start += p.duration_ms;
    }
    out
}

/// A picture beside the tracks: cover.jpg, folder.jpg or front.jpg.
fn folder_cover(files: &[Probed], source: Source, whole_folder: bool) -> Option<PathBuf> {
    let list = |dir: &Path| -> Vec<(String, PathBuf)> {
        match source {
            Source::Zip { files, .. } => files
                .iter()
                .filter(|f| f.origin.parent() == Some(dir))
                .map(|f| (file_name(&f.origin), f.disk.clone()))
                .collect(),
            Source::Scratch => Vec::new(),
            _ => std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .filter_map(|e| e.ok())
                .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
                .collect(),
        }
    };
    let first = &files[0].0.origin;
    let own = parent(first);
    let mut dirs = vec![own.clone(), book_folder(first).0];
    dirs.dedup();
    for dir in dirs {
        let entries = list(&dir);
        let audio_files = entries
            .iter()
            .filter(|(n, _)| audio::audio_kind_by_name(Path::new(n)).is_some())
            .count();
        // "cover.jpg" beside several books isn't any one book's cover.
        let alone = whole_folder && (files.len() > 1 || audio_files <= 1);
        let names: Vec<String> = if alone {
            ["cover", "folder", "front"].map(String::from).into()
        } else {
            vec![stem(first).to_lowercase()]
        };
        for name in names {
            let hit = entries
                .iter()
                .find(|(n, _)| image_ext(n).is_some() && stem(Path::new(n)).to_lowercase() == name);
            if let Some((_, path)) = hit {
                return Some(path.clone());
            }
        }
    }
    None
}

fn find_cover(files: &[Probed], source: Source, whole_folder: bool) -> Option<(Vec<u8>, String)> {
    // Every track usually carries the same picture; a few tries are enough.
    files
        .iter()
        .take(3)
        .find_map(|(f, _)| audio::embedded_cover(&f.disk))
        .or_else(|| {
            let path = folder_cover(files, source, whole_folder)?;
            let mut bytes = Vec::new();
            File::open(path)
                .ok()?
                .take(MAX_COVER_BYTES + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.len() as u64 > MAX_COVER_BYTES {
                return None;
            }
            audio::cover_from_bytes(bytes)
        })
}

/// Work out the audiobooks in one folder's worth of files. A file that can't
/// be read fails its book: a silently missing part would be worse.
pub(crate) fn plan(group: Vec<AudioFile>, source: Source) -> Vec<Result<Planned>> {
    let mut good: Vec<Probed> = Vec::new();
    let mut bad: Vec<Error> = Vec::new();
    for f in group {
        // The name decides about Audible files even inside a zip, where the
        // file on disk has another one.
        let probe = match audio::audio_kind_by_name(&f.origin) {
            Some(AudioKind::Audible) => Err(audio::protected_error()),
            _ => audio::probe(&f.disk),
        };
        match probe {
            Ok(p) => good.push((f, p)),
            Err(e @ Error::Invalid(_)) => bad.push(e),
            Err(e) => bad.push(Error::Invalid(format!(
                "\"{}\" can't be played: {e}",
                file_name(&f.origin)
            ))),
        }
    }
    let books = split_albums(good);
    let single = books.len() == 1;
    if single {
        if let Some(e) = bad.pop() {
            return vec![Err(e)];
        }
    }
    let mut out: Vec<Result<Planned>> = bad.into_iter().map(Err).collect();
    for mut files in books {
        if files.is_empty() {
            continue;
        }
        sort_tracks(&mut files);
        let titles = track_titles(&files);
        let author = most(&files, |p| p.album_artist.as_ref())
            .filter(|a| !a.eq_ignore_ascii_case("various artists"))
            .or_else(|| most(&files, |p| p.artist.as_ref()));
        let meta = BookMetadata {
            title: Some(book_title(&files, source)),
            authors: author.map(|a| split_authors(&a)).unwrap_or_default(),
            language: most(&files, |p| p.language.as_ref()),
            publisher: most(&files, |p| p.publisher.as_ref()),
            description: most(&files, |p| p.description.as_ref()),
            cover: find_cover(&files, source, single),
            ..Default::default()
        };
        let narrator = most(&files, |p| p.narrator.as_ref());
        let chapters = join_chapters(&files, &titles);
        let (files, probes) = files.into_iter().unzip();
        out.push(Ok(Planned {
            files,
            probes,
            titles,
            meta,
            narrator,
            chapters,
        }));
    }
    out
}

/// One book's fingerprint from its tracks'. A single file keeps its own hash;
/// several are combined in sorted order, so the same tracks match whether
/// they came from a folder or a zip, and whatever they're called.
pub fn combined_hash(tracks: &[String]) -> String {
    if let [one] = tracks {
        return one.clone();
    }
    let mut sorted: Vec<&String> = tracks.iter().collect();
    sorted.sort();
    let mut h = Sha256::new();
    h.update(b"better-bookshelf audiobook v1\n");
    for t in sorted {
        h.update(t.as_bytes());
        h.update(b"\n");
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Unzip the audio files and pictures into `dir`. Files get numbered names,
/// so nothing in the zip can choose where it is written; the names it gave
/// are kept in `origin`. `on_bytes` hears (bytes done, bytes expected).
pub(crate) fn unzip(
    zip_path: &Path,
    dir: &Path,
    mut on_bytes: impl FnMut(u64, u64),
) -> Result<Vec<AudioFile>> {
    let mut zip = zip::ZipArchive::new(BufReader::new(File::open(zip_path)?))?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(Error::Invalid("this zip holds too many files".into()));
    }
    let too_big = || Error::Invalid("this zip is too large when unpacked".into());
    // Audio hardly shrinks in a zip. One that grows a lot is a zip bomb.
    let zipped = std::fs::metadata(zip_path)?.len();
    let limit = MAX_ZIP_BYTES.min(zipped.saturating_mul(20).saturating_add(64 << 20));

    let mut wanted = Vec::new();
    let mut expected = 0u64;
    for i in 0..zip.len() {
        let (name, size) = {
            let f = zip.by_index_raw(i)?;
            if f.is_dir() || f.is_symlink() {
                continue;
            }
            (f.name().to_string(), f.size())
        };
        // ".." and drive letters are dropped; what's left is only a label.
        let origin: PathBuf = name
            .split(['/', '\\'])
            .filter(|p| !p.is_empty() && *p != "." && *p != ".." && !p.ends_with(':'))
            .collect();
        let ext = match audio::audio_kind_by_name(&origin) {
            Some(AudioKind::Open(e)) => e,
            // Kept in the list (without its bytes) so it's reported.
            Some(AudioKind::Audible) => "aax",
            None => match image_ext(&name) {
                Some(e) if size <= MAX_COVER_BYTES => e,
                _ => continue,
            },
        };
        if is_junk_entry(&name) {
            continue;
        }
        expected = expected.saturating_add(size);
        wanted.push((i, origin, ext));
    }
    if wanted.len() > MAX_ZIP_FILES {
        return Err(Error::Invalid("this zip holds too many files".into()));
    }
    if expected > limit {
        return Err(too_big());
    }

    let mut out = Vec::new();
    let mut total = 0u64;
    let mut buf = vec![0u8; 256 * 1024];
    for (n, (i, origin, ext)) in wanted.into_iter().enumerate() {
        let disk = dir.join(format!("{n}.{ext}"));
        if ext != "aax" {
            let mut f = zip.by_index(i)?;
            let mut w = File::create(&disk)?;
            loop {
                let k = f.read(&mut buf)?;
                if k == 0 {
                    break;
                }
                // Sizes in the zip's index can lie, so count what comes out.
                total += k as u64;
                if total > limit {
                    return Err(too_big());
                }
                w.write_all(&buf[..k])?;
                on_bytes(total, expected.max(total));
            }
        }
        out.push(AudioFile { disk, origin });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(origin: &str) -> AudioFile {
        AudioFile {
            disk: origin.into(),
            origin: origin.into(),
        }
    }

    fn probed(origin: &str, album: &str, disc: u32, track: u32) -> Probed {
        let some = |n: u32| (n > 0).then_some(n);
        (
            f(origin),
            AudioProbe {
                duration_ms: 60_000,
                album: (!album.is_empty()).then(|| album.to_string()),
                disc: some(disc),
                track: some(track),
                ..Default::default()
            },
        )
    }

    fn sorted(mut v: Vec<Probed>) -> Vec<String> {
        sort_tracks(&mut v);
        v.iter()
            .map(|(f, _)| f.origin.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn disc_names() {
        let d = |s: &str| split_disc(s).map(|(p, n)| format!("{p}|{n}"));
        assert_eq!(d("CD1").as_deref(), Some("|1"));
        assert_eq!(d("Disc 2").as_deref(), Some("|2"));
        assert_eq!(d("disk_03").as_deref(), Some("|3"));
        assert_eq!(d("Disc 1 of 12").as_deref(), Some("|1"));
        assert_eq!(
            d("The Lighthouse (Disc 2)").as_deref(),
            Some("The Lighthouse|2")
        );
        assert_eq!(
            d("The Lighthouse - CD 10").as_deref(),
            Some("The Lighthouse|10")
        );
        assert_eq!(d("CD1 - Opening").as_deref(), Some("|1"));
        assert_eq!(d("Part 2").as_deref(), Some("|2"));
        for plain in [
            "The Voyage Part 2",
            "1984",
            "ABCD1",
            "Discworld",
            "CD",
            "Émile",
        ] {
            assert_eq!(split_disc(plain), None, "{plain}");
        }
    }

    #[test]
    fn groups_by_folder_and_merges_discs() {
        let g = group_by_folder(vec![
            f("/a/Emma/CD1/1.mp3"),
            f("/a/Emma/CD2/1.mp3"),
            f("/a/Dune CD1/1.mp3"),
            f("/a/Dune CD2/1.mp3"),
            f("/a/Kim cd1/1.mp3"),
            f("/a/Emma/whole.m4b"),
            f("/a/Emma/second.m4b"),
        ]);
        let sizes: Vec<usize> = g.iter().map(Vec::len).collect();
        assert_eq!(sizes, [2, 2, 1, 1, 1]);
    }

    #[test]
    fn splits_albums_only_when_clear() {
        let n = |v| split_albums(v).len();
        assert_eq!(n(vec![probed("1", "A", 0, 1), probed("2", "B", 0, 1)]), 2);
        assert_eq!(n(vec![probed("1", "A", 0, 1), probed("2", "", 0, 2)]), 1);
        assert_eq!(
            n(vec![
                probed("1", "A (Disc 1)", 0, 1),
                probed("2", "a (disc 2)", 0, 1)
            ]),
            1
        );
        // Chapter names in the album field.
        assert_eq!(
            n(vec![
                probed("1", "One", 0, 1),
                probed("2", "Two", 0, 2),
                probed("3", "Three", 0, 3)
            ]),
            1
        );
    }

    #[test]
    fn sorts_tracks() {
        // Natural names when there are no numbers, or when they repeat.
        let by_name = ["b/2.mp3", "b/10.mp3"];
        for (a, b) in [(0, 0), (1, 1), (0, 1)] {
            let v = vec![probed("b/10.mp3", "", 0, a), probed("b/2.mp3", "", 0, b)];
            assert_eq!(sorted(v), by_name);
        }
        // Numbers beat names when they are complete.
        let v = vec![probed("b/2.mp3", "", 0, 2), probed("b/10.mp3", "", 0, 1)];
        assert_eq!(sorted(v), ["b/10.mp3", "b/2.mp3"]);
        // Folder discs first, then numbers that restart on each disc.
        let v = vec![
            probed("b/CD10/a.mp3", "", 0, 1),
            probed("b/CD2/b.mp3", "", 0, 2),
            probed("b/CD2/c.mp3", "", 0, 1),
        ];
        assert_eq!(sorted(v), ["b/CD2/c.mp3", "b/CD2/b.mp3", "b/CD10/a.mp3"]);
        // Disc tags.
        let v = vec![probed("b/a.mp3", "", 2, 1), probed("b/b.mp3", "", 1, 1)];
        assert_eq!(sorted(v), ["b/b.mp3", "b/a.mp3"]);
    }

    #[test]
    fn titles_without_tags() {
        let t = |names: &[&str], s| {
            let v: Vec<Probed> = names.iter().map(|n| probed(n, "", 0, 0)).collect();
            book_title(&v, s)
        };
        let two = ["/x/Harbor_Lights/01.mp3", "/x/Harbor_Lights/02.mp3"];
        assert_eq!(t(&two, Source::Folder), "Harbor Lights");
        assert_eq!(t(&two, Source::Loose), "Harbor Lights");
        assert_eq!(t(&two, Source::Scratch), "Audiobook");
        let named = [
            "/Downloads/Harbor - Chapter 1.mp3",
            "/Downloads/Harbor - Chapter 10.mp3",
        ];
        assert_eq!(t(&named, Source::Loose), "Harbor");
        let zip = Source::Zip {
            stem: "Harbor_Lights",
            files: &[],
        };
        assert_eq!(t(&["CD1/1.mp3", "CD2/1.mp3"], zip), "Harbor Lights");
        assert_eq!(t(&["The Pier/1.mp3", "The Pier/2.mp3"], zip), "The Pier");
        assert_eq!(t(&["/Downloads/Low Tide.mp3"], Source::Loose), "Low Tide");
    }

    #[test]
    fn hashes_ignore_order() {
        let (a, b) = ("aa".to_string(), "bb".to_string());
        assert_eq!(combined_hash(std::slice::from_ref(&a)), a);
        let ab = combined_hash(&[a.clone(), b.clone()]);
        assert_eq!(ab.len(), 64);
        assert_eq!(ab, combined_hash(&[b, a]));
    }
}
