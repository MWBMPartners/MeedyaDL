// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

//! "Fill gaps": finishes the after-download steps an album is still missing,
//! from the Library page, with no download at all (#759 part B, D-142).
//!
//! What it does, and what it never does:
//!
//! * It looks at the album's gap report (`enrichment_gaps`) and, for each step
//!   the report calls missing AND that is switched on in today's settings,
//!   does that step again. A step switched off is never run (current settings
//!   only), and a step the report cannot judge is left alone.
//! * It only ADDS or REFRESHES what a step makes: lyrics files beside the
//!   songs, loudness and fingerprint tags, a missing cover picture. It never
//!   renames or moves a file or folder, and never deletes one.
//! * It never starts a download program and never makes the extra-format
//!   copies. Steps that need a download (word-by-word lyrics from the
//!   download program, the lyrics fallback, music videos, animated covers) stay
//!   with **Re-download**.
//! * It reuses the code the download itself uses: the per-file lyrics steps,
//!   the app-wide per-file write lock, the safe tag saving, the cover
//!   fallback. Nothing here writes a tag itself.
//! * It runs in the queue's maintenance slot, so it never runs while a
//!   download, its extra copies or its after-download work are running.
//! * Afterwards it saves what it did into the album's records
//!   (`record_stages`), so Library Scan shows the step as complete.
//!
//! A source-text test pins the "never" list: this file's code has no
//! download-program call and no rename or delete.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::models::manifest::ManifestFile;
use crate::models::settings::AppSettings;
use crate::services::enrichment_gaps::{
    collect_audio_files, scan_album_dir, EnrichmentGapReport, EnrichmentStage,
};
use crate::services::enrichment_record::{Outcome, StageLog};

/// How long a fill waits for the queue's slot before it gives up and says so.
const SLOT_WAIT: Duration = Duration::from_secs(15 * 60);
/// How often it looks again while waiting.
const SLOT_POLL: Duration = Duration::from_secs(2);

/// The steps Fill gaps can do without a download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillStep {
    EnhancedLrc,
    WebVtt,
    RichSrt,
    Ass,
    Lyricsfile,
    AcoustId,
    ReplayGain,
    Cover,
}

impl FillStep {
    /// The enrichment stage this step finishes.
    pub fn stage(self) -> EnrichmentStage {
        match self {
            Self::EnhancedLrc => EnrichmentStage::EnhancedLrc,
            Self::WebVtt => EnrichmentStage::WebVtt,
            Self::RichSrt => EnrichmentStage::RichSrt,
            Self::Ass => EnrichmentStage::AssSubtitles,
            Self::Lyricsfile => EnrichmentStage::Lyricsfile,
            Self::AcoustId => EnrichmentStage::AcoustId,
            Self::ReplayGain => EnrichmentStage::ReplayGain,
            Self::Cover => EnrichmentStage::StaticCoverFallback,
        }
    }

    /// Every step, in the order the download runs them.
    pub const ALL: &'static [FillStep] = &[
        Self::Cover,
        Self::EnhancedLrc,
        Self::RichSrt,
        Self::WebVtt,
        Self::Ass,
        Self::Lyricsfile,
        Self::AcoustId,
        Self::ReplayGain,
    ];
}

/// Which steps are switched on in today's settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Switches {
    pub enhanced_lrc: bool,
    pub keep_sidecar: bool,
    pub webvtt: bool,
    pub rich_srt: bool,
    pub ass: bool,
    pub lyricsfile: bool,
    pub acoustid: bool,
    pub replaygain: bool,
    pub cover: bool,
    /// Steps Fill gaps cannot do itself, but whose being switched off
    /// still means they are not gaps (they need a download).
    pub lyrics_fallback: bool,
    pub animated_artwork: bool,
    pub music_videos: bool,
}

impl Switches {
    /// Reads the switches from the saved settings. AcoustID counts as on
    /// only when a key is available (`has_acoustid_key`).
    pub fn from_settings(s: &AppSettings, has_acoustid_key: bool) -> Self {
        Self {
            enhanced_lrc: s.enhanced_lrc,
            keep_sidecar: s.keep_lyrics_sidecar,
            webvtt: s.generate_webvtt,
            rich_srt: s.generate_rich_srt,
            ass: s.generate_ass,
            lyricsfile: s.generate_lyricsfile,
            acoustid: s.acoustid_enabled && has_acoustid_key,
            replaygain: s.replaygain_enabled,
            cover: s.save_cover,
            lyrics_fallback: s.lyrics_fallback_enabled,
            animated_artwork: s.animated_artwork_enabled,
            music_videos: s.music_video_companion,
        }
    }

