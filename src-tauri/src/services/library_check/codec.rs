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
