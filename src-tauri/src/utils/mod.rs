// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Utility modules providing cross-cutting concerns.
// ==================================================
//
// This module aggregates three utility sub-modules that are used throughout
// the application by both the `commands` and `services` layers. None of
// these modules hold state; they are purely functional helpers.
//
// Module map:
//   utils/
//   +-- platform.rs   -- OS detection and path resolution
//   +-- archive.rs    -- HTTP download + archive extraction (ZIP, TAR.GZ)
//   +-- process.rs    -- GAMDL subprocess output parsing (regex-based)
//
// These utilities are imported by services like `python_manager`,
// `gamdl_service`, and `dependency_manager` to perform platform-specific
// file operations, download and unpack release archives, and parse GAMDL's
// stdout/stderr into structured events for the React frontend.

/// Platform detection, path resolution, and OS-specific utilities.
///
/// Provides functions to resolve the app data directory, Python binary
/// path, pip binary path, tools directory, and GAMDL config path for
/// the current operating system (macOS, Windows, Linux).
///
/// Used by: `services::python_manager`, `services::dependency_manager`,
///          `services::config_service`, `commands::system`
pub mod platform;

/// The one way a Python program is started, with a cleaned environment.
pub mod python_env;

/// Archive download and extraction utilities (ZIP, TAR.GZ).
///
/// Provides an async `download_file()` that streams HTTP responses to disk
/// with progress logging, plus format-specific extractors (`extract_zip`,
/// `extract_tar_gz`) that run synchronous I/O on Tokio's blocking thread
/// pool. The high-level `download_and_extract_verified()` combines both steps.
///
/// Used by: `services::python_manager`, `services::dependency_manager`
pub mod archive;

/// Subprocess stdout/stderr parsing for GAMDL CLI output.
///
/// Uses compiled regex patterns (via `LazyLock`) to parse yt-dlp-style
/// download progress lines, GAMDL track information, post-processing
/// steps, error messages, and file-save confirmations into a
/// `GamdlOutputEvent` enum that the frontend can render as a progress UI.
///
/// Used by: `services::gamdl_service`, `services::download_queue`
pub mod process;

/// App-wide activity log emission helpers.
///
/// Provides `emit_download_log()` and `emit_app_log()` functions for emitting
/// structured activity log events from any backend module. Centralises the
/// `ActivityLogEvent` struct that was previously private to `download_queue.rs`.
///
/// Used by: `services::download_queue`, `services::metadata_tag_service`,
///          `commands::gamdl`, `commands::updates`, `commands::dependencies`,
///          `commands::cookies`, `commands::settings`, `commands::login_window`
pub mod activity_log;

/// IPC command rate limiter.
///
/// Simple sliding-window rate limiter that prevents abuse of expensive
/// commands (downloads, API calls, updates). Each command has a configurable
/// max calls / window seconds limit.
///
/// Used by: `commands::gamdl`, `commands::updates`, `commands::cookies`
pub mod rate_limiter;

/// Collision-proof filesystem helpers.
///
/// Every `std::fs::rename` / `std::fs::write` / `std::fs::copy` path in
/// the app must use one of the helpers here rather than the raw stdlib
/// call, because `fs::rename` silently overwrites on Unix (data-loss
/// risk) and errors on Windows (platform-inconsistent). Exposes
/// `safe_rename`, `rename_if_dest_free`, `write_non_clobbering`,
/// `resolve_non_clobbering_path`, and `same_file`.
pub mod fs_safe;

/// Depth-bounded recursive directory traversal helper (#716 finding #1).
///
/// Replaces 5+ ad-hoc walkers across `services/` that each open-coded
/// `read_dir → recurse on subdirs → filter by extension/predicate →
/// accumulate`. Single primitive `walk_dir_depth(base, max_depth, visitor)`
/// covers every collect-paths / count-files / find-first use case via
/// a closure visitor. New callers should use this; existing callers
/// migrate opportunistically (#716 follow-up sub-tasks).
pub mod fs_walk;

/// Centralised reqwest::Client construction (#716 finding #2).
///
/// Replaces 13+ ad-hoc `reqwest::Client::builder()...build()` instances
/// across services/ + utils/ + commands/, each rebuilding the same
/// timeout + error-message pattern. `build_client(ClientConfig)` is
/// the single primitive; `build_simple(timeout_secs)` is the
/// convenience wrapper for the common case. New callers should use
/// these; existing callers migrate opportunistically.
pub mod http_client;

/// `context_err!` macro for Tauri command error wrapping (audit v2 #7).
///
/// Replaces ~30-40 sites of `.map_err(|e| format!("...: {e}"))?`
/// with `context_err!(result, "...")?`. The macro is exported via
/// `#[macro_export]` so it lives at crate root (`crate::context_err!`)
/// rather than under `utils::error_context::`. Real value isn't LOC
/// saved — it's having one place to evolve error formatting if we
/// ever migrate to a structured `CommandError` type.
pub mod error_context;

