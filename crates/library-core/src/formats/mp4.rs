//! The parts of an MP4 file (m4b, m4a) the tag library doesn't read: chapter
//! lists and whether the audio is encrypted.
//!
//! Chapters come in two shapes, and files often carry both: a "chpl" list
//! (Nero, at most 255 entries) and a text track the audio track points to
//! (QuickTime, what iTunes and phones read). Only headers and small tables
//! are read, each with a size limit, never the audio itself.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// A box table bigger than this is damage or an attack, not chapters.
const MAX_TABLE: u64 = 8 << 20;
/// Boxes looked at per file.
const MAX_BOXES: usize = 20_000;
pub(super) const MAX_CHAPTERS: usize = 5_000;

#[derive(Debug, Default)]
pub(super) struct Mp4Info {
    /// (title, start in ms), in file order.
    pub chapters: Vec<(String, i64)>,
    /// The audio is encrypted (Audible, old iTunes purchases).
    pub protected: bool,
}

#[derive(Clone, Copy)]
struct Bx {
    kind: [u8; 4],
    /// Where the payload starts and ends.
    start: u64,
    end: u64,
}

struct Reader {
    f: BufReader<File>,
    boxes_left: usize,
}

impl Reader {
    fn children(&mut self, start: u64, end: u64) -> io::Result<Vec<Bx>> {
        let mut out = Vec::new();
        let mut at = start;
        while at.saturating_add(8) <= end && self.boxes_left > 0 {
            self.boxes_left -= 1;
            self.f.seek(SeekFrom::Start(at))?;
            let mut h = [0u8; 8];
            self.f.read_exact(&mut h)?;
            let mut size = be32(&h, 0) as u64;
            let mut head = 8;
            if size == 1 {
                let mut l = [0u8; 8];
                self.f.read_exact(&mut l)?;
                size = u64::from_be_bytes(l);
                head = 16;
            } else if size == 0 {
                size = end - at;
            }
            let Some(next) = at.checked_add(size).filter(|n| size >= head && *n <= end) else {
                break;
            };
            out.push(Bx {
                kind: [h[4], h[5], h[6], h[7]],
                start: at + head,
                end: next,
            });
            at = next;
        }
        Ok(out)
    }

    fn payload(&mut self, b: Bx) -> io::Result<Vec<u8>> {
        let len = b.end - b.start;
        if len > MAX_TABLE {
            return Ok(Vec::new());
        }
        self.f.seek(SeekFrom::Start(b.start))?;
        let mut v = vec![0; len as usize];
        self.f.read_exact(&mut v)?;
        Ok(v)
    }

    /// Follow a path of box names down from `b`.
    fn find(&mut self, b: Bx, path: &[&[u8; 4]]) -> io::Result<Option<Bx>> {
        let mut cur = b;
        for kind in path {
            match self
                .children(cur.start, cur.end)?
                .into_iter()
                .find(|c| &c.kind == *kind)
            {
                Some(c) => cur = c,
                None => return Ok(None),
            }
        }
        Ok(Some(cur))
    }

    fn table(&mut self, b: Bx, path: &[&[u8; 4]]) -> io::Result<Vec<u8>> {
        match self.find(b, path)? {
            Some(b) => self.payload(b),
            None => Ok(Vec::new()),
        }
    }
}

fn be32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4)
        .map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
        .unwrap_or(0)
}

fn be64(b: &[u8], at: usize) -> u64 {
    ((be32(b, at) as u64) << 32) | be32(b, at + 4) as u64
}

struct Track {
    bx: Bx,
    id: u32,
    /// Tracks holding this track's chapter titles.
    chapter_refs: Vec<u32>,
    /// The first sample format ("mp4a", "text", "drms", ...).
    codec: [u8; 4],
}

pub(super) fn read(path: &Path) -> io::Result<Mp4Info> {
    let f = File::open(path)?;
    let len = f.metadata()?.len();
    let mut r = Reader {
        f: BufReader::new(f),
        boxes_left: MAX_BOXES,
    };
    let mut info = Mp4Info::default();
    let Some(moov) = r.children(0, len)?.into_iter().find(|b| &b.kind == b"moov") else {
        return Ok(info);
    };

    let mut tracks = Vec::new();
    for t in r.children(moov.start, moov.end)? {
        if &t.kind != b"trak" {
            continue;
        }
        let tkhd = r.table(t, &[b"tkhd"])?;
        let id = be32(&tkhd, if tkhd.first() == Some(&1) { 20 } else { 12 });
        let refs = r.table(t, &[b"tref", b"chap"])?;
        let stsd = r.table(t, &[b"mdia", b"minf", b"stbl", b"stsd"])?;
        let codec = be32(&stsd, 12).to_be_bytes();
        info.protected |= matches!(&codec, b"drms" | b"aavd" | b"enca");
        tracks.push(Track {
            bx: t,
            id,
            chapter_refs: refs.as_chunks::<4>().0.iter().map(|c| be32(c, 0)).collect(),
            codec,
        });
    }

    let nero = r.table(moov, &[b"udta", b"chpl"])?;
    let nero = parse_chpl(&nero);
    let mut quicktime = Vec::new();
    // The same reference also lists a picture track (chapter images).
    let text = tracks
        .iter()
        .flat_map(|t| &t.chapter_refs)
        .filter_map(|id| tracks.iter().find(|t| t.id == *id))
        .find(|t| matches!(&t.codec, b"text" | b"tx3g"));
    if let Some(t) = text {
        // A damaged chapter track shouldn't cost the reader the book.
        quicktime = text_track(&mut r, t.bx, len).unwrap_or_default();
    }
    // The Nero list stops at 255 chapters, so the longer one is the whole one.
    info.chapters = if nero.len() > quicktime.len() {
        nero
    } else {
        quicktime
    };
    Ok(info)
}

