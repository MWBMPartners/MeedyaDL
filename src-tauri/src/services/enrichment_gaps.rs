// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

//! Enrichment gap detection for downloaded albums (#759 Phase 1).
//!
//! Inspects an album directory + its `manifest.meedyadl` to determine
//! which enrichment stages are missing. The deliverable for Phase 1
//! is **detection only** — the Library Scan UI surfaces the result
//! so users can see which albums have incomplete enrichments.
//!
//! The actual gap-FILL runner that re-executes missing stages is
//! deferred to Phase 2 (separate follow-up PR) because each stage's
//! service needs to be refactored to be re-entrant in isolation
//! (current pipeline assumes a fresh download). Phase 1 lays the
//! manifest-schema + detector foundation cleanly; Phase 2 wires the
//! runner on top.
//!
//! ## Detection signals
//!
//! Hybrid: the manifest's [`EnrichmentRecord`] is authoritative when
//! present, otherwise fall back to **file-based heuristics** so
//! historical downloads (with no `enrichment` block in the manifest)
//! still surface useful gap data.
//!
//! | Stage | File-based signal |
//! |---|---|
//! | Enhanced LRC | Every audio file has a sibling `.lrc` |
//! | Rich SRT | Every audio file has a sibling `.srt` |
//! | WebVTT | Every audio file has a sibling `.vtt` |
//! | ASS subtitles | Every audio file has a sibling `.ass` |
//! | Animated artwork (square) | `FrontCover.mp4` (or hidden `.FrontCover.mp4` on Linux) exists in the album dir |
//! | Animated artwork (portrait) | `FrontCoverPortrait.mp4` / legacy `PortraitCover.mp4` (or their hidden `.`-prefixed variants) exists |
//! | Album spotlight video | `AlbumSpotlightCover.mp4` (or hidden `.AlbumSpotlightCover.mp4` on Linux) exists |
//! | Static cover fallback | `Cover.{jpg,png}` exists |
//!
//! For tag-embedded enrichments (AcoustID, ReplayGain, MusicBrainz,
//! API metadata, BPM) the manifest's record is the only reliable
//! signal — they're inside MP4 atoms and require ffprobe / a tag
//! library to check per file. Phase 1 trusts the manifest record;
//! Phase 2 will add an ffprobe-based heuristic for manifests that
//! pre-date the schema extension.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;

use crate::models::manifest::ManifestFile;

/// Canonical name for every enrichment stage. Lives here (not in
/// each stage's service) so the registry stays the single source of
/// truth — adding a new stage in a future feature means adding a
/// new variant here and registering its detector below.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrichmentStage {
    AppleMusicApiMetadata,
    ItunesLookup,
    SyllableLyrics,
    EnhancedLrc,
    LyricsFallback,
    WebVtt,
    RichSrt,
    SubtitleEmbed,
    AssSubtitles,
    AnimatedArtworkSquare,
    AnimatedArtworkPortrait,
    AlbumSpotlight,
    ArtistSpotlight,
    StaticCoverFallback,
    AcoustId,
    ReplayGain,
    MusicBrainz,
    MusicVideoCompanion,
    BpmAnalysis,
    ContentAdvisorySuffix,
    Lyricsfile,
    BestCoverUpgrade,
    SongLinks,
}

