// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// The real sound format of an MP4 file (#1448).
// =============================================
//
// Reads only box headers and the first sample description of each sound
// track (`moov/trak/mdia/minf/stbl/stsd`), which names the format the audio
// really is: `alac`, `mp4a` (AAC), `ec-3`, `ac-3`. Used by the library check
// because format tags written into files by older builds cannot be trusted
// on their own, and the tag library used elsewhere does not report this.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use sha2::{Digest, Sha256};

/// How many boxes are looked at in one level before giving up on a damaged
/// file.
const MAX_BOXES: usize = 4096;

/// The format name every sound track in the file shares, or `None` when it
/// cannot be read, there is no sound track, or the tracks differ.
pub fn sound_format(path: &Path) -> Option<[u8; 4]> {
    let mut file = File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    let moov = children(&mut file, 0, length)?
        .into_iter()
        .find(|b| &b.kind == b"moov")?;
    let mut found: Option<[u8; 4]> = None;
    for trak in children(&mut file, moov.start, moov.end)? {
        if &trak.kind != b"trak" {
            continue;
        }
        let Some(mdia) = child(&mut file, &trak, b"mdia") else {
            continue;
        };
        let Some(hdlr) = child(&mut file, &mdia, b"hdlr") else {
            continue;
        };
        // Version and flags (4), pre-defined (4), then the handler kind.
        if read_four(&mut file, hdlr.start + 8, hdlr.end)? != *b"soun" {
            continue;
        }
        let minf = child(&mut file, &mdia, b"minf")?;
        let stbl = child(&mut file, &minf, b"stbl")?;
        let stsd = child(&mut file, &stbl, b"stsd")?;
        // Version and flags (4), entry count (4), then the first entry's
        // size (4) and format name.
        let format = read_four(&mut file, stsd.start + 12, stsd.end)?;
        if found.is_some_and(|f| f != format) {
            return None;
        }
        found = Some(format);
    }
    found
}

/// The sample tables of every track whose handler is `handler`; `None` when
/// the file cannot be read.
fn sample_tables(file: &mut File, handler: &[u8; 4]) -> Option<Vec<Mp4Box>> {
    let length = file.metadata().ok()?.len();
    let moov = children(file, 0, length)?
        .into_iter()
        .find(|b| &b.kind == b"moov")?;
    let mut tables = Vec::new();
    for trak in children(file, moov.start, moov.end)? {
        if &trak.kind != b"trak" {
            continue;
        }
        let Some(mdia) = child(file, &trak, b"mdia") else {
            continue;
        };
        let Some(hdlr) = child(file, &mdia, b"hdlr") else {
            continue;
        };
        if read_four(file, hdlr.start + 8, hdlr.end)? != *handler {
            continue;
        }
        let minf = child(file, &mdia, b"minf")?;
        tables.push(child(file, &minf, b"stbl")?);
    }
    Some(tables)
}

/// The first sample description of a sample table.
fn first_entry(file: &mut File, stbl: &Mp4Box) -> Option<Mp4Box> {
    let stsd = child(file, stbl, b"stsd")?;
    // Version and flags (4) and the entry count (4) come first.
    children(file, stsd.start.checked_add(8)?, stsd.end)?
        .into_iter()
        .next()
}

/// `N` bytes at `at`, when they lie before `end`.
fn read_at<const N: usize>(file: &mut File, at: u64, end: u64) -> Option<[u8; N]> {
    if at.checked_add(N as u64)? > end {
        return None;
    }
    file.seek(SeekFrom::Start(at)).ok()?;
    let mut bytes = [0u8; N];
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

/// How good a lossless (ALAC) sound track is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LosslessQuality {
    pub bits: u8,
    pub rate: u32,
    pub channels: u8,
}

/// The bit depth, sample rate and channel count every ALAC sound track in the
/// file shares, from the decoder's own settings box. `None` when it cannot be
/// told.
pub fn lossless_quality(path: &Path) -> Option<LosslessQuality> {
    let mut file = File::open(path).ok()?;
    let mut found = None;
    for stbl in sample_tables(&mut file, b"soun")? {
        let entry = first_entry(&mut file, &stbl)?;
        if &entry.kind != b"alac" {
            return None;
        }
        // Only the plain (version 0) sound entry is understood; its own
        // boxes then start after 28 bytes.
        if read_at::<2>(&mut file, entry.start + 8, entry.end)? != [0, 0] {
            return None;
        }
        let cookie = children(&mut file, entry.start.checked_add(28)?, entry.end)?
            .into_iter()
            .find(|b| &b.kind == b"alac")?;
        // Version and flags (4), then the decoder settings (24).
        let settings = read_at::<28>(&mut file, cookie.start, cookie.end)?;
        let quality = LosslessQuality {
            bits: settings[9],
            channels: settings[13],
            rate: u32::from_be_bytes(settings[24..28].try_into().ok()?),
        };
        if quality.bits == 0 || quality.rate == 0 || quality.channels == 0 {
            return None;
        }
        if found.is_some_and(|f| f != quality) {
            return None;
        }
        found = Some(quality);
    }
    found
}

