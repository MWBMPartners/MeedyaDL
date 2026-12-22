// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Download-related data models.
// Defines the structures used for download requests, queue items,
// and status tracking throughout the application.
//
// ## Architecture
//
// The download pipeline works as follows:
//
// 1. The React frontend submits a `DownloadRequest` via the `start_download`
//    Tauri command (see `commands/download.rs`).
// 2. The backend creates a `QueueItemStatus` for each URL, assigns it a
//    unique ID, and pushes it onto the download queue.
// 3. The download manager processes queue items sequentially (or with
//    concurrency, depending on configuration), updating the `DownloadState`
//    as the GAMDL subprocess progresses.
// 4. State transitions are emitted to the frontend as Tauri events so
//    the UI can update in real time.
//
// ## State machine
//
// ```text
//   ┌─────────┐      ┌─────────────┐      ┌────────────┐      ┌──────────┐
//   │ Queued  │─────>│ Downloading │─────>│ Processing │─────>│ Complete │
//   └─────────┘      └─────────────┘      └────────────┘      └──────────┘
//        │                  │                    │
//        │                  │                    │
//        ▼                  ▼                    ▼
//   ┌───────────┐    ┌───────────┐        ┌───────────┐
//   │ Cancelled │    │   Error   │        │   Error   │
//   └───────────┘    └───────────┘        └───────────┘
// ```
//
// - **Queued -> Downloading**: item is picked up by the download manager.
// - **Downloading -> Processing**: GAMDL finishes fetching; remuxing/tagging begins.
// - **Processing -> Complete**: all post-processing finished successfully.
// - **Any -> Error**: an unrecoverable error occurred at any stage.
// - **Queued/Downloading -> Cancelled**: user cancelled the download.
//
// ## References
//
// - serde: <https://docs.rs/serde/latest/serde/>
// - Tauri events: <https://v2.tauri.app/develop/calling-rust/#event-system>

use serde::{Deserialize, Serialize};

use super::gamdl_options::GamdlOptions;

/// A download request submitted by the user from the React frontend.
///
/// This struct is deserialized from the JSON payload of the `start_download`
/// Tauri command. It contains the target URL(s) and optional quality/format
/// overrides that take precedence over the global `AppSettings`.
///
/// ## Frontend origin
///
/// Created by the download form component (`src/components/download/DownloadForm.tsx`)
/// when the user clicks "Download". The frontend serializes this as JSON
/// and sends it via `invoke("start_download", { request: ... })`.
///
/// ## Processing
///
/// The backend's download command handler in `commands/download.rs`:
/// 1. Reads the current `AppSettings` and converts them to `GamdlOptions`.
/// 2. Merges `self.options` (if present) on top of the global options.
/// 3. Creates one `QueueItemStatus` per URL and enqueues them.
///
/// `Default` is implemented so callers can use struct-update syntax
/// (`DownloadRequest { urls: ..., ..Default::default() }`) — important
/// because adding new optional fields (e.g. `mv_companion_override` in
/// #717 5e) shouldn't require updating every existing struct literal.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DownloadRequest {
    /// One or more Apple Music URLs to download. Each URL can be a song,
    /// album, playlist, or music video link. The download manager creates
    /// a separate `QueueItemStatus` for each URL.
    pub urls: Vec<String>,

    /// Optional per-download overrides for GAMDL options.
    ///
    /// - `None` -- use the global `AppSettings` for all options.
    /// - `Some(opts)` -- only the `Some(...)` fields within `opts` override
    ///   the global settings; `None` fields are inherited.
    ///
    /// See `GamdlOptions` in `gamdl_options.rs` for why all fields are
    /// `Option<T>` and how the merge works.
    pub options: Option<GamdlOptions>,

    /// Per-item override for the music-video-companion enrichment stage
    /// (#717 sub-feature 5e, Phase 5d-prep).
    ///
    /// - `None` -- inherit `AppSettings.music_video_companion`. Default
    ///   for normal queue additions from the Download form / clipboard /
    ///   deep links.
    /// - `Some(true)` -- force-enable MV companion downloads for THIS item
    ///   only, regardless of the global setting. Used by the Library Scan
    ///   gap-fill flow when the user opts in to "Yes, include music
    ///   videos" on a re-download where the global setting is off.
    /// - `Some(false)` -- force-disable MV companion downloads for THIS
    ///   item only. Used when the user opts out on a re-download where
    ///   the global setting is on.
    ///
    /// Stored on the resulting `QueueItem` so the enrichment task can
    /// consult it before falling back to settings. Persists across app
    /// restarts via `PersistedQueueItem` so an in-flight queue carrying
    /// per-item MV decisions survives a crash recovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mv_companion_override: Option<bool>,

    /// True when duplicate detection replaced the person's own album,
    /// playlist or artist link(s) with per-song `album?i=` links (D-156).
    /// Those links are an internal way of asking for part of an album, so
    /// the download is NOT a "single-song link" in the sense of D-139:
    /// the after-download steps must treat it like an album download.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub urls_rewritten: bool,
}

