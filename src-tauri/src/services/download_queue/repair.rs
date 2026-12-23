// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Repairing a damaged download (#1508).
// =====================================
//
// A song or music video MeedyaDL downloaded that FAILED a full check is
// downloaded again, on its own, into a private folder in MeedyaDL's cache;
// the new copy is checked fully, and only then put in the damaged file's
// place (the safe file writing standard, "MeedyaDL automatic repair"). The
// person is asked to do nothing.
//
// AAC songs need one more proof (D-104). The AAC kinds (plain, binaural,
// downmix, web and their high-efficiency forms) look alike inside a file, so
// the kind is confirmed by comparing the encoded sound itself, packet by
// packet and without decoding it, between the damaged file and the new copy.
// A kind that does not match is ruled out and the next one is asked for.
//
// What must hold before anything is replaced, and is tested:
//
//   * the damaged file is exactly as it was when it was checked (the library
//     compares its facts, change time included; "changed" is final);
//   * the new copy is confirmed FROM ITSELF, before any tags are copied onto
//     it, to be the same song or video (Apple Music's number), the same
//     Clean or Explicit version and the same format;
//   * the new copy passed a full check, and has not been touched since;
//   * the damaged file is not only in the cloud.
//
// Anything else leaves the damaged file as it is. Nothing here deletes or
// writes any file of the person's except through that one checked swap; the
// only things removed are MeedyaDL's own private repair folders.
//
// The rules and the state are here; running the download, the checks and the
// swap are behind `RepairTools`, so every case can be tested without them.

// A swap that did not happen carries the library's whole failure; failures
// are rare, so its size does not matter (as in `utils::tag_save`).
#![allow(clippy::result_large_err)]

use super::*;

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};

use meedya_core::metadata::check::{
    check_with_retries, CannotRun, CheckDepths, CheckReport, CheckRequest, Depth, MediaChecker,
    Outcome,
};
use meedya_core::metadata::{PendingRetry, RetrySettings, SaveError, SaveFailure};
use serde::{Deserialize, Serialize};

use crate::models::gamdl_options::{SongCodec, VideoCodec};
use crate::services::download_check;
use crate::utils::tag_save::{file_facts, FileFacts, NotReplaced};

/// The record of repairs and checks still to do, in the app's data folder.
pub(crate) const STORE_FILE: &str = "pending-repairs.json";

/// The folder, inside MeedyaDL's cache, holding one private folder a repair.
pub(crate) const REPAIRS_FOLDER: &str = "repairs";

/// After this many files of one download whose new copies came back damaged,
/// the rest of that download wait: the fault is probably upstream.
pub(crate) const MOST_BAD_FILES: usize = 2;

// ============================================================
// What a file is
// ============================================================

/// The make-up of a media file as FFmpeg's `ffprobe` reads it: what must not
/// differ between a damaged file and its replacement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Signature {
    /// Each picture track: codec, width, height. Cover pictures are not
    /// tracks.
    pub video: Vec<(String, u64, u64)>,
    /// Each sound track: codec, channels, sample rate, bits a sample (0 when
    /// the codec has none).
    pub audio: Vec<(String, u64, u64, u64)>,
}

/// Reads [`Signature`] from `ffprobe -show_streams -of json`. `None` when
/// the answer is unusable or has no track.
pub(crate) fn parse_signature(json: &str) -> Option<Signature> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let mut signature = Signature {
        video: Vec::new(),
        audio: Vec::new(),
    };
    for stream in value.get("streams")?.as_array()? {
        let text = |key: &str| stream.get(key).and_then(|v| v.as_str());
        // ffprobe writes some numbers as text.
        let number = |key: &str| {
            stream
                .get(key)
                .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
        };
        let codec = text("codec_name").unwrap_or_default().to_string();
        match text("codec_type") {
            Some("video") => {
                let attached = stream
                    .get("disposition")
                    .and_then(|d| d.get("attached_pic"))
                    .and_then(|v| v.as_u64())
                    == Some(1);
                if !attached {
                    signature
                        .video
                        .push((codec, number("width")?, number("height")?));
                }
            }
            Some("audio") => signature.audio.push((
                codec,
                number("channels")?,
                number("sample_rate")?,
                number("bits_per_raw_sample").unwrap_or(0),
            )),
            _ => {}
        }
    }
    (!signature.video.is_empty() || !signature.audio.is_empty()).then_some(signature)
}

/// The format asked for again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Wanted {
    Song(SongCodec),
    Video(VideoCodec),
}

// ============================================================
// The AAC kinds
// ============================================================

/// The most downloads one damaged AAC file may take, over all runs. Being
/// offline or stopped uses none.
pub(crate) const MOST_AAC_DOWNLOADS: u32 = 4;

/// How many packets of real sound, from the start, two files must share
/// before their kind counts as confirmed.
const REAL_SOUND_PACKETS: usize = 200;

/// A packet no larger than this carries no real sound. Silence encodes to a
/// few bytes, the same in different AAC kinds.
const SILENT_PACKET_BYTES: u64 = 16;

const LOW_COMPLEXITY: [SongCodec; 4] = [
    SongCodec::Aac,
    SongCodec::AacLegacy,
    SongCodec::AacBinaural,
    SongCodec::AacDownmix,
];

const HIGH_EFFICIENCY: [SongCodec; 4] = [
    SongCodec::AacHe,
    SongCodec::AacHeLegacy,
    SongCodec::AacHeBinaural,
    SongCodec::AacHeDownmix,
];

fn is_aac(wanted: &Wanted) -> bool {
    matches!(wanted, Wanted::Song(codec)
        if LOW_COMPLEXITY.contains(codec) || HIGH_EFFICIENCY.contains(codec))
}

/// The search for the kind of one damaged AAC file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AacSearch {
    /// Kinds not yet ruled out; the first is asked for next.
    pub to_try: Vec<SongCodec>,
    /// Downloads used so far.
    pub downloads: u32,
}

/// The kinds to try: the recorded one first, then the others of the file's
/// own profile (`high_efficiency` as read from the file; the recorded kind's
/// when that cannot be read), at most [`MOST_AAC_DOWNLOADS`] in all. A
/// recorded kind of the other profile cannot be the file's and is left out.
fn aac_search(recorded: &SongCodec, high_efficiency: Option<bool>) -> AacSearch {
    let high = high_efficiency.unwrap_or_else(|| HIGH_EFFICIENCY.contains(recorded));
    let others = if high {
        HIGH_EFFICIENCY
    } else {
        LOW_COMPLEXITY
    };
    let mut to_try = Vec::new();
    if others.contains(recorded) {
        to_try.push(recorded.clone());
    }
    to_try.extend(others.into_iter().filter(|kind| kind != recorded));
    to_try.truncate(MOST_AAC_DOWNLOADS as usize);
    AacSearch {
        to_try,
        downloads: 0,
    }
}

/// One encoded sound packet: its size and checksum.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Packet {
    pub size: u64,
    pub checksum: String,
}

/// The sound packets in FFmpeg's `framemd5` listing of one sound track.
pub(crate) fn parse_framemd5(listing: &str) -> Vec<Packet> {
    listing
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            // stream, dts, pts, duration, size, checksum[, side data]
            let mut fields = line.split(',').map(str::trim).skip(4);
            Some(Packet {
                size: fields.next()?.parse().ok()?,
                checksum: fields.next()?.to_string(),
            })
        })
        .collect()
}

/// Where the [`REAL_SOUND_PACKETS`]th packet of real sound is in the damaged
/// file: one larger than [`SILENT_PACKET_BYTES`] that occurs only once in
/// that file. `None` when the file has too few to confirm anything.
pub(crate) fn last_packet_to_match(damaged: &[Packet]) -> Option<usize> {
    let mut times: HashMap<&Packet, usize> = HashMap::new();
    for packet in damaged {
        *times.entry(packet).or_default() += 1;
    }
    damaged
        .iter()
        .enumerate()
        .filter(|(_, packet)| packet.size > SILENT_PACKET_BYTES && times[packet] == 1)
        .nth(REAL_SOUND_PACKETS - 1)
        .map(|(at, _)| at)
}

/// What comparing two files' sound packets shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Encoding {
    Same,
    Different,
    /// There is not enough real sound to compare.
    TooLittle,
}

/// Whether two files' sound packets show the same encoding: every packet from
/// the start up to the damaged file's [`last_packet_to_match`] identical, at
/// the same place, and at least 95 in 100 of the packets both files have.
pub(crate) fn same_encoding(damaged: &[Packet], copy: &[Packet]) -> Encoding {
    let common = damaged.len().min(copy.len());
    let Some(last) = last_packet_to_match(damaged).filter(|&last| last < common) else {
        return Encoding::TooLittle;
    };
    let matching = damaged.iter().zip(copy).filter(|(a, b)| a == b).count();
    if damaged[..=last] == copy[..=last] && matching * 100 >= common * 95 {
        Encoding::Same
    } else {
        Encoding::Different
    }
}