impl EnrichmentStage {
    /// Stable string identifier used as the manifest key. Adding new
    /// variants must NOT change existing identifiers — manifests
    /// already on disk reference these strings.
    pub fn manifest_key(self) -> &'static str {
        match self {
            Self::AppleMusicApiMetadata => "apple_music_api",
            Self::ItunesLookup => "itunes_lookup",
            Self::SyllableLyrics => "syllable_lyrics",
            Self::EnhancedLrc => "enhanced_lrc",
            Self::LyricsFallback => "lyrics_fallback",
            Self::WebVtt => "webvtt",
            Self::RichSrt => "rich_srt",
            Self::SubtitleEmbed => "subtitle_embed",
            Self::AssSubtitles => "ass_subtitles",
            Self::AnimatedArtworkSquare => "animated_artwork_square",
            Self::AnimatedArtworkPortrait => "animated_artwork_portrait",
            Self::AlbumSpotlight => "album_spotlight",
            Self::ArtistSpotlight => "artist_spotlight",
            Self::StaticCoverFallback => "static_cover_fallback",
            Self::AcoustId => "acoustid",
            Self::ReplayGain => "replaygain",
            Self::MusicBrainz => "musicbrainz",
            Self::MusicVideoCompanion => "music_video_companion",
            Self::BpmAnalysis => "bpm_analysis",
            Self::ContentAdvisorySuffix => "content_advisory_suffix",
            Self::Lyricsfile => "lyricsfile",
            Self::BestCoverUpgrade => "best_cover_upgrade",
            Self::SongLinks => "song_links",
        }
    }

    /// Human-friendly label for the UI.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::AppleMusicApiMetadata => "Apple Music API metadata",
            Self::ItunesLookup => "iTunes Lookup metadata",
            Self::SyllableLyrics => "Word-level syllable lyrics",
            Self::EnhancedLrc => "Enhanced LRC lyrics",
            Self::LyricsFallback => "Lyrics fallback (TTML→LRC)",
            Self::WebVtt => "WebVTT subtitles",
            Self::RichSrt => "Rich SRT subtitles",
            Self::SubtitleEmbed => "Embedded subtitle atoms",
            Self::AssSubtitles => "ASS subtitles",
            Self::AnimatedArtworkSquare => "Animated artwork (square)",
            Self::AnimatedArtworkPortrait => "Animated artwork (portrait)",
            Self::AlbumSpotlight => "Album spotlight video",
            Self::ArtistSpotlight => "Artist spotlight video",
            Self::StaticCoverFallback => "Static cover fallback",
            Self::AcoustId => "AcoustID fingerprint",
            Self::ReplayGain => "ReplayGain loudness",
            Self::MusicBrainz => "MusicBrainz cross-platform URLs",
            Self::MusicVideoCompanion => "Music video companions",
            Self::BpmAnalysis => "BPM analysis (not active yet)",
            Self::ContentAdvisorySuffix => "Content advisory suffixes",
            Self::Lyricsfile => "Lyricsfile (.lyrics) files",
            Self::BestCoverUpgrade => "Cover art upgrade from other services",
            Self::SongLinks => "Links on other music services",
        }
    }

    /// Every stage in canonical iteration order. Adding new stages
    /// here makes them visible to the gap detector automatically.
    pub const ALL: &'static [EnrichmentStage] = &[
        Self::AppleMusicApiMetadata,
        Self::ItunesLookup,
        Self::SyllableLyrics,
        Self::EnhancedLrc,
        Self::LyricsFallback,
        Self::WebVtt,
        Self::RichSrt,
        Self::SubtitleEmbed,
        Self::AssSubtitles,
        Self::AnimatedArtworkSquare,
        Self::AnimatedArtworkPortrait,
        Self::AlbumSpotlight,
        Self::ArtistSpotlight,
        Self::StaticCoverFallback,
        Self::AcoustId,
        Self::ReplayGain,
        Self::MusicBrainz,
        Self::MusicVideoCompanion,
        Self::BpmAnalysis,
        Self::ContentAdvisorySuffix,
        Self::Lyricsfile,
        Self::BestCoverUpgrade,
        Self::SongLinks,
    ];
}

/// Whether a stage's file-based detector is reliable (i.e. the
/// detector can give a confident "missing" verdict without trusting
/// the manifest record). Stages backed by sidecar files have
/// reliable file detection; stages backed by tag atoms only do not
/// (Phase 1 — Phase 2 adds ffprobe-based tag detection).
fn has_reliable_file_detector(stage: EnrichmentStage) -> bool {
    matches!(
        stage,
        EnrichmentStage::EnhancedLrc
            | EnrichmentStage::RichSrt
            | EnrichmentStage::WebVtt
            | EnrichmentStage::AssSubtitles
            | EnrichmentStage::AnimatedArtworkSquare
            | EnrichmentStage::AnimatedArtworkPortrait
            | EnrichmentStage::AlbumSpotlight
            | EnrichmentStage::StaticCoverFallback
    )
}