/// Response returned by the `start_download` Tauri command.
///
/// Contains the unique download ID and an optional duplicate warning
/// when the submitted URL is already present in the active queue.
/// The frontend uses the `duplicate_warning` field to show a toast
/// notification without blocking the download.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartDownloadResult {
    /// The unique download ID (UUID v4) assigned to this download.
    pub download_id: String,
    /// Optional warning message when a duplicate URL is detected in the queue.
    /// `None` when the URL is not a duplicate.
    pub duplicate_warning: Option<String>,
}

/// The possible states of a download queue item.
///
/// This enum models the state machine for a single download. See the
/// ASCII diagram in the module-level comment above for the full transition
/// graph.
///
/// ## Serialization
///
/// `#[serde(rename_all = "snake_case")]` ensures these serialize to
/// `"queued"`, `"downloading"`, etc. in JSON, matching the conventions
/// used in the React frontend's TypeScript types.
///
/// ## Frontend consumption
///
/// The React frontend pattern-matches on these string values to render
/// the appropriate status badge, progress bar, and action buttons for
/// each queue item in the download queue UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    /// **Initial state.** The item is waiting in the queue to be picked
    /// up by the download manager. The user can cancel from this state.
    Queued,

    /// **Active state.** The GAMDL subprocess is running and fetching
    /// content from Apple Music's CDN. Progress percentage and speed
    /// are updated in real time. The user can cancel from this state.
    Downloading,

    /// **Active state.** The download has finished and GAMDL is
    /// performing post-download processing: decrypting, remuxing into
    /// the target container format, embedding metadata tags, and
    /// attaching cover art. This stage cannot be cancelled.
    Processing,

    /// **Terminal state (success).** The download completed successfully.
    /// `QueueItemStatus::output_path` contains the path to the result.
    Complete,

    /// **Terminal state (failure).** An unrecoverable error occurred
    /// during downloading or processing. `QueueItemStatus::error`
    /// contains the error message. The user can retry from the UI.
    Error,

    /// **Terminal state (user-initiated).** The user cancelled the
    /// download while it was in the `Queued` or `Downloading` state.
    /// Any partially-downloaded files are cleaned up.
    Cancelled,
}