/// Version and flags, 4 reserved bytes (version 1 only), a one-byte count,
/// then per chapter: start in 100 ns units, title length, title.
fn parse_chpl(b: &[u8]) -> Vec<(String, i64)> {
    let mut at = if b.first() == Some(&0) { 4 } else { 8 };
    let count = b.get(at).copied().unwrap_or(0) as usize;
    at += 1;
    let mut out = Vec::new();
    for _ in 0..count {
        let Some(len) = b.get(at + 8).map(|l| *l as usize) else {
            break;
        };
        let Some(title) = b.get(at + 9..at + 9 + len) else {
            break;
        };
        out.push((
            String::from_utf8_lossy(title).into_owned(),
            (be64(b, at) / 10_000) as i64,
        ));
        at += 9 + len;
    }
    out
}

/// Chapter titles stored as the samples of a text track.
fn text_track(r: &mut Reader, trak: Bx, file_len: u64) -> io::Result<Vec<(String, i64)>> {
    let mdhd = r.table(trak, &[b"mdia", b"mdhd"])?;
    let scale = be32(&mdhd, if mdhd.first() == Some(&1) { 20 } else { 12 }).max(1) as u64;
    let Some(stbl) = r.find(trak, &[b"mdia", b"minf", b"stbl"])? else {
        return Ok(Vec::new());
    };
    let stts = r.table(stbl, &[b"stts"])?;
    let stsz = r.table(stbl, &[b"stsz"])?;
    let stsc = r.table(stbl, &[b"stsc"])?;
    let mut offsets = r.table(stbl, &[b"stco"])?;
    let mut wide = 4;
    if offsets.is_empty() {
        offsets = r.table(stbl, &[b"co64"])?;
        wide = 8;
    }

    let samples = (be32(&stsz, 8) as usize).min(MAX_CHAPTERS);
    let same_size = be32(&stsz, 4);

    // Start time of each sample.
    let mut starts = Vec::with_capacity(samples);
    let mut t = 0u64;
    'times: for e in stts.get(8..).unwrap_or_default().as_chunks::<8>().0 {
        for _ in 0..be32(e, 0) {
            if starts.len() == samples {
                break 'times;
            }
            starts.push(t);
            t = t.saturating_add(be32(e, 4) as u64);
        }
    }

    // Walk the chunks: samples are packed back to back inside each one.
    let runs: Vec<(u32, u32)> = stsc
        .get(8..)
        .unwrap_or_default()
        .as_chunks::<12>()
        .0
        .iter()
        .map(|e| (be32(e, 0), be32(e, 4)))
        .collect();
    let mut out = Vec::new();
    let (mut sample, mut run) = (0usize, 0usize);
    for (chunk, o) in offsets
        .get(8..)
        .unwrap_or_default()
        .chunks_exact(wide)
        .enumerate()
    {
        while run + 1 < runs.len() && runs[run + 1].0 as usize <= chunk + 1 {
            run += 1;
        }
        let mut at = if wide == 8 {
            be64(o, 0)
        } else {
            be32(o, 0) as u64
        };
        for _ in 0..runs.get(run).map_or(0, |r| r.1) {
            if sample >= starts.len() {
                return Ok(out);
            }
            let size = if same_size > 0 {
                same_size
            } else {
                be32(&stsz, 12 + sample * 4)
            } as u64;
            if at.saturating_add(size) > file_len {
                return Ok(out);
            }
            let mut buf = vec![0; size.min(2048) as usize];
            r.f.seek(SeekFrom::Start(at))?;
            r.f.read_exact(&mut buf)?;
            let ms = (starts[sample] as u128 * 1000 / scale as u128).min(i64::MAX as u128) as i64;
            out.push((sample_text(&buf), ms));
            sample += 1;
            at += size;
        }
    }
    Ok(out)
}

/// A text sample: a two-byte length, then UTF-8 or (with a byte order mark)
/// UTF-16. Style boxes may follow.
fn sample_text(b: &[u8]) -> String {
    let len = b.get(..2).map_or(0, |l| u16::from_be_bytes([l[0], l[1]])) as usize;
    let text = b.get(2..).unwrap_or_default();
    let text = &text[..len.min(text.len())];
    if text.starts_with(&[0xFE, 0xFF]) || text.starts_with(&[0xFF, 0xFE]) {
        let big = text[0] == 0xFE;
        let units: Vec<u16> = text[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                if big {
                    u16::from_be_bytes([c[0], c[1]])
                } else {
                    u16::from_le_bytes([c[0], c[1]])
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(text).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nero_list_survives_truncation() {
        let mut b = vec![1, 0, 0, 0, 0, 0, 0, 0, 2];
        b.extend(0u64.to_be_bytes());
        b.extend([3]);
        b.extend(b"One");
        b.extend(15_000_000u64.to_be_bytes());
        b.extend([3]);
        b.extend(b"Two");
        let all = vec![("One".to_string(), 0), ("Two".to_string(), 1500)];
        assert_eq!(parse_chpl(&b), all);
        for n in 0..b.len() {
            let got = parse_chpl(&b[..n]);
            assert!(all.starts_with(&got));
        }
    }

    #[test]
    fn text_samples() {
        assert_eq!(sample_text(b"\0\x02HiXX"), "Hi");
        assert_eq!(sample_text(b"\0\x06\xFE\xFF\0H\0i"), "Hi");
        assert_eq!(sample_text(b"\xFF\xFFHi"), "Hi");
        assert_eq!(sample_text(b"\0"), "");
    }
}