/// What a file says about itself: what a replacement must also say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Identity {
    /// Apple Music's number for the song or video.
    pub song_id: String,
    /// The Clean or Explicit mark (`rtng`); `None` when the file has none.
    pub rating: Option<u8>,
    pub wanted: Wanted,
    pub signature: Signature,
}

/// Why a failed file cannot be identified well enough to repair it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unidentified {
    /// Its tags cannot be read.
    Tags,
    /// It carries no Apple Music number.
    Number,
    /// Its exact format cannot be confirmed.
    Format,
    /// No link that asks for just this item can be made.
    Link,
}

/// The song number, rating and format a file states. `song_id` supplies the
/// number only when the file has none of its own.
///
/// For Lossless, Dolby Atmos, Dolby Digital and videos the file itself shows
/// the format. For AAC it shows only that it is AAC: the kind returned is
/// the one MeedyaDL recorded (the label in its name, else its binaural or
/// downmix tag, else plain AAC), which may be wrong and is only a first
/// guess ([`AacSearch`]).
///
/// # Errors
///
/// What cannot be told, and the detail for the log.
pub(crate) fn read_identity(
    path: &Path,
    signature: Option<Signature>,
    song_id: impl FnOnce() -> Option<String>,
) -> Result<Identity, (Unidentified, String)> {
    use crate::services::library_check::judge::Format;
    use crate::services::library_check::read::UNLABELLED_LOSSY;
    let no_format = |why: &str| (Unidentified::Format, why.to_string());
    let tag = mp4ameta::Tag::read_from_path(path)
        .map_err(|e| (Unidentified::Tags, format!("its tags cannot be read: {e}")))?;
    let song_id = crate::services::metadata_tag_service::song_id_of(&tag)
        .or_else(song_id)
        .ok_or_else(|| {
            (
                Unidentified::Number,
                "it carries no song or video number".to_string(),
            )
        })?;
    let rating = tag.advisory_rating().map(|r| r.code());
    let signature = signature.ok_or_else(|| no_format("its format cannot be read"))?;
    let video = is_video_name(path);
    let wanted = if video {
        match signature.video.as_slice() {
            [(codec, _, _)] if codec == "h264" => Wanted::Video(VideoCodec::H264),
            [(codec, _, _)] if codec == "hevc" => Wanted::Video(VideoCodec::H265),
            _ => return Err(no_format("its picture format cannot be told")),
        }
    } else {
        let found = crate::services::library_check::read::read_found_file(path);
        let (codec, name) = match found.format {
            Format::Lossless => (SongCodec::Alac, "alac"),
            Format::Atmos => (SongCodec::Atmos, "eac3"),
            Format::Lossy(ref kind) if kind == SongCodec::Ac3.to_cli_string() => {
                (SongCodec::Ac3, "ac3")
            }
            Format::Lossy(ref kind) if kind == UNLABELLED_LOSSY => (tagged_aac_kind(&tag), "aac"),
            Format::Lossy(ref kind) => match SongCodec::from_cli_string(kind) {
                Some(codec) => (codec, "aac"),
                None => return Err(no_format("its format is not one that is known")),
            },
            Format::Unknown => return Err(no_format("its format cannot be told")),
        };
        if !matches!(signature.audio.as_slice(), [(c, ..)] if c == name) {
            return Err(no_format("its sound does not match its stated format"));
        }
        Wanted::Song(codec)
    };
    Ok(Identity {
        song_id,
        rating,
        wanted,
        signature,
    })
}

/// The AAC kind an unlabelled file's own tags name, else plain AAC.
fn tagged_aac_kind(tag: &mp4ameta::Tag) -> SongCodec {
    let marked = |name: &'static str| {
        let ident = mp4ameta::FreeformIdent::new_static("com.apple.iTunes", name);
        let found = tag
            .strings_of(&ident)
            .any(|value| value.eq_ignore_ascii_case("Y"));
        found
    };
    if marked("isBinaural") {
        SongCodec::AacBinaural
    } else if marked("isDownmix") {
        SongCodec::AacDownmix
    } else {
        SongCodec::Aac
    }
}

/// Whether a media file's name says it is a video.
fn is_video_name(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mp4") || e.eq_ignore_ascii_case("m4v"))
}

/// How a new copy differs from what the damaged file was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Difference {
    /// Not the same song or video, or not the same version of it.
    Item(&'static str),
    Format,
}

/// `None` when the copy is the same item in the same format, as far as the
/// two files show. The AAC kinds do not show: between two AAC files only the
/// make-up is compared here, and the kind by [`same_encoding`].
fn difference(damaged: &Identity, copy: &Identity) -> Option<Difference> {
    let kind_shows = !(is_aac(&damaged.wanted) && is_aac(&copy.wanted));
    if copy.song_id != damaged.song_id {
        Some(Difference::Item("it is a different song or video"))
    } else if copy.rating != damaged.rating {
        Some(Difference::Item(
            "it is a different Clean or Explicit version",
        ))
    } else if (kind_shows && copy.wanted != damaged.wanted) || copy.signature != damaged.signature {
        Some(Difference::Format)
    } else {
        None
    }
}

// ============================================================
// What is to be repaired
// ============================================================

/// A checked new copy waiting to be swapped in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct VerifiedCopy {
    pub path: PathBuf,
    /// Its facts when it passed; it must not change before the swap.
    pub facts: FileFacts,
}

/// One damaged file to repair.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct RepairTarget {
    /// Names its private folder.
    pub id: String,
    /// The download it came from.
    pub download: String,
    pub path: PathBuf,
    /// The download folder it was saved in, where records stop.
    pub root: PathBuf,
    /// The download's own option overrides.
    #[serde(default)]
    pub overrides: Option<GamdlOptions>,
    /// The link that asks for just this song or video.
    pub link: String,
    pub identity: Identity,
    /// For an AAC file only: which kinds are still to be tried.
    #[serde(default)]
    pub aac: Option<AacSearch>,
    /// The damaged file's facts when it was checked. Never taken again.
    pub facts: FileFacts,
    /// Later runs of MeedyaDL still allowed.
    pub runs_left: u32,
    /// The library's own note of a swap to try again.
    #[serde(default)]
    pub pending: Option<PendingRetry>,
    #[serde(default)]
    pub copy: Option<VerifiedCopy>,
}

impl RepairTarget {
    /// The format to ask for now.
    pub(crate) fn asking(&self) -> Wanted {
        self.aac
            .as_ref()
            .and_then(|aac| aac.to_try.first())
            .map_or_else(
                || self.identity.wanted.clone(),
                |kind| Wanted::Song(kind.clone()),
            )
    }
}

/// A file that could not be checked yet.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PendingCheck {
    pub download: String,
    pub path: PathBuf,
    pub root: PathBuf,
    /// The download's links, to repair it should the check fail.
    pub urls: Vec<String>,
    #[serde(default)]
    pub overrides: Option<GamdlOptions>,
    /// Its facts when MeedyaDL saved it.
    pub facts: FileFacts,
    pub runs_left: u32,
}

/// A download that failed because all its files were damaged, with every one
/// of them still to be repaired (#1520). Once they all are, it is no longer
/// a failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FailedItem {
    pub download: String,
    /// The download's first link, to find it in History.
    pub url: String,
}

/// A music video whose subtitle could not be saved, to try again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PendingSubtitle {
    pub video: PathBuf,
    /// Later runs of MeedyaDL still allowed.
    pub runs_left: u32,
}

/// Everything still to do.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(crate) struct Pending {
    #[serde(default)]
    pub repairs: Vec<RepairTarget>,
    #[serde(default)]
    pub checks: Vec<PendingCheck>,
    #[serde(default)]
    pub failed_items: Vec<FailedItem>,
    #[serde(default)]
    pub subtitles: Vec<PendingSubtitle>,
}

impl Pending {
    /// A file of `download` is now past repairing, or no longer its own: the
    /// download stays as it ended.
    fn stays_failed(&mut self, download: &str) {
        self.failed_items.retain(|f| f.download != download);
    }

    /// Takes off every record of `path`. When another download than `by`
    /// owned one, that download's file has been replaced under it, so it can
    /// no longer be shown to be repaired.
    ///
    /// Returns `path` when another download's record was removed (the caller
    /// says so once per run with `replaced_line`), otherwise `None`.
    fn take_over(&mut self, path: &Path, by: &str) -> Option<PathBuf> {
        let others: Vec<String> = (self.repairs.iter().map(|r| (&r.path, &r.download)))
            .chain(self.checks.iter().map(|c| (&c.path, &c.download)))
            .filter(|(p, download)| p.as_path() == path && download.as_str() != by)
            .map(|(_, download)| download.clone())
            .collect();
        let told = (!others.is_empty()).then(|| path.to_path_buf());
        for download in others {
            self.stays_failed(&download);
        }
        self.repairs.retain(|r| r.path != path);
        self.checks.retain(|c| c.path != path);
        told
    }
}