/// Detailed status of a single download queue item.
///
/// This struct is the primary data structure for communicating download
/// progress between the Rust backend and the React frontend. It is:
///
/// - Returned by the `get_queue_status` Tauri command (bulk query).
/// - Emitted as the payload of `download-progress` Tauri events
///   (real-time updates).
///
/// ## Unique ID
///
/// The `id` field is a UUID v4 string generated at queue insertion time.
/// It uniquely identifies this queue item across the lifetime of the
/// application session. The frontend uses it as a React list key and
/// to correlate incoming events with the correct queue item.
///
/// ## Reference
///
/// - UUID v4 generation: <https://docs.rs/uuid/latest/uuid/>
/// - Tauri events: <https://v2.tauri.app/develop/calling-rust/#event-system>
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueItemStatus {
    /// Unique identifier for this queue item (UUID v4 string).
    /// Generated once at creation time and never changes. Used as the
    /// correlation key between backend state and frontend UI elements.
    pub id: String,

    /// The original Apple Music URL(s) being downloaded. For single-track
    /// downloads this contains one URL; for batch requests it may contain
    /// multiple. Displayed in the queue UI as the item's title/subtitle.
    pub urls: Vec<String>,

    /// The detected media service for this download (e.g., "apple-music",
    /// "spotify", "youtube"). Detected at enqueue time from the URL domain.
    /// `None` for items queued before multi-service support was added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,

    /// The download engine used for this item (e.g., "gamdl", "votify",
    /// "ytdlp"). Resolved at enqueue time via the engine registry.
    /// `None` for items queued before multi-service support was added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,

    /// Current state in the download state machine. See `DownloadState`
    /// for the full list of states and allowed transitions.
    pub state: DownloadState,

    /// Download progress as a percentage (0.0 to 100.0). Updated in real
    /// time by parsing GAMDL's stdout output. For album/playlist downloads,
    /// this reflects overall progress across all tracks.
    pub progress: f64,

    /// Name of the track currently being downloaded. Populated when
    /// downloading albums or playlists; `None` for single-track downloads.
    /// Parsed from GAMDL's stdout progress lines.
    pub current_track: Option<String>,

    /// Album name for display in the progress bar. Populated at download
    /// start from the Apple Music API or parsed from the URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_name: Option<String>,

    /// Album artist name for display in the progress bar. Populated at
    /// download start from the Apple Music API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist_name: Option<String>,

    /// Pre-resolved 120x120 JPEG thumbnail URL for the album cover, used
    /// by the queue row Tier 1 album-art column (#911-2). Populated by
    /// `try_fetch_metadata()` at enqueue time alongside `album_name` /
    /// `artist_name`; remains `None` for non-Apple-Music services and
    /// for items queued before the early-metadata fetch returns.
    ///
    /// The URL is built by substituting `{w}` / `{h}` / `{c}` / `{f}`
    /// in `AlbumMetadata::artwork_url_template` (the same template the
    /// `cover_art_fallback` service uses for full-size cover writes).
    /// 120×120 covers a 60-pixel display at 2× retina. Frontend renders
    /// via lazy-loaded `<img loading="lazy">`; image load failures fall
    /// through to a generic music-note placeholder rendered client-side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artwork_url: Option<String>,

    /// Total number of tracks to download. `Some(n)` for albums/playlists,
    /// `None` for single-track downloads. Used by the frontend to render
    /// "Track 3 of 12" style progress indicators.
    pub total_tracks: Option<usize>,

    /// Number of tracks completed so far. Incremented each time GAMDL
    /// reports a track as finished. Combined with `total_tracks` to
    /// calculate per-track progress.
    pub completed_tracks: Option<usize>,

    /// Current download speed as a human-readable string (e.g., `"2.5 MB/s"`).
    /// Parsed from GAMDL/yt-dlp stdout. `None` when not actively
    /// downloading (i.e., in Queued, Processing, or terminal states).
    pub speed: Option<String>,

    /// Estimated time remaining as a human-readable string (e.g., `"00:45"`).
    /// Parsed from GAMDL/yt-dlp stdout. `None` when ETA is not available.
    pub eta: Option<String>,

    /// Human-readable label describing what's currently happening during
    /// the Processing state. Updated by enrichment stages and companion
    /// downloads so the UI can show specific activity instead of generic
    /// "Processing..." (e.g., "Enriching metadata...", "Companion: ALAC 5/28",
    /// "ReplayGain 12/28"). `None` outside of Processing state.
    pub processing_label: Option<String>,

    /// Intra-Processing progress estimate in the range 0.0–1.0 (#576).
    ///
    /// Set by each enrichment stage at its start / end so the queue-level
    /// progress bar shows visible forward motion DURING the Processing
    /// state — not just a single 0 → 1 jump when the item transitions
    /// from `Processing` to `Complete`.
    ///
    /// Cumulative across all enrichment stages: 0.0 when the item first
    /// enters Processing, 1.0 when the final stage (manifest write)
    /// completes. Each stage contributes a fixed weight from the
    /// stage-weights table in `services::download_queue`.
    ///
    /// `None` in non-Processing states. The UI's queue-level aggregation
    /// treats `None` within a Processing item as 0.5 — a safe mid-credit
    /// default, equivalent to the pre-#576 flat credit.
    #[serde(default)]
    pub processing_progress: Option<f32>,

    /// Error message if the download failed (`state == Error`). Contains
    /// the stderr output or exception message from the GAMDL subprocess.
    /// `None` in all non-error states.
    pub error: Option<String>,

    /// Absolute path to the output file or directory on completion
    /// (`state == Complete`). For single tracks this is the file path;
    /// for albums/playlists this is the folder path. `None` before
    /// completion.
    pub output_path: Option<String>,

    /// The audio codec that was actually used for this download. May
    /// differ from the user's preferred codec if the fallback system
    /// was triggered (see `AppSettings::fallback_enabled`). Displayed
    /// in the queue UI so the user knows what quality they received.
    pub codec_used: Option<String>,

    /// Whether the audio codec fallback chain was used for this
    /// download. When `true`, the download succeeded but with a
    /// different codec than the user's first preference. The frontend
    /// uses this to show a warning indicator. Only ever set by
    /// `try_fallback()`, which refuses to run for a music video — a
    /// video's codec order is walked by GAMDL inside a single run, and
    /// its resolution is a ceiling that cannot fail.
    pub fallback_occurred: bool,

    /// Whether this download was attempted using the wrapper authentication
    /// system. Used by the frontend to conditionally show the "Retry without
    /// Wrapper" button on failed downloads, so users can fall back to
    /// cookie-based auth. Set from the merged options at enqueue time.
    #[serde(default)]
    pub used_wrapper: bool,

    /// Whether `output_path` points to a directory (album/playlist) rather
    /// than a single file. The frontend uses this to decide whether to show
    /// "Open File" (single track) vs only "Open Folder" (album directory),
    /// and to open the directory directly instead of extracting a parent path.
    #[serde(default)]
    pub output_is_directory: bool,

    /// Non-fatal warnings collected during the download (e.g., GAMDL
    /// error-pattern lines that didn't prevent the process from exiting
    /// successfully). Displayed in the queue UI as amber text below the
    /// URL for completed items. Empty for clean completions.
    #[serde(default)]
    pub warnings: Vec<String>,

    /// Union of `audioTraits` across all tracks in this download as
    /// returned by the Apple Music catalog API (e.g.,
    /// `["atmos", "lossless", "lossy-stereo", "spatial"]`). Populated
    /// during the early-metadata fetch in `process_queue` and used by
    /// `plan_companions` (#504) to skip companion tiers whose codec
    /// has no matching trait, instead of letting GAMDL crash with
    /// `NoneType.audio_track`. Empty when no API metadata was reachable.
    #[serde(default)]
    pub audio_traits: Vec<String>,

    /// Number of music-video companions discovered for this item, once
    /// the enrichment task has run its MV-relation lookup (#776). `None`
    /// before the lookup runs (or when MV companions are disabled);
    /// `Some(n)` once the count is known. Read by the completion-task
    /// timeout calculation so the *companion-wait* deadline can scale
    /// against the real number of MV downloads still pending instead of
    /// the conservative `min(track_count, 30)` estimate used pre-lookup.
    /// Cleared on retry alongside the other per-attempt state.
    #[serde(default)]
    pub mv_companion_count: Option<usize>,

    /// ISO 8601 timestamp (`YYYY-MM-DDTHH:MM:SS.sssZ`) when this item
    /// was added to the queue. Used for sorting the queue display and
    /// for calculating elapsed time.
    pub created_at: String,
}

