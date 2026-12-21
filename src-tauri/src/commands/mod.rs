// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Command modules for Tauri IPC handlers.
// =========================================
//
// This module aggregates all `#[tauri::command]` functions that the React
// frontend can call via `invoke("command_name", { ...args })`. Each
// sub-module groups related commands by domain.
//
// Architectural pattern:
//   Commands are **thin wrappers**. They accept deserialized arguments from
//   the frontend, extract managed state (via `State<'_, T>`), call the
//   appropriate `services` function to perform the actual work, and return
//   a serializable result. Business logic does NOT belong in command handlers.
//
// Registration:
//   All command functions must be listed in the `generate_handler!` macro
//   in `lib.rs`. Forgetting to register a command will cause a runtime
//   "command not found" error when the frontend tries to invoke it.
//
// Error handling:
//   Commands return `Result<T, String>` where `T` is the success payload
//   (serialized to JSON) and `String` is a human-readable error message.
//   Tauri automatically converts `Err(String)` into a rejected Promise
//   on the JavaScript side.
//
// Module map:
//   commands/
//   +-- system.rs       -- Platform info, app data directory path
//   +-- dependencies.rs -- Check/install Python, GAMDL, and external tools
//   +-- settings.rs     -- Read/write app settings, validate cookies file
//   +-- gamdl.rs        -- Start/cancel/retry downloads, queue management
//   +-- credentials.rs  -- Secure credential storage (keychain/credential vault)
//   +-- updates.rs      -- Check for component updates, upgrade GAMDL
//
// Reference: https://v2.tauri.app/develop/calling-rust/
// Reference: https://docs.rs/tauri/latest/tauri/macro.generate_handler.html

/// System information commands (platform detection, directory paths).
///
/// Provides `get_platform_info` and `get_app_data_dir` for the frontend
/// to discover the current OS, architecture, and data directory at startup.
pub mod system;

/// Dependency management commands (Python, GAMDL, `FFmpeg`, mp4decrypt, etc.).
///
/// Provides commands to check installation status and install each
/// dependency. Delegates to `services::python_manager` and
/// `services::dependency_manager` for the actual download/install work.
pub mod dependencies;

/// Application settings commands (read, write, validate).
///
/// Provides `get_settings`, `save_settings`, `validate_cookies_file`, and
/// `get_default_output_path`. Delegates to `services::config_service`.
pub mod settings;

/// Remembering one answer given outside the Settings screen.
///
/// Eight such answers were written to the page's own copy of the
/// settings and never to disk, so eight finished features did nothing.
/// See the file for the list and why it takes one named answer rather
/// than a settings object.
pub mod stored_preference;

/// GAMDL download execution commands (start, cancel, retry, queue status).
///
/// Provides `start_download`, `cancel_download`, `retry_download`,
/// `clear_queue`, `get_queue_status`, and `check_gamdl_update`. Delegates
/// to `services::download_queue` and `services::gamdl_service`.
pub mod gamdl;

/// Saved-key commands (save, read, delete), where keys are kept on Linux,
/// and developer access.
///
/// Keys go through `services::key_store`: the macOS Keychain, Windows
/// Credential Manager, or on Linux the desktop keyring or the key file.
pub mod credentials;

/// Update checking commands (check versions, upgrade GAMDL).
///
/// Provides `check_all_updates`, `upgrade_gamdl`, and
/// `check_component_update`. Delegates to `services::update_checker`.
pub mod updates;

/// Cookie management commands (browser detection, auto-import, FDA check).
///
/// Provides `detect_browsers`, `import_cookies_from_browser`, and
/// `check_full_disk_access`. Delegates to `services::cookie_service`.
pub mod cookies;

/// Embedded Apple Music login window commands (open, extract, close).
///
/// Provides `open_apple_login`, `extract_login_cookies`, and
/// `close_apple_login`. Delegates to `services::login_window_service`.
pub mod login_window;

/// Animated artwork download commands (manual trigger for album artwork).
///
/// Provides `download_animated_artwork` for explicitly fetching animated
/// cover art from Apple Music for a specific album. Delegates to
/// `services::animated_artwork_service` for the actual API query and download.
pub mod artwork;

/// Crash report IPC commands (list, get, delete, export, log frontend errors).
///
/// Provides commands for the frontend to manage crash reports and to
/// persist frontend errors to the same crash report system used by the
/// Rust panic handler. Delegates to `services::crash_report_service`.
pub mod crash_reports;