/// The one plain activity-log line for the files whose earlier notes were
/// removed because a newer download replaced them; `None` when there were none.
fn replaced_line(paths: &[PathBuf]) -> Option<String> {
    match paths {
        [] => None,
        [one] => Some(format!(
            "\"{}\" was replaced by a newer download, so the note about checking or \
             repairing the earlier copy was removed.",
            download_check::file_label(one)
        )),
        many => Some(format!(
            "{} files were replaced by a newer download, so the notes about checking or \
             repairing the earlier copies were removed.",
            many.len()
        )),
    }
}

/// Remembers a download that failed with every file waiting to be repaired.
pub(crate) fn note_failed(data_dir: &Path, item: FailedItem) {
    update(data_dir, |pending| {
        pending.stays_failed(&item.download);
        pending.failed_items.push(item);
    });
}

/// Remembers a video whose subtitle is to be tried again.
pub(crate) fn note_subtitle(data_dir: &Path, video: &Path, runs: u32) {
    update(data_dir, |pending| {
        pending.subtitles.retain(|s| s.video != video);
        pending.subtitles.push(PendingSubtitle {
            video: video.to_path_buf(),
            runs_left: runs,
        });
    });
}

/// Records one later try of a video's subtitle, and says so when it was the
/// last and failed.
pub(crate) fn subtitle_tried(data_dir: &Path, video: &Path, failed: bool) -> Option<String> {
    let mut gave_up = false;
    update(data_dir, |pending| {
        for s in &mut pending.subtitles {
            if s.video == video && failed {
                s.runs_left = s.runs_left.saturating_sub(1);
                gave_up = s.runs_left == 0;
            }
        }
        pending
            .subtitles
            .retain(|s| s.video != video || (failed && !gave_up));
    });
    gave_up.then(|| {
        format!(
            "MeedyaDL could not save the subtitle of \"{}\" after several tries. The video \
             itself is fine.",
            download_check::file_label(video)
        )
    })
}

/// Forgets the records of one file. `for_good` says it was not repaired and
/// will not be, so its download stays failed; both change as one step.
fn finish_file(data_dir: &Path, path: &Path, download: &str, for_good: bool) {
    update(data_dir, |pending| {
        pending.repairs.retain(|r| r.path != path);
        pending.checks.retain(|c| c.path != path);
        if for_good {
            pending.stays_failed(download);
        }
    });
}

static STORE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The record in `data_dir`.
///
/// # Errors
///
/// It is there but cannot be read; it is then left as it is.
pub(crate) fn load(data_dir: &Path) -> Result<Pending, String> {
    match std::fs::read(data_dir.join(STORE_FILE)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| format!("Could not read the pending repairs: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Pending::default()),
        Err(e) => Err(format!("Could not read the pending repairs: {e}")),
    }
}

/// Reads, changes and saves the record as one step.
pub(crate) fn update(data_dir: &Path, change: impl FnOnce(&mut Pending)) {
    let _held = STORE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let saved = load(data_dir).and_then(|mut pending| {
        change(&mut pending);
        std::fs::create_dir_all(data_dir)
            .map_err(|e| format!("Could not save the pending repairs: {e}"))?;
        let bytes = serde_json::to_vec_pretty(&pending)
            .map_err(|e| format!("Could not save the pending repairs: {e}"))?;
        crate::utils::atomic_write::atomic_write_private(
            &data_dir.join(STORE_FILE),
            &bytes,
            "the pending repairs",
        )
    });
    if let Err(e) = saved {
        log::warn!("{e}");
    }
}

fn json_of(value: &impl Serialize) -> Result<serde_json::Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

/// Points pending repairs, checks and subtitles at the new places of moved
/// files, under `root`. Stored facts are refreshed only where they still are
/// the facts the file had before the move; otherwise the file is looked at
/// again. Fields this build does not know are kept. Safe to repeat.
///
/// Notes already under a new place are dealt with as `take_over` does: one
/// that describes the file there now stays and ours is left where it was;
/// older ones are removed, and another download that owned one stays failed.
///
/// # Errors
///
/// The record cannot be read or written; it is then left as it is.
pub(crate) fn relocate(
    data_dir: &Path,
    root: &Path,
    moves: &[crate::utils::tag_save::Relocated],
) -> Result<(), String> {
    let _held = STORE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let fail = |e: String| format!("Could not update the pending repairs: {e}");
    let bytes = match std::fs::read(data_dir.join(STORE_FILE)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(fail(e.to_string())),
    };
    let known: Pending = serde_json::from_slice(&bytes).map_err(|e| fail(e.to_string()))?;
    let mut value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| fail(e.to_string()))?;
    let mut any = false;
    // Older notes to take away, by their place in each list, and the
    // downloads that lose a file by it.
    let mut old_repairs = BTreeSet::new();
    let mut old_checks = BTreeSet::new();
    let mut old_subtitles = BTreeSet::new();
    let mut lost = BTreeSet::new();
    for moved in moves {
        let to = json_of(&moved.to).map_err(fail)?;
        let now = crate::utils::tag_save::file_facts(&moved.to).ok();
        let moving: BTreeSet<&str> = (known.repairs.iter().map(|r| (&r.path, &r.download)))
            .chain(known.checks.iter().map(|c| (&c.path, &c.download)))
            .filter(|(path, _)| **path == moved.from)
            .map(|(_, download)| download.as_str())
            .collect();
        let current = (known.repairs.iter().map(|r| (&r.path, &r.facts)))
            .chain(known.checks.iter().map(|c| (&c.path, &c.facts)))
            .any(|(path, facts)| *path == moved.to && now.as_ref() == Some(facts));
        let follows = !moving.is_empty() && !current;
        if follows {
            for (i, repair) in known.repairs.iter().enumerate() {
                if repair.path == moved.to {
                    old_repairs.insert(i);
                    if !moving.contains(repair.download.as_str()) {
                        lost.insert(repair.download.clone());
                    }
                }
            }
            for (i, check) in known.checks.iter().enumerate() {
                if check.path == moved.to {
                    old_checks.insert(i);
                    if !moving.contains(check.download.as_str()) {
                        lost.insert(check.download.clone());
                    }
                }
            }
        }
        if known.subtitles.iter().any(|s| s.video == moved.from) {
            let older = known.subtitles.iter().enumerate();
            old_subtitles.extend(older.filter(|(_, s)| s.video == moved.to).map(|(i, _)| i));
        }
        let new_facts = |stored: &FileFacts| {
            moved
                .after
                .filter(|_| moved.before.as_ref() == Some(stored))
        };
        for (i, repair) in known.repairs.iter().enumerate() {
            if !follows || repair.path != moved.from {
                continue;
            }
            let entry = &mut value["repairs"][i];
            entry["path"] = to.clone();
            entry["root"] = json_of(&root).map_err(fail)?;
            if let Some(facts) = new_facts(&repair.facts) {
                entry["facts"] = json_of(&facts).map_err(fail)?;
            }
            if entry["pending"].is_object() {
                entry["pending"]["path"] = to.clone();
            }
            any = true;
        }
        for (i, check) in known.checks.iter().enumerate() {
            if !follows || check.path != moved.from {
                continue;
            }
            let entry = &mut value["checks"][i];
            entry["path"] = to.clone();
            entry["root"] = json_of(&root).map_err(fail)?;
            if let Some(facts) = new_facts(&check.facts) {
                entry["facts"] = json_of(&facts).map_err(fail)?;
            }
            any = true;
        }
        for (i, subtitle) in known.subtitles.iter().enumerate() {
            if subtitle.video == moved.from {
                value["subtitles"][i]["video"] = to.clone();
                any = true;
            }
        }
    }
    if !any {
        return Ok(());
    }
    for (list, gone) in [
        ("repairs", old_repairs),
        ("checks", old_checks),
        ("subtitles", old_subtitles),
    ] {
        if let Some(entries) = value.get_mut(list).and_then(|v| v.as_array_mut()) {
            // From the end, so the places still to go do not shift.
            for i in gone.into_iter().rev() {
                entries.remove(i);
            }
        }
    }
    if let Some(items) = value.get_mut("failed_items").and_then(|v| v.as_array_mut()) {
        items.retain(|f| !f["download"].as_str().is_some_and(|d| lost.contains(d)));
    }
    let bytes = serde_json::to_vec_pretty(&value).map_err(|e| fail(e.to_string()))?;
    crate::utils::atomic_write::atomic_write_private(
        &data_dir.join(STORE_FILE),
        &bytes,
        "the pending repairs",
    )
}

/// Whether a repair or a check of the file at `path` is still waiting.
///
/// # Errors
///
/// When the record cannot be read.
pub(crate) fn is_waiting(data_dir: &Path, path: &Path) -> Result<bool, String> {
    let _held = STORE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let pending = load(data_dir)?;
    Ok(pending.repairs.iter().any(|r| r.path == path)
        || pending.checks.iter().any(|c| c.path == path))
}

/// Puts `target` in the record, in place of any entry for the same file.
fn note_repair(data_dir: &Path, target: &RepairTarget) {
    let mut told = None;
    update(data_dir, |pending| {
        told = pending.take_over(&target.path, &target.download);
        pending.repairs.push(target.clone());
    });
    if let Some(line) = replaced_line(&told.into_iter().collect::<Vec<_>>()) {
        crate::utils::tag_save::tell_activity_log(&line);
    }
}