// ============================================================
// Unit Tests
// ============================================================

#[cfg(test)]
mod tests {
    use super::*;

    // ----------------------------------------------------------
    // DownloadState serde serialization
    // ----------------------------------------------------------

    /// Verifies that `DownloadState::Queued` serializes to the
    /// snake_case string `"queued"` as expected by the React frontend.
    #[test]
    fn download_state_queued_serializes_correctly() {
        let json = serde_json::to_string(&DownloadState::Queued).unwrap();
        assert_eq!(json, "\"queued\"");
    }

    /// Verifies that `DownloadState::Downloading` serializes to
    /// `"downloading"` for the frontend status badge rendering.
    #[test]
    fn download_state_downloading_serializes_correctly() {
        let json = serde_json::to_string(&DownloadState::Downloading).unwrap();
        assert_eq!(json, "\"downloading\"");
    }

    /// Verifies that `DownloadState::Processing` serializes to
    /// `"processing"` for the frontend progress indicator.
    #[test]
    fn download_state_processing_serializes_correctly() {
        let json = serde_json::to_string(&DownloadState::Processing).unwrap();
        assert_eq!(json, "\"processing\"");
    }

    /// Verifies that `DownloadState::Complete` serializes to
    /// `"complete"` for the frontend completion indicator.
    #[test]
    fn download_state_complete_serializes_correctly() {
        let json = serde_json::to_string(&DownloadState::Complete).unwrap();
        assert_eq!(json, "\"complete\"");
    }

    /// Verifies that `DownloadState::Error` serializes to
    /// `"error"` for the frontend error display.
    #[test]
    fn download_state_error_serializes_correctly() {
        let json = serde_json::to_string(&DownloadState::Error).unwrap();
        assert_eq!(json, "\"error\"");
    }