/// Subprocess line-reader spawn helper (audit v2 finding #5).
///
/// `spawn_line_reader(stream, visitor)` captures the truly-common
/// shell at every subprocess reader site (`BufReader → next_line
/// loop → visitor call`) without forcing the per-line work into a
/// generic shape. Direct enabler for new pip-engine implementations
/// (Votify M9, yt-dlp M10) which follow the engine_runner pattern;
/// callers with caller-specific per-stream state (companion
/// supervisor's watchdog/accumulator, download queue's last-clean
/// threading) keep their inline implementations and document the
/// choice in-source.
pub mod subprocess_reader;

/// Atomic JSON file write helper (#716 finding #8).
///
/// Replaces 5+ services that independently implement the same
/// `serialize → write to .tmp → rename` durability pattern (settings,
/// queue, history, crash reports, manifest, engine config). Single
/// primitive `atomic_write_json(path, data, context)` makes future
/// durability changes (fsync, retry-on-EBUSY, lock-file support)
/// touch one place.
pub mod atomic_write;

/// Per-file write-coordination locks for concurrent enrichment stages
/// (#779 Option 2). When AcoustID and ReplayGain both write freeform
/// atoms to the same M4A file (`tag_save`), the
/// read-modify-write cycle races at the byte level — last write wins,
/// losing the other stage's atoms. `FileWriteLocks` serialises writes
/// at the granularity of a single file so the slow per-file analyses
/// (chromaprint, FFmpeg ebur128) can run truly in parallel while the
/// fast millisecond-scale writes coordinate correctly.
pub mod file_locks;

/// Ring-buffer for subprocess output lines with per-line size cap
/// (#893). Replaces the pre-#893 `Arc<Mutex<Vec<String>>>` buffers
/// in `services::download_queue` that accumulated unbounded
/// per-GAMDL-subprocess output for the lifetime of the download —
/// the largest single contributor to RSS growth identified in the
/// 2026-05-28 memory audit (#897).
/// Reading timestamps out of lyrics and subtitle files.
///
/// One reader shared by every output format. Three separate copies used to
/// exist and they disagreed about spaces and about unreadable values, so the
/// same file could produce different timings depending on which format you
/// asked for (#1158).
/// Keeping a saved file that could not be read, before something overwrites it.
///
/// Settings, the queue and the history are all read at startup. When one
/// cannot be read the app used to carry on with nothing and say nothing, and
/// the next save then destroyed the evidence (#1156).
/// Reading a picture's size and kind from the first few bytes of it.
///
/// Used to decide whether a cover found elsewhere is genuinely better than the
/// one already saved, and to give the saved file the right name (#1159).
pub mod image_info;

pub mod damaged_file;

pub mod lyric_time;

pub mod bounded_log;

/// Cutting text short without crashing on ordinary punctuation.
///
/// Rust strings are stored as bytes; cutting one at a fixed byte position
/// can land in the middle of a multi-byte character (a curly quote, a
/// long dash, an accented letter) and Rust stops the program rather than
/// produce a broken half-character. `truncate_str` / `truncate_string_in_place`
/// walk back to the nearest whole-character boundary first, so shortening
/// ordinary human-written text — album notes, release notes, error
/// messages — can never crash the app.
pub mod text;

/// Working out whether this build of the app is finished or unfinished.
///
/// One rule, in one place. It used to be written out separately in each
/// place that asked, and when one copy was corrected the others were
/// not — see the file itself for what that cost.
pub mod version;

/// Language tags, in one place (#1244): what to store for the metadata
/// language, which storefront a locale points at, what goes into a lyric
/// file's language line, what a music video's subtitle files are called,
/// and the order of the Metadata Language list. A thin layer over the
/// shared `meedya-lang` crate, which implements the shared language policy
/// (docs/standards/media-language-bcp47-policy.md). Every use of that
/// crate's traits is in this one file, so a change to its API is a change
/// here only.
pub mod language;

/// The wrapper's decryption address: automatic or typed, and splitting it
/// into host and port (#1433).
pub mod wrapper_address;

/// Recognising sync-service folders from a path's names (#1448, S4a).
pub mod sync_folders;

/// Telling slow disk work from work that stands still (#1448).
pub mod signs_of_life;

/// MeedyaDL's own working folders (#1448): the two folder names every search
/// through the download folder must step over, and where they live.
pub mod working_folders;

/// Date and time helpers (#1449): the one place that writes and reads
/// stored dates, so their text form never drifts from what older versions
/// of the app wrote.
pub mod time_compat;

/// Saving loudness values into Matroska files (MKV, MKA) by an FFmpeg rewrite
/// that is checked before it replaces anything (#329, D-136).
pub mod matroska_tags;

/// Saving changes to music and video files (#1444): the only caller of the
/// shared library's save functions, with the records, the later tries and the
/// plain wording for what could not be saved.
pub mod tag_save;

/// Plain wording for failures of the computer's secure store (macOS
/// Keychain, Windows Credential Manager, the Linux desktop keyring).
///
/// Used by: `services::key_store`
pub mod secure_store;

/// Test-only: comparing produced text with checked-in expected files.
#[cfg(test)]
pub(crate) mod golden;