    /// True when `stage` is one Fill gaps could do but is switched off now.
    /// A step switched off is left alone everywhere (D-142).
    pub fn is_switched_off_stage(self, stage: EnrichmentStage) -> bool {
        match stage {
            EnrichmentStage::LyricsFallback => return !self.lyrics_fallback,
            EnrichmentStage::AnimatedArtworkSquare | EnrichmentStage::AnimatedArtworkPortrait => {
                return !self.animated_artwork
            }
            EnrichmentStage::MusicVideoCompanion => return !self.music_videos,
            _ => {}
        }
        FillStep::ALL
            .iter()
            .any(|&step| step.stage() == stage && !self.is_on(step))
    }

    fn is_on(self, step: FillStep) -> bool {
        match step {
            FillStep::EnhancedLrc => self.enhanced_lrc,
            // The later lyrics files are only made when separate files are kept.
            FillStep::WebVtt => self.webvtt && self.keep_sidecar,
            FillStep::RichSrt => self.rich_srt && self.keep_sidecar,
            FillStep::Ass => self.ass && self.keep_sidecar,
            FillStep::Lyricsfile => self.lyricsfile && self.keep_sidecar,
            FillStep::AcoustId => self.acoustid,
            FillStep::ReplayGain => self.replaygain,
            FillStep::Cover => self.cover,
        }
    }
}

/// The steps to do: those the report calls missing and that are switched
/// on now. A step the report calls complete or cannot judge is left alone
/// ("when unsure, change nothing").
pub fn plan_steps(report: &EnrichmentGapReport, switches: Switches) -> Vec<FillStep> {
    FillStep::ALL
        .iter()
        .copied()
        .filter(|&step| {
            switches.is_on(step)
                && report
                    .stages
                    .iter()
                    .any(|s| s.stage == step.stage() && s.status == "missing")
        })
        .collect()
}

/// Turns every missing stage that is switched off now into "off" and
/// recounts, so a step nobody asked for never counts as a gap and never
/// stops an otherwise complete album reading "All complete".
pub fn leave_out_switched_off(report: &mut EnrichmentGapReport, switches: Switches) {
    for s in report.stages.iter_mut() {
        if s.status == "missing" && switches.is_switched_off_stage(s.stage) {
            s.status = "off";
        }
    }
    report.missing_count = report
        .stages
        .iter()
        .filter(|s| s.status == "missing")
        .count();
    report.complete_count = report
        .stages
        .iter()
        .filter(|s| s.status == "complete")
        .count();
    report.off_count = report.stages.iter().filter(|s| s.status == "off").count();
    report.unknown_count =
        report.stages.len() - report.missing_count - report.complete_count - report.off_count;
}

/// The labels of stages the report calls missing that Fill gaps does not do,
/// so the answer can point to Re-download. A stage that is switched off is
/// left out: a Re-download would not do it either.
pub fn left_for_redownload(
    report: &EnrichmentGapReport,
    done: &[FillStep],
    switches: Switches,
) -> Vec<String> {
    let handled: Vec<EnrichmentStage> = done.iter().map(|s| s.stage()).collect();
    report
        .stages
        .iter()
        .filter(|s| {
            s.status == "missing"
                && !handled.contains(&s.stage)
                && !switches.is_switched_off_stage(s.stage)
        })
        .map(|s| s.label.to_string())
        .collect()
}

/// The files in `audio` with no `<same name>.<extension>` beside them.
pub fn files_lacking_sidecar(audio: &[PathBuf], extension: &str) -> Vec<PathBuf> {
    audio
        .iter()
        .filter(|p| !p.with_extension(extension).exists())
        .cloned()
        .collect()
}

/// The `.m4a` files in `audio` that carry no tag `mean`/`name`.
pub fn files_lacking_tag(audio: &[PathBuf], mean: &str, name: &str) -> Vec<PathBuf> {
    let ident = mp4ameta::FreeformIdent::new_borrowed(mean, name);
    audio
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("m4a")))
        .filter(|p| {
            // A damaged file the tag library chokes on counts as lacking.
            !crate::utils::tag_save::read_tag_guarded(p)
                .map(|t| t.strings_of(&ident).next().is_some())
                .unwrap_or(false)
        })
        .cloned()
        .collect()
}