/// One row of the gap-detection report.
#[derive(Debug, Clone, Serialize)]
pub struct StageStatus {
    pub stage: EnrichmentStage,
    /// `"complete" | "missing" | "unknown"`. `"unknown"` means the
    /// stage's file-detector is unreliable AND the manifest doesn't
    /// carry a record — Phase 1 can't tell; the UI should display
    /// these as "not assessed" rather than "missing" to avoid a
    /// false-positive on legacy downloads.
    pub status: &'static str,
    /// Display label for the UI (avoid frontend duplicating the map).
    pub label: &'static str,
    /// Optional: stage's manifest key for cross-reference.
    pub key: &'static str,
}

/// Complete gap-detection report for one album directory.
#[derive(Debug, Clone, Serialize)]
pub struct EnrichmentGapReport {
    /// Absolute path of the inspected album directory.
    pub album_dir: String,
    /// Count of audio files found (drives the per-track sidecar
    /// detectors — Enhanced LRC etc. need to know how many tracks
    /// should have a `.lrc`).
    pub audio_file_count: usize,
    /// Per-stage status. Order matches [`EnrichmentStage::ALL`] so
    /// the UI can render without sorting.
    pub stages: Vec<StageStatus>,
    /// Count of stages explicitly marked `"missing"`. Drives the
    /// row badge in Library Scan (`12/15`).
    pub missing_count: usize,
    /// Count of stages with a `"complete"` verdict.
    pub complete_count: usize,
    /// Count of stages whose status couldn't be determined (Phase 1
    /// limitation for tag-embedded stages without a manifest record).
    pub unknown_count: usize,
    /// Count of stages that are switched off now (status `"off"`). They are
    /// neither gaps nor unknown, so they never stop an album reading "All
    /// complete". Only the Library Scan page sets this (D-142).
    pub off_count: usize,
}

/// Inspect an album directory + optional manifest and report
/// per-stage status.
///
/// Manifest record is authoritative when present. Falls back to
/// file-based heuristics for stages with sidecar outputs. Stages
/// whose output is embedded in audio-file tags (AcoustID, ReplayGain,
/// MusicBrainz, BPM, …) return `"unknown"` when the manifest record
/// is absent — Phase 2 will add an ffprobe-based detector for these.
pub fn scan_album_dir(
    album_dir: impl AsRef<Path>,
    manifest: Option<&ManifestFile>,
) -> EnrichmentGapReport {
    let dir = album_dir.as_ref();
    let audio_files = collect_audio_files(dir);
    let audio_count = audio_files.len();

    // Gather the enrichment records across all sources. Most manifests
    // have a single source, but a multi-source manifest (e.g. re-downloaded
    // from a different platform) uses the union of its records.
    let mut combined: BTreeMap<String, Verdict> = BTreeMap::new();
    if let Some(mf) = manifest {
        for source in &mf.sources {
            if let Some(records) = &source.enrichment {
                for (key, rec) in records {
                    // A stage that was switched off when it was written says
                    // nothing about the files: judge it as if no record.
                    if rec.outcome.as_deref() == Some("off") {
                        continue;
                    }
                    let verdict = verdict_of(rec, dir, &audio_files);
                    combined
                        .entry(key.clone())
                        .and_modify(|c| *c = c.best(verdict))
                        .or_insert(verdict);
                }
            }
        }
    }

    let mut stages = Vec::with_capacity(EnrichmentStage::ALL.len());
    let mut missing_count = 0usize;
    let mut complete_count = 0usize;
    let mut unknown_count = 0usize;

    for &stage in EnrichmentStage::ALL {
        let key = stage.manifest_key();
        let status = if let Some(&verdict) = combined.get(key) {
            match verdict {
                Verdict::Complete => "complete",
                Verdict::Missing => "missing",
            }
        } else if has_reliable_file_detector(stage) {
            if file_detector(stage, dir, &audio_files) {
                "complete"
            } else {
                "missing"
            }
        } else {
            tag_detector(stage, &audio_files).unwrap_or("unknown")
        };

        match status {
            "complete" => complete_count += 1,
            "missing" => missing_count += 1,
            _ => unknown_count += 1,
        }

        stages.push(StageStatus {
            stage,
            status,
            label: stage.display_name(),
            key,
        });
    }

    EnrichmentGapReport {
        album_dir: dir.to_string_lossy().into_owned(),
        audio_file_count: audio_count,
        stages,
        missing_count,
        complete_count,
        unknown_count,
        off_count: 0,
    }
}