/// What the picture track of a video is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PictureTrack {
    pub codec: [u8; 4],
    pub width: u16,
    pub height: u16,
    /// A fingerprint of the whole sample description (profile, colour).
    pub description: String,
    /// How many bytes of picture the file holds.
    pub bytes: u64,
}

/// The largest sample description and sample count looked at.
const MAX_DESCRIPTION: u64 = 1 << 16;
const MAX_SAMPLES: u32 = 2_000_000;

/// The file's picture track: `Some(None)` when it has none, `None` when that
/// or anything about the track cannot be told (two picture tracks included).
pub fn picture_track(path: &Path) -> Option<Option<PictureTrack>> {
    let mut file = File::open(path).ok()?;
    let tables = sample_tables(&mut file, b"vide")?;
    let stbl = match tables.as_slice() {
        [] => return Some(None),
        [one] => one,
        _ => return None,
    };
    let entry = first_entry(&mut file, stbl)?;
    // Reserved (6), data reference (2), pre-defined and reserved (16), then
    // width and height.
    let size = read_at::<4>(&mut file, entry.start + 24, entry.end)?;
    let width = u16::from_be_bytes([size[0], size[1]]);
    let height = u16::from_be_bytes([size[2], size[3]]);
    let length = entry.end - entry.start;
    if width == 0 || height == 0 || length > MAX_DESCRIPTION {
        return None;
    }
    let mut description = vec![0u8; usize::try_from(length).ok()?];
    file.seek(SeekFrom::Start(entry.start)).ok()?;
    file.read_exact(&mut description).ok()?;
    let stsz = child(&mut file, stbl, b"stsz")?;
    let head = read_at::<12>(&mut file, stsz.start, stsz.end)?;
    let each = u32::from_be_bytes(head[4..8].try_into().ok()?);
    let count = u32::from_be_bytes(head[8..12].try_into().ok()?);
    if count == 0 || count > MAX_SAMPLES {
        return None;
    }
    let bytes = if each != 0 {
        u64::from(each) * u64::from(count)
    } else {
        if stsz.start + 12 + u64::from(count) * 4 > stsz.end {
            return None;
        }
        let mut table = vec![0u8; count as usize * 4];
        file.seek(SeekFrom::Start(stsz.start + 12)).ok()?;
        file.read_exact(&mut table).ok()?;
        table
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u64::from(u32::from_be_bytes(*c)))
            .sum()
    };
    Some(Some(PictureTrack {
        codec: entry.kind,
        width,
        height,
        description: Sha256::digest(&description)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        bytes,
    }))
}

/// One box: its kind and where its contents start and end.
struct Mp4Box {
    kind: [u8; 4],
    start: u64,
    end: u64,
}

/// The boxes directly between `start` and `end`.
fn children(file: &mut File, start: u64, end: u64) -> Option<Vec<Mp4Box>> {
    let mut boxes = Vec::new();
    let mut at = start;
    while at.checked_add(8)? <= end {
        if boxes.len() >= MAX_BOXES {
            return None;
        }
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut header = [0u8; 8];
        file.read_exact(&mut header).ok()?;
        let mut size = u64::from(u32::from_be_bytes(header[..4].try_into().ok()?));
        let kind: [u8; 4] = header[4..].try_into().ok()?;
        let mut body = at + 8;
        if size == 1 {
            let mut large = [0u8; 8];
            file.read_exact(&mut large).ok()?;
            size = u64::from_be_bytes(large);
            body += 8;
        } else if size == 0 {
            size = end - at;
        }
        let next = at.checked_add(size)?;
        if next < body || next > end {
            return None;
        }
        boxes.push(Mp4Box {
            kind,
            start: body,
            end: next,
        });
        at = next;
    }
    Some(boxes)
}

/// The first box of `kind` directly inside `parent`.
fn child(file: &mut File, parent: &Mp4Box, kind: &[u8; 4]) -> Option<Mp4Box> {
    children(file, parent.start, parent.end)?
        .into_iter()
        .find(|b| &b.kind == kind)
}

/// Four bytes at `at`, when they lie before `end`.
fn read_four(file: &mut File, at: u64, end: u64) -> Option<[u8; 4]> {
    if at.checked_add(4)? > end {
        return None;
    }
    file.seek(SeekFrom::Start(at)).ok()?;
    let mut bytes = [0u8; 4];
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::metadata_tag_service::test_support::{
        minimal_m4a, minimal_m4a_with_codec,
    };

    #[test]
    fn the_sound_format_is_read_from_the_track_and_survives_tag_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.m4a");
        for codec in [b"alac", b"mp4a", b"ec-3", b"ac-3"] {
            minimal_m4a_with_codec(&path, codec);
            assert_eq!(sound_format(&path), Some(*codec));
        }
        minimal_m4a(&path, 1, 1, false);
        assert_eq!(sound_format(&path), None);
        for damaged in [&b""[..], b"\0\0\0\x03moov", b"not an mp4 at all"] {
            std::fs::write(&path, damaged).unwrap();
            assert_eq!(sound_format(&path), None);
        }
    }
}