/// The same as [`files_lacking_tag`], run on a blocking thread so reading many
/// files never holds up the async runtime. A failed job counts every file as
/// lacking the tag.
pub async fn files_lacking_tag_blocking(audio: &[PathBuf], mean: &str, name: &str) -> Vec<PathBuf> {
    let (all, mean, name) = (audio.to_vec(), mean.to_string(), name.to_string());
    let fallback = audio.to_vec();
    tokio::task::spawn_blocking(move || files_lacking_tag(&all, &mean, &name))
        .await
        .unwrap_or(fallback)
}

/// What one step did.
#[derive(Debug, Clone, Serialize)]
pub struct StepResult {
    /// The stage's key (the same word the manifest uses).
    pub key: &'static str,
    /// Plain label for the screen.
    pub label: &'static str,
    /// `done`, `nothing_available` or `failed`.
    pub outcome: &'static str,
    /// How many files it changed or made.
    pub files: usize,
}

/// What a fill did, for the Library page.
#[derive(Debug, Clone, Default, Serialize)]
pub struct FillSummary {
    pub album_dir: String,
    pub steps: Vec<StepResult>,
    /// Missing steps Fill gaps does not do; Re-download is the way.
    pub left_for_redownload: Vec<String>,
    /// Set when the queue's slot was not free in time: nothing was changed.
    pub busy: bool,
}