/// What a saved record says about one stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Complete,
    Missing,
}

impl Verdict {
    /// Of two sources' verdicts for one stage, complete wins.
    fn best(self, other: Self) -> Self {
        if self == Self::Complete || other == Self::Complete {
            Self::Complete
        } else {
            Self::Missing
        }
    }
}

/// Judges one stage's saved record. A record that lists files is complete
/// only if every audio file in the folder is in that list (#759); one that
/// lists none is judged as a whole by `completed_at`, as records written
/// before the lists existed always were.
fn verdict_of(
    rec: &crate::models::manifest::EnrichmentRecord,
    dir: &Path,
    audio_files: &[std::path::PathBuf],
) -> Verdict {
    if rec.completed_at.is_none() {
        return Verdict::Missing;
    }
    if rec.files.is_empty() {
        return Verdict::Complete;
    }
    let listed: std::collections::HashSet<String> =
        rec.files.iter().map(|f| f.to_lowercase()).collect();
    let all_listed = audio_files.iter().all(|p| {
        let rel = p
            .strip_prefix(dir)
            .unwrap_or(p.as_path())
            .to_string_lossy()
            .replace('\\', "/")
            .to_lowercase();
        listed.contains(&rel)
    });
    if all_listed {
        Verdict::Complete
    } else {
        Verdict::Missing
    }
}

/// Tag-based verdicts for older downloads that have no record. ReplayGain
/// is reliable (every song should carry a track gain); AcoustID can only
/// say "complete" (some songs legitimately have no match, so absence is not
/// proof of a gap). `None` means "cannot tell".
fn tag_detector(
    stage: EnrichmentStage,
    audio_files: &[std::path::PathBuf],
) -> Option<&'static str> {
    let (mean, name) = match stage {
        EnrichmentStage::ReplayGain => ("com.apple.iTunes", "replaygain_track_gain"),
        EnrichmentStage::AcoustId => ("com.apple.iTunes", "Acoustid Id"),
        _ => return None,
    };
    // Only `.m4a` files can be read this way.
    if audio_files.is_empty()
        || !audio_files
            .iter()
            .all(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("m4a")))
    {
        return None;
    }
    let ident = mp4ameta::FreeformIdent::new_borrowed(mean, name);
    let all_have = audio_files.iter().all(|p| {
        mp4ameta::Tag::read_from_path(p)
            .map(|t| t.strings_of(&ident).next().is_some())
            .unwrap_or(false)
    });
    match (stage, all_have) {
        (_, true) => Some("complete"),
        (EnrichmentStage::ReplayGain, false) => Some("missing"),
        _ => None,
    }
}

/// Reliable file-based detector for sidecar/cover-bearing stages.
/// Returns `true` when the stage's output is present.
fn file_detector(
    stage: EnrichmentStage,
    album_dir: &Path,
    audio_files: &[std::path::PathBuf],
) -> bool {
    match stage {
        EnrichmentStage::EnhancedLrc => all_have_sibling(audio_files, "lrc"),
        EnrichmentStage::RichSrt => all_have_sibling(audio_files, "srt"),
        EnrichmentStage::WebVtt => all_have_sibling(audio_files, "vtt"),
        EnrichmentStage::AssSubtitles => all_have_sibling(audio_files, "ass"),
        // #990: animated artwork may be hidden by
        // `animated_artwork_service::hide_file` — on Linux this is a
        // `.`-prefix rename (the filename changes, unlike macOS
        // `chflags hidden` / Windows `attrib +H` which preserve it).
        // `hide_animated_artwork` defaults to true, so checking only
        // the visible name here would false-positive "missing" on
        // every Linux download and trigger repeated re-downloads.
        EnrichmentStage::AnimatedArtworkSquare => exists_maybe_hidden(album_dir, "FrontCover.mp4"),
        EnrichmentStage::AnimatedArtworkPortrait => {
            // `FrontCoverPortrait.mp4` is the current filename
            // (renamed from `PortraitCover.mp4` post-v0.38); legacy
            // files on disk were never auto-renamed, so both names
            // are checked, each with the hidden-variant fallback.
            exists_maybe_hidden(album_dir, "FrontCoverPortrait.mp4")
                || exists_maybe_hidden(album_dir, "PortraitCover.mp4")
        }
        EnrichmentStage::AlbumSpotlight => {
            exists_maybe_hidden(album_dir, "AlbumSpotlightCover.mp4")
        }
        EnrichmentStage::StaticCoverFallback => {
            album_dir.join("Cover.jpg").exists()
                || album_dir.join("Cover.png").exists()
                || album_dir.join("FrontCover.jpg").exists()
                || album_dir.join("FrontCover.png").exists()
                || album_dir.join("Folder.jpg").exists()
                || album_dir.join("Folder.png").exists()
        }
        // All other stages have no reliable file-based detector in
        // Phase 1. Caller short-circuits these via
        // `has_reliable_file_detector` and returns "unknown".
        _ => false,
    }
}