    /// Verifies that `DownloadState::Cancelled` serializes to
    /// `"cancelled"` for the frontend cancellation indicator.
    #[test]
    fn download_state_cancelled_serializes_correctly() {
        let json = serde_json::to_string(&DownloadState::Cancelled).unwrap();
        assert_eq!(json, "\"cancelled\"");
    }

    /// Verifies that all `DownloadState` variants survive a full
    /// serde roundtrip (serialize to JSON, then deserialize back)
    /// without data loss or corruption.
    #[test]
    fn download_state_serde_roundtrip_all_variants() {
        let variants = vec![
            DownloadState::Queued,
            DownloadState::Downloading,
            DownloadState::Processing,
            DownloadState::Complete,
            DownloadState::Error,
            DownloadState::Cancelled,
        ];

        for variant in variants {
            let json = serde_json::to_string(&variant).unwrap();
            let deserialized: DownloadState = serde_json::from_str(&json).unwrap();
            assert_eq!(
                deserialized, variant,
                "Roundtrip failed for {:?} (json: {})",
                variant, json
            );
        }
    }

    // ----------------------------------------------------------
    // DownloadRequest serde roundtrip
    // ----------------------------------------------------------

    /// Verifies that a `DownloadRequest` with URLs but no per-download
    /// options survives a serde roundtrip, ensuring the `options: None`
    /// case is handled correctly.
    #[test]
    fn download_request_serde_roundtrip_without_options() {
        let request = DownloadRequest {
            urls: vec![
                "https://music.apple.com/us/album/example/123456789".to_string(),
                "https://music.apple.com/us/album/another/987654321".to_string(),
            ],
            options: None,
            ..Default::default()
        };

        let json = serde_json::to_string(&request).unwrap();
        let deserialized: DownloadRequest = serde_json::from_str(&json).unwrap();

        assert_eq!(deserialized.urls, request.urls);
        assert!(deserialized.options.is_none());
    }