/// Does the fill: finishes every planned step for one album. The caller
/// holds the queue's maintenance slot.
pub async fn fill_gaps(app: &AppHandle, album_dir: &Path) -> Result<FillSummary, String> {
    let manifest_path = album_dir.join("manifest.meedyadl");
    let manifest: ManifestFile = std::fs::read_to_string(&manifest_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .ok_or_else(|| "This album has no readable download record.".to_string())?;
    let source = manifest
        .sources
        .first()
        .ok_or_else(|| "This album's download record lists no download.".to_string())?;
    let (url, codec) = (source.url.clone(), source.codec.clone());

    let settings = crate::services::config_service::load_settings(app)?;
    let acoustid_key =
        crate::services::acoustid_service::resolve_api_key(&settings.acoustid_api_key);
    let switches = Switches::from_settings(&settings, acoustid_key.is_some());
    let report = scan_album_dir(album_dir, Some(&manifest));
    let planned = plan_steps(&report, switches);

    let mut summary = FillSummary {
        album_dir: album_dir.to_string_lossy().into_owned(),
        left_for_redownload: left_for_redownload(&report, &planned, switches),
        ..FillSummary::default()
    };
    if planned.is_empty() {
        return Ok(summary);
    }
    // A stand-alone `/song/` link names no album, so the album details the
    // Lyricsfile and cover steps need would not be found (#1626 item 5).
    // Ask which album the song is on, as the download itself does; the
    // record is still written under the original link.
    let lookup_url = album_link_for(&url).await;

    let shutdown = app
        .try_state::<crate::services::download_queue::ShutdownSignal>()
        .map(|s| s.inner().clone());
    let audio = collect_audio_files(album_dir);
    let dir_text = album_dir.to_string_lossy().into_owned();
    let in_flight = crate::services::download_queue::lyrics_steps::new_in_flight_writes();
    let mut log = StageLog::default();

    for step in planned {
        if shutdown.as_ref().is_some_and(|s| s.is_triggered()) {
            break;
        }
        let done = match step {
            FillStep::EnhancedLrc | FillStep::RichSrt | FillStep::WebVtt | FillStep::Ass => {
                run_lyrics_step(step, &audio, &settings, &in_flight, None, &mut log).await
            }
            FillStep::Lyricsfile => {
                // The file keeps its names for good, so they must be the real
                // ones: from the album's details, or the step is left out.
                let names = lyricsfile_names(app, &lookup_url).await;
                if names.is_none() {
                    log.record_whole(EnrichmentStage::Lyricsfile, Outcome::NothingAvailable);
                    0
                } else {
                    run_lyrics_step(step, &audio, &settings, &in_flight, names, &mut log).await
                }
            }
            FillStep::AcoustId => {
                let key = acoustid_key.clone().unwrap_or_default();
                run_acoustid(&dir_text, &audio, &key, &in_flight, &mut log).await
            }
            FillStep::ReplayGain => {
                run_replaygain(app, &dir_text, &audio, &settings, &in_flight, &mut log).await
            }
            FillStep::Cover => run_cover(app, album_dir, &lookup_url, &settings, &mut log).await,
        };
        let stage = step.stage();
        summary.steps.push(StepResult {
            key: stage.manifest_key(),
            label: stage.display_name(),
            outcome: log.get(stage).map_or("failed", |e| e.outcome.as_str()),
            files: done,
        });
    }

    crate::services::download_queue::record_stages(
        &dir_text,
        std::slice::from_ref(&url),
        codec.as_deref(),
        &log,
    );
    Ok(summary)
}

/// The link the album-details steps read: for a stand-alone `/song/` link,
/// the album link of the album the song is on (found the same way the
/// download finds it); any other link, or when the lookup finds nothing,
/// unchanged.
async fn album_link_for(url: &str) -> String {
    use crate::services::apple_music_api as api;
    let song_only = api::parse_apple_music_url(url)
        .filter(|p| p.content_type == "song" && p.album_id.is_empty());
    let album = match song_only {
        Some(p) => match p.song_id.as_deref() {
            Some(id) => api::fetch_song_album(id, &p.storefront).await,
            None => None,
        },
        None => None,
    };
    api::enrichment_link(url, album.as_deref())
}

/// One lyrics step over the files that lack its file.
async fn run_lyrics_step(
    step: FillStep,
    audio: &[PathBuf],
    settings: &AppSettings,
    in_flight: &crate::services::download_queue::lyrics_steps::InFlightWrites,
    names: Option<(String, String)>,
    log: &mut StageLog,
) -> usize {
    use crate::services::download_queue::lyrics_steps as ls;
    let extension = match step {
        FillStep::EnhancedLrc => "lrc",
        FillStep::RichSrt => "srt",
        FillStep::WebVtt => "vtt",
        FillStep::Ass => "ass",
        _ => "lyrics",
    };
    let targets = files_lacking_sidecar(audio, extension);
    let keep = settings.keep_lyrics_sidecar;
    // Only the Lyricsfile step uses the names; it is never run without them.
    let (title, artist) = names.unwrap_or_default();
    let job_files = targets.clone();
    let result = ls::run_blocking_held(in_flight, move || match step {
        FillStep::EnhancedLrc => ls::enhanced_lrc_for_files(&job_files, keep),
        FillStep::RichSrt => ls::rich_srt_for_files(&job_files),
        FillStep::WebVtt => ls::webvtt_for_files(&job_files),
        FillStep::Ass => ls::ass_for_files(&job_files),
        _ => ls::lyricsfile_for_files(&job_files, &title, &artist),
    })
    .await
    .unwrap_or_else(|e| Err(format!("lyrics step stopped: {e}")));
    // Judged from the disk afterwards, like the download does.
    log.record_sidecar(step.stage(), true, audio, extension);
    result.unwrap_or(0)
}

/// The album's real title and artist for the Lyricsfile step, from the
/// album's Apple Music details. `None` when either is unknown: a `.lyrics`
/// file is kept once written, so a made-up name would stay for good.
async fn lyricsfile_names(app: &AppHandle, url: &str) -> Option<(String, String)> {
    let metadata =
        crate::services::metadata_tag_service::try_fetch_metadata(app, &[url.to_string()], None)
            .await?;
    names_from(
        metadata.album_name.as_deref(),
        metadata.artist_name.as_deref(),
    )
}

/// Both names, trimmed, or `None` if either is missing or empty.
fn names_from(title: Option<&str>, artist: Option<&str>) -> Option<(String, String)> {
    let clean = |s: Option<&str>| {
        s.map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    Some((clean(title)?, clean(artist)?))
}

/// Fingerprints the songs with no fingerprint tag yet.
async fn run_acoustid(
    dir: &str,
    audio: &[PathBuf],
    key: &str,
    in_flight: &crate::services::download_queue::lyrics_steps::InFlightWrites,
    log: &mut StageLog,
) -> usize {
    let scope = files_lacking_tag_blocking(audio, "com.apple.iTunes", "Acoustid Id").await;
    let result = crate::services::acoustid_service::process_acoustid_for_scope(
        dir,
        Some(&scope),
        key,
        |_, _| {},
        Some(crate::utils::file_locks::global()),
        Some(in_flight),
    )
    .await;
    match result {
        // A finished run is done even when some songs have no match: there
        // is nothing more to fetch for them.
        Ok(n) => {
            let all: Vec<PathBuf> = audio
                .iter()
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("m4a")))
                .cloned()
                .collect();
            log.record(EnrichmentStage::AcoustId, Outcome::Done, all, Vec::new());
            n
        }
        Err(_) => {
            log.record_whole(EnrichmentStage::AcoustId, Outcome::Failed);
            0
        }
    }
}

