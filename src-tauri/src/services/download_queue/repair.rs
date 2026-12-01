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

/// The song number, rating and format a file states. `song_id` supplies the
/// number only when the file has none of its own.
///
/// A format is told only where the file itself shows it: Lossless, Dolby
/// Atmos, Dolby Digital, or a video's picture codec. The AAC kinds (plain,
/// binaural, downmix) look alike inside the file, so they cannot be
/// confirmed and are never repaired.
///
/// # Errors
///
/// What cannot be told, for the log.
pub(crate) fn read_identity(
    path: &Path,
    signature: Option<Signature>,
    song_id: impl FnOnce() -> Option<String>,
) -> Result<Identity, String> {
    use crate::services::library_check::judge::Format;
    let tag =
        mp4ameta::Tag::read_from_path(path).map_err(|e| format!("its tags cannot be read: {e}"))?;
    let song_id = crate::services::metadata_tag_service::song_id_of(&tag)
        .or_else(song_id)
        .ok_or_else(|| "it carries no song or video number".to_string())?;
    let rating = tag.advisory_rating().map(|r| r.code());
    let signature = signature.ok_or_else(|| "its format cannot be read".to_string())?;
    let video = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mp4") || e.eq_ignore_ascii_case("m4v"));
    let wanted = if video {
        match signature.video.as_slice() {
            [(codec, _, _)] if codec == "h264" => Wanted::Video(VideoCodec::H264),
            [(codec, _, _)] if codec == "hevc" => Wanted::Video(VideoCodec::H265),
            _ => return Err("its picture format cannot be told".to_string()),
        }
    } else {
        let found = crate::services::library_check::read::read_found_file(path);
        let (codec, name) = match found.format {
            Format::Lossless => (SongCodec::Alac, "alac"),
            Format::Atmos => (SongCodec::Atmos, "eac3"),
            Format::Lossy(ref kind) if kind == SongCodec::Ac3.to_cli_string() => {
                (SongCodec::Ac3, "ac3")
            }
            _ => {
                return Err("which kind of AAC (or other format) it is cannot be told \
                            from the file"
                    .to_string())
            }
        };
        if !matches!(signature.audio.as_slice(), [(c, ..)] if c == name) {
            return Err("its sound does not match its stated format".to_string());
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

/// How a new copy differs from what the damaged file was, or `None` when it
/// is the same item in the same format.
fn difference(damaged: &Identity, copy: &Identity) -> Option<&'static str> {
    if copy.song_id != damaged.song_id {
        Some("it is a different song or video")
    } else if copy.rating != damaged.rating {
        Some("it is a different Clean or Explicit version")
    } else if copy.wanted != damaged.wanted || copy.signature != damaged.signature {
        Some("it is in a different format")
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

/// Everything still to do.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(crate) struct Pending {
    #[serde(default)]
    pub repairs: Vec<RepairTarget>,
    #[serde(default)]
    pub checks: Vec<PendingCheck>,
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

/// Puts `target` in the record, in place of any entry for the same file, or
/// removes that entry (`None`).
fn note_repair(data_dir: &Path, path: &Path, target: Option<&RepairTarget>) {
    update(data_dir, |pending| {
        pending.repairs.retain(|r| r.path != path);
        pending.checks.retain(|c| c.path != path);
        pending.repairs.extend(target.cloned());
    });
}

// ============================================================
// Planning
// ============================================================

/// Why a failed file is not being repaired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NotRepairable {
    /// Its song or format cannot be told. The reason is for the log.
    Unidentified(String),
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
        .or_else(|| (parsed.content_type == "album").then(|| parsed.album_id.clone()))?;
    crate::services::duplicate_detector::build_track_url(
        &parsed.storefront,
        &album,
        &identity.song_id,
    )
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
    .map_err(NotRepairable::Unidentified)?;
    let link = item_link(path, &identity, source.urls).ok_or_else(|| {
        NotRepairable::Unidentified("no link for just this item can be made".to_string())
    })?;
    Ok(RepairTarget {
        id: uuid::Uuid::new_v4().to_string(),
        download: source.download.to_string(),
        path: path.to_path_buf(),
        root: source.root.to_path_buf(),
        overrides: source.overrides.cloned(),
        link,
        identity,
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
    /// Stopped by the person or by quitting.
    Stopped,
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

    /// Downloads a new copy and proves it.
    async fn new_copy(&self, target: &RepairTarget) -> Copy {
        remove_private(&self.cache_dir, &target.id);
        let folder = private_folder(&self.cache_dir, &target.id);
        if let Err(e) = std::fs::create_dir_all(&folder) {
            return Copy::Trouble(format!("no private folder could be made: {e}"));
        }
        let new = match self.tools.fetch(target, &folder, self.cancel.clone()).await {
            Ok(new) => new,
            Err(FetchError::Offline) => return Copy::Offline,
            Err(FetchError::Cancelled) => return Copy::Stopped,
            Err(FetchError::Failed(why)) => return Copy::Trouble(why),
        };
        if self.stopped() {
            return Copy::Stopped;
        }
        if !new.starts_with(&folder) {
            return Copy::Trouble("the new copy is not in its private folder".to_string());
        }
        let target = target.clone();
        self.blocking(move |env| {
            // Confirmed from the new copy itself, BEFORE the damaged file's
            // tags are copied onto it: afterwards it would only repeat them.
            let identity = match read_identity(&new, env.tools.signature(&new), || None) {
                Ok(identity) => identity,
                Err(why) => return Copy::Bad(format!("the new copy: {why}")),
            };
            if let Some(why) = difference(&target.identity, &identity) {
                return Copy::Bad(format!("the new copy cannot be used: {why}"));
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

    /// One swap, holding the file's own write lock.
    async fn swap(
        &self,
        target: &RepairTarget,
        copy: &VerifiedCopy,
    ) -> Option<Result<(), NotReplaced>> {
        let held = crate::utils::file_locks::global().lock(&target.path).await;
        let (target, copy) = (target.clone(), copy.clone());
        self.blocking(move |env| {
            let _held = held;
            env.tools.replace(
                &target.path,
                &copy.path,
                &target.facts,
                target.pending.as_ref(),
            )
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
                    match self.new_copy(target).await {
                        Copy::Good(copy) => copy,
                        Copy::Offline => return WAIT,
                        Copy::Stopped => return Repaired::Stopped,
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
            note_repair(&self.data_dir, &target.path, Some(target));
            if self.stopped() {
                return Repaired::Stopped;
            }
            // Nothing may have touched the copy since it passed.
            if file_facts(&copy.path).ok() != Some(copy.facts) {
                target.copy = None;
                if tries < self.immediate {
                    tries += 1;
                    continue;
                }
                break;
            }
            return match self.swap(target, &copy).await {
                Some(Ok(())) => Repaired::Done,
                Some(Err(NotReplaced::CloudOnly | NotReplaced::NotReady)) | None => WAIT,
                Some(Err(NotReplaced::Failed(failure))) => self.after_failure(target, failure),
            };
        }
        // No good copy this time.
        if !bad && target.runs_left > 0 {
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
            note_repair(&self.data_dir, &target.path, Some(&target));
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
                note_repair(&self.data_dir, &target.path, Some(target));
            }
            _ => {
                note_repair(&self.data_dir, &target.path, None);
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
    }
}

/// The line when repair is switched off.
pub(crate) fn off_message(name: &str) -> String {
    format!(
        "\"{name}\" failed its check and may be damaged. It was kept as it is (automatic \
         repair is off)."
    )
}

/// The line when the song or format cannot be told.
pub(crate) fn unidentified_message(name: &str) -> String {
    format!(
        "\"{name}\" is damaged, and MeedyaDL cannot tell exactly which song it is, so it was \
         kept as it is."
    )
}

/// The line for a failed file MeedyaDL cannot show it wrote in this
/// download.
pub(crate) fn not_ours_message(name: &str) -> String {
    format!(
        "\"{name}\" failed its check and may be damaged. MeedyaDL did not save it in this \
         download, so it was kept as it is."
    )
}

/// The line for files that could not be checked.
pub(crate) fn will_check_message(count: usize) -> String {
    format!("MeedyaDL could not check {count} file(s) yet; it will check them by itself.")
}

// ============================================================
// After a check, and at start-up
// ============================================================

/// How many files could not be checked.
fn could_not_check(reports: &[CheckReport]) -> usize {
    reports
        .iter()
        .filter(|r| matches!(r.outcome, Outcome::CouldNotRun { .. }))
        .count()
}

/// Remembers files to check in a later run.
fn note_checks(data_dir: &Path, source: &Source<'_>, files: Vec<(PathBuf, FileFacts)>) {
    if files.is_empty() {
        return;
    }
    update(data_dir, |pending| {
        for (path, facts) in files {
            pending.checks.retain(|c| c.path != path);
            pending.repairs.retain(|r| r.path != path);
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
}

/// For a download that could not be checked at all (no FFmpeg): remembers
/// its files, to be checked in a later run.
pub(crate) fn remember_unchecked(
    data_dir: &Path,
    source: &Source<'_>,
    facts: &HashMap<PathBuf, FileFacts>,
    reports: Vec<CheckReport>,
) -> Handled {
    let files = reports
        .iter()
        .filter(|r| matches!(r.outcome, Outcome::CouldNotRun { .. }))
        .filter_map(|r| facts.get(&r.path).map(|f| (r.path.clone(), *f)))
        .collect();
    note_checks(data_dir, source, files);
    let count = could_not_check(&reports);
    Handled {
        reports,
        log: Vec::new(),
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
        .unwrap_or_else(|| Err(NotRepairable::Unidentified("planning stopped".into())))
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
            match self.plan(source, &path, facts).await {
                Ok(target) => targets.push(target),
                Err(NotRepairable::Unidentified(why)) => {
                    log::info!("Not repairing {}: {why}", path.display());
                    warnings.push(unidentified_message(&name));
                }
                Err(NotRepairable::Changed) => {
                    warnings.push(message(&name, &Repaired::Changed));
                }
                Err(NotRepairable::CannotShow) => {
                    warnings.push(message(&name, &Repaired::CannotShow));
                }
                Err(NotRepairable::CloudOnly) => {
                    waiting.push((path, facts));
                    warnings.push(message(&name, &WAIT));
                }
            }
        }

        let results = self.repair_all(targets, progress).await;
        let mut log_lines = Vec::new();
        for (target, end) in results {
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
            .filter_map(|r| {
                download
                    .facts
                    .get(&r.path)
                    .map(|facts| (r.path.clone(), *facts))
            })
            .collect();
        let count = could_not_check(&reports);
        if count > 0 {
            warnings.push(will_check_message(count));
        }
        waiting.extend(unchecked);
        note_checks(&self.data_dir, source, waiting);
        Handled {
            reports,
            log: log_lines,
            warnings,
        }
    }

    /// What earlier runs left to do: checks that could not be made, then
    /// repairs. Returns the lines for the activity log.
    pub(crate) async fn run_pending(&self, repair: bool) -> Vec<String> {
        remove_unowned_folders(&self.data_dir, &self.cache_dir);
        let pending = match load(&self.data_dir) {
            Ok(pending) => pending,
            Err(e) => return vec![e],
        };
        let mut lines = Vec::new();
        let mut targets = pending.repairs.clone();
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
            match looked {
                Looked::Keep => {}
                Looked::UsedATry => {
                    update(&self.data_dir, |pending| {
                        for c in &mut pending.checks {
                            if c.path == check.path {
                                c.runs_left = c.runs_left.saturating_sub(1);
                            }
                        }
                        pending
                            .checks
                            .retain(|c| c.path != check.path || c.runs_left > 0);
                    });
                }
                Looked::Forget => note_repair(&self.data_dir, &check.path, None),
                Looked::Passed => {
                    forget_checks(
                        std::slice::from_ref(&check.path),
                        &check.root,
                        &self.data_dir,
                    );
                    note_repair(&self.data_dir, &check.path, None);
                    lines.push(format!("\"{name}\" passed its check."));
                }
                Looked::Failed(report) => {
                    record_checks(
                        std::slice::from_ref(report.as_ref()),
                        &check.root,
                        &self.data_dir,
                    );
                    if !repair {
                        note_repair(&self.data_dir, &check.path, None);
                        lines.push(off_message(&name));
                        continue;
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
                            note_repair(&self.data_dir, &check.path, None);
                            lines.push(match why {
                                NotRepairable::Changed => message(&name, &Repaired::Changed),
                                NotRepairable::CannotShow => message(&name, &Repaired::CannotShow),
                                _ => unidentified_message(&name),
                            });
                        }
                    }
                }
            }
        }
        if repair && !self.stopped() {
            for (target, end) in self.repair_all(targets, |_| {}).await {
                lines.push(message(&download_check::file_label(&target.path), &end));
            }
        }
        lines
    }

    /// Looks at a file that could not be checked before.
    fn look_at(&self, check: &PendingCheck) -> Looked {
        if self.tools.cloud_only(&check.path) {
            return Looked::Keep;
        }
        match file_facts(&check.path) {
            // Changed since MeedyaDL saved it: no longer MeedyaDL's to act
            // on. Its record stays.
            Ok(now) if now != check.facts => return Looked::Forget,
            Ok(_) => {}
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && check.path.parent().is_some_and(Path::is_dir) =>
            {
                return Looked::Forget
            }
            Err(_) => return Looked::Keep,
        }
        let Some(report) = self.recheck(&check.path) else {
            return Looked::Forget;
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

/// What a second look at an unchecked file found.
enum Looked {
    Keep,
    UsedATry,
    Forget,
    Passed,
    Failed(Box<CheckReport>),
}

#[cfg(test)]
#[path = "repair_tests.rs"]
mod tests;