// ============================================================
// Planning
// ============================================================

/// Why a failed file is not being repaired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NotRepairable {
    /// It cannot be identified well enough. The detail is for the log.
    Unidentified(Unidentified, String),
    /// Planning stopped before it was done.
    Stopped,
    /// It is no longer as it was checked.
    Changed,
    /// Its drive cannot show whether it changed.
    CannotShow,
    /// It is only in the cloud, so it is not opened yet.
    CloudOnly,
}

/// Whether facts can show that a file is unchanged.
fn can_show(facts: &FileFacts) -> bool {
    facts.changed.is_some() && (facts.modified.is_some() || facts.identity != (0, 0))
}

/// The number of the one track in a manifest near `path` that has the file's
/// disc and track number and whose title is in its name.
fn manifest_song_id(path: &Path, root: &Path) -> Option<String> {
    let name = path.file_stem()?.to_str()?;
    let (disc, track) = super::lyrics_pass::numbers_from_file_name(name);
    let (disc, track) = (disc.unwrap_or(1), track?);
    let lower = name.to_lowercase();
    for folder in path.ancestors().skip(1).take(3) {
        if !folder.starts_with(root) {
            break;
        }
        let Ok(text) = std::fs::read_to_string(folder.join("manifest.meedyadl")) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<crate::models::manifest::ManifestFile>(&text)
        else {
            continue;
        };
        let mut ids: Vec<String> = manifest
            .sources
            .iter()
            .flat_map(|s| &s.tracks)
            .filter(|t| t.disc == disc && t.number == track)
            .filter(|t| !t.title.is_empty() && lower.contains(&t.title.to_lowercase()))
            .filter_map(|t| t.song_id.clone())
            .collect();
        ids.sort();
        ids.dedup();
        return (ids.len() == 1).then(|| ids.remove(0));
    }
    None
}

/// The link that asks for just this song or video, in the store of the
/// download's own link.
fn item_link(path: &Path, identity: &Identity, urls: &[String]) -> Option<String> {
    let parsed = crate::services::apple_music_api::parse_apple_music_url(urls.first()?)?;
    if matches!(identity.wanted, Wanted::Video(_)) {
        return Some(format!(
            "https://music.apple.com/{}/music-video/_/{}",
            parsed.storefront, identity.song_id
        ));
    }
    let tag = mp4ameta::Tag::read_from_path(path).ok()?;
    let ident = mp4ameta::FreeformIdent::new_static(
        crate::models::tag_registry::MEEDYA_NAMESPACE,
        crate::models::tag_registry::APPLE_MUSIC_ALBUM_ID_TAG,
    );
    let album = tag
        .strings_of(&ident)
        .next()
        .map(str::to_string)
        .or_else(|| (parsed.content_type == "album").then(|| parsed.album_id.clone()));
    match album {
        Some(album) => crate::services::duplicate_detector::build_track_url(
            &parsed.storefront,
            &album,
            &identity.song_id,
        ),
        // A playlist song: ask for the song on its own. GAMDL 3.9.1 and 4.x
        // both take `/{storefront}/song/{any name}/{id}`.
        None => (!parsed.storefront.is_empty() && !identity.song_id.is_empty()).then(|| {
            format!(
                "https://music.apple.com/{}/song/_/{}",
                parsed.storefront, identity.song_id
            )
        }),
    }
}

/// What a download tells about a file to repair.
#[derive(Debug, Clone)]
pub(crate) struct Source<'a> {
    pub download: &'a str,
    pub urls: &'a [String],
    pub overrides: Option<&'a GamdlOptions>,
    pub root: &'a Path,
    pub runs: u32,
}

/// A repair for the file at `path`, which failed a full check while its
/// facts were `checked`.
pub(crate) fn plan_repair(
    tools: &dyn RepairTools,
    source: &Source<'_>,
    path: &Path,
    checked: &FileFacts,
) -> Result<RepairTarget, NotRepairable> {
    if tools.cloud_only(path) {
        return Err(NotRepairable::CloudOnly);
    }
    if !can_show(checked) {
        return Err(NotRepairable::CannotShow);
    }
    if file_facts(path).ok().as_ref() != Some(checked) {
        return Err(NotRepairable::Changed);
    }
    let identity = read_identity(path, tools.signature(path), || {
        manifest_song_id(path, source.root)
    })
    .map_err(|(why, detail)| NotRepairable::Unidentified(why, detail))?;
    let link = item_link(path, &identity, source.urls).ok_or_else(|| {
        NotRepairable::Unidentified(
            Unidentified::Link,
            "no link for just this item can be made".to_string(),
        )
    })?;
    let aac = match &identity.wanted {
        Wanted::Song(codec) if is_aac(&identity.wanted) => {
            Some(aac_search(codec, tools.aac_high_efficiency(path)))
        }
        _ => None,
    };
    Ok(RepairTarget {
        id: uuid::Uuid::new_v4().to_string(),
        download: source.download.to_string(),
        path: path.to_path_buf(),
        root: source.root.to_path_buf(),
        overrides: source.overrides.cloned(),
        link,
        identity,
        aac,
        facts: *checked,
        runs_left: source.runs,
        pending: None,
        copy: None,
    })
}

// ============================================================
// Repairing
// ============================================================

/// Why a new copy could not be downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FetchError {
    /// There is no internet connection.
    Offline,
    /// Apple Music does not offer the item in the format asked for.
    NotOffered,
    Failed(String),
    Cancelled,
}

/// The work a repair needs done.
pub(crate) trait RepairTools: Send + Sync {
    /// Downloads the one item into `folder`, a private folder, and returns
    /// the media file written there.
    fn fetch<'a>(
        &'a self,
        target: &'a RepairTarget,
        folder: &'a Path,
        cancel: Arc<AtomicBool>,
    ) -> Pin<Box<dyn Future<Output = Result<PathBuf, FetchError>> + Send + 'a>>;
    /// The file's make-up.
    fn signature(&self, path: &Path) -> Option<Signature>;
    /// Whether the file's AAC sound is the high-efficiency kind. `None` when
    /// that cannot be read.
    fn aac_high_efficiency(&self, path: &Path) -> Option<bool>;
    /// A fingerprint of each packet of the file's encoded sound, without
    /// decoding it ([`parse_framemd5`]). `None` when it cannot be done.
    fn packets(&self, path: &Path, cancel: &AtomicBool) -> Option<Vec<Packet>>;
    /// Copies the damaged file's tags and artwork onto the private copy.
    fn copy_tags(&self, from: &Path, to: &Path) -> Result<(), String>;
    /// Puts the copy in the damaged file's place.
    fn replace(
        &self,
        path: &Path,
        copy: &Path,
        expected: &FileFacts,
        previous: Option<&PendingRetry>,
    ) -> Result<(), NotReplaced>;
    /// Whether the file is only in the cloud.
    fn cloud_only(&self, path: &Path) -> bool;
}

/// What repairs run with.
#[derive(Clone)]
pub(crate) struct RepairEnv {
    pub tools: Arc<dyn RepairTools>,
    pub checker: Arc<dyn MediaChecker>,
    /// The person's depths; a new copy is never checked below the standard.
    pub depths: CheckDepths,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    /// Further tries at once.
    pub immediate: u32,
    pub cancel: Arc<AtomicBool>,
}

/// The depths a new copy, or a file about to be repaired, is checked at: the
/// person's, but never below the standard.
pub(crate) fn repair_depths(depths: CheckDepths) -> CheckDepths {
    let standard = CheckDepths::STANDARD;
    CheckDepths {
        audio: depths.audio.max(standard.audio),
        video: depths.video.max(standard.video),
        sound_in_video: depths.sound_in_video.max(standard.sound_in_video),
    }
}

/// Whether a check at `depths` was a full check of this kind of file (a
/// lowered check is not a reason to replace anything).
pub(crate) fn was_full_check(path: &Path, depths: &CheckDepths) -> bool {
    let video = download_check::expect_for(path, None)
        .is_some_and(|e| e.kind == Some(meedya_core::metadata::check::MediaKind::Video));
    if video {
        depths.video >= Depth::Quick && depths.sound_in_video >= Depth::Full
    } else {
        depths.audio >= Depth::Full
    }
}

/// How the repair of one file ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Repaired {
    /// The good copy is in place.
    Done,
    /// To be tried again in a later run. `used_a_try` says whether this
    /// run counts against the later runs allowed (being offline, the file
    /// being out of reach or waiting its turn do not).
    Later { used_a_try: bool },
    /// No good copy could be had; the file was kept.
    GaveUp {
        /// The new copies came back damaged or wrong.
        bad_copies: bool,
    },
    /// The file could not be confirmed unchanged.
    Changed,
    /// Its drive cannot show whether it changed.
    CannotShow,
    /// The library would not replace it, for good.
    CouldNotReplace,
    /// No new copy could be confirmed to be the same AAC format; the file
    /// was kept.
    Unconfirmed,
    /// Stopped by the person or by quitting.
    Stopped,
}