/// Download history IPC commands (list, search, clear).
///
/// Provides commands for the frontend to view, search, and clear
/// the persistent download history. Delegates to
/// `services::history_service`.
pub mod history;

/// Clipboard IPC command for the clipboard monitoring feature.
///
/// Provides `read_clipboard` to read the current clipboard text.
/// The frontend polls this command to detect supported URLs.
pub mod clipboard;
pub mod kept_files;
pub mod live_progress;

/// API field audit command — diagnostic tool for discovering new API fields.
///
/// Provides `audit_api_fields` which fetches an Apple Music album and diffs
/// its JSON attributes against the tag definitions in the tag registry.
/// Delegates to `services::api_audit_service`.
pub mod api_audit;

/// Remote feature-flag commands (#1071) — read the resolved availability
/// snapshot (`get_feature_flags`, no network) and trigger a refresh
/// (`refresh_feature_flags`, rate-limited 1/min). Delegates to
/// `services::feature_flag_service`, whose resolution chain is infallible.
pub mod feature_flags;

/// Smart Download command — cross-platform quality search.
pub mod smart_download;

/// Activity log IPC commands (#541) — export the persistent on-disk
/// activity log and reveal the logs folder in the OS file manager.
/// Complements `commands::gamdl::export_activity_log`, which exports
/// the in-memory (possibly-trimmed) entries.
pub mod activity_log;

/// Legal / compliance IPC commands (#802) — surface the embedded
/// `ACKNOWLEDGEMENTS.md` and `THIRD_PARTY_NOTICES.md` files to the
/// frontend's Help > About > Open Source Acknowledgements view. The
/// files are compiled in via `include_str!()` so the notices ride
/// inside the binary on every platform without bundle-resource
/// path quirks.
pub mod legal;

/// Snapshot + restore commands (#466). Wraps `backup_service` with
/// IPC entry points: create, list, restore, delete. Each runs on a
/// blocking thread so the FS work doesn't block the main runtime.
pub mod backup;

/// SQLite download-index IPC surface (#875 M4). Exposes the
/// read-only query helpers from
/// `services::download_index::queries` so the Library Scan +
/// Activity Log frontends can: search activity events with
/// SQL-grade filters, enumerate library gaps (known tracks not yet
/// downloaded), and upsert known tracks discovered from external
/// sources (Apple Music library sync, MusicBrainz, user-added).
/// All commands fail soft (empty list / `false`) when the DB is
/// missing — the JSON-backed flows remain authoritative.
pub mod download_index;

/// .meedyabundle profile export/import IPC surface (#876 P2 + P3 +
/// P5). Wraps `services::profile_bundle` with the Tauri commands the
/// Settings UI and import wizard call.
pub mod profile_bundle;

/// Spotify anti-ban IPC surface (M9-4). Consent acknowledgment,
/// daily-cap status, counter reset, and the dispatch-gate preview
/// the download form consumes before showing the Spotify path.
/// Companion to `services::spotify_anti_ban`.
pub mod spotify_anti_ban;

/// Wrapper-v2 interactive sign-in IPC surface (#1029). Drives the
/// daemon's own `POST /login` + `POST /login/2fa` Apple sign-in from
/// the Settings > Advanced > Wrapper "Sign in to wrapper" modal, plus
/// sign-out and an `auth.state` status probe. Companion to the
/// wrapper-v2 helpers in `services::health_check_service`.
pub mod wrapper;

/// macOS self-relocation IPC surface (#1057). Exposes the startup
/// eligibility check (`check_app_relocation`, a cheap read of managed
/// state) and the user-initiated move (`relocate_app_bundle`).
/// Companion to `services::app_relocation`.
pub mod app_relocation;

/// Word-level lyrics connectivity test IPC command (#934). Provides
/// `test_lyrics_connection`, a side-effect-free diagnostic the Settings >
/// Lyrics tab calls to verify syllable-lyrics fetch credentials without
/// running a full download. Delegates to `services::apple_music_api`.
pub mod lyrics;

/// Language-list ordering IPC command (#1249). Provides
/// `order_languages_for_display`, which orders the Metadata Language list
/// in Settings > General by the shared language policy (the person's own
/// languages first, then alphabetical by name). Delegates to
/// `utils::language`, which calls the shared `meedya-lang` crate.
pub mod language;