/// Measures loudness for the songs with no loudness tag. With album gain on
/// it needs every song of the album, so it measures them all then.
async fn run_replaygain(
    app: &AppHandle,
    dir: &str,
    audio: &[PathBuf],
    settings: &AppSettings,
    in_flight: &crate::services::download_queue::lyrics_steps::InFlightWrites,
    log: &mut StageLog,
) -> usize {
    let all: Vec<PathBuf> = audio
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("m4a")))
        .cloned()
        .collect();
    let scope = if settings.replaygain_album_gain {
        all.clone()
    } else {
        files_lacking_tag_blocking(audio, "com.apple.iTunes", "replaygain_track_gain").await
    };
    let result = crate::services::replaygain_service::process_replaygain_for_scope(
        app,
        dir,
        Some(&scope),
        settings.replaygain_reference_level,
        settings.replaygain_prevent_clipping,
        settings.replaygain_album_gain,
        |_, _| {},
        Some(crate::utils::file_locks::global()),
        Some(in_flight),
    )
    .await;
    // The songs already tagged count as finished; the ones just done must
    // all have worked for the stage to read done.
    log.record_counted(
        EnrichmentStage::ReplayGain,
        &scope,
        result.as_ref().ok().copied(),
    );
    if let Some(e) = log.get(EnrichmentStage::ReplayGain) {
        if e.outcome == Outcome::Done {
            log.record(EnrichmentStage::ReplayGain, Outcome::Done, all, Vec::new());
        }
    }
    result.unwrap_or(0)
}

/// Fetches a missing cover picture through the same fallback the download uses.
async fn run_cover(
    app: &AppHandle,
    album_dir: &Path,
    url: &str,
    settings: &AppSettings,
    log: &mut StageLog,
) -> usize {
    use crate::services::cover_art_fallback::{ensure_cover_present, CoverFallbackOutcome};
    let metadata =
        crate::services::metadata_tag_service::try_fetch_metadata(app, &[url.to_string()], None)
            .await;
    let Some(metadata) = metadata else {
        log.record_whole(EnrichmentStage::StaticCoverFallback, Outcome::Failed);
        return 0;
    };
    let outcome = ensure_cover_present(
        album_dir,
        &metadata,
        &settings.cover_format,
        settings.cover_art_name.to_filename_stem(),
    )
    .await;
    match outcome {
        CoverFallbackOutcome::AlreadyPresent { .. } => {
            log.record_whole(EnrichmentStage::StaticCoverFallback, Outcome::Done);
            0
        }
        CoverFallbackOutcome::FetchedFallback { .. } => {
            log.record_whole(EnrichmentStage::StaticCoverFallback, Outcome::Done);
            1
        }
        CoverFallbackOutcome::NoTemplate => {
            log.record_whole(
                EnrichmentStage::StaticCoverFallback,
                Outcome::NothingAvailable,
            );
            0
        }
        CoverFallbackOutcome::AllFallbacksFailed { .. } => {
            log.record_whole(EnrichmentStage::StaticCoverFallback, Outcome::Failed);
            0
        }
    }
}

/// Holds the queue's maintenance slot and gives it back when dropped, if it
/// was not already given back with [`SlotGuard::release`].
struct SlotGuard {
    queue: crate::services::download_queue::QueueHandle,
    slot: u64,
    released: bool,
}

impl SlotGuard {
    fn new(queue: crate::services::download_queue::QueueHandle, slot: u64) -> Self {
        Self {
            queue,
            slot,
            released: false,
        }
    }

    /// Gives the slot back now.
    async fn release(mut self) {
        self.released = true;
        self.queue.lock().await.release_maintenance(self.slot);
    }
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        let (queue, slot) = (self.queue.clone(), self.slot);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                queue.lock().await.release_maintenance(slot);
            });
        } else if let Ok(mut q) = queue.try_lock() {
            q.release_maintenance(slot);
        }
    }
}