/// How one try at the swap ended.
enum Swap {
    Stopped,
    /// The private copy is no longer the file that passed its check.
    CopyTouched,
    Tried(Result<(), NotReplaced>),
}

/// "Try again in a later run", without using up a try.
const WAIT: Repaired = Repaired::Later { used_a_try: false };

/// Whether two files hold the same bytes. `false` when either cannot be read.
fn same_bytes(a: &Path, b: &Path) -> bool {
    use std::io::Read;
    let (Ok(a), Ok(b)) = (std::fs::File::open(a), std::fs::File::open(b)) else {
        return false;
    };
    let (Ok(la), Ok(lb)) = (a.metadata(), b.metadata()) else {
        return false;
    };
    if la.len() != lb.len() {
        return false;
    }
    let (mut a, mut b) = (std::io::BufReader::new(a), std::io::BufReader::new(b));
    let (mut one, mut two) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
    loop {
        let Ok(n) = a.read(&mut one) else {
            return false;
        };
        if n == 0 {
            return true;
        }
        if b.read_exact(&mut two[..n]).is_err() || one[..n] != two[..n] {
            return false;
        }
    }
}

/// The private folder of one repair.
pub(crate) fn private_folder(cache_dir: &Path, id: &str) -> PathBuf {
    cache_dir.join(REPAIRS_FOLDER).join(id)
}

/// Removes a repair's own private folder.
fn remove_private(cache_dir: &Path, id: &str) {
    // Only ever a folder this module made: a plain name inside `repairs`.
    if id.is_empty() || id.contains(['/', '\\']) || id.contains("..") {
        return;
    }
    let folder = private_folder(cache_dir, id);
    if let Err(e) = std::fs::remove_dir_all(&folder) {
        if e.kind() != std::io::ErrorKind::NotFound {
            log::warn!("Could not remove {}: {e}", folder.display());
        }
    }
}

/// Removes private folders that no pending repair owns. They are MeedyaDL's
/// own, never a person's files.
pub(crate) fn remove_unowned_folders(data_dir: &Path, cache_dir: &Path) {
    let Ok(pending) = load(data_dir) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(cache_dir.join(REPAIRS_FOLDER)) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let owned = pending.repairs.iter().any(|r| r.id == name);
        if !owned && entry.file_type().is_ok_and(|t| t.is_dir()) {
            remove_private(cache_dir, &name);
        }
    }
}

/// How one attempt at a good private copy ended.
enum Copy {
    Good(VerifiedCopy),
    /// The new copy is damaged, wrong, or not confirmed.
    Bad(String),
    /// Something that may pass.
    Trouble(String),
    /// An AAC copy of another kind, or a kind Apple Music does not offer.
    OtherKind(String),
    /// The sound cannot be compared, so nothing can be confirmed.
    Unconfirmed(String),
    /// The comparing tool could not read a file's sound: try later.
    CompareFailed(String),
    Offline,
    Stopped,
}

