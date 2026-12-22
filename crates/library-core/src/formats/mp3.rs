//! How long an MP3 plays when it doesn't say.
//!
//! Files with a variable bitrate should start with a Xing or VBRI header that
//! holds the number of frames. Without one, a length worked out from the first
//! frame's bitrate can be far off, so here the frames are counted instead.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Longer than any frame plus the next frame's header.
const WINDOW: usize = 256 * 1024;

/// A frame header, as far as it matters for counting.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Frame {
    /// Version, layer and sample rate: the same in all frames of a stream.
    stream: (u8, u8, u32),
    len: usize,
    samples: u32,
    /// Where a Xing header sits, from the start of the frame.
    xing_at: usize,
}

fn parse(h: &[u8]) -> Option<Frame> {
    let &[a, b, c, d, ..] = h else { return None };
    if a != 0xFF || b & 0xE0 != 0xE0 {
        return None;
    }
    let (version, layer) = ((b >> 3) & 3, (b >> 1) & 3);
    let (bitrate, rate) = ((c >> 4) as usize, ((c >> 2) & 3) as usize);
    // Reserved values, and "free" bitrates, whose frames don't tell their size.
    if version == 1 || layer == 0 || bitrate == 0 || bitrate == 15 || rate == 3 {
        return None;
    }
    let v1 = version == 3;
    let kbps: [u32; 14] = match (v1, layer) {
        (true, 3) => [
            32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448,
        ],
        (true, 2) => [
            32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
        ],
        (true, _) => [
            32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
        ],
        (false, 3) => [
            32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
        ],
        (false, _) => [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
    };
    let bps = kbps[bitrate - 1] * 1000;
    let hz = [44_100, 48_000, 32_000][rate] >> [2, 0, 1, 0][version as usize];
    let samples = match (layer, v1) {
        (3, _) => 384,
        (1, false) => 576,
        _ => 1152,
    };
    let pad = ((c >> 1) & 1) as u32;
    let len = if layer == 3 {
        (12 * bps / hz + pad) * 4
    } else {
        samples / 8 * bps / hz + pad
    };
    let mono = d >> 6 == 3;
    let side = match (v1, mono) {
        (true, false) => 32,
        (true, true) | (false, false) => 17,
        (false, true) => 9,
    };
    Some(Frame {
        stream: (version, layer, hz),
        len: len as usize,
        samples,
        xing_at: 4 + side,
    })
}

/// A piece of the file, moved along as it is read.
struct Window {
    file: File,
    buf: Vec<u8>,
    start: usize,
    end: usize,
}

impl Window {
    /// The next `n` bytes, or fewer at the end of the file.
    fn peek(&mut self, n: usize) -> std::io::Result<&[u8]> {
        if self.end - self.start < n {
            self.buf.copy_within(self.start..self.end, 0);
            self.end -= self.start;
            self.start = 0;
            while self.end < n {
                match self.file.read(&mut self.buf[self.end..])? {
                    0 => break,
                    k => self.end += k,
                }
            }
        }
        Ok(&self.buf[self.start..self.end.min(self.start + n)])
    }

    fn skip(&mut self, n: usize) -> std::io::Result<()> {
        let here = n.min(self.end - self.start);
        self.start += here;
        if n > here {
            self.file.seek(SeekFrom::Current((n - here) as i64))?;
        }
        Ok(())
    }
}

/// Does the first frame say how many frames follow?
fn says_length(frame: &[u8], f: &Frame) -> bool {
    let count = |at: usize| frame.get(at..at + 4).is_some_and(|b| b != [0; 4]);
    // An encoder's checksum moves the header along by two bytes.
    let xing = [f.xing_at, f.xing_at + 2].into_iter().any(|at| {
        matches!(frame.get(at..at + 4), Some(b"Xing" | b"Info"))
            && frame.get(at + 7).is_some_and(|flags| flags & 1 == 1)
            && count(at + 8)
    });
    xing || (frame.get(36..40) == Some(b"VBRI") && count(50))
}

/// Playing time from counting every frame, reading along the file once.
/// None when a header gives the length, or no frames were found.
pub(super) fn counted_length_ms(path: &Path) -> std::io::Result<Option<i64>> {
    let mut w = Window {
        file: File::open(path)?,
        buf: vec![0; WINDOW],
        start: 0,
        end: 0,
    };
    let mut seconds = 0.0;
    let mut stream = None;
    loop {
        let head = w.peek(10)?;
        if head.len() < 4 {
            break;
        }
        // Tags hold pictures, whose bytes can look like frames. Files glued
        // together have them in the middle too.
        if head.len() == 10 && head.starts_with(b"ID3") && head[6..].iter().all(|b| *b < 128) {
            let size = head[6..].iter().fold(0, |n, b| n << 7 | *b as usize);
            let footer = if head[5] & 0x10 != 0 { 10 } else { 0 };
            w.skip(10 + size + footer)?;
            continue;
        }
        let Some(f) = parse(head) else {
            w.skip(1)?;
            continue;
        };
        let known = stream == Some(f.stream);
        let bytes = w.peek(f.len + 4)?;
        if bytes.len() < f.len {
            if known {
                break;
            }
            w.skip(1)?;
            continue;
        }
        // Out of step, only believe a frame that another one follows.
        if !known {
            if parse(&bytes[f.len..]).is_none_or(|n| n.stream != f.stream) {
                w.skip(1)?;
                continue;
            }
            if stream.is_none() && says_length(bytes, &f) {
                return Ok(None);
            }
            stream = Some(f.stream);
        }
        seconds += f.samples as f64 / f.stream.2 as f64;
        w.skip(f.len)?;
    }
    Ok((seconds > 0.0).then_some((seconds * 1000.0) as i64))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Silent-ish frames of MPEG 1 layer III, 44.1 kHz, by bitrate index.
    fn frames(index: u8, n: usize) -> Vec<u8> {
        let head = [0xFF, 0xFB, index << 4, 0];
        let mut one = head.to_vec();
        one.resize(parse(&head).unwrap().len, 0);
        one.repeat(n)
    }

    fn length(bytes: &[u8]) -> Option<i64> {
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(f.path(), bytes).unwrap();
        counted_length_ms(f.path()).unwrap()
    }

    #[test]
    fn frame_sizes() {
        let len = |h: [u8; 4]| parse(&h).map(|f| (f.len, f.samples, f.stream.2));
        assert_eq!(len([0xFF, 0xFB, 0x90, 0]), Some((417, 1152, 44_100)));
        assert_eq!(len([0xFF, 0xFB, 0x92, 0]), Some((418, 1152, 44_100)));
        // MPEG 2 and 2.5 layer III, MPEG 1 layers II and I.
        assert_eq!(len([0xFF, 0xF3, 0x80, 0]), Some((208, 576, 22_050)));
        assert_eq!(len([0xFF, 0xE3, 0x48, 0]), Some((288, 576, 8_000)));
        assert_eq!(len([0xFF, 0xFD, 0x84, 0]), Some((384, 1152, 48_000)));
        assert_eq!(len([0xFF, 0xFF, 0xC4, 0]), Some((384, 384, 48_000)));
        assert_eq!(len([0xFF, 0xF9, 0x48, 0]), None);
        assert_eq!(len([0xFF, 0xFB, 0xF0, 0]), None);
    }

    #[test]
    fn counts_frames_of_any_bitrate() {
        // Starts at 32 kbit/s, goes on at 320, with tags and junk between.
        let mut b = b"ID3\x04\0\0\0\0\x02\0".to_vec();
        b.extend(frames(9, 1).into_iter().take(256));
        b.extend(frames(1, 1000));
        b.extend(b"ID3\x04\0\0\0\0\0\x05hello");
        b.extend(frames(14, 1000));
        b.extend([0xFF; 700]);
        b.extend(frames(5, 1000));
        b.extend(frames(5, 1).into_iter().take(50));
        b.extend(b"TAG");
        b.resize(b.len() + 125, b' ');
        assert_eq!(length(&b), Some(3000 * 1152 * 1000 / 44_100));
        assert_eq!(length(&[0xFF; 5000]), None);
        assert_eq!(length(b""), None);
    }

    #[test]
    fn leaves_files_with_a_length_alone() {
        let mut b = frames(9, 5);
        b[36..48].copy_from_slice(b"Xing\0\0\0\x01\0\0\x01\0");
        assert_eq!(length(&b), None);
        // No frame count in it: that says nothing.
        b[43] = 2;
        assert!(length(&b).is_some());
        let mut b = frames(9, 5);
        b[36..40].copy_from_slice(b"VBRI");
        b[53] = 9;
        assert_eq!(length(&b), None);
    }
}