    /// Verifies that a `DownloadRequest` with both URLs and per-download
    /// option overrides survives a serde roundtrip, preserving the
    /// nested `GamdlOptions` structure.
    #[test]
    fn download_request_serde_roundtrip_with_options() {
        let request = DownloadRequest {
            urls: vec!["https://music.apple.com/us/album/test/111".to_string()],
            options: Some(GamdlOptions {
                song_codec: Some(super::super::gamdl_options::SongCodec::Alac),
                overwrite: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        };

        let json = serde_json::to_string(&request).unwrap();
        let deserialized: DownloadRequest = serde_json::from_str(&json).unwrap();

        assert_eq!(deserialized.urls.len(), 1);
        assert!(deserialized.options.is_some());
        let opts = deserialized.options.unwrap();
        assert_eq!(
            opts.song_codec,
            Some(super::super::gamdl_options::SongCodec::Alac)
        );
        assert_eq!(opts.overwrite, Some(true));
    }

    // ----------------------------------------------------------
    // QueueItemStatus serde roundtrip
    // ----------------------------------------------------------

    /// Verifies that a fully populated `QueueItemStatus` with all
    /// optional fields set survives a serde roundtrip, ensuring no
    /// field data is lost during serialization.
    #[test]
    fn queue_item_status_serde_roundtrip_all_fields() {
        let status = QueueItemStatus {
            id: "550e8400-e29b-41d4-a716-446655440000".to_string(),
            urls: vec!["https://music.apple.com/us/album/test/123".to_string()],
            service: Some("apple-music".to_string()),
            engine: Some("gamdl".to_string()),
            state: DownloadState::Downloading,
            progress: 42.5,
            current_track: Some("Track Name".to_string()),
            total_tracks: Some(12),
            completed_tracks: Some(5),
            speed: Some("2.5 MB/s".to_string()),
            eta: Some("00:45".to_string()),
            processing_label: None,
            processing_progress: None,
            error: None,
            output_path: None,
            codec_used: Some("alac".to_string()),
            fallback_occurred: false,
            used_wrapper: false,
            output_is_directory: false,
            album_name: Some("Test Album".to_string()),
            artist_name: Some("Test Artist".to_string()),
            artwork_url: Some("https://example.com/cover-120x120.jpg".to_string()),
            warnings: Vec::new(),
            audio_traits: Vec::new(),
            mv_companion_count: None,
            created_at: "2025-01-15T10:30:00.000Z".to_string(),
        };

        let json = serde_json::to_string(&status).unwrap();
        let deserialized: QueueItemStatus = serde_json::from_str(&json).unwrap();

        assert_eq!(deserialized.id, status.id);
        assert_eq!(deserialized.urls, status.urls);
        assert_eq!(deserialized.state, status.state);
        assert!((deserialized.progress - status.progress).abs() < f64::EPSILON);
        assert_eq!(deserialized.current_track, status.current_track);
        assert_eq!(deserialized.total_tracks, status.total_tracks);
        assert_eq!(deserialized.completed_tracks, status.completed_tracks);
        assert_eq!(deserialized.speed, status.speed);
        assert_eq!(deserialized.eta, status.eta);
        assert_eq!(deserialized.error, status.error);
        assert_eq!(deserialized.output_path, status.output_path);
        assert_eq!(deserialized.codec_used, status.codec_used);
        assert_eq!(deserialized.fallback_occurred, status.fallback_occurred);
        assert_eq!(deserialized.created_at, status.created_at);
    }

    /// Verifies that a `QueueItemStatus` in the error terminal state
    /// with an error message and all progress fields as `None` survives
    /// a serde roundtrip correctly.
    #[test]
    fn queue_item_status_serde_roundtrip_error_state() {
        let status = QueueItemStatus {
            id: "error-item-id".to_string(),
            urls: vec!["https://music.apple.com/us/album/fail/999".to_string()],
            service: Some("apple-music".to_string()),
            engine: Some("gamdl".to_string()),
            state: DownloadState::Error,
            progress: 0.0,
            current_track: None,
            total_tracks: None,
            completed_tracks: None,
            speed: None,
            eta: None,
            processing_label: None,
            processing_progress: None,
            error: Some("Network timeout after 30 seconds".to_string()),
            output_path: None,
            codec_used: None,
            fallback_occurred: false,
            used_wrapper: false,
            output_is_directory: false,
            album_name: None,
            artist_name: None,
            artwork_url: None,
            warnings: Vec::new(),
            audio_traits: Vec::new(),
            mv_companion_count: None,
            created_at: "2025-02-01T08:00:00.000Z".to_string(),
        };

        let json = serde_json::to_string(&status).unwrap();
        let deserialized: QueueItemStatus = serde_json::from_str(&json).unwrap();

        assert_eq!(deserialized.state, DownloadState::Error);
        assert_eq!(
            deserialized.error,
            Some("Network timeout after 30 seconds".to_string())
        );
        assert!(deserialized.current_track.is_none());
        assert!(deserialized.speed.is_none());
    }

    /// Verifies that a `QueueItemStatus` in the complete terminal state
    /// with an output path and codec information survives a serde
    /// roundtrip, including the fallback_occurred flag.
    #[test]
    fn queue_item_status_serde_roundtrip_complete_with_fallback() {
        let status = QueueItemStatus {
            id: "complete-item-id".to_string(),
            urls: vec!["https://music.apple.com/us/album/done/555".to_string()],
            service: Some("apple-music".to_string()),
            engine: Some("gamdl".to_string()),
            state: DownloadState::Complete,
            progress: 100.0,
            current_track: None,
            total_tracks: Some(1),
            completed_tracks: Some(1),
            speed: None,
            eta: None,
            processing_label: None,
            processing_progress: None,
            error: None,
            output_path: Some("/Users/test/Music/Artist/Album/01 Track.m4a".to_string()),
            codec_used: Some("aac".to_string()),
            fallback_occurred: true,
            used_wrapper: false,
            output_is_directory: false,
            album_name: Some("Done Album".to_string()),
            artist_name: None,
            artwork_url: None,
            warnings: Vec::new(),
            audio_traits: Vec::new(),
            mv_companion_count: None,
            created_at: "2025-03-10T14:22:00.000Z".to_string(),
        };

        let json = serde_json::to_string(&status).unwrap();
        let deserialized: QueueItemStatus = serde_json::from_str(&json).unwrap();

        assert_eq!(deserialized.state, DownloadState::Complete);
        assert_eq!(
            deserialized.output_path,
            Some("/Users/test/Music/Artist/Album/01 Track.m4a".to_string())
        );
        assert_eq!(deserialized.codec_used, Some("aac".to_string()));
        assert!(deserialized.fallback_occurred);
        assert!((deserialized.progress - 100.0).abs() < f64::EPSILON);
    }
}