impl RepairEnv {
    fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Self) -> T + Send + 'static,
    ) -> Option<T> {
        let env = self.clone();
        tokio::task::spawn_blocking(move || work(&env))
            .await
            .map_err(|e| log::warn!("A repair step stopped unexpectedly: {e}"))
            .ok()
    }

    /// The full check of a private copy.
    fn check_copy(&self, path: &Path) -> Outcome {
        let Some(expect) = download_check::expect_for(path, None) else {
            return Outcome::Cancelled;
        };
        let request = CheckRequest {
            path,
            expect,
            depths: repair_depths(self.depths),
            cancel: Some(&self.cancel),
        };
        let retries = RetrySettings {
            immediate: self.immediate,
            ..RetrySettings::default()
        };
        check_with_retries(self.checker.as_ref(), &request, &retries).outcome
    }

    /// Checks the copy and, when it passes, notes its facts. Nothing writes
    /// to it after this.
    fn verify(&self, path: &Path) -> Copy {
        match self.check_copy(path) {
            Outcome::Passed => match file_facts(path) {
                Ok(facts) => Copy::Good(VerifiedCopy {
                    path: path.to_path_buf(),
                    facts,
                }),
                Err(e) => Copy::Trouble(format!("the new copy cannot be read: {e}")),
            },
            Outcome::Failed { reason, .. } => Copy::Bad(format!(
                "the new copy failed its check: {}",
                download_check::tidy_reason(&reason)
            )),
            Outcome::Cancelled => Copy::Stopped,
            _ => Copy::Trouble("the new copy could not be fully checked".to_string()),
        }
    }

    /// The fingerprint of a file's sound packets, off the async threads.
    async fn packets_of(&self, path: &Path) -> Option<Vec<Packet>> {
        let path = path.to_path_buf();
        self.blocking(move |env| env.tools.packets(&path, &env.cancel))
            .await
            .flatten()
    }

    /// Downloads a new copy and proves it. A download of an AAC file is
    /// counted in `target`.
    async fn new_copy(&self, target: &mut RepairTarget) -> Copy {
        remove_private(&self.cache_dir, &target.id);
        let folder = private_folder(&self.cache_dir, &target.id);
        if let Err(e) = std::fs::create_dir_all(&folder) {
            return Copy::Trouble(format!("no private folder could be made: {e}"));
        }
        // An AAC file is compared packet by packet, so with too little to
        // compare there is no point downloading anything.
        let aac = target.aac.is_some();
        let damaged_packets = if aac {
            let packets = self.packets_of(&target.path).await;
            if self.stopped() {
                return Copy::Stopped;
            }
            match packets {
                Some(packets) if last_packet_to_match(&packets).is_some() => Some(packets),
                Some(_) => {
                    return Copy::Unconfirmed("it has too little sound to compare".to_string())
                }
                None => return Copy::CompareFailed("its sound packets cannot be read".to_string()),
            }
        } else {
            None
        };
        let fetched = self.tools.fetch(target, &folder, self.cancel.clone()).await;
        if matches!(fetched, Err(FetchError::Offline)) {
            return Copy::Offline;
        }
        if matches!(fetched, Err(FetchError::Cancelled)) || self.stopped() {
            return Copy::Stopped;
        }
        // A download that only failed answered nothing, so it uses up none of
        // the kinds' downloads (the tries and later runs still limit them).
        if let Some(search) = target.aac.as_mut() {
            if matches!(fetched, Ok(_) | Err(FetchError::NotOffered)) {
                search.downloads += 1;
            }
        }
        let new = match fetched {
            Ok(new) => new,
            Err(FetchError::NotOffered) if aac => {
                return Copy::OtherKind("this kind is not offered".to_string())
            }
            Err(FetchError::Failed(why)) => return Copy::Trouble(why),
            Err(_) => return Copy::Trouble("the format asked for is not offered".to_string()),
        };
        if !new.starts_with(&folder) {
            return Copy::Trouble("the new copy is not in its private folder".to_string());
        }
        let target = target.clone();
        self.blocking(move |env| {
            // Confirmed from the new copy itself, BEFORE the damaged file's
            // tags are copied onto it: afterwards it would only repeat them.
            let identity = match read_identity(&new, env.tools.signature(&new), || None) {
                Ok(identity) => identity,
                Err((_, why)) => return Copy::Bad(format!("the new copy: {why}")),
            };
            match difference(&target.identity, &identity) {
                Some(Difference::Item(why)) => {
                    return Copy::Bad(format!("the new copy cannot be used: {why}"))
                }
                Some(Difference::Format) => {
                    let why = "the new copy is in a different format".to_string();
                    return if aac {
                        Copy::OtherKind(why)
                    } else {
                        Copy::Bad(why)
                    };
                }
                None => {}
            }
            // As well as everything above, never instead of it.
            if let Some(damaged) = damaged_packets {
                let new_packets = env.tools.packets(&new, &env.cancel);
                if env.stopped() {
                    return Copy::Stopped;
                }
                match new_packets {
                    None => {
                        return Copy::CompareFailed(
                            "the new copy's sound packets cannot be read".to_string(),
                        )
                    }
                    Some(copy) => match same_encoding(&damaged, &copy) {
                        Encoding::Same => {}
                        Encoding::Different => {
                            return Copy::OtherKind("its sound packets differ".to_string())
                        }
                        Encoding::TooLittle => {
                            return Copy::Unconfirmed(
                                "the new copy has too little sound to compare".to_string(),
                            )
                        }
                    },
                }
            }
            if let Err(e) = env.tools.copy_tags(&target.path, &new) {
                return Copy::Trouble(format!("its tags could not be copied: {e}"));
            }
            env.verify(&new)
        })
        .await
        .unwrap_or_else(|| Copy::Trouble("a repair step stopped".to_string()))
    }

    /// Whether the damaged file is as it was checked. `Err` says how the
    /// repair ends if not.
    fn as_checked(&self, target: &RepairTarget) -> Result<(), Repaired> {
        if self.tools.cloud_only(&target.path) {
            return Err(WAIT);
        }
        let now = match file_facts(&target.path) {
            Ok(now) => now,
            // Its folder (or drive) is away: look again later.
            Err(_) if !target.path.parent().is_some_and(Path::is_dir) => return Err(WAIT),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Repaired::Changed),
            Err(_) => return Err(WAIT),
        };
        if now == target.facts && can_show(&now) {
            return Ok(());
        }
        // Stopped just after an earlier swap: the file is the new copy.
        if target
            .copy
            .as_ref()
            .is_some_and(|c| same_bytes(&target.path, &c.path))
        {
            return Err(Repaired::Done);
        }
        Err(if can_show(&now) {
            Repaired::Changed
        } else {
            Repaired::CannotShow
        })
    }

    /// One swap, holding the file's own write lock. The last looks (stopped?
    /// is the private copy still the file that passed?) are made with the
    /// lock held, immediately before the replace: waiting for the lock can
    /// take a long time.
    async fn swap(&self, target: &RepairTarget, copy: &VerifiedCopy) -> Option<Swap> {
        let held = crate::utils::file_locks::global().lock(&target.path).await;
        let (target, copy) = (target.clone(), copy.clone());
        self.blocking(move |env| {
            let _held = held;
            if env.stopped() {
                return Swap::Stopped;
            }
            // Nothing may have touched the copy since it passed.
            if file_facts(&copy.path).ok() != Some(copy.facts) {
                return Swap::CopyTouched;
            }
            Swap::Tried(env.tools.replace(
                &target.path,
                &copy.path,
                &target.facts,
                target.pending.as_ref(),
            ))
        })
        .await
    }

    /// Repairs one file. `target` is updated with what must be remembered.
    pub(crate) async fn repair(&self, target: &mut RepairTarget) -> Repaired {
        let mut tries = 0;
        let mut bad = false;
        loop {
            if self.stopped() {
                return Repaired::Stopped;
            }
            let probe = target.clone();
            match self.blocking(move |env| env.as_checked(&probe)).await {
                Some(Ok(())) => {}
                Some(Err(end)) => return end,
                None => return WAIT,
            }
            // A copy kept from before is checked again, and must be the very
            // file that passed.
            let kept = match target.copy.clone() {
                Some(copy) if file_facts(&copy.path).ok() == Some(copy.facts) => {
                    let path = copy.path.clone();
                    match self.blocking(move |env| env.verify(&path)).await {
                        Some(Copy::Good(copy)) => Some(copy),
                        Some(Copy::Stopped) => return Repaired::Stopped,
                        _ => None,
                    }
                }
                _ => None,
            };
            let copy = match kept {
                Some(copy) => copy,
                None => {
                    target.copy = None;
                    if let Some(search) = &target.aac {
                        if search.to_try.is_empty() {
                            return Repaired::Unconfirmed;
                        }
                        if search.downloads >= MOST_AAC_DOWNLOADS {
                            return Repaired::GaveUp { bad_copies: bad };
                        }
                    }
                    let result = self.new_copy(target).await;
                    if target.aac.is_some() {
                        // The downloads used are remembered at once.
                        note_repair(&self.data_dir, target);
                    }
                    match result {
                        Copy::Good(copy) => copy,
                        Copy::Offline => return WAIT,
                        Copy::Stopped => return Repaired::Stopped,
                        Copy::CompareFailed(why) => {
                            log::warn!("Repair of {}: {why}", target.path.display());
                            return if target.runs_left > 0 {
                                Repaired::Later { used_a_try: true }
                            } else {
                                Repaired::Unconfirmed
                            };
                        }
                        Copy::Unconfirmed(why) => {
                            log::warn!("Repair of {}: {why}", target.path.display());
                            return Repaired::Unconfirmed;
                        }
                        // Another format, not a damaged copy: on to the next
                        // kind. It uses none of the tries at once.
                        Copy::OtherKind(why) => {
                            log::info!("Repair of {}: {why}", target.path.display());
                            if let Some(search) = target.aac.as_mut() {
                                if !search.to_try.is_empty() {
                                    search.to_try.remove(0);
                                }
                            }
                            note_repair(&self.data_dir, target);
                            continue;
                        }
                        Copy::Bad(why) | Copy::Trouble(why) if tries < self.immediate => {
                            log::warn!("Repair of {}: {why}", target.path.display());
                            tries += 1;
                            continue;
                        }
                        Copy::Bad(why) => {
                            log::warn!("Repair of {}: {why}", target.path.display());
                            bad = true;
                            break;
                        }
                        Copy::Trouble(why) => {
                            log::warn!("Repair of {}: {why}", target.path.display());
                            break;
                        }
                    }
                }
            };
            // Remembered before the swap, so a crash here is picked up.
            target.copy = Some(copy.clone());
            note_repair(&self.data_dir, target);
            return match self.swap(target, &copy).await {
                Some(Swap::Stopped) => Repaired::Stopped,
                Some(Swap::CopyTouched) => {
                    target.copy = None;
                    if tries < self.immediate {
                        tries += 1;
                        continue;
                    }
                    break;
                }
                Some(Swap::Tried(Ok(()))) => Repaired::Done,
                Some(Swap::Tried(Err(NotReplaced::CloudOnly | NotReplaced::NotReady))) | None => {
                    WAIT
                }
                Some(Swap::Tried(Err(NotReplaced::Failed(failure)))) => {
                    self.after_failure(target, failure)
                }
            };
        }
        // No good copy this time.
        let spent = target
            .aac
            .as_ref()
            .is_some_and(|search| search.downloads >= MOST_AAC_DOWNLOADS);
        if !bad && !spent && target.runs_left > 0 {
            Repaired::Later { used_a_try: true }
        } else {
            Repaired::GaveUp { bad_copies: bad }
        }
    }

    fn after_failure(&self, target: &mut RepairTarget, failure: SaveFailure) -> Repaired {
        if let Some(error) = failure.error() {
            log::warn!("Repair of {}: {error}", target.path.display());
        }
        // Final, whatever caused it: new facts are never taken in answer.
        if matches!(failure.error(), Some(SaveError::ChangedSinceChecked { .. })) {
            return match file_facts(&target.path) {
                Ok(now) if !can_show(&now) => Repaired::CannotShow,
                _ => Repaired::Changed,
            };
        }
        match failure {
            SaveFailure::RetryLater { pending, .. } => {
                // The same facts go with it next time. The library counts
                // these tries itself.
                target.pending = Some(pending);
                WAIT
            }
            SaveFailure::Cancelled { .. } => Repaired::Stopped,
            _ => Repaired::CouldNotReplace,
        }
    }

    /// Repairs each target in turn, remembering what is left to do and
    /// forgetting the records of the files repaired. Stops repairing a
    /// download's files after [`MOST_BAD_FILES`] of them got damaged copies.
    pub(crate) async fn repair_all(
        &self,
        targets: Vec<RepairTarget>,
        mut progress: impl FnMut(usize),
    ) -> Vec<(RepairTarget, Repaired)> {
        let mut bad: HashMap<String, usize> = HashMap::new();
        let mut results = Vec::new();
        let total = targets.len();
        for mut target in targets {
            progress(total - results.len());
            note_repair(&self.data_dir, &target);
            let held_back = bad.get(&target.download).copied().unwrap_or(0) >= MOST_BAD_FILES;
            let end = if held_back {
                WAIT
            } else {
                self.repair(&mut target).await
            };
            if end == (Repaired::GaveUp { bad_copies: true }) {
                *bad.entry(target.download.clone()).or_default() += 1;
            }
            self.settle(&mut target, &end);
            results.push((target, end));
        }
        results
    }

    /// Records the end of one repair.
    fn settle(&self, target: &mut RepairTarget, end: &Repaired) {
        match end {
            Repaired::Later { .. } | Repaired::Stopped => {
                // A copy is kept only to finish the swap itself later.
                let keep_copy = matches!(end, Repaired::Later { .. }) && target.copy.is_some();
                if !keep_copy {
                    target.copy = None;
                    remove_private(&self.cache_dir, &target.id);
                }
                if *end == (Repaired::Later { used_a_try: true }) {
                    target.runs_left = target.runs_left.saturating_sub(1);
                }
                note_repair(&self.data_dir, target);
            }
            _ => {
                finish_file(
                    &self.data_dir,
                    &target.path,
                    &target.download,
                    *end != Repaired::Done,
                );
                remove_private(&self.cache_dir, &target.id);
                if *end == Repaired::Done {
                    let lost = forget_checks(
                        std::slice::from_ref(&target.path),
                        &target.root,
                        &self.data_dir,
                    );
                    if !lost.is_empty() {
                        log::warn!(
                            "The old check record of {} could not be removed",
                            target.path.display()
                        );
                    }
                }
            }
        }
    }
}