/// Runs a fill while holding the queue's maintenance slot. If the slot is
/// not free (a download is running, or the queue is paused) it says so in
/// the activity log and waits; after [`SLOT_WAIT`] it gives up with `busy`
/// set and changes nothing. The slot is always given back, and the queue is
/// nudged so waiting downloads start.
pub async fn fill_with_slot(
    app: AppHandle,
    queue: crate::services::download_queue::QueueHandle,
    album_dir: PathBuf,
) -> Result<FillSummary, String> {
    let waited_from = std::time::Instant::now();
    let mut said_waiting = false;
    let slot = loop {
        if let Some(slot) = queue.lock().await.reserve_maintenance() {
            break slot;
        }
        if !said_waiting {
            said_waiting = true;
            crate::utils::activity_log::emit_app_log(
                &app,
                "Fill gaps is waiting for downloads to finish before it starts",
            );
        }
        if waited_from.elapsed() >= SLOT_WAIT {
            return Ok(FillSummary {
                album_dir: album_dir.to_string_lossy().into_owned(),
                busy: true,
                ..FillSummary::default()
            });
        }
        tokio::time::sleep(SLOT_POLL).await;
    };
    // The guard travels with the job, so the slot is given back when the
    // work itself has ended (finished, failed or panicked), never earlier:
    // if this caller is dropped, the job still runs on and keeps the slot
    // until it is done (#1626 item 6).
    let guard = SlotGuard::new(queue.clone(), slot);
    let job = {
        let (app, album_dir) = (app.clone(), album_dir.clone());
        tokio::spawn(async move {
            let result = fill_gaps(&app, &album_dir).await;
            guard.release().await;
            result
        })
    };
    let result = match job.await {
        Ok(r) => r,
        Err(_) => Err("Fill gaps stopped unexpectedly. Nothing else was changed.".to_string()),
    };
    let _ = crate::services::download_queue::process_queue(app.clone(), queue).await;
    if let Ok(summary) = &result {
        crate::utils::activity_log::emit_app_log(
            &app,
            &format!(
                "Fill gaps finished for {}: {} step(s) run",
                album_dir.display(),
                summary.steps.len()
            ),
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::enrichment_gaps::StageStatus;

    fn report(statuses: &[(EnrichmentStage, &'static str)]) -> EnrichmentGapReport {
        EnrichmentGapReport {
            album_dir: "/x".into(),
            audio_file_count: 1,
            stages: statuses
                .iter()
                .map(|&(stage, status)| StageStatus {
                    stage,
                    status,
                    label: stage.display_name(),
                    key: stage.manifest_key(),
                })
                .collect(),
            missing_count: 0,
            complete_count: 0,
            unknown_count: 0,
            off_count: 0,
        }
    }

    fn all_on() -> Switches {
        Switches {
            enhanced_lrc: true,
            keep_sidecar: true,
            webvtt: true,
            rich_srt: true,
            ass: true,
            lyricsfile: true,
            acoustid: true,
            replaygain: true,
            cover: true,
            lyrics_fallback: true,
            animated_artwork: true,
            music_videos: true,
        }
    }

    #[test]
    fn only_missing_steps_that_are_switched_on_are_planned() {
        let r = report(&[
            (EnrichmentStage::EnhancedLrc, "missing"),
            (EnrichmentStage::WebVtt, "missing"),
            (EnrichmentStage::RichSrt, "complete"),
            (EnrichmentStage::ReplayGain, "unknown"),
            (EnrichmentStage::AcoustId, "missing"),
        ]);
        let mut sw = all_on();
        sw.webvtt = false;
        assert_eq!(
            plan_steps(&r, sw),
            vec![FillStep::EnhancedLrc, FillStep::AcoustId]
        );
    }

    #[test]
    fn later_lyrics_files_need_separate_files_kept() {
        let r = report(&[
            (EnrichmentStage::EnhancedLrc, "missing"),
            (EnrichmentStage::Lyricsfile, "missing"),
            (EnrichmentStage::AssSubtitles, "missing"),
        ]);
        let mut sw = all_on();
        sw.keep_sidecar = false;
        assert_eq!(plan_steps(&r, sw), vec![FillStep::EnhancedLrc]);
    }

    #[test]
    fn steps_that_need_a_download_are_never_planned() {
        let r = report(&[
            (EnrichmentStage::LyricsFallback, "missing"),
            (EnrichmentStage::SyllableLyrics, "missing"),
            (EnrichmentStage::MusicVideoCompanion, "missing"),
            (EnrichmentStage::AnimatedArtworkSquare, "missing"),
        ]);
        assert!(plan_steps(&r, all_on()).is_empty());
        let left = left_for_redownload(&r, &[], all_on());
        assert_eq!(left.len(), 4);
    }

    #[test]
    fn switched_off_steps_are_not_offered_for_redownload() {
        let r = report(&[
            (EnrichmentStage::WebVtt, "missing"),
            (EnrichmentStage::ReplayGain, "missing"),
            (EnrichmentStage::LyricsFallback, "missing"),
        ]);
        let mut sw = all_on();
        sw.webvtt = false;
        sw.replaygain = false;
        let left = left_for_redownload(&r, &[], sw);
        assert_eq!(left, vec![EnrichmentStage::LyricsFallback.display_name()]);
    }

    #[test]
    fn switched_off_steps_do_not_count_as_gaps() {
        let mut r = report(&[
            (EnrichmentStage::WebVtt, "missing"),
            (EnrichmentStage::EnhancedLrc, "missing"),
        ]);
        let mut sw = all_on();
        sw.webvtt = false;
        leave_out_switched_off(&mut r, sw);
        assert_eq!(r.missing_count, 1);
        assert_eq!(r.stages[0].status, "off");
        assert_eq!(r.off_count, 1);
        assert_eq!(r.unknown_count, 0);
    }

    #[test]
    fn steps_fill_gaps_cannot_do_are_not_gaps_when_switched_off() {
        let mut r = report(&[
            (EnrichmentStage::LyricsFallback, "missing"),
            (EnrichmentStage::AnimatedArtworkSquare, "missing"),
            (EnrichmentStage::MusicVideoCompanion, "missing"),
        ]);
        let mut sw = all_on();
        sw.music_videos = false;
        sw.animated_artwork = false;
        leave_out_switched_off(&mut r, sw);
        assert_eq!(r.missing_count, 1, "only the lyrics fallback is still on");
        assert_eq!(r.off_count, 2);
        let left = left_for_redownload(&r, &[], sw);
        assert_eq!(left, vec![EnrichmentStage::LyricsFallback.display_name()]);
    }

    #[test]
    fn nothing_is_planned_when_everything_is_complete() {
        let r = report(&[(EnrichmentStage::EnhancedLrc, "complete")]);
        assert!(plan_steps(&r, all_on()).is_empty());
    }

    #[test]
    fn left_for_redownload_leaves_out_what_the_fill_does() {
        let r = report(&[
            (EnrichmentStage::EnhancedLrc, "missing"),
            (EnrichmentStage::LyricsFallback, "missing"),
        ]);
        let left = left_for_redownload(&r, &[FillStep::EnhancedLrc], all_on());
        assert_eq!(left, vec![EnrichmentStage::LyricsFallback.display_name()]);
    }

    #[test]
    fn files_lacking_a_sidecar_are_found_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("01 A.m4a");
        let b = dir.path().join("02 B.m4a");
        std::fs::write(&a, b"x").unwrap();
        std::fs::write(&b, b"x").unwrap();
        std::fs::write(dir.path().join("01 A.lrc"), b"x").unwrap();
        assert_eq!(files_lacking_sidecar(&[a, b.clone()], "lrc"), vec![b]);
    }

    #[test]
    fn a_file_with_no_readable_tags_counts_as_lacking_the_tag() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("01 A.m4a");
        std::fs::write(&a, b"not really audio").unwrap();
        let flac = dir.path().join("02 B.flac");
        std::fs::write(&flac, b"x").unwrap();
        let got = files_lacking_tag(
            &[a.clone(), flac],
            "com.apple.iTunes",
            "replaygain_track_gain",
        );
        assert_eq!(got, vec![a]);
    }

    #[tokio::test]
    async fn the_slot_is_given_back_when_the_work_panics() {
        let queue = crate::services::download_queue::new_queue_handle();
        let slot = queue.lock().await.reserve_maintenance().expect("a slot");
        assert!(queue.lock().await.reserve_maintenance().is_none());
        let q2 = queue.clone();
        let joined = tokio::spawn(async move {
            let _guard = SlotGuard::new(q2, slot);
            panic!("test panic while filling");
        })
        .await;
        assert!(joined.is_err());
        // The guard's drop gives the slot back on its own task; wait for it.
        for _ in 0..100 {
            if queue.lock().await.reserve_maintenance().is_some() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the slot was never given back");
    }

    #[test]
    fn lyricsfile_names_are_real_or_the_step_is_left_out() {
        assert_eq!(
            names_from(Some(" Album "), Some("Artist")),
            Some(("Album".to_string(), "Artist".to_string()))
        );
        assert_eq!(names_from(None, Some("Artist")), None);
        assert_eq!(names_from(Some("Album"), Some("  ")), None);
        let src = include_str!("enrichment_fill.rs");
        let code = src.split("#[cfg(test)]").next().unwrap();
        assert!(!code.contains(concat!("\"Untit", "led\"")));
        assert!(!code.contains(concat!("\"Unknown ", "Artist\"")));
    }

    #[test]
    fn switches_follow_the_settings_and_need_a_key_for_acoustid() {
        let s = AppSettings {
            acoustid_enabled: true,
            ..AppSettings::default()
        };
        assert!(!Switches::from_settings(&s, false).acoustid);
        assert!(Switches::from_settings(&s, true).acoustid);
    }

    const TTML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
        <tt xmlns="http://www.w3.org/ns/ttml"
            xmlns:itunes="http://music.apple.com/lyric-ttml-internal"
            itunes:timing="Line">
          <body><div>
            <p begin="00:12.450" end="00:15.800">Hello world today</p>
          </div></body>
        </tt>"#;

    #[tokio::test]
    async fn a_lyrics_step_adds_only_the_missing_file_and_changes_no_name() {
        use crate::services::metadata_tag_service::test_support::minimal_m4a;
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("01 A.m4a");
        let b = dir.path().join("02 B.m4a");
        minimal_m4a(&a, 1, 1, false);
        minimal_m4a(&b, 2, 1, false);
        std::fs::write(dir.path().join("01 A.ttml"), TTML).unwrap();
        std::fs::write(dir.path().join("02 B.ttml"), TTML).unwrap();
        // The second song already has its lyrics file: it must stay as it is.
        std::fs::write(dir.path().join("02 B.lrc"), "[00:01.00]mine\n").unwrap();
        let before: Vec<String> = names(dir.path());
        let settings = AppSettings {
            keep_lyrics_sidecar: true,
            ..AppSettings::default()
        };
        let in_flight = crate::services::download_queue::lyrics_steps::new_in_flight_writes();
        let mut log = StageLog::default();
        let audio = vec![a.clone(), b.clone()];
        run_lyrics_step(
            FillStep::EnhancedLrc,
            &audio,
            &settings,
            &in_flight,
            None,
            &mut log,
        )
        .await;
        assert!(dir.path().join("01 A.lrc").is_file());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("02 B.lrc")).unwrap(),
            "[00:01.00]mine\n"
        );
        // Only the new file is added: every earlier name is still there.
        let after = names(dir.path());
        for n in &before {
            assert!(after.contains(n), "{n} disappeared");
        }
        assert_eq!(after.len(), before.len() + 1);
        assert_eq!(
            log.get(EnrichmentStage::EnhancedLrc).unwrap().outcome,
            Outcome::Done
        );
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    /// The code of this file (before its tests) must never start a download
    /// program, rename or delete: Fill gaps only adds and refreshes files.
    #[test]
    fn fill_gaps_never_starts_a_download_renames_or_deletes() {
        let src = include_str!("enrichment_fill.rs");
        let code = src.split("#[cfg(test)]").next().unwrap();
        for forbidden in [
            "gamdl_service",
            "run_engine",
            "RunFolder",
            "build_gamdl",
            "spawn_companion",
            "fs::rename",
            "remove_file",
            "remove_dir",
            "apply_advisory",
            "apply_deferred_file_renames",
            "rename_cover_art",
            "tokio::process",
            "Command::new",
        ] {
            assert!(
                !code.contains(forbidden),
                "enrichment_fill.rs must not use `{forbidden}`"
            );
        }
    }

    /// Tag writes go through the shared per-file steps and the app-wide lock.
    #[test]
    fn fill_gaps_uses_the_shared_lock_and_never_writes_tags_itself() {
        let src = include_str!("enrichment_fill.rs");
        let code = src.split("#[cfg(test)]").next().unwrap();
        assert!(code.contains("file_locks::global()"));
        for forbidden in ["edit_mp4", "write_common", "write_to_path", "Tag::write"] {
            assert!(!code.contains(forbidden), "must not call `{forbidden}`");
        }
    }
}