/// Does `dir/name` exist, either under its visible name or the
/// Linux dot-hidden variant (`.name`)? (#990)
///
/// `animated_artwork_service::hide_file` hides animated-artwork
/// files after download when `hide_animated_artwork` is enabled
/// (default: true). macOS uses `chflags hidden` and Windows uses
/// `attrib +H` — both preserve the filename, so the visible-name
/// check already works there. Linux has no filesystem-level hidden
/// attribute, so it falls back to a `.`-prefix rename, which
/// *changes* the filename. Checking only the visible name on Linux
/// always reports "missing" for a file that's actually present.
fn exists_maybe_hidden(dir: &Path, name: &str) -> bool {
    dir.join(name).exists() || dir.join(format!(".{name}")).exists()
}

/// Does every audio file have a sibling with the given extension?
/// (e.g. `01 Song.m4a` → expect `01 Song.lrc`.) Empty audio list →
/// `true` (vacuously) so empty album dirs aren't flagged as missing.
fn all_have_sibling(audio_files: &[std::path::PathBuf], ext: &str) -> bool {
    if audio_files.is_empty() {
        return true;
    }
    audio_files.iter().all(|path| {
        let sidecar = path.with_extension(ext);
        sidecar.exists()
    })
}

/// Collect every audio file in `album_dir` and in its disc sub-folders (one
/// level down, as `Disc 1/…` layouts put them). MeedyaDL's own working folders
/// are never entered.
pub(crate) fn collect_audio_files(album_dir: &Path) -> Vec<std::path::PathBuf> {
    const AUDIO_EXTS: &[&str] = &["m4a", "flac", "mp3", "ogg", "opus", "wav"];
    let mut files = crate::utils::fs_walk::walk_dir_depth(album_dir, 1, |p| {
        let is_audio = p.is_file()
            && p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| AUDIO_EXTS.iter().any(|a| a.eq_ignore_ascii_case(e)));
        is_audio.then(|| p.to_path_buf())
    });
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_files_in_disc_folders_are_found_but_not_in_working_folders() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Disc 2")).unwrap();
        std::fs::create_dir_all(dir.path().join(".MeedyaDL_temp.nosync")).unwrap();
        std::fs::create_dir_all(dir.path().join("a/b")).unwrap();
        for f in [
            "01 A.m4a",
            "Disc 2/01 B.m4a",
            ".MeedyaDL_temp.nosync/x.m4a",
            "a/b/deep.m4a",
            "cover.jpg",
        ] {
            std::fs::write(dir.path().join(f), b"x").unwrap();
        }
        let got = collect_audio_files(dir.path());
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got.iter().any(|p| p.ends_with("Disc 2/01 B.m4a")));
    }

    use crate::models::manifest::{EnrichmentRecord, ManifestFile, ManifestSource, ManifestTrack};
    use std::fs::File;

    fn make_manifest(records: Vec<(&str, Option<&str>)>) -> ManifestFile {
        let mut enrichment = BTreeMap::new();
        for (key, completed_at) in records {
            enrichment.insert(
                key.to_string(),
                EnrichmentRecord {
                    completed_at: completed_at.map(String::from),
                    stage_version: 1,
                    ..EnrichmentRecord::default()
                },
            );
        }
        ManifestFile {
            checks: Vec::new(),
            version: 1,
            app: "MeedyaDL".to_string(),
            created_at: "2026-05-18T00:00:00Z".to_string(),
            updated_at: "2026-05-18T00:00:00Z".to_string(),
            sources: vec![ManifestSource {
                platform: "apple-music".to_string(),
                url: "https://music.apple.com/test".to_string(),
                storefront: Some("us".to_string()),
                downloaded_at: "2026-05-18T00:00:00Z".to_string(),
                codec: Some("alac".to_string()),
                last_modified_date: None,
                tracks: vec![ManifestTrack {
                    number: 1,
                    disc: 1,
                    title: "T".to_string(),
                    url: None,
                    codec: None,
                    isrc: None,
                    song_id: None,
                    has_lyricsfile: false,
                }],
                enrichment: Some(enrichment),
                cross_platform_urls: None,
                is_library: false,
                companion_tiers: None,
            }],
        }
    }

    /// #989 regression test: unknown manifest keys (from a future
    /// MeedyaDL that registered new enrichment stages we don't know
    /// yet) must not change the gap report — the `combined` map
    /// used to key on a `Box::leak`-ed `'static str` per unknown key,
    /// leaking heap memory on every Library Scan without ever being
    /// read back (the status loop only queries known
    /// `stage.manifest_key()` values, so an unknown key is
    /// unreachable dead weight). The scan result for a manifest with
    /// extra unknown keys must be byte-identical to the same scan
    /// without them.
    #[test]
    fn unknown_manifest_keys_do_not_change_report() {
        let tmp = tempfile::tempdir().unwrap();
        let known_only = make_manifest(vec![
            ("replaygain", Some("2026-05-18T00:00:00Z")),
            ("acoustid", None),
        ]);
        let with_unknown = make_manifest(vec![
            ("replaygain", Some("2026-05-18T00:00:00Z")),
            ("acoustid", None),
            ("future_stage_x", Some("2026-05-18T00:00:00Z")),
            ("future_stage_y", None),
        ]);

        let report_known_only = scan_album_dir(tmp.path(), Some(&known_only));
        let report_with_unknown = scan_album_dir(tmp.path(), Some(&with_unknown));

        // `EnrichmentGapReport` only derives `Serialize`, not
        // `PartialEq` — compare via JSON so the whole shape
        // (per-stage status/label/key + the three summary counts)
        // is asserted identical in one go.
        let json_known_only = serde_json::to_string(&report_known_only).unwrap();
        let json_with_unknown = serde_json::to_string(&report_with_unknown).unwrap();
        assert_eq!(
            json_known_only, json_with_unknown,
            "unknown manifest keys must not alter the gap report"
        );
    }

    #[test]
    fn manifest_complete_record_reports_complete() {
        let tmp = tempfile::tempdir().unwrap();
        let report = scan_album_dir(
            tmp.path(),
            Some(&make_manifest(vec![(
                "replaygain",
                Some("2026-05-18T00:00:00Z"),
            )])),
        );
        let rg = report
            .stages
            .iter()
            .find(|s| s.stage == EnrichmentStage::ReplayGain)
            .unwrap();
        assert_eq!(rg.status, "complete");
    }

    #[test]
    fn manifest_record_with_null_completed_at_reports_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let report = scan_album_dir(tmp.path(), Some(&make_manifest(vec![("replaygain", None)])));
        let rg = report
            .stages
            .iter()
            .find(|s| s.stage == EnrichmentStage::ReplayGain)
            .unwrap();
        assert_eq!(rg.status, "missing");
    }

    #[test]
    fn tag_stage_without_manifest_record_is_unknown() {
        let tmp = tempfile::tempdir().unwrap();
        let report = scan_album_dir(tmp.path(), None);
        // AcoustID has no reliable file detector; without a manifest
        // record it must be "unknown" — Phase 1 won't false-positive
        // legacy downloads as missing.
        let aid = report
            .stages
            .iter()
            .find(|s| s.stage == EnrichmentStage::AcoustId)
            .unwrap();
        assert_eq!(aid.status, "unknown");
    }

    #[test]
    fn sidecar_stage_uses_file_detector_when_no_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let audio = tmp.path().join("01 Song.m4a");
        File::create(&audio).unwrap();
        // No `.lrc` sibling → Enhanced LRC should be "missing".
        let report = scan_album_dir(tmp.path(), None);
        let lrc = report
            .stages
            .iter()
            .find(|s| s.stage == EnrichmentStage::EnhancedLrc)
            .unwrap();
        assert_eq!(lrc.status, "missing");

        // Add the sibling → should flip to "complete".
        File::create(tmp.path().join("01 Song.lrc")).unwrap();
        let report2 = scan_album_dir(tmp.path(), None);
        let lrc2 = report2
            .stages
            .iter()
            .find(|s| s.stage == EnrichmentStage::EnhancedLrc)
            .unwrap();
        assert_eq!(lrc2.status, "complete");
    }

    #[test]
    fn cover_sidecar_alternatives_all_count() {
        let tmp = tempfile::tempdir().unwrap();
        // None of the alternates exist → missing.
        let r0 = scan_album_dir(tmp.path(), None);
        assert_eq!(
            r0.stages
                .iter()
                .find(|s| s.stage == EnrichmentStage::StaticCoverFallback)
                .unwrap()
                .status,
            "missing"
        );
        // Folder.png alone counts.
        File::create(tmp.path().join("Folder.png")).unwrap();
        let r1 = scan_album_dir(tmp.path(), None);
        assert_eq!(
            r1.stages
                .iter()
                .find(|s| s.stage == EnrichmentStage::StaticCoverFallback)
                .unwrap()
                .status,
            "complete"
        );
    }

    /// #990 regression test: `exists_maybe_hidden` (and therefore
    /// the animated-artwork detectors that use it) must find the
    /// dot-prefixed name that Linux's `hide_animated_artwork`
    /// rename produces, not just the visible name.
    #[test]
    fn exists_maybe_hidden_finds_dot_prefixed_file() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!exists_maybe_hidden(tmp.path(), "FrontCover.mp4"));
        File::create(tmp.path().join(".FrontCover.mp4")).unwrap();
        assert!(exists_maybe_hidden(tmp.path(), "FrontCover.mp4"));
    }

    /// Square animated artwork hidden via the Linux dot-rename
    /// (`.FrontCover.mp4`) must report "complete", not "missing".
    #[test]
    fn hidden_square_artwork_reports_complete() {
        let tmp = tempfile::tempdir().unwrap();
        File::create(tmp.path().join(".FrontCover.mp4")).unwrap();
        let report = scan_album_dir(tmp.path(), None);
        let square = report
            .stages
            .iter()
            .find(|s| s.stage == EnrichmentStage::AnimatedArtworkSquare)
            .unwrap();
        assert_eq!(square.status, "complete");
    }

    /// The legacy portrait filename (`PortraitCover.mp4`, pre-#455
    /// rename, never auto-migrated on disk) must still be detected
    /// as complete, visible-name case.
    #[test]
    fn legacy_portrait_filename_reports_complete() {
        let tmp = tempfile::tempdir().unwrap();
        File::create(tmp.path().join("PortraitCover.mp4")).unwrap();
        let report = scan_album_dir(tmp.path(), None);
        let portrait = report
            .stages
            .iter()
            .find(|s| s.stage == EnrichmentStage::AnimatedArtworkPortrait)
            .unwrap();
        assert_eq!(portrait.status, "complete");
    }

    /// An empty album dir has none of the animated-artwork files —
    /// all three stages must report "missing", not a false
    /// "complete" from an overly permissive hidden-file check.
    #[test]
    fn empty_dir_reports_animated_artwork_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let report = scan_album_dir(tmp.path(), None);
        for stage in [
            EnrichmentStage::AnimatedArtworkSquare,
            EnrichmentStage::AnimatedArtworkPortrait,
            EnrichmentStage::AlbumSpotlight,
        ] {
            let status = report.stages.iter().find(|s| s.stage == stage).unwrap();
            assert_eq!(
                status.status, "missing",
                "{stage:?} should be missing in an empty dir"
            );
        }
    }

    #[test]
    fn counts_aggregate_correctly() {
        let tmp = tempfile::tempdir().unwrap();
        File::create(tmp.path().join("01.m4a")).unwrap();
        File::create(tmp.path().join("01.lrc")).unwrap();
        let report = scan_album_dir(
            tmp.path(),
            Some(&make_manifest(vec![
                ("replaygain", Some("2026-05-18T00:00:00Z")),
                ("acoustid", None),
            ])),
        );
        // ReplayGain → complete; AcoustID → missing.
        // Enhanced LRC → complete via file detector.
        // All other tag stages → unknown.
        assert!(report.complete_count >= 2);
        assert!(report.missing_count >= 1);
        assert!(report.unknown_count > 0);
        assert_eq!(report.audio_file_count, 1);
    }

    fn manifest_with(records: Vec<(&str, EnrichmentRecord)>) -> ManifestFile {
        let mut m = make_manifest(vec![]);
        m.sources[0].enrichment = Some(
            records
                .into_iter()
                .map(|(k, r)| (k.to_string(), r))
                .collect(),
        );
        m
    }

    fn status_of(report: &EnrichmentGapReport, stage: EnrichmentStage) -> &'static str {
        report
            .stages
            .iter()
            .find(|s| s.stage == stage)
            .unwrap()
            .status
    }

    /// A record that lists files is complete only while every audio file in
    /// the folder is on the list; a new file turns it back into "missing".
    #[test]
    fn record_with_files_is_complete_only_for_the_files_it_lists() {
        let tmp = tempfile::tempdir().unwrap();
        File::create(tmp.path().join("01 A.m4a")).unwrap();
        File::create(tmp.path().join("02 B.m4a")).unwrap();
        let rec = |files: &[&str]| EnrichmentRecord {
            completed_at: Some("t".into()),
            outcome: Some("done".into()),
            files: files.iter().map(|f| f.to_string()).collect(),
            ..EnrichmentRecord::default()
        };
        let both = manifest_with(vec![("acoustid", rec(&["01 A.m4a", "02 B.m4a"]))]);
        assert_eq!(
            status_of(
                &scan_album_dir(tmp.path(), Some(&both)),
                EnrichmentStage::AcoustId
            ),
            "complete"
        );
        let one = manifest_with(vec![("acoustid", rec(&["01 A.m4a"]))]);
        assert_eq!(
            status_of(
                &scan_album_dir(tmp.path(), Some(&one)),
                EnrichmentStage::AcoustId
            ),
            "missing"
        );
    }

    /// A stage that was off when it was saved says nothing: it falls back to
    /// the file check, so a stage switched on later reads as missing.
    #[test]
    fn off_record_is_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        File::create(tmp.path().join("01 A.m4a")).unwrap();
        let off = EnrichmentRecord {
            completed_at: None,
            outcome: Some("off".into()),
            ..EnrichmentRecord::default()
        };
        let m = manifest_with(vec![("webvtt", off)]);
        assert_eq!(
            status_of(
                &scan_album_dir(tmp.path(), Some(&m)),
                EnrichmentStage::WebVtt
            ),
            "missing"
        );
    }

    /// A failed record reads as missing, a nothing-available one as complete.
    #[test]
    fn failed_reads_missing_and_nothing_available_reads_complete() {
        let tmp = tempfile::tempdir().unwrap();
        let failed = EnrichmentRecord {
            completed_at: None,
            outcome: Some("failed".into()),
            ..EnrichmentRecord::default()
        };
        let none = EnrichmentRecord {
            completed_at: Some("t".into()),
            outcome: Some("nothing_available".into()),
            ..EnrichmentRecord::default()
        };
        let m = manifest_with(vec![("itunes_lookup", failed), ("musicbrainz", none)]);
        let r = scan_album_dir(tmp.path(), Some(&m));
        assert_eq!(status_of(&r, EnrichmentStage::ItunesLookup), "missing");
        assert_eq!(status_of(&r, EnrichmentStage::MusicBrainz), "complete");
    }

    /// The three stages added for #759 are in the list, with their own keys,
    /// and have no file check (no record means "not assessed").
    #[test]
    fn new_stages_are_listed_and_unassessed_without_a_record() {
        let tmp = tempfile::tempdir().unwrap();
        let r = scan_album_dir(tmp.path(), None);
        for (stage, key) in [
            (EnrichmentStage::Lyricsfile, "lyricsfile"),
            (EnrichmentStage::BestCoverUpgrade, "best_cover_upgrade"),
            (EnrichmentStage::SongLinks, "song_links"),
        ] {
            assert_eq!(stage.manifest_key(), key);
            assert_eq!(status_of(&r, stage), "unknown");
        }
        assert!(EnrichmentStage::BpmAnalysis
            .display_name()
            .contains("not active"));
    }
}