/// The one line the person reads about a repair.
pub(crate) fn message(name: &str, end: &Repaired) -> String {
    match end {
        Repaired::Done => format!(
            "\"{name}\" was damaged, so MeedyaDL downloaded it again and put the good copy \
             in its place."
        ),
        Repaired::Later { .. } | Repaired::Stopped => format!(
            "\"{name}\" is damaged. MeedyaDL will download it again and replace it by itself \
             next time it starts."
        ),
        Repaired::GaveUp { .. } => format!(
            "\"{name}\" is damaged, and MeedyaDL could not get a good copy after several \
             tries. It was kept as it is."
        ),
        Repaired::Changed => format!(
            "\"{name}\" failed its check, but MeedyaDL could not confirm the file is \
             unchanged, so it was left as it is."
        ),
        Repaired::CannotShow => format!(
            "\"{name}\" failed its check, but its drive cannot show whether it has changed, \
             so MeedyaDL left it as it is."
        ),
        Repaired::CouldNotReplace => format!(
            "\"{name}\" is damaged, and MeedyaDL could not replace it. It was kept as it is."
        ),
        Repaired::Unconfirmed => unidentified_message(name, Unidentified::Format),
    }
}

/// The line when repair is switched off.
pub(crate) fn off_message(name: &str) -> String {
    format!(
        "\"{name}\" failed its check and may be damaged. It was kept as it is (automatic \
         repair is off)."
    )
}

/// The line when a damaged file cannot be identified well enough to repair.
pub(crate) fn unidentified_message(name: &str, why: Unidentified) -> String {
    let video = is_video_name(Path::new(name));
    let thing = if video { "video" } else { "song" };
    match why {
        Unidentified::Format => {
            let format = if video {
                "video format"
            } else {
                "sound format"
            };
            format!(
                "\"{name}\" is damaged, and MeedyaDL cannot confirm its exact {format}, so it \
                 cannot be sure a new copy would match. It was kept as it is."
            )
        }
        Unidentified::Tags => format!(
            "\"{name}\" is too badly damaged for MeedyaDL to read its details, so it was \
             kept as it is."
        ),
        Unidentified::Number => format!(
            "\"{name}\" is damaged, and MeedyaDL cannot tell which {thing} it is, so it was \
             kept as it is."
        ),
        Unidentified::Link => format!(
            "\"{name}\" is damaged, and MeedyaDL cannot ask Apple Music for just this \
             {thing}, so it was kept as it is."
        ),
    }
}

/// The line for a failed file that no repair could be planned for.
fn not_repairable_message(name: &str, why: &NotRepairable) -> String {
    match why {
        NotRepairable::Unidentified(why, _) => unidentified_message(name, *why),
        NotRepairable::Changed => message(name, &Repaired::Changed),
        NotRepairable::CannotShow => message(name, &Repaired::CannotShow),
        NotRepairable::CloudOnly => message(name, &WAIT),
        // Planning stopped part-way, which only a fault inside it does (a
        // badly damaged file can fault the tag reader).
        NotRepairable::Stopped => unidentified_message(name, Unidentified::Tags),
    }
}

/// The line for a failed file MeedyaDL cannot show it wrote in this
/// download.
pub(crate) fn not_ours_message(name: &str) -> String {
    format!(
        "\"{name}\" failed its check and may be damaged. MeedyaDL cannot show it saved this \
         file in this download, so it kept it as it is."
    )
}

/// The line for files that could not be checked.
pub(crate) fn will_check_message(count: usize) -> String {
    format!("MeedyaDL could not check {count} file(s) yet; it will check them by itself.")
}

// ============================================================
// After a check, and at start-up
// ============================================================

/// Remembers files to check in a later run, after forgetting those in
/// `done` (checked in this run), as one change.
pub(crate) fn note_checks(
    data_dir: &Path,
    source: &Source<'_>,
    done: &[PathBuf],
    files: Vec<(PathBuf, FileFacts)>,
) {
    if done.is_empty() && files.is_empty() {
        return;
    }
    let mut told = Vec::new();
    update(data_dir, |pending| {
        pending.checks.retain(|c| !done.contains(&c.path));
        for (path, facts) in files {
            told.extend(pending.take_over(&path, source.download));
            pending.checks.push(PendingCheck {
                download: source.download.to_string(),
                path,
                root: source.root.to_path_buf(),
                urls: source.urls.to_vec(),
                overrides: source.overrides.cloned(),
                facts,
                runs_left: source.runs,
            });
        }
    });
    if let Some(line) = replaced_line(&told) {
        crate::utils::tag_save::tell_activity_log(&line);
    }
}

/// The files a run's checks reached an answer for (or could not check): all
/// but those stopped before their check ended, which stay noted.
fn answered(reports: &[CheckReport]) -> Vec<PathBuf> {
    reports
        .iter()
        .filter(|r| r.outcome != Outcome::Cancelled)
        .map(|r| r.path.clone())
        .collect()
}

/// For a download that could not be checked at all (no FFmpeg): remembers
/// its files, to be checked in a later run.
pub(crate) fn remember_unchecked(
    data_dir: &Path,
    source: &Source<'_>,
    facts: &HashMap<PathBuf, FileFacts>,
    not_ours: &std::collections::HashSet<PathBuf>,
    reports: Vec<CheckReport>,
) -> Handled {
    let files: Vec<_> = reports
        .iter()
        .filter(|r| matches!(r.outcome, Outcome::CouldNotRun { .. }))
        // A file MeedyaDL cannot show it saved is never looked at later: a
        // later check that failed would lead to replacing it.
        .filter(|r| !not_ours.contains(&r.path))
        .filter_map(|r| facts.get(&r.path).map(|f| (r.path.clone(), *f)))
        .collect();
    let count = files.len();
    note_checks(data_dir, source, &answered(&reports), files);
    Handled {
        reports,
        log: Vec::new(),
        all_failures_pending: false,
        warnings: (count > 0)
            .then(|| will_check_message(count))
            .into_iter()
            .collect(),
    }
}

/// What a download's checks led to.
#[derive(Debug, Default)]
pub(crate) struct Handled {
    /// The reports, with each repaired file now passing.
    pub reports: Vec<CheckReport>,
    /// Lines for the activity log only (files repaired).
    pub log: Vec<String>,
    /// Lines the download keeps as warnings.
    pub warnings: Vec<String>,
    /// Files failed, and every one of them still has a repair to come.
    pub all_failures_pending: bool,
}

/// What is known about a finished check of a download.
#[derive(Debug)]
pub(crate) struct CheckedDownload<'a> {
    pub source: Source<'a>,
    /// Each file's facts, taken just before its check.
    pub facts: &'a HashMap<PathBuf, FileFacts>,
    /// Files MeedyaDL cannot show it saved in this download.
    pub not_ours: &'a std::collections::HashSet<PathBuf>,
    /// Whether the person leaves automatic repair on.
    pub repair: bool,
}

impl RepairEnv {
    fn recheck(&self, path: &Path) -> Option<CheckReport> {
        let expect = download_check::expect_for(path, None)?;
        let request = CheckRequest {
            path,
            expect,
            depths: repair_depths(self.depths),
            cancel: Some(&self.cancel),
        };
        let retries = RetrySettings {
            immediate: self.immediate,
            ..RetrySettings::default()
        };
        Some(check_with_retries(
            self.checker.as_ref(),
            &request,
            &retries,
        ))
    }

    /// A target for a file that failed a full check, or the line saying why
    /// there is none.
    async fn plan(
        &self,
        source: &Source<'_>,
        path: &Path,
        facts: FileFacts,
    ) -> Result<RepairTarget, NotRepairable> {
        let owned = (
            source.download.to_string(),
            source.urls.to_vec(),
            source.overrides.cloned(),
            source.root.to_path_buf(),
            source.runs,
        );
        let file = path.to_path_buf();
        self.blocking(move |env| {
            let (download, urls, overrides, root, runs) = owned;
            let source = Source {
                download: &download,
                urls: &urls,
                overrides: overrides.as_ref(),
                root: &root,
                runs,
            };
            plan_repair(env.tools.as_ref(), &source, &file, &facts)
        })
        .await
        .unwrap_or(Err(NotRepairable::Stopped))
    }

    /// Acts on a download's checks: repairs what failed a full check, and
    /// remembers what could not be checked.
    pub(crate) async fn handle_check(
        &self,
        download: &CheckedDownload<'_>,
        mut reports: Vec<CheckReport>,
        progress: impl FnMut(usize),
    ) -> Handled {
        let source = &download.source;
        let mut warnings = Vec::new();
        let mut targets = Vec::new();
        let mut waiting: Vec<(PathBuf, FileFacts)> = Vec::new();
        for report in &mut reports {
            if !matches!(report.outcome, Outcome::Failed { .. }) {
                continue;
            }
            let path = report.path.clone();
            let name = download_check::file_label(&path);
            if download.not_ours.contains(&path) {
                warnings.push(not_ours_message(&name));
                continue;
            }
            if !was_full_check(&path, &self.depths) {
                // A lowered check is not a reason to replace anything: look
                // again properly.
                let file = path.clone();
                match self.blocking(move |env| env.recheck(&file)).await.flatten() {
                    Some(again) => *report = again,
                    None => continue,
                }
                if report.outcome == Outcome::Passed {
                    forget_checks(std::slice::from_ref(&path), source.root, &self.data_dir);
                }
                if !matches!(report.outcome, Outcome::Failed { .. }) {
                    continue;
                }
            }
            if !download.repair {
                warnings.push(off_message(&name));
                continue;
            }
            let Some(facts) = download.facts.get(&path).copied() else {
                warnings.push(message(&name, &Repaired::Changed));
                continue;
            };
            // Stopped (cancelled or quitting): plan it at the next start.
            if self.stopped() {
                waiting.push((path, facts));
                continue;
            }
            match self.plan(source, &path, facts).await {
                Ok(target) => targets.push(target),
                Err(why) => {
                    if let NotRepairable::Unidentified(_, detail) = &why {
                        log::info!("Not repairing {}: {detail}", path.display());
                    }
                    warnings.push(not_repairable_message(&name, &why));
                    if why == NotRepairable::CloudOnly {
                        waiting.push((path, facts));
                    }
                }
            }
        }

        let results = self.repair_all(targets, progress).await;
        let mut log_lines = Vec::new();
        let mut still_to_come = std::collections::HashSet::new();
        for (target, end) in results {
            if matches!(end, Repaired::Later { .. } | Repaired::Stopped) {
                still_to_come.insert(target.path.clone());
            }
            let line = message(&download_check::file_label(&target.path), &end);
            if end == Repaired::Done {
                log_lines.push(line);
                if let Some(report) = reports.iter_mut().find(|r| r.path == target.path) {
                    report.outcome = Outcome::Passed;
                }
            } else {
                warnings.push(line);
            }
        }

        let unchecked: Vec<(PathBuf, FileFacts)> = reports
            .iter()
            .filter(|r| matches!(r.outcome, Outcome::CouldNotRun { .. }))
            .filter(|r| !download.not_ours.contains(&r.path))
            .filter_map(|r| {
                download
                    .facts
                    .get(&r.path)
                    .map(|facts| (r.path.clone(), *facts))
            })
            .collect();
        if !unchecked.is_empty() {
            warnings.push(will_check_message(unchecked.len()));
        }
        waiting.extend(unchecked);
        note_checks(&self.data_dir, source, &answered(&reports), waiting);
        let mut failed = reports
            .iter()
            .filter(|r| matches!(r.outcome, Outcome::Failed { .. }))
            .peekable();
        let all_failures_pending =
            failed.peek().is_some() && failed.all(|r| still_to_come.contains(&r.path));
        Handled {
            all_failures_pending,
            reports,
            log: log_lines,
            warnings,
        }
    }

    /// What earlier runs left to do: checks that could not be made, then
    /// repairs.
    pub(crate) async fn run_pending(&self, repair: bool) -> PendingRun {
        remove_unowned_folders(&self.data_dir, &self.cache_dir);
        let mut run = PendingRun::default();
        let pending = match load(&self.data_dir) {
            Ok(pending) => pending,
            Err(e) => {
                run.lines.push(e);
                return run;
            }
        };
        let mut targets = Vec::new();
        if repair {
            targets = pending.repairs;
        } else {
            for target in pending.repairs {
                self.drop_repair(target, &mut run.lines).await;
            }
        }
        for check in pending.checks {
            if self.stopped() {
                break;
            }
            let name = download_check::file_label(&check.path);
            let probe = check.clone();
            let looked = self
                .blocking(move |env| env.look_at(&probe))
                .await
                .unwrap_or(Looked::Keep);
            let given_up = format!(
                "\"{name}\" could not be checked after several tries, so MeedyaDL stopped \
                 trying. It was kept as it is."
            );
            let finish = |for_good| {
                finish_file(&self.data_dir, &check.path, &check.download, for_good);
            };
            match looked {
                Looked::Keep => {}
                Looked::UsedATry => {
                    let mut last = false;
                    update(&self.data_dir, |pending| {
                        for c in &mut pending.checks {
                            if c.path == check.path {
                                c.runs_left = c.runs_left.saturating_sub(1);
                                last = c.runs_left == 0;
                            }
                        }
                        if last {
                            pending.checks.retain(|c| c.path != check.path);
                            pending.stays_failed(&check.download);
                        }
                    });
                    if last {
                        run.lines.push(given_up);
                    }
                }
                Looked::Unsupported => {
                    finish(true);
                    run.lines.push(given_up);
                }
                Looked::Changed => {
                    finish(true);
                    run.lines.push(format!(
                        "\"{name}\" was changed after MeedyaDL saved it (for example by a \
                         newer download of the same song), so MeedyaDL did not check it \
                         again."
                    ));
                }
                Looked::Gone => {
                    finish(true);
                    run.lines.push(format!(
                        "\"{name}\" is no longer there, so it was not checked."
                    ));
                }
                Looked::Passed => {
                    forget_checks(
                        std::slice::from_ref(&check.path),
                        &check.root,
                        &self.data_dir,
                    );
                    finish(false);
                    run.lines.push(format!("\"{name}\" passed its check."));
                }
                Looked::Failed(report) => {
                    record_checks(
                        std::slice::from_ref(report.as_ref()),
                        &check.root,
                        &self.data_dir,
                    );
                    if !repair {
                        finish(true);
                        run.lines.push(off_message(&name));
                        continue;
                    }
                    // Stopped: the check stays, to be planned next time.
                    if self.stopped() {
                        break;
                    }
                    let source = Source {
                        download: &check.download,
                        urls: &check.urls,
                        overrides: check.overrides.as_ref(),
                        root: &check.root,
                        runs: check.runs_left,
                    };
                    match self.plan(&source, &check.path, check.facts).await {
                        Ok(target) => targets.push(target),
                        Err(NotRepairable::CloudOnly) => {}
                        Err(why) => {
                            finish(true);
                            run.lines.push(not_repairable_message(&name, &why));
                        }
                    }
                }
            }
        }
        if repair && !self.stopped() {
            for (target, end) in self.repair_all(targets, |_| {}).await {
                run.lines
                    .push(message(&download_check::file_label(&target.path), &end));
            }
        }
        // A failed download with nothing of its own left to do, and nothing
        // given up on, had every damaged file repaired.
        update(&self.data_dir, |pending| {
            let owns = |p: &Pending, download: &str| {
                p.repairs.iter().any(|r| r.download == download)
                    || p.checks.iter().any(|c| c.download == download)
            };
            let (waiting, repaired): (Vec<_>, Vec<_>) = std::mem::take(&mut pending.failed_items)
                .into_iter()
                .partition(|f| owns(pending, &f.download));
            pending.failed_items = waiting;
            run.repaired = repaired;
        });
        run
    }

    /// Drops one waiting repair because repair is off, and says so.
    async fn drop_repair(&self, target: RepairTarget, lines: &mut Vec<String>) {
        // The library is part-way through trying the swap again: leave it.
        if target.pending.is_some() {
            return;
        }
        let probe = target.clone();
        let swapped =
            self.blocking(move |env| env.as_checked(&probe)).await == Some(Err(Repaired::Done));
        let name = download_check::file_label(&target.path);
        // Stopped just after an earlier swap, it is the good copy already.
        lines.push(if swapped {
            message(&name, &Repaired::Done)
        } else {
            off_message(&name)
        });
        finish_file(&self.data_dir, &target.path, &target.download, !swapped);
        remove_private(&self.cache_dir, &target.id);
    }

    /// Looks at a file that could not be checked before.
    fn look_at(&self, check: &PendingCheck) -> Looked {
        if self.tools.cloud_only(&check.path) {
            return Looked::Keep;
        }
        match file_facts(&check.path) {
            // Changed since MeedyaDL saved it: no longer MeedyaDL's to act
            // on. Its record stays.
            Ok(now) if now != check.facts => return Looked::Changed,
            Ok(_) => {}
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && check.path.parent().is_some_and(Path::is_dir) =>
            {
                return Looked::Gone
            }
            Err(_) => return Looked::Keep,
        }
        let Some(report) = self.recheck(&check.path) else {
            return Looked::Unsupported;
        };
        match &report.outcome {
            Outcome::Passed => Looked::Passed,
            Outcome::Failed { .. } => Looked::Failed(Box::new(report)),
            Outcome::CouldNotRun {
                why: CannotRun::ToolMissing { .. },
                ..
            }
            | Outcome::Cancelled => Looked::Keep,
            _ => Looked::UsedATry,
        }
    }
}

/// What a start-up run over earlier work led to.
#[derive(Debug, Default)]
pub(crate) struct PendingRun {
    /// Lines for the activity log.
    pub lines: Vec<String>,
    /// Failed downloads whose damaged files have now all been repaired.
    pub repaired: Vec<FailedItem>,
}

/// What a second look at an unchecked file found.
enum Looked {
    Keep,
    UsedATry,
    Changed,
    Gone,
    /// This kind of file cannot be checked.
    Unsupported,
    Passed,
    Failed(Box<CheckReport>),
}

#[cfg(test)]
#[path = "repair_tests.rs"]
mod tests;
