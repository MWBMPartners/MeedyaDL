// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Settings and configuration service.
// Handles loading/saving the application's JSON settings file and
// syncing relevant settings to GAMDL's config.ini file. This ensures
// that GAMDL CLI commands use the same configuration as the GUI.
//
// The app has two config files:
// 1. settings.json - GUI settings (all AppSettings fields, JSON format)
// 2. config.ini - GAMDL's native config (INI format, subset of settings)
//
// ## Dual-Config Pattern
//
// This application uses a dual-config architecture:
//
// ```
// settings.json (source of truth)     config.ini (derived, for GAMDL CLI)
// ================================     ====================================
// {                                    [gamdl]
//   "default_song_codec": "alac",      (not synced - see note below)
//   "save_cover": true,         -->    save_cover = true
//   "cover_format": "raw",             cover_format = raw
//   "theme": "dark",                   (not synced - GUI-only setting)
//   ...                                ...
// }
// ```
//
// Note: codec preference is NOT written to config.ini (#617). Neither
// `song_codec` nor `song_codec_priority` round-trips through GAMDL's INI
// loader on any release in our support window — `song_codec` was removed
// in v2.9.1, and `song_codec_priority` is dropped because upstream's
// dataclass field is misspelled as `song_codec_piority`. The CLI flag
// path (`--song-codec-priority`, emitted by `GamdlOptions::audio_cli_args`)
// is authoritative. See `.github/audits/gamdl-v3.2-audit.md`.
//
// ## Key Names: Underscores, Not Hyphens
//
// GAMDL's config reader uses Python Click's `param.name` to look up keys.
// Click converts CLI flag names (e.g., `--save-cover`) to Python identifiers
// with underscores (`save_cover`). Since `configparser.ConfigParser` looks
// up keys by exact `param.name`, config keys MUST use underscores.
//
// ## Boolean Flags: `key = true`, Not Bare Keys
//
// GAMDL uses `configparser.ConfigParser(interpolation=None)` WITHOUT
// `allow_no_value=True`. Bare keys (e.g., `save_cover` on a line by itself)
// cause `configparser.ParsingError`. Boolean flags must use `key = true`.
//
// The JSON file is the single source of truth, managed by the React frontend
// via Tauri commands (load_settings, save_settings). When settings are saved,
// `sync_gamdl_config()` writes a config.ini that GAMDL can read natively.
//
// The config.ini is passed to GAMDL via `--config-path` in gamdl_service.rs.
// This avoids having to pass every setting as a CLI flag, and allows GAMDL
// to read settings it may look up that we don't explicitly pass as flags.
//
// GUI-only settings (e.g., theme, window size) exist only in settings.json
// and are not synced to config.ini since GAMDL doesn't need them.
//
// ## References
//
// - serde_json for JSON serialization: https://docs.rs/serde_json/latest/serde_json/
// - Python's configparser, which GAMDL 3 uses to read config.ini: https://docs.python.org/3/library/configparser.html
// - GAMDL config file format: https://github.com/glomatico/gamdl#configuration
// - dirs crate for platform-standard directories: https://docs.rs/dirs/latest/dirs/

use tauri::AppHandle;

// AppSettings is the Rust struct that mirrors all GUI settings.
// It derives Serialize/Deserialize for JSON round-tripping and Default for first-run defaults.
// Defined in models/settings.rs.
use crate::models::settings::{AfterQueueAction, AppSettings};
// Platform utilities for resolving the app data directory and config file paths
// across macOS, Windows, and Linux.
use crate::utils::platform;

// ============================================================
// Settings file integrity check (SHA-256)
// ============================================================

/// Compute SHA-256 hex digest of the given string content.
fn sha256_hex(content: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    crate::utils::archive::hex_lower(&hasher.finalize())
}

/// Write a checksum companion file alongside the settings file.
/// The checksum file is `settings.json.sha256` containing the hex digest.
fn write_settings_checksum(settings_path: &std::path::Path, json_content: &str) {
    let checksum_path = settings_path.with_extension("json.sha256");
    let checksum = sha256_hex(json_content);
    if let Err(e) = std::fs::write(&checksum_path, &checksum) {
        log::warn!("Failed to write settings checksum: {e}");
    }
}

/// Verify the settings file integrity against its companion checksum file.
/// Returns `true` if the checksum matches or if no checksum file exists
/// (backwards compatibility with pre-checksum settings).
/// Returns `false` if the checksum file exists but doesn't match.
fn verify_settings_checksum(settings_path: &std::path::Path, json_content: &str) -> bool {
    let checksum_path = settings_path.with_extension("json.sha256");
    if !checksum_path.exists() {
        // No checksum file — settings were written by an older version.
        // Accept them (backwards compatible) but write a checksum for next time.
        write_settings_checksum(settings_path, json_content);
        return true;
    }
    match std::fs::read_to_string(&checksum_path) {
        Ok(stored) => {
            let computed = sha256_hex(json_content);
            if stored.trim() == computed {
                true
            } else {
                log::warn!(
                    "Settings file integrity check failed: checksum mismatch \
                     (stored={}, computed={}). File may have been modified externally.",
                    &stored.trim()[..8.min(stored.trim().len())],
                    &computed[..8],
                );
                false
            }
        }
        Err(e) => {
            log::warn!("Failed to read settings checksum file: {e}");
            true // Can't verify — accept the settings
        }
    }
}

/// Runs any needed settings migrations to bring old settings files up to
/// the current schema version. Migrations run sequentially (v0→v1, v1→v2, etc.).
fn migrate_settings(settings: &mut AppSettings) {
    use crate::models::settings::CURRENT_SETTINGS_VERSION;

    if settings.settings_version >= CURRENT_SETTINGS_VERSION {
        return; // Already current
    }

    let old_version = settings.settings_version;

    // v0 → v1: initial migration (no structural changes, just stamps the version)
    if settings.settings_version == 0 {
        settings.settings_version = 1;
    }

    // v1 → v2: introduces `duplicate_detection` (#510). Serde `#[serde(default)]`
    // on the field means old settings files deserialize with
    // `DuplicateDetectionSettings::default()`, which enables dedup for the
    // "IntraAndQueued" scope — the user-agreed default. Existing users who
    // never opted in see the new behaviour turn on silently, which is the
    // intended rollout (the feature is opt-out via scope=Off).
    if settings.settings_version == 1 {
        settings.settings_version = 2;
    }

    // v2 → v3: repair legacy no-album templates (#531).
    //
    // Early MeedyaDL releases shipped `no_album_folder_template` as
    // `"{artist}/[Unknown]"` and `no_album_file_template` as
    // `"{disc} - "`. Serde only fills in MISSING fields with defaults,
    // so upgrading users keep the original (broken) values. The former
    // yields a literal `[Unknown]` directory, and the latter yields
    // empty filenames like `-.mp4` for content without `{disc}` or
    // `{title}` (notably music videos). Heal exact matches of the old
    // defaults to the current defaults; leave intentionally customised
    // values untouched.
    if settings.settings_version == 2 {
        if settings.no_album_folder_template == "{artist}/[Unknown]" {
            settings.no_album_folder_template = "{artist}/Unknown Album".to_string();
        }
        if settings.no_album_file_template == "{disc} - " {
            settings.no_album_file_template = "{title}".to_string();
        }
        settings.settings_version = 3;
    }

    // v3 → v4: repair playlist + compilation template collisions (#545, #552).
    //
    // Two upstream GAMDL defaults we inherited lack stable uniqueness
    // placeholders:
    //   - `"Playlists/{playlist_artist}/{playlist_title}"` — two playlists
    //     with the same artist + title silently overwrote each other's
    //     `.m3u8` (#545).
    //   - `"Compilations/{album}"` — two Various-Artists compilations with
    //     the same album name intermixed in one folder (#552).
    //
    // Heal both to include Apple Music's stable numeric ID in the same
    // exact-match style as the v2→v3 migration: only adjust values that
    // match the pre-v4 default; user-customised values are left alone.
    if settings.settings_version == 3 {
        if settings.playlist_file_template == "Playlists/{playlist_artist}/{playlist_title}" {
            settings.playlist_file_template =
                "Playlists/{playlist_artist}/{playlist_title} ({playlist_id})".to_string();
        }
        if settings.compilation_folder_template == "Compilations/{album}" {
            settings.compilation_folder_template = "Compilations/{album} ({album_id})".to_string();
        }
        settings.settings_version = 4;
    }

    // v4 → v5: introduces `wrapper_decrypt_ip` (#743). The new field
    // gets `"127.0.0.1:10020"` via `#[serde(default = …)]` for upgrading
    // users — same value GAMDL would have used at the CLI default, so
    // local-wrapper setups see no behavioural change. Remote-wrapper
    // users now have a settings field they can configure to point at
    // their wrapper host (previously impossible from the UI).
    if settings.settings_version == 4 {
        settings.settings_version = 5;
    }

    // v5 → v6: introduces `wrapper_url` (#853, GAMDL v3.6 support).
    //
    // The new field gets `"http://127.0.0.1"` via `#[serde(default = …)]`
    // for upgrading users — same value GAMDL v3.6's `WrapperApi.create()`
    // uses as its CLI default, so users with a local wrapper-v2 daemon
    // on port 80 see no behavioural change. Users still on GAMDL ≤ 3.5.x
    // continue to use the existing `wrapper_account_url` /
    // `wrapper_m3u8_ip` / `wrapper_decrypt_ip` triple (capability-gated
    // in the CLI/INI emission sites). Both field families coexist in the
    // settings file; the runtime picks which to emit based on the
    // detected GAMDL version.
    if settings.settings_version == 5 {
        settings.settings_version = 6;
    }

    // v6 → v7: cron channels (Nightly/Weekly/Monthly) removed.
    //
    // The producer-side cron-channel workflows (nightly-release.yml,
    // weekly-release.yml, monthly-release.yml) were removed alongside
    // their corresponding GitHub branches + tags + releases in the
    // v1.11.0 cleanup. The `UpdateChannel` enum still has the three
    // variants for backwards-compat deserialisation of older
    // settings.json files — without that, a user upgrading from a
    // pre-v1.11.0 build with `"update_channel": "nightly"` would fail
    // settings load entirely.
    //
    // This migration promotes any user previously subscribed to a
    // deprecated cron channel up to Alpha (the closest active channel).
    // Alpha is the new bleeding-edge channel and is push-driven on
    // the alpha long-lived branch; from the user's perspective the
    // build cadence is similar (or slightly slower) but the
    // conflict-issue noise is gone.
    if settings.settings_version == 6 {
        let old_channel = settings.update_channel;
        settings.update_channel = settings.update_channel.migrate_deprecated_to_alpha();
        if old_channel != settings.update_channel {
            log::info!(
                "Migrated deprecated update channel {:?} → {:?} (v1.11.0 cron-channel cleanup)",
                old_channel,
                settings.update_channel
            );
        }
        settings.settings_version = 7;
    }

    // v7 -> v8: introduces `animated_artwork_resolution` (#972); serde
    // default Fhd for upgrading users. Deliberate behaviour change (was
    // always highest rendition). Only stamps the version.
    if settings.settings_version == 7 {
        settings.settings_version = 8;
    }

    // v8 -> v9: introduces `musicbrainz_search_fallback` (MusicBrainz
    // 2026-11-30 search-upgrade readiness, #1120 — guarded S1/S2 search
    // fallback tier). The new field gets `true` via `#[serde(default = …)]` for
    // upgrading users; that default is inert unless the user has also
    // enabled `musicbrainz_lookup` or `music_video_companion` (both
    // default-off), so no upgrading user sees new network traffic just
    // from this migration. Only stamps the version.
    if settings.settings_version == 8 {
        settings.settings_version = 9;
    }

    // v9 -> v10: `default_video_codec_priority` (a single comma-separated
    // `String`) became `video_codec_fallback_chain` (a real, ordered list
    // of `VideoCodec` values — the same shape the audio fallback chain
    // already used). Music videos can now step down through codecs the
    // same way songs do, instead of the whole priority list being one
    // hand-typed piece of text nothing validated.
    //
    // Nothing here actually converts the old value to the new one — that
    // conversion happens inside the field's own reader,
    // `deserialize_video_codec_chain` in `models/settings.rs`, which
    // accepts either the old text or the new list. It has to live there
    // and not here: a settings file whose JSON doesn't match a field's
    // Rust type fails to parse as a WHOLE, before this function is ever
    // reached, so a plain type change on this field would make an
    // upgrading person's entire settings file look "damaged" and get
    // reset to defaults. See the long comment above
    // `AppSettings::video_codec_fallback_chain` for the full reasoning.
    //
    // The old `video_fallback_chain` (a list of video RESOLUTIONS to
    // fall back through) is dropped in this same version bump, with
    // nothing replacing it. It's safe to just delete: nothing in the
    // codebase ever read it, so no download's outcome depended on it —
    // a chain of different resolution ceilings can't change whether a
    // video is available, only a chain of different codecs can (see the
    // doc comment on `VideoResolution` for why).
    if settings.settings_version == 9 {
        settings.settings_version = 10;
    }

    // v10 -> v11: adds `drm_backend` and `prd_path` (GAMDL 3.9's second way
    // of unlocking copy-protected tracks, PlayReady).
    //
    // Nothing to convert. Both fields are new, both take their defaults
    // through `#[serde(default)]` for anyone upgrading, and those defaults
    // — GAMDL's built-in Widevine unlocking, and no device file — are
    // exactly what every download did before the fields existed. MeedyaDL
    // does not even send the options to GAMDL while they hold those values,
    // so an upgrading person's command line is unchanged, not merely
    // equivalent. This only stamps the version.
    if settings.settings_version == 10 {
        settings.settings_version = 11;
    }

    // v11 -> v12: the notifications rework (#1431) adds
    // `native_notification_when`, `native_notification_scope` and four
    // per-event switches (`notify_download_complete`,
    // `notify_download_failed`, `notify_queue_finished`,
    // `notify_clipboard_link`).
    //
    // Nothing to convert. Every new field takes its default through
    // `#[serde(default)]` when an older file is read, and those defaults
    // are the maintainer's chosen starting point (system notifications
    // only for important messages, only while MeedyaDL is not in front,
    // every per-event switch on). The three existing notification fields
    // (`desktop_notifications`, `notification_style`,
    // `notification_auto_dismiss_seconds`) keep whatever the person had.
    // This only stamps the version.
    if settings.settings_version == 11 {
        settings.settings_version = 12;
    }

    // v12 -> v13: the wrapper decryption address becomes AUTOMATIC when
    // empty (#1433): it is then worked out from the wrapper address in use
    // plus the standard port. The old default `127.0.0.1:10020` was what
    // every untouched install stored; for a local wrapper the automatic
    // value is the very same address, so clearing it changes nothing for
    // them, and for a remote wrapper it now follows the wrapper address.
    // Any other value was typed by the person and is kept.
    if settings.settings_version == 12 {
        if settings.wrapper_decrypt_ip.trim() == "127.0.0.1:10020" {
            settings.wrapper_decrypt_ip = String::new();
        }
        settings.settings_version = 13;
    }

    // v13 -> v14: the "Wrapper URL" becomes AUTOMATIC when empty (#1459).
    //
    // Decided by the maintainer:
    // docs/decisions/D-003-wrapper-url-automatic-when-empty.md (#1459).
    //
    // The old default `http://127.0.0.1` (port 80, a trailing `/` allowed)
    // was what every untouched install stored. It is right for GAMDL 3.6 to
    // 4.0.x but wrong for 4.1 and newer (port 8080), and the automatic
    // value gives the same address on the older GAMDL versions, so
    // clearing it changes nothing there. Any other value (including
    // `http://127.0.0.1:80`) was typed by the person and is kept.
    if settings.settings_version == 13 {
        let url = settings.wrapper_url.trim();
        if url == "http://127.0.0.1" || url == "http://127.0.0.1/" {
            settings.wrapper_url = String::new();
        }
        settings.settings_version = 14;
    }

    // v14 -> v15: adds `library_check_mode` (#1448, #1437). An older file has
    // no entry and serde fills in the default (compare only, which changes
    // nothing about downloads).
    if settings.settings_version == 14 {
        settings.settings_version = 15;
    }

    // v15 -> v16: adds the five "saving changes to files" settings. An older
    // file has no entries and serde fills in the defaults (no extra folders,
    // 2 immediate and 3 later tries, keep other programs' details, do not
    // keep the old file date).
    if settings.settings_version == 15 {
        settings.settings_version = 16;
    }

    // v16 -> v17: adds `download_check_depths` (#1508). An older file has no
    // entry and serde fills in the recommended depths.
    if settings.settings_version == 16 {
        settings.settings_version = 17;
    }

    // v17 -> v18: adds `repair_damaged_downloads` (#1508). An older file has
    // no entry and serde fills in the default (on).
    if settings.settings_version == 17 {
        settings.settings_version = 18;
    }

    // v18 -> v19: adds `menu_bar_progress` and `progress_panel` (#1603). An
    // older file has neither and serde fills in the defaults (off, off).
    if settings.settings_version == 18 {
        settings.settings_version = 19;
    }

    // v19 -> v20: adds `hold_replaced_files` and `hold_days` (#1448). An
    // older file has neither and serde fills in the defaults (off, 30).
    if settings.settings_version == 19 {
        settings.settings_version = 20;
    }

    // v20 -> v21: adds `staging_enabled` (#1448). An older file has no entry
    // and serde fills in the default (off).
    if settings.settings_version == 20 {
        settings.settings_version = 21;
    }

    if old_version != settings.settings_version {
        log::info!(
            "Migrated settings from v{old_version} to v{}",
            settings.settings_version
        );
    }
}

/// Reads the stored settings, and does nothing else.
///
/// This is the plain read: open the file, warn if the checksum does not
/// match, parse it, run any schema migrations, and hand back what was
/// there. On a first run — or a file too damaged to parse — it hands back
/// the standard settings.
///
/// It deliberately has NO side effects. `load_settings_at_startup` is this
/// plus the things that only make sense when the app is starting up: resetting
/// verbose logging, recording the version just seen, rewriting GAMDL's
/// config file, and setting the live logging flag.
///
/// **Why the separation is load-bearing.** `update_settings_field` changes
/// one field and writes the file straight back. If it read through
/// `load_settings_at_startup`, it would quietly carry every one of those startup
/// actions with it — so somebody with verbose logging switched on would
/// have had it switched off *and saved* simply by collapsing the sidebar,
/// because the read did that on the way past. That is precisely the class
/// of "this write touched something I never asked it to" the narrow write
/// exists to prevent. Caught in review, before it shipped.
pub(crate) fn read_settings_from_disk(app: &AppHandle) -> Result<AppSettings, String> {
    // Resolve the settings file path: {app_data_dir}/settings.json
    // On macOS: ~/Library/Application Support/com.meedyasuite.meedyadl/settings.json
    // On Windows: %APPDATA%\com.meedyasuite.meedyadl\settings.json
    // On Linux: ~/.local/share/com.meedyasuite.meedyadl/settings.json
    let settings_path = platform::get_app_data_dir(app).join("settings.json");

    let settings = if settings_path.exists() {
        // Read the entire file into a string. This is synchronous (blocking I/O)
        // since settings are loaded during Tauri command handlers which run on
        // the Tokio thread pool and can tolerate brief blocking.
        let contents = std::fs::read_to_string(&settings_path)
            .map_err(|e| format!("Failed to read settings file: {e}"))?;

        // Verify integrity: check the SHA-256 checksum companion file.
        // A mismatch means the file was modified externally (manual edit,
        // import from another machine, or tampering). We log a warning
        // but still load the settings — the user may have intentionally
        // edited the file.
        if !verify_settings_checksum(&settings_path, &contents) {
            log::warn!("Settings file may have been modified externally — loading anyway");
        }

        // Deserialize the JSON into AppSettings. serde_json handles:
        // - Missing fields: filled with #[serde(default)] values
        // - Extra fields: silently ignored (forward compatibility)
        // - Type mismatches: returns a descriptive parse error
        //
        // If parsing fails (e.g., a field type changed between versions),
        // fall back to defaults rather than returning an error, so the app
        // still starts. But this is whole-file, not per-field: serde does
        // not parse a struct field by field and keep the good ones -- if
        // ONE field's JSON shape doesn't match its Rust type, the WHOLE
        // file fails to parse, and the `Err` branch below returns
        // `AppSettings::default()` for every field, not just the broken
        // one. The output folder, cookies path, templates, credentials --
        // everything the person had configured -- reverts to defaults
        // together. See `models/settings.rs`'s comment on
        // `video_codec_fallback_chain` for the full explanation of why
        // that matters and how a field with a real shape change avoids
        // triggering this by handling both the old and new shape in its
        // own reader instead.
        // Ref: https://docs.rs/serde_json/latest/serde_json/fn.from_str.html
        match serde_json::from_str(&contents) {
            Ok(mut parsed) => {
                // Run any needed schema migrations (v0→v1, etc.)
                migrate_settings(&mut parsed);
                parsed
            }
            Err(e) => {
                // Keep the unreadable file, and say so (#1156).
                //
                // The note that used to be here said the file was "preserved
                // on disk". That was true at this instant and not for long:
                // the app then runs on defaults, and the first thing that
                // saves settings writes those defaults straight over the file
                // it could not read. Everything the person had configured was
                // gone, and the only sign was a line in a log.
                //
                // Moving it aside makes it recoverable. The stale checksum
                // companion goes with it, or the next genuine save would be
                // greeted by a "your settings may have been modified" warning
                // that has nothing to do with anything the person did.
                log::error!(
                    "could not read the settings file — carrying on with defaults. \
                     Error: {e}. File: {}",
                    settings_path.display()
                );
                let kept = crate::utils::damaged_file::preserve_damaged_file(&settings_path);
                if kept.is_some() {
                    let checksum_path = settings_path.with_extension("json.sha256");
                    if checksum_path.exists() {
                        let _ = std::fs::remove_file(&checksum_path);
                    }
                }
                crate::utils::damaged_file::report_damaged_file(
                    app,
                    "settings",
                    kept.as_deref(),
                    "MeedyaDL has started with its standard settings, so anything you had \
                     changed will need setting again.",
                );
                AppSettings::default()
            }
        }
    } else {
        // First run: no settings file exists yet. Return the default settings
        // which are defined via #[derive(Default)] on AppSettings.
        // The defaults provide sensible out-of-the-box values for all settings.
        log::info!("No settings file found, using defaults");
        AppSettings::default()
    };

    Ok(settings)
}

/// The app version the person was running before this launch.
///
/// Written once, by the first run of [`load_settings_at_startup`], from
/// the settings file as it was found — before that function writes the
/// current version over it. Read by [`get_version_at_last_launch`].
///
/// Empty means a fresh install: there was no previous version. That is
/// not the same as "we do not know", and callers rely on the difference
/// to avoid showing an upgrade notice to somebody who has just installed
/// the app for the first time.
static VERSION_AT_LAST_LAUNCH: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// What version was the person running before this launch?
///
/// * `Some("1.10.7")` — they upgraded, and that is where they came from.
/// * `Some("")` — a fresh install. There was no previous version.
/// * `None` — settings have not been loaded yet this run, so nobody
///   knows. Callers should treat this as "not now" rather than guessing.
///
/// Reading the settings file for this instead would give the wrong
/// answer, because the stored value is overwritten with the current
/// version during startup. See the comment where this is set.
pub fn get_version_at_last_launch() -> Option<String> {
    VERSION_AT_LAST_LAUNCH.get().cloned()
}

/// Should startup switch verbose logging off for this version?
///
/// Yes on a finished release, no on an unfinished one. Verbose logs can
/// hold cookies and tokens, so they must not survive a restart on a
/// build that ordinary people run; testers on an unfinished build need
/// them to survive, which is the whole point of having them on.
///
/// # Why this is its own function
///
/// So a test can call THE REAL DECISION. The test that used to stand for
/// this called the shared rule and compared it against a copy of the
/// same rule written out in the test — which passes whatever startup
/// actually does, including going back to the old broken half-rule. A
/// reviewer pointed out it was protecting nothing, and it is the second
/// time a test on this exact rule has been written from the same belief
/// as the code it was checking.
///
/// `load_settings_at_startup` cannot be called without a running app, so
/// this is the largest piece of its reasoning that a test can reach.
fn should_reset_verbose_logging(version: &str) -> bool {
    // One shared rule, in `utils::version`, rather than written out here
    // — see that file for what it costs when each place writes its own
    // and one of them is later corrected.
    !crate::utils::version::is_unfinished_build(version)
}

/// Loads the application settings for app startup.
///
/// This is `read_settings_from_disk` — the plain read — plus the actions
/// that only make sense when the app is starting up:
///
/// * verbose activity logging is switched back off on a full release, so a
///   session that had it on cannot leak sensitive lines into the next one;
/// * the version just seen is recorded, so the frontend can tell a first
///   launch after an update;
/// * GAMDL's `config.ini` is rewritten to match;
/// * the live verbose-logging flag is set.
///
/// **Anything that just wants to read or change a stored value must NOT
/// call this.** Use `read_settings_from_disk` to read, or
/// `update_settings_field` to change one field. Those startup actions are
/// changes in their own right, and carrying them into an ordinary write
/// means the write alters things nobody asked it to.
///
/// # Arguments
/// * `app` - The Tauri app handle (for path resolution)
///
/// # Errors
///
/// Returns `Err(String)` if the settings file exists but cannot be read.
///
/// # Returns
/// * `Ok(settings)` - The loaded or default settings, after startup actions
pub fn load_settings_at_startup(app: &AppHandle) -> Result<AppSettings, String> {
    // The plain read first — see `read_settings_from_disk`. Everything
    // below this line is a startup action, and is exactly what a
    // single-field write must NOT inherit.
    let settings_path = platform::get_app_data_dir(app).join("settings.json");
    let mut settings = read_settings_from_disk(app)?;

    // Set when the reset below actually changes something, so the write
    // afterwards happens only when there is something to record — and
    // without reading the file a second time to find out.
    let mut verbose_was_just_switched_off = false;

    // Version-aware verbose logging reset.
    //
    // The current app version determines whether verbose logging persists:
    //   - Pre-release (v0.x.x): verbose logging is preserved across restarts
    //     because it's critical for debugging pre-release issues.
    //   - Full release (v1.0.0+): verbose logging is reset to false every
    //     startup to prevent sensitive data exposure in production.
    //   - Upgrade from pre-release → full release: verbose logging is reset
    //     on the first launch of the new full release.
    //
    // The `last_seen_version` field tracks the previous app version so we
    // can detect version transitions.
    let current_version = env!("CARGO_PKG_VERSION");
    let is_prerelease = !should_reset_verbose_logging(current_version);

    if is_prerelease {
        // Pre-release: preserve verbose_activity_log setting as-is.
        // This helps developers and testers keep verbose logging enabled
        // across restarts for continuous debugging.
        if settings.verbose_activity_log {
            log::info!(
                "Pre-release build (v{current_version}): preserving verbose_activity_log=true"
            );
        }
    } else {
        // Full release: always reset verbose logging to disabled on startup.
        // Verbose logging can expose sensitive data (cookies, auth tokens, API
        // responses, MusicKit credentials) so it must not persist across sessions.
        // Users can re-enable it per-session in Settings > Advanced > Diagnostics.
        if settings.verbose_activity_log {
            log::info!(
                "Full release (v{current_version}): resetting verbose_activity_log to false"
            );
            settings.verbose_activity_log = false;
            verbose_was_just_switched_off = true;
        }
    }

    // If verbose logging was just switched off, WRITE that down —
    // through the locked single-field write, not by hand.
    //
    // It used to be changed in memory only, and saved as a side effect of
    // recording a new version, which happens once per upgrade. So on an
    // ordinary restart the file still said "on", the next read handed
    // that back, and the next save turned it on again — off at every
    // startup, on again at the first save, for ever.
    //
    // The first fix wrote the whole settings object here, unlocked. A
    // reviewer pointed out that this function also runs from a task three
    // seconds after launch, by which time other things are saving: an
    // unlocked write of a whole object read moments earlier can put back
    // an older copy of everything else. Changing the one field under the
    // lock cannot. It costs a second read inside that call, once per
    // launch, which is not worth optimising.
    if verbose_was_just_switched_off {
        if let Err(e) = update_settings_field(app, |s| s.verbose_activity_log = false) {
            log::warn!("Failed to record that verbose logging was switched off: {e}");
        }
    }

    // Track version changes for first-load notices and transition logic.
    let previous_version = settings.last_seen_version.clone();

    // Remember, for the rest of this run, which version the person was on
    // BEFORE this launch.
    //
    // # Why this has to be kept separately
    //
    // The screen that says "here is what changed" needs the old version.
    // It used to read `last_seen_version` out of the settings — but by
    // the time the screen asks, this function has already written the
    // CURRENT version over it. So the screen's "previous version" was
    // always the version it was already running, the two were always
    // equal, and it never appeared. Not once, on any build, since it was
    // written. Issue #387.
    //
    // Hence a copy kept in memory that nothing overwrites. `set` only
    // succeeds the first time, which is what is wanted here: this
    // function runs more than once during startup, and only the first
    // run sees the real pre-upgrade value.
    //
    // An empty string means a fresh install — there was no previous
    // version. That is deliberately kept as an empty string rather than
    // turned into "none", so the caller can tell a fresh install apart
    // from an upgrade and show nothing on a fresh install.
    let _ = VERSION_AT_LAST_LAUNCH.set(previous_version.clone());

    if previous_version != current_version {
        log::info!(
            "Version changed: {} → {}",
            if previous_version.is_empty() {
                "(first run)"
            } else {
                &previous_version
            },
            current_version
        );
        settings.last_seen_version = current_version.to_string();
        // Persist the updated last_seen_version immediately so subsequent
        // loads (e.g., from load_settings_from_default_path) see the new value.
        //
        // This writes the file directly rather than going through
        // `save_settings`, and that matters. `update_settings_field` holds
        // the settings write lock while it calls this function, and that
        // lock is not reentrant — so calling `save_settings` here, which
        // takes the same lock, would freeze the app solid the first time a
        // single-field save ran after a version change. Writing the file
        // directly skips the lock, and skips the config.ini regeneration,
        // which the lines just below this block do anyway.
        //
        // Honest limitation: when `load_settings` is called by an ordinary
        // reader rather than from inside a locked write, this one write is
        // unserialised. Accepted, because it happens at most once per app
        // version — on the first load after an upgrade — and it writes a
        // value that no other writer ever changes.
        if let Err(e) = write_settings_to_path(&settings_path, &settings) {
            log::warn!("Failed to persist last_seen_version update: {e}");
        }
    }

    // Always regenerate GAMDL's config.ini on load to ensure the on-disk INI
    // matches the current code's key format (underscores, `key = true` booleans).
    // Without this, upgrading from a version that wrote hyphens/bare keys would
    // leave a stale config.ini that GAMDL's configparser rejects.
    if let Err(e) = sync_gamdl_config(app, &settings) {
        log::warn!("Failed to sync config.ini on load: {e}");
    }

    // Sync the verbose activity log flag to the global atomic.
    crate::utils::activity_log::set_verbose_logging(settings.verbose_activity_log);

    Ok(settings)
}

/// Loads settings from the default platform path without requiring a Tauri
/// `AppHandle`. Used during early startup (before Tauri is fully initialised)
/// to read settings like `sentry_enabled` for tracing/Sentry configuration.
///
/// Falls back to `AppSettings::default()` if the file is missing or unreadable.
/// Does NOT sync to GAMDL's config.ini (no `AppHandle` available).
///
/// Uses `platform::resolve_early_app_data_root()` rather than the current
/// bundle identifier directly so that, for exactly the first launch after
/// the `io.github.meedyadl` -> `com.meedyasuite.meedyadl` rename (before
/// `services::bundle_migration` has run inside `.setup()`), this still
/// finds the user's pre-existing `sentry_enabled` value instead of
/// silently resetting it to the default for one launch.
pub fn load_settings_from_default_path() -> Result<AppSettings, String> {
    let settings_path = platform::resolve_early_app_data_root().join("settings.json");

    if settings_path.exists() {
        let contents = std::fs::read_to_string(&settings_path)
            .map_err(|e| format!("Failed to read settings file: {e}"))?;
        serde_json::from_str(&contents).map_err(|e| format!("Failed to parse settings file: {e}"))
    } else {
        Ok(AppSettings::default())
    }
}

/// Reads the stored settings. No side effects.
///
/// **This is what almost everything wants.** It is the plain read: open
/// the file, check it, parse it, upgrade an older one, hand it back.
///
/// # Why this name belongs to the harmless one
///
/// It used to belong to the startup version below, which also switches
/// verbose logging off, records the version just seen, rewrites the
/// download engine's own configuration file and sets a global flag. Its
/// documentation said, in as many words, that anything just wanting to
/// read a value must not call it.
///
/// Forty-nine places called it anyway. Not one of them was startup.
///
/// That is not forty-nine people ignoring a warning — it is a name that
/// promised something harmless attached to something that was not, with
/// the warning kept somewhere you only look if you already suspect. The
/// effects were real: switching verbose logging off during an ordinary
/// download, and handing the Settings screen a value that then got saved
/// over the person's own choice.
///
/// So the name now belongs to the harmless one, and the startup version
/// is called `load_settings_at_startup`, which cannot be called by
/// accident and says what it does at every call site. A reviewer found
/// that changing six of the forty-nine had not finished the job; this
/// finishes it for all of them at once.
///
/// # Errors
///
/// Returns `Err(String)` if the settings file exists but cannot be read.
pub fn load_settings(app: &AppHandle) -> Result<AppSettings, String> {
    read_settings_from_disk(app)
}

/// Serialises every write to `settings.json`.
///
/// Changing one field is three steps — read the file, change the field,
/// write it back. Nothing stops a full "Save Changes" from the Settings
/// screen landing between step one and step three. If that happened, the
/// narrow write would put the pre-save file back and the person's edits
/// would be gone. The window is only milliseconds wide, but a lock costs
/// nothing and closes it completely.
///
/// Both writers have to take this lock for it to mean anything. A lock
/// only one writer takes is decoration.
///
/// A plain `std::sync::Mutex` is the right choice here because both
/// writers are ordinary blocking functions — the lock is never held
/// across an `.await`, so it cannot stall the async runtime.
///
/// It is NOT reentrant, so nothing called while holding it may take it
/// again. That is why `load_settings_at_startup` writes `last_seen_version` through
/// `write_settings_to_path` rather than `save_settings`; see the comment
/// at that call site.
static SETTINGS_WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Runs `f` while holding `SETTINGS_WRITE_LOCK`.
///
/// For the settings cache's first fill only (`SettingsCache::get_or_load`),
/// which must read the file and store it with no settings write able to
/// land in between — see the comment there. Everything else that needs the
/// lock is in this file and takes it directly. Never call this from inside
/// a function that already holds the lock: it is not reentrant.
pub(crate) fn with_settings_write_lock<T>(f: impl FnOnce() -> T) -> T {
    let _guard = SETTINGS_WRITE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f()
}

/// Writes the settings JSON to a specific path: atomic replace, 0600
/// permissions on Unix, and the matching `.sha256` companion file.
///
/// This is split out of `save_settings` for one reason. `save_settings`
/// needs a Tauri `AppHandle` only to work out where the file lives, and
/// that requirement is what kept the actual write — the atomic rename,
/// the permissions, the checksum — untested. With the path passed in, a
/// test can point it at a temporary folder and check all three.
///
/// It deliberately does NOT take `SETTINGS_WRITE_LOCK`. Callers take the
/// lock around the whole read-change-write sequence they are performing;
/// taking it here as well would deadlock them.
pub(crate) fn write_settings_to_path(
    settings_path: &std::path::Path,
    settings: &AppSettings,
) -> Result<(), String> {
    // Ensure the parent directory exists (important on first run or after data dir deletion)
    if let Some(parent) = settings_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create settings directory: {e}"))?;
    }

    // Serialize to pretty-printed JSON for human readability.
    // Pretty printing adds indentation, making the file easy to inspect and debug.
    // Ref: https://docs.rs/serde_json/latest/serde_json/fn.to_string_pretty.html
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("Failed to serialize settings: {e}"))?;

    // Atomic write: write to a temp file in the same directory, then rename.
    // This prevents corruption if the process crashes or loses power mid-write,
    // because rename() is atomic on all major filesystems (APFS, ext4, NTFS).
    // See: https://github.com/MWBMPartners/MeedyaDL/issues/230
    //
    // Note: this site is NOT migrated to `utils::atomic_write::atomic_write_json`
    // (#716 finding #8) because the in-memory `json` string is reused below
    // for `write_settings_checksum`. Migrating would force a redundant
    // re-serialisation. Future enhancement: split the helper into a two-phase
    // API that returns the serialised string for callers that need it.
    let temp_path = settings_path.with_extension("json.tmp");
    // On Unix, create the temp file with 0600 permissions from the very
    // first `open()` call so there is no window — however brief — where
    // the file (and, after rename, `settings_path` itself, since rename
    // preserves the source file's permission bits) is readable by other
    // local accounts. The previous code wrote via `std::fs::write`
    // (default umask permissions, typically 0644) and only restricted to
    // 0600 *after* the rename had already made the world-readable file
    // live at `settings_path`.
    #[cfg(unix)]
    {
        use std::fs::OpenOptions;
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temp_path)
            .map_err(|e| format!("Failed to write temp settings file: {e}"))?;
        file.write_all(json.as_bytes())
            .map_err(|e| format!("Failed to write temp settings file: {e}"))?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&temp_path, &json)
            .map_err(|e| format!("Failed to write temp settings file: {e}"))?;
    }
    std::fs::rename(&temp_path, settings_path)
        .map_err(|e| format!("Failed to rename temp settings file: {e}"))?;

    // Belt-and-braces: re-assert 0600 on the final path (#459). Redundant
    // with the 0600-mode temp-file creation above under normal operation,
    // but keeps the invariant correct even if a future call site changes
    // the write strategy without noticing the mode-on-open trick.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o600);
        if let Err(e) = std::fs::set_permissions(settings_path, perms) {
            log::debug!("Failed to set settings.json permissions: {e}");
        }
    }

    // Write integrity checksum alongside the settings file.
    // Used by load_settings() to detect tampering or corruption.
    write_settings_checksum(settings_path, &json);

    log::info!("Settings saved to {}", settings_path.display());

    Ok(())
}

/// Saves the application settings to the JSON settings file.
///
/// Writes the settings as pretty-printed JSON for human readability.
/// Also syncs relevant settings to GAMDL's config.ini file so that
/// CLI commands launched by the app use the same configuration.
///
/// This takes the whole settings object, so it is the right call only
/// when the caller genuinely means to commit every field — in practice,
/// the Settings screen's "Save Changes" button. To change one field
/// without touching the rest, use [`update_settings_field`] instead;
/// sending a whole object for a one-field change is how a half-finished
/// edit gets committed by accident (#1175).
///
/// # Arguments
/// * `app` - The Tauri app handle (for path resolution)
/// * `settings` - The settings to save
///
/// # Errors
///
/// Returns `Err(String)` if directory creation, JSON serialization, or
/// file write fails.
pub fn save_settings(app: &AppHandle, settings: &AppSettings) -> Result<(), String> {
    // Hold the write lock for the whole save so a narrow single-field
    // write cannot slip in between this read of the path and the rename.
    // A poisoned lock (a previous holder panicked) is recovered rather
    // than propagated: the data it guards is a file on disk, not an
    // in-memory structure that could have been left half-updated.
    let _guard = SETTINGS_WRITE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // A whole-object write never decides the one-off after-queue action;
    // the running app's value wins (see one_off_in_memory).
    let mut settings = settings.clone();
    if let Some(running) = one_off_in_memory(app) {
        settings.after_queue_once = running;
    }
    save_settings_while_locked(app, &settings)
}

/// The running app's value of the one-off after-queue action, if the
/// settings cache has been filled. `None` means "no running copy yet" (not
/// "no action").
///
/// # Why every write asks this
///
/// The one-off "shut down / hibernate after the queue" has TWO homes: the
/// settings file and the running app's cache. When the queue uses it up and
/// the file write fails (a full disk), only the cache is cleared. From then
/// on the FILE is wrong — and every writer that read the file and wrote it
/// back, then refreshed the cache from what it wrote, put the used-up action
/// back: ticking "don't ask again", importing cookies, signing in… and the
/// computer shut down again after the next queue, unasked (stand-in review,
/// 24 Sept 2026, after Codex's review closed the same gap for the Settings
/// screen's Save alone). Fixing each writer one by one is how that gap
/// survived; so the rule lives here and every write goes through it: the
/// running app's value wins, unless the write is itself changing the
/// one-off.
fn one_off_in_memory(app: &AppHandle) -> Option<Option<AfterQueueAction>> {
    use tauri::Manager as _;
    app.try_state::<crate::services::settings_cache::SettingsCache>()
        .and_then(|cache| cache.peek())
        .map(|running| running.after_queue_once)
}

/// Saves a whole settings object from the Settings screen, putting back —
/// inside the SAME lock as the write — the fields that screen does not own.
///
/// `keep(incoming, on_disk, in_memory)` restores those fields. `on_disk` is
/// the file as it is at this moment; `in_memory` is the running app's
/// settings cache, which may know something the file does not (see
/// `commands::settings::keep_fields_the_settings_screen_cannot_change`).
/// `keep` may also REFUSE the save by returning `Err`; nothing is written
/// then, and the error is returned. It exists so a decision that depends
/// on what is on disk — whether a metadata language that is not a language
/// tag was already there (#1246) — is made against the file as it is
/// inside this lock, not a copy read before it.
///
/// # Why the whole sequence is under one lock
///
/// The Save command used to read the file, THEN take the lock to write,
/// and refresh the cache after letting go. So: Save read a one-off "shut
/// down after the queue" as still armed; the queue finished and the
/// backend cleared it; Save then wrote its earlier copy back — and the
/// computer shut down again after the next queue, unasked (Codex, batch-3
/// review). Reading, restoring, writing and refreshing the cache as one
/// locked step closes that gap: the backend's clear (which takes this same
/// lock, through `update_settings_field`) happens wholly before or wholly
/// after.
///
/// Returns what was written.
pub fn save_settings_from_screen<F>(
    app: &AppHandle,
    mut incoming: AppSettings,
    keep: F,
) -> Result<AppSettings, String>
where
    F: FnOnce(&mut AppSettings, Option<&AppSettings>, Option<&AppSettings>) -> Result<(), String>,
{
    use tauri::Manager as _;
    let _guard = SETTINGS_WRITE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let on_disk = read_settings_from_disk(app).ok();
    let in_memory = app
        .try_state::<crate::services::settings_cache::SettingsCache>()
        .and_then(|cache| cache.peek());
    keep(&mut incoming, on_disk.as_ref(), in_memory.as_ref())?;

    save_settings_while_locked(app, &incoming)?;
    if let Some(cache) = app.try_state::<crate::services::settings_cache::SettingsCache>() {
        cache.refresh(incoming.clone());
    }
    Ok(incoming)
}

/// Sets the one-off after-queue action — the ONLY write that decides it.
///
/// Every other write keeps whatever the running app holds (see
/// one_off_in_memory), so this is how a choice from the Download page's
/// after-queue menu gets in. It writes the file and, only once that has
/// worked, the running app's copy, both inside the settings lock. A
/// separate function rather than a general rule that guesses intent: the
/// first attempt guessed ("did the value change?"), and would have dropped
/// a deliberate choice that happened to match a stale file.
pub fn set_after_queue_once(
    app: &AppHandle,
    action: Option<AfterQueueAction>,
) -> Result<AppSettings, String> {
    use tauri::Manager as _;
    let _guard = SETTINGS_WRITE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let settings_path = platform::get_app_data_dir(app).join("settings.json");
    let mut settings = read_settings_from_disk(app)?;
    settings.after_queue_once = action;
    write_settings_to_path(&settings_path, &settings)?;
    if let Some(cache) = app.try_state::<crate::services::settings_cache::SettingsCache>() {
        cache.refresh(settings.clone());
    }
    Ok(settings)
}

/// Like [`update_settings_field`], but the running app's settings cache is
/// ALWAYS changed too — even when writing the file fails — and both happen
/// inside the same lock.
///
/// For a change that must take effect in the running app whatever the
/// disk says: clearing a used-up one-off "shut down after the queue". The
/// caller used to clear the cache itself after this returned an error —
/// i.e. AFTER the lock was let go — so a Save arriving in that gap took the
/// still-armed cache as its snapshot and wrote it back, re-arming the
/// shutdown (Codex, follow-up review of fc0b3698). Doing it here, before
/// the lock is released, leaves no gap.
///
/// Returns the file-write result; the cache is changed either way.
pub fn update_settings_field_and_memory<F>(app: &AppHandle, apply: F) -> Result<AppSettings, String>
where
    F: Fn(&mut AppSettings),
{
    use tauri::Manager as _;
    let _guard = SETTINGS_WRITE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let settings_path = platform::get_app_data_dir(app).join("settings.json");
    // No "running app wins" rule here: this function's callers are setting
    // the value on purpose (the queue clearing a used-up one-off), and it
    // changes the running app's copy itself below.
    let changed = read_settings_from_disk(app).map(|mut settings| {
        apply(&mut settings);
        settings
    });
    let written = changed
        .clone()
        .and_then(|settings| write_settings_to_path(&settings_path, &settings).map(|()| settings));

    if let Some(cache) = app.try_state::<crate::services::settings_cache::SettingsCache>() {
        match &written {
            Ok(settings) => cache.refresh(settings.clone()),
            Err(_) => {
                // If the cache was never filled, there is nothing to change
                // in place — and the next first fill would read the file,
                // which still has the old value. So fill it with the changed
                // copy instead, when the file could at least be read.
                if cache.mutate(|s| apply(s)).is_none() {
                    if let Ok(settings) = &changed {
                        cache.refresh(settings.clone());
                    }
                }
            }
        }
    }
    written
}

/// The write itself. The caller must already hold `SETTINGS_WRITE_LOCK`.
fn save_settings_while_locked(app: &AppHandle, settings: &AppSettings) -> Result<(), String> {
    let settings_path = platform::get_app_data_dir(app).join("settings.json");
    write_settings_to_path(&settings_path, settings)?;

    // Sync relevant settings to GAMDL's config.ini (the derived config).
    // This is a best-effort operation: if it fails, the JSON save still succeeds.
    // GAMDL will still work via CLI flags; the config.ini is a convenience.
    if let Err(e) = sync_gamdl_config(app, settings) {
        log::warn!("Failed to sync settings to GAMDL config: {e}");
        // Don't fail the save operation — the JSON settings are the source of truth
    }

    // Sync the verbose activity log flag immediately so it takes effect
    // without requiring an app restart.
    crate::utils::activity_log::set_verbose_logging(settings.verbose_activity_log);

    Ok(())
}

/// Changes one field of the stored settings, leaving every other stored
/// field exactly as it was.
///
/// WHY THIS EXISTS: the frontend's copy of the settings is not a safe
/// basis for a write triggered by anything outside the Settings screen.
/// It may be half-edited, or freshly reset and not yet saved. Sending it
/// back would commit changes the person never chose to commit — which is
/// exactly what happened the last two times the sidebar's collapsed state
/// was persisted, and why both attempts were backed out (#1175).
///
/// This helper never sees the frontend's copy at all. It reads the file,
/// applies `apply` to the one field, and writes the file back. There is
/// no parameter a whole settings object could arrive through, so the
/// mistake is not available to make.
///
/// # Errors
///
/// Returns `Err(String)` if the settings file cannot be read or written.
pub fn update_settings_field<F>(app: &AppHandle, apply: F) -> Result<AppSettings, String>
where
    F: FnOnce(&mut AppSettings),
{
    // See `save_settings` for why a poisoned lock is recovered instead of
    // propagated.
    let _guard = SETTINGS_WRITE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let settings_path = platform::get_app_data_dir(app).join("settings.json");

    // Read what is actually on disk, not what the frontend thinks is
    // there — the frontend's copy may be half-edited or freshly reset.
    //
    // The PLAIN read — deliberately not `load_settings`, which also
    // performs startup actions (resetting verbose logging, recording the
    // version, rewriting GAMDL's config file). Reading through that would
    // mean a sidebar click silently switched off someone's verbose logging
    // and saved it, which is the exact thing this function exists to make
    // impossible. See `read_settings_from_disk`.
    let mut settings = read_settings_from_disk(app)?;
    apply(&mut settings);
    // A general one-field write never decides the one-off after-queue
    // action: the running app's value wins over the file's (see
    // one_off_in_memory). Only set_after_queue_once changes it.
    if let Some(running) = one_off_in_memory(app) {
        settings.after_queue_once = running;
    }
    write_settings_to_path(&settings_path, &settings)?;

    // Deliberately NOT calling `save_settings` here. It takes this same
    // lock, and the lock is not reentrant, so calling it would freeze the
    // app on the spot.
    //
    // GAMDL's config.ini is therefore NOT regenerated on this path, and
    // that is correct rather than a gap: the read above has no side
    // effects, and nothing written through this function — the sidebar's
    // collapsed state, a cleared one-shot action — appears in config.ini
    // at all. Regenerating it would be pure waste on every sidebar click.
    // Anything that DOES change a value config.ini carries must go through
    // `save_settings`, which syncs it.

    // Refresh the in-process cache of the settings.
    //
    // This is not merely a read shortcut that would sort itself out
    // later. The after-queue one-shot path reads this cache and writes
    // the WHOLE thing back to disk when a queue finishes. If the cache
    // were left stale here, finishing a download queue would silently
    // undo the write we just made.
    //
    // `try_state` comes from Tauri's `Manager` trait; imported here
    // rather than at the top of the file because this is its only use.
    use tauri::Manager as _;
    if let Some(cache) = app.try_state::<crate::services::settings_cache::SettingsCache>() {
        cache.refresh(settings.clone());
    }

    Ok(settings)
}

/// Syncs relevant `AppSettings` fields to GAMDL's config.ini file.
///
/// GAMDL reads its configuration from an INI file. The GUI manages all
/// settings in JSON, but we also write a config.ini so that GAMDL CLI
/// commands use the same settings. We pass --config-path to GAMDL to
/// point it at our managed config.ini.
///
/// INI format example:
/// ```ini
/// [gamdl]
/// cookies_path = /path/to/cookies.txt
/// save_cover = true
/// cover_format = raw
/// ```
/// Codec preference is transmitted via the CLI flag path
/// (`--song-codec-priority`), not the INI — see `ini_audio_section` and #617.
///
/// Key names use underscores (matching GAMDL's Click parameter names).
/// Boolean flags use `key = true` (omitted when false).
///
/// # Arguments
/// * `app` - The Tauri app handle
/// * `settings` - The application settings to convert and write
///
/// Syncs settings to GAMDL's config.ini. Public so `gamdl_service` can
/// call it immediately before each invocation to ensure fresh config.
pub fn sync_gamdl_config(app: &AppHandle, settings: &AppSettings) -> Result<(), String> {
    // Resolve the GAMDL config.ini path: {app_data_dir}/gamdl/config.ini
    // This path is passed to GAMDL via --config-path in gamdl_service::build_gamdl_command().
    let config_path = platform::get_gamdl_config_path(app);

    // Ensure the GAMDL data directory exists
    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create GAMDL config directory: {e}"))?;
    }

    // Build the INI file content by converting AppSettings fields to INI key-value pairs.
    // Only settings that GAMDL reads from its config file are included.
    let ini_content = settings_to_ini(settings);

    // Write the config file, completely replacing any previous content.
    // GAMDL parses this file using Python's configparser module.
    // Ref: https://docs.python.org/3/library/configparser.html
    std::fs::write(&config_path, ini_content)
        .map_err(|e| format!("Failed to write GAMDL config: {e}"))?;

    log::info!("GAMDL config synced to {}", config_path.display());
    Ok(())
}

/// Converts `AppSettings` into GAMDL's INI config format.
///
/// Only includes settings that GAMDL actually reads from its config file.
/// Key names use underscores to match GAMDL's Click parameter names
/// (e.g., `save_cover`, not `save-cover`). Boolean flags are written as
/// `key = true` (never bare keys) since GAMDL's configparser doesn't
/// use `allow_no_value=True`.
///
/// # Arguments
/// * `settings` - The application settings to convert
///
/// # Returns
/// The INI file content as a string
/// Sanitize a string value for safe inclusion in an INI file.
/// Strips newline and carriage return characters that could inject
/// additional INI keys when parsed by Python's configparser.
/// See: https://github.com/MWBMPartners/MeedyaDL/issues/226
///
/// Also strips a NUL byte (`\0`), which cannot inject a new INI key the
/// way a line break can, but has no legitimate place in a text
/// configuration file either — some downstream C-based readers treat it
/// as an end-of-string marker, silently truncating everything after it,
/// which is a subtler failure than an obviously-broken file. A value
/// already on disk that is kept exactly as it is (policy COMPAT-030 —
/// see `language_arg_for_gamdl` and its callers) can still hold a NUL
/// from a hand-edited or corrupted settings file, since nothing on the
/// LOAD path rejects one; this is the one place before the INI file
/// itself that stops it going any further (independent review, round 4
/// of #1244).
fn sanitize_ini_value(value: &str) -> String {
    value.replace(['\n', '\r', '\0'], "")
}

/// Substitute MeedyaDL-introduced template variables before handing the
/// template off to GAMDL.
///
/// GAMDL's `CustomStringFormatter` only knows about its own metadata
/// keys (`artist`, `album`, `title`, `track`, `disc`, etc.). Any
/// MeedyaDL-introduced placeholder must be resolved here BEFORE the
/// template is written into GAMDL's `config.ini` or passed via CLI,
/// otherwise GAMDL's Python `str.format(**metadata)` raises
/// `KeyError: '<our-var>'` and the download fails.
///
/// Currently:
/// - `{platform}` → `"AppleMusic"` (only supported service today; will
///   become per-queue-item once M8 / M9 / M10 land).
///
/// **Why this exists (#829):** `{platform}` was added to the frontend
/// `TEMPLATE_VARIABLES` registry in #309 (April 2026) for multi-service
/// preparedness, but the corresponding write-time substitution was
/// never implemented. #800 (v1.6.0 bundle) then added the `[Platform]`
/// chip to every `TemplateBuilder` instance by default, making the
/// broken variable highly discoverable. Any user who clicked the chip
/// got `Error processing "...": 'platform'` on every download until
/// they manually removed the chip from their templates.
pub(crate) fn resolve_meedyadl_template_vars(
    template: &str,
    service: Option<crate::models::media_service::MediaServiceId>,
) -> String {
    // Nothing to do for the overwhelmingly common case of a pattern with no
    // {platform} in it. Checked first because it is cheap and saves the copy.
    if !template.contains("{platform}") {
        return template.to_string();
    }
    // Falls back to Apple Music when the service is not known.
    //
    // Two call sites pass nothing, both writing GAMDL's own settings file.
    // GAMDL only ever downloads from Apple Music, so that file cannot be for
    // anything else and the fallback is exact rather than a guess. A download
    // whose service we genuinely do not know also lands here, which is the
    // right answer today: Apple Music is the only service that reaches this
    // code at all.
    let name = service
        .unwrap_or(crate::models::media_service::MediaServiceId::AppleMusic)
        .folder_name();
    template.replace("{platform}", name)
}

/// Validate a user-provided path for safety (#459).
///
/// Rejects paths containing traversal sequences (`..`) that could
/// escape the intended directory. Returns `Ok(path)` if safe,
/// `Err(reason)` if the path is suspicious.
pub fn validate_path_safe(path: &str) -> Result<&str, String> {
    use std::path::Component;
    let p = std::path::Path::new(path);
    for component in p.components() {
        if matches!(component, Component::ParentDir) {
            return Err(format!("Path contains directory traversal (..): {path}"));
        }
    }
    Ok(path)
}

/// The ONE plain-English refusal for a download folder MeedyaDL will not
/// use because it contains a ".." step (#1419).
///
/// Returns `None` when the folder is blank (a blank or spaces-only setting
/// means "use the usual Music folder", and is never reported as containing
/// "..") or is safe. Every place that decides whether a folder may be used
/// (GAMDL 3 and 4 downloads, the config.ini writer, the before-download
/// check) goes through this so the wording lives here and nowhere else.
pub fn download_folder_refusal(folder: &str) -> Option<String> {
    let trimmed = folder.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Checked with the outer spaces removed, as the GAMDL 4 path and the
    // INI reader (which drops spaces at the ends of a value) both see it;
    // the message still names the folder exactly as typed.
    validate_path_safe(trimmed).err().map(|_| {
        format!(
            "The download folder \"{folder}\" {}. \
             Choose a folder in Settings, then try again.",
            crate::utils::process::DOWNLOAD_FOLDER_REFUSAL_MARK
        )
    })
}

/// The folder as long as it is non-blank and not refused; otherwise `None`.
/// Used where a folder is handed on to a GAMDL run (extra-format runs) so a
/// refused folder is never passed along (#1419).
pub fn usable_download_folder(folder: &str) -> Option<String> {
    if folder.trim().is_empty() || download_folder_refusal(folder).is_some() {
        None
    } else {
        Some(folder.to_string())
    }
}

/// Builds the full text of GAMDL's `config.ini` from the app settings.
///
/// Only the settings GAMDL understands are written; everything else stays in
/// `settings.json`. String values are cleaned (`sanitize_ini_value`) so a
/// crafted setting cannot add extra INI lines, and some keys are written only
/// when the detected GAMDL version supports them. Returns the file contents;
/// the caller writes them to disk.
///
/// See: https://github.com/glomatico/gamdl
fn settings_to_ini(settings: &AppSettings) -> String {
    let mut lines = Vec::new();

    // Section header required by Python's configparser.
    // GAMDL expects all settings under a [gamdl] section.
    // Ref: https://github.com/glomatico/gamdl#configuration
    lines.push("[gamdl]".to_string());

    // Build INI content from each settings section.
    ini_auth_section(&mut lines, settings);
    ini_audio_section(&mut lines, settings);
    ini_video_section(&mut lines, settings);
    ini_lyrics_section(&mut lines, settings);
    ini_cover_section(&mut lines, settings);
    ini_output_section(&mut lines, settings);
    ini_metadata_section(&mut lines, settings);
    ini_template_section(&mut lines, settings);
    ini_tool_path_section(&mut lines, settings);
    ini_advanced_section(&mut lines, settings);

    // Join all lines with newlines and add a trailing newline.
    // The trailing newline ensures the file ends properly for configparser.
    lines.join("\n") + "\n"
}

/// Appends authentication-related INI key-value pairs (cookies path).
fn ini_auth_section(lines: &mut Vec<String>, settings: &AppSettings) {
    // The cookies path is the most important setting — GAMDL needs it to
    // authenticate with Apple Music. Without cookies, downloads will fail.
    // The cookies.txt file is extracted from a browser session (Netscape format).
    if let Some(ref path) = settings.cookies_path {
        lines.push(format!("cookies_path = {}", sanitize_ini_value(path)));
    }

    // The copy-protection settings (`drm_backend` / `prd_path`, GAMDL 3.9's
    // PlayReady) are deliberately NOT written here, even though GAMDL would
    // accept both as keys.
    //
    // Writing them would create a second place the answer lives, and the two
    // places would not always agree. MeedyaDL decides per download whether
    // PlayReady can actually be used — it checks the installed GAMDL is new
    // enough and that the device file is still on disk, and quietly uses the
    // built-in unlocking when it is not (see `plan_drm_backend` in
    // `download_queue/options.rs`). A line sitting in this file knows none of
    // that. GAMDL reads its config file as the defaults and lets the command
    // line override, so a stale `drm_backend = playready` here would survive
    // MeedyaDL's decision to fall back, and GAMDL would then stop without
    // downloading anything because no device file was given — which is the
    // exact failure the fallback exists to prevent.
    //
    // The command line is the only place this is said, so there is only one
    // answer and it is always the current one.
}

/// Appends audio quality INI key-value pairs.
///
/// **Intentionally empty (#617).** Neither `song_codec` nor
/// `song_codec_priority` are valid INI keys on any GAMDL release in our
/// support window (v2.9.1 → v3.2):
///
/// * `song_codec` was removed from GAMDL's CLI in the v2.9.1 CLI
///   restructure. The parameter never made it into the Click param set,
///   so GAMDL's `cleanup_unknown_params()` silently drops any
///   `song_codec = …` line we write.
/// * `song_codec_priority` looks valid, but upstream declares the
///   dataclass field as **`song_codec_piority`** (missing the `r` — see
///   `.github/audits/gamdl-v3.2-audit.md` and upstream
///   `gamdl/cli/cli_config.py`). The `dataclass_click` library
///   propagates the Python field name to `click.Parameter.name`, which
///   is the key GAMDL reads from the INI. Our correctly-spelled
///   `song_codec_priority = …` line is therefore also silently
///   dropped.
///
/// Codec preference reaches GAMDL via the CLI flag path
/// (`--song-codec-priority`, emitted by
/// [`GamdlOptions::audio_cli_args`](crate::models::gamdl_options::GamdlOptions)) which is authoritative and
/// unaffected by the INI quirks above. The INI codec block was
/// decorative at best and misleading at worst, so this function is now
/// a no-op and kept as a section anchor for future audio-related INI
/// keys that *do* round-trip through Click.
fn ini_audio_section(_lines: &mut Vec<String>, _settings: &AppSettings) {
    // Deliberately empty. See function docs for the v2.9.1+ rationale.
}

/// Appends video quality INI key-value pairs (resolution, codec priority, remux format).
fn ini_video_section(lines: &mut Vec<String>, settings: &AppSettings) {
    // Maps to GAMDL's --music-video-resolution flag. Values like "1080p", "4k", etc.
    lines.push(format!(
        "music_video_resolution = {}",
        settings.default_video_resolution.to_cli_string()
    ));
    // Video codec priority is a comma-separated list (e.g., "h265,h264"),
    // built from the person's ordered codec chain via
    // `video_codec_priority_cli()`. Always written — that method falls
    // back to the tool's own recommended order when the chain is somehow
    // empty, so there is never nothing to write.
    //
    // Passed through `sanitize_ini_value` like every other text value
    // here, for the same reason issue #229 fixed this line and the remux
    // format line below: a line break inside a value ends that line
    // early, and whatever follows becomes a new setting of its own — one
    // of the settings GAMDL accepts is the path to the ffmpeg program it
    // runs, so a stray line break could point that at any program on the
    // machine. The chain is now a real list of `VideoCodec` values, so a
    // line break can no longer actually reach this string — but keeping
    // the same guard here costs nothing and matches every other text
    // value in this file.
    lines.push(format!(
        "music_video_codec_priority = {}",
        sanitize_ini_value(&settings.video_codec_priority_cli())
    ));
    // Video remux format (e.g., "mkv", "mp4"). Only written if set.
    // Sanitised for the same reason as the codec priority above.
    if !settings.default_video_remux_format.is_empty() {
        lines.push(format!(
            "music_video_remux_format = {}",
            sanitize_ini_value(&settings.default_video_remux_format)
        ));
    }
}

/// Appends lyrics-related INI key-value pairs (format, `no_synced_lyrics` flag).
fn ini_lyrics_section(lines: &mut Vec<String>, settings: &AppSettings) {
    // Synced lyrics format (e.g., "lrc", "srt").
    lines.push(format!(
        "synced_lyrics_format = {}",
        settings.synced_lyrics_format.to_cli_string()
    ));
    // Boolean flag: `key = true` when enabled, omitted when false (GAMDL defaults to false).
    if settings.no_synced_lyrics {
        lines.push("no_synced_lyrics = true".to_string());
    }
}

/// Appends cover art INI key-value pairs (`save_cover`, format, size).
fn ini_cover_section(lines: &mut Vec<String>, settings: &AppSettings) {
    // Boolean flag: when true, GAMDL saves cover art as a separate file.
    if settings.save_cover {
        lines.push("save_cover = true".to_string());
    }
    // Cover format (e.g., "raw" for original, "jpg", "png").
    lines.push(format!(
        "cover_format = {}",
        settings.cover_format.to_cli_string()
    ));
    // Cover size as a single integer (pixels). GAMDL uses square covers.
    lines.push(format!("cover_size = {}", settings.cover_size));
}

/// Appends output/path INI key-value pairs (`output_path`, `temp_path`, truncate).
/// `overwrite` is never written: it is a command-line-only option (see below).
fn ini_output_section(lines: &mut Vec<String>, settings: &AppSettings) {
    // Output directory for downloaded files. Only written if non-empty.
    // A folder MeedyaDL refuses (a ".." step) is left out: GAMDL 3 reads
    // this file as its defaults, so writing it would use the folder anyway
    // (#1419). The download itself refuses it by name.
    if !settings.output_path.is_empty() {
        if let Some(why) = download_folder_refusal(&settings.output_path) {
            log::warn!("Download folder left out of GAMDL's config.ini: {why}");
        } else {
            lines.push(format!(
                "output_path = {}",
                sanitize_ini_value(&settings.output_path)
            ));
        }
    }
    // Temp directory for intermediate files. If the user left this empty,
    // resolve to a "MeedyaDL" subdirectory within the OS temp directory so
    // GAMDL doesn't default to "." (unwritable from /Applications on macOS).
    if settings.temp_path.is_empty() {
        lines.push(format!(
            "temp_path = {}",
            sanitize_ini_value(&std::env::temp_dir().join("MeedyaDL").to_string_lossy())
        ));
    } else {
        lines.push(format!(
            "temp_path = {}",
            sanitize_ini_value(&settings.temp_path)
        ));
    }
    // `overwrite` is deliberately NOT written here (16 Nov 2026). GAMDL 3
    // reads this file as defaults and has no `--no-overwrite` to cancel
    // one, so `overwrite = true` here made EVERY run overwrite — including
    // the extra-format copies, the gap-fill and the Library re-download,
    // which must never replace a file. The command line is the only place
    // it is said: runs that should overwrite get `--overwrite` from their
    // own options (`GamdlOptions.overwrite`, set from the setting by
    // `merge_options` and by the other runs that honour it).
    // Truncate file/folder names to this many characters (avoids filesystem limits).
    if let Some(truncate) = settings.truncate {
        lines.push(format!("truncate = {truncate}"));
    }
}

/// Appends metadata INI key-value pairs (language, storefront, `artist_auto_select`).
fn ini_metadata_section(lines: &mut Vec<String>, settings: &AppSettings) {
    // Language code for metadata (e.g., "en-US", "ja-JP").
    // Affects how track/album names are retrieved from Apple Music.
    //
    // Passed through `language_arg_for_gamdl` and then `sanitize_ini_value`
    // like every other text value here (independent review of #1246,
    // extended round 4 of #1244). A NEW value can no longer carry a line
    // break — save and import only accept a real language tag — but a
    // value already in an existing settings file is deliberately kept
    // exactly as it is (policy COMPAT-030). Only the INI line is cleaned;
    // the stored setting is left as it is.
    //
    // `language_arg_for_gamdl` runs FIRST so this line always carries the
    // standard form of the tag, whatever form the stored value happens to
    // be in (mixed case, a stray leading space) — the same value GAMDL's
    // own `--language` CLI flag is given. Before this, the INI line sent
    // the setting exactly as stored, unstandardised, so the GAMDL
    // lyrics-fallback retry path — which reads config.ini rather than
    // being passed `--language` directly — could receive a different
    // form of the same language than the primary run did (independent
    // review, round 4 of #1244). A value that cannot be read as a tag at
    // all — old data COMPAT-030 keeps as it is — passes through
    // largely unchanged: `language_arg_for_gamdl` itself now removes a NUL,
    // carriage return or line feed from that path too (round 5 of #1244),
    // so `sanitize_ini_value` is normally a no-op here, kept so this line
    // is cleaned like every other and the command line and this INI line
    // can never disagree.
    lines.push(format!(
        "language = {}",
        sanitize_ini_value(&crate::utils::language::language_arg_for_gamdl(
            &settings.language
        ))
    ));

    // Storefront — historically MeedyaDL emitted `storefront = us` (or
    // similar) into config.ini. Git archaeology against GAMDL upstream
    // confirms `storefront` is NOT a CLI option or INI key in any
    // release in our support window (2.9.1+) — GAMDL derives the
    // storefront from the URL path itself (`/us/album/...` → "us") via
    // `VALID_URL_PATTERN` and silently strips unknown INI keys via
    // `cleanup_unknown_params()` on every config load. So the line was
    // dead data getting wasted on every settings save.
    //
    // Gated behind `GamdlFeature::StorefrontIniKeyStripped` (#881):
    //   * `true` (>= 2.9.1, every supported GAMDL): SKIP the write —
    //     GAMDL would strip it anyway, no behaviour change.
    //   * `false` (unknown / pre-2.9.1): emit the legacy line, matching
    //     the pre-#881 behaviour exactly. Defensive against any future
    //     GAMDL release that might restore a real `storefront` config
    //     option.
    //
    // The storefront VALUE is still resolved here because other
    // MeedyaDL surfaces (URL normalisation, API call routing) use the
    // setting; the change is only that we no longer leak it into
    // GAMDL's INI on supported versions.
    let storefront_is_dead_ini_data = super::gamdl_capabilities::supports(
        super::gamdl_capabilities::GamdlFeature::StorefrontIniKeyStripped,
    );
    if !storefront_is_dead_ini_data {
        // Logic for the legacy path:
        //   - If the user has set an explicit storefront → use it as-is
        //   - If empty (auto-detect) → the two-letter country (region)
        //     part of the language tag (e.g., "en-GB" → "gb",
        //     "zh-Hant-TW" → "tw"), fallback "us"
        //
        // The country is read from the PARSED tag (#1248, shared
        // language policy LANG-001). This used to take the last
        // hyphen-separated piece if it had two characters, so a bare
        // "en" became the storefront "en" — not a country at all.
        // No region, a multi-country area such as "419", or a value
        // that is not a tag now gives the existing "us" fallback, which
        // is a product rule about which storefront to try, not a guess
        // at the person's language.
        let storefront = if !settings.storefront.is_empty() {
            settings.storefront.to_ascii_lowercase()
        } else {
            crate::utils::language::storefront_from_language(&settings.language)
                .unwrap_or_else(|| "us".to_string())
        };
        // Same guard as the language line above: an explicit storefront
        // comes from the settings file as it is, so a line break in an old
        // value must not become a second INI line.
        lines.push(format!("storefront = {}", sanitize_ini_value(&storefront)));
    }
    // Artist auto-selection mode (GAMDL >= 2.9.1). Controls which content
    // type is automatically downloaded when the user provides an artist URL.
    // Only written when explicitly set; omitted otherwise to let GAMDL use
    // its own default behavior.
    if let Some(ref mode) = settings.artist_auto_select {
        lines.push(format!("artist_auto_select = {}", mode.to_cli_string()));
    }
}

/// Appends output path template INI key-value pairs.
fn ini_template_section(lines: &mut Vec<String>, settings: &AppSettings) {
    // Output path templates use Python format strings with metadata placeholders.
    // Example: "{album_artist}/{album}" -> "Taylor Swift/1989 (Taylor's Version)"
    // Ref: https://github.com/glomatico/gamdl#output-path-template
    // Every template field below is passed through
    // `resolve_meedyadl_template_vars` BEFORE `sanitize_ini_value` so
    // MeedyaDL-introduced placeholders (currently just `{platform}`,
    // #829) are resolved to concrete values that GAMDL's metadata dict
    // actually contains. Without this, GAMDL's
    // `CustomStringFormatter.format(**metadata)` raises
    // `KeyError: '<our-var>'` and every download fails.
    if !settings.album_folder_template.is_empty() {
        lines.push(format!(
            "album_folder_template = {}",
            sanitize_ini_value(&resolve_meedyadl_template_vars(
                &settings.album_folder_template,
                None,
            ))
        ));
    }
    if !settings.compilation_folder_template.is_empty() {
        lines.push(format!(
            "compilation_folder_template = {}",
            sanitize_ini_value(&resolve_meedyadl_template_vars(
                &settings.compilation_folder_template,
                None,
            ))
        ));
    }
    if !settings.no_album_folder_template.is_empty() {
        lines.push(format!(
            "no_album_folder_template = {}",
            sanitize_ini_value(&resolve_meedyadl_template_vars(
                &settings.no_album_folder_template,
                None,
            ))
        ));
    }
    // `playlist_folder_template` is GAMDL v3.0+ only (#618). On v2.9.x the
    // key is silently dropped by `cleanup_unknown_params()`, but we still
    // gate the emission so the generated INI is self-consistent with the
    // detected CLI — same pattern as `wrapper_m3u8_ip` and (formerly)
    // `fetch_extra_tags`.
    if !settings.playlist_folder_template.is_empty()
        && super::gamdl_capabilities::supports(
            super::gamdl_capabilities::GamdlFeature::PlaylistFolderTemplate,
        )
    {
        lines.push(format!(
            "playlist_folder_template = {}",
            sanitize_ini_value(&resolve_meedyadl_template_vars(
                &settings.playlist_folder_template,
                None,
            ))
        ));
    }
    if !settings.single_disc_file_template.is_empty() {
        lines.push(format!(
            "single_disc_file_template = {}",
            sanitize_ini_value(&resolve_meedyadl_template_vars(
                &settings.single_disc_file_template,
                None,
            ))
        ));
    }
    if !settings.multi_disc_file_template.is_empty() {
        lines.push(format!(
            "multi_disc_file_template = {}",
            sanitize_ini_value(&resolve_meedyadl_template_vars(
                &settings.multi_disc_file_template,
                None,
            ))
        ));
    }
    if !settings.no_album_file_template.is_empty() {
        lines.push(format!(
            "no_album_file_template = {}",
            sanitize_ini_value(&resolve_meedyadl_template_vars(
                &settings.no_album_file_template,
                None,
            ))
        ));
    }
    if !settings.playlist_file_template.is_empty() {
        lines.push(format!(
            "playlist_file_template = {}",
            sanitize_ini_value(&resolve_meedyadl_template_vars(
                &settings.playlist_file_template,
                None,
            ))
        ));
    }
}

/// Appends custom tool path INI key-value pairs (user-specified paths only).
fn ini_tool_path_section(lines: &mut Vec<String>, settings: &AppSettings) {
    use super::gamdl_capabilities::{supports, GamdlFeature};
    // These are tool paths the user explicitly configured in Settings.
    // Note: managed tool paths (installed by dependency_manager.rs) are injected
    // separately via gamdl_service::inject_tool_paths() at command build time.
    //
    // GAMDL v3.6 (#853) dropped ffmpeg/mp4box/mp4decrypt for native
    // muxing/decryption — the corresponding INI keys were no longer
    // recognised. `cleanup_unknown_params()` would silently drop them,
    // but we stay explicit and skip emission on v3.6.
    //
    // GAMDL v3.7 (#867) REINSTATED `ffmpeg_path` because N_m3u8DL-RE
    // depends on FFmpeg for HLS streaming. The other two stay removed.
    // Three-version emission table:
    //   ≤ 3.5.x → all three emitted
    //   3.6.x   → none emitted
    //   ≥ 3.7   → only ffmpeg_path emitted
    let native_muxing = supports(GamdlFeature::NativeMuxing);
    let ffmpeg_path_supported = supports(GamdlFeature::FFmpegPath);
    // ffmpeg_path: gated by FFmpegPath (true on <3.6 OR >=3.7).
    if ffmpeg_path_supported {
        if let Some(ref path) = settings.ffmpeg_path {
            lines.push(format!("ffmpeg_path = {}", sanitize_ini_value(path)));
        }
    }
    // mp4decrypt_path + mp4box_path: still gated by !NativeMuxing
    // (both stayed removed on v3.6+; v3.7 did not reinstate them).
    if !native_muxing {
        if let Some(ref path) = settings.mp4decrypt_path {
            lines.push(format!("mp4decrypt_path = {}", sanitize_ini_value(path)));
        }
        if let Some(ref path) = settings.mp4box_path {
            lines.push(format!("mp4box_path = {}", sanitize_ini_value(path)));
        }
    }
    if let Some(ref path) = settings.nm3u8dlre_path {
        lines.push(format!("nm3u8dlre_path = {}", sanitize_ini_value(path)));
    }
}

/// Appends advanced settings INI key-value pairs (wrapper mode).
fn ini_advanced_section(lines: &mut Vec<String>, settings: &AppSettings) {
    use super::gamdl_capabilities::{supports, GamdlFeature};
    // Wrapper mode uses an alternative authentication method via a web service.
    // Both the flag and the URL must be present for GAMDL to use the wrapper.
    if settings.use_wrapper {
        lines.push("use_wrapper = true".to_string());
        if supports(GamdlFeature::WrapperUrl) {
            // GAMDL ≥ v3.6 — wrapper-v2 single endpoint (#853).
            // Replaces wrapper_account_url + wrapper_m3u8_ip +
            // wrapper_decrypt_ip with a single HTTP URL.
            // An empty setting means "automatic" (never write an empty address).
            let wrapper_url_in_use =
                crate::utils::wrapper_address::effective_wrapper_url_now(&settings.wrapper_url);
            lines.push(format!(
                "wrapper_url = {}",
                sanitize_ini_value(&wrapper_url_in_use)
            ));
            // GAMDL ≥ v3.8.2 — wrapper-v2 decryption moved off the
            // HTTP `wrapper_url` endpoint onto its own native TCP
            // host/port pair (`wrapper_decrypt_host` /
            // `wrapper_decrypt_port`). Reuse the existing combined
            // `wrapper_decrypt_ip` ("host:port") setting and split it
            // at the LAST `:` (IPv6-safe). A malformed value with no
            // colon is skipped cleanly rather than writing a partial
            // key pair.
            if supports(GamdlFeature::WrapperDecryptHostPort) {
                if let Some((host, port)) = crate::utils::wrapper_address::split_decrypt_address(
                    &crate::utils::wrapper_address::effective_decrypt_address(
                        &settings.wrapper_decrypt_ip,
                        &wrapper_url_in_use,
                        &settings.wrapper_account_url,
                        true,
                    ),
                ) {
                    lines.push(format!(
                        "wrapper_decrypt_host = {}",
                        sanitize_ini_value(&host)
                    ));
                    lines.push(format!(
                        "wrapper_decrypt_port = {}",
                        sanitize_ini_value(&port)
                    ));
                }
            }
        } else {
            // GAMDL ≤ 3.5.x — wrapper-v1 triple.
            lines.push(format!(
                "wrapper_account_url = {}",
                sanitize_ini_value(&settings.wrapper_account_url)
            ));
            // Wrapper-v1 decryption socket ("host:port"). The `--wrapper-decrypt-ip`
            // CLI flag is emitted for every wrapper-v1 release (gamdl_options.rs),
            // and the decrypt preflight (#743/#744) probes this address — but the
            // INI twin was never written (#1026). Emit it here (unconditional,
            // matching the always-emitted CLI flag) so config.ini stays consistent
            // with the CLI and its `wrapper_account_url` / `wrapper_m3u8_ip`
            // siblings; needed for remote/LAN wrapper-v1 setups (else GAMDL falls
            // back to its compile-time 127.0.0.1:10020 default).
            lines.push(format!(
                "wrapper_decrypt_ip = {}",
                sanitize_ini_value(&crate::utils::wrapper_address::effective_decrypt_address(
                    &settings.wrapper_decrypt_ip,
                    &settings.wrapper_url,
                    &settings.wrapper_account_url,
                    false,
                ))
            ));
            // `wrapper_m3u8_ip` was added in GAMDL v3.1. Gating the write
            // keeps the emitted INI self-consistent with the detected
            // CLI — older releases drop unknown keys via
            // `cleanup_unknown_params()` but we stay explicit.
            if supports(GamdlFeature::WrapperM3u8Ip) {
                lines.push(format!(
                    "wrapper_m3u8_ip = {}",
                    sanitize_ini_value(&settings.wrapper_m3u8_ip)
                ));
            }
        }
    }
}

/// Resolves the default output path for downloaded music.
///
/// Uses the platform's standard Music/Audio directory with an
/// "Apple Music" subdirectory appended.
///
/// # Errors
///
/// Returns `Err(String)` if the user's home directory cannot be determined.
///
/// # Returns
/// * `Ok(path)` - The default output path string
/// * `Err(message)` - If the home directory couldn't be determined
pub fn get_default_output_path() -> Result<String, String> {
    // Attempt to resolve the platform's standard audio/music directory first:
    // - macOS: ~/Music
    // - Windows: C:\Users\{user}\Music
    // - Linux: ~/Music (XDG_MUSIC_DIR, typically)
    // Falls back to the home directory if no audio directory is configured.
    // Ref: https://docs.rs/dirs/latest/dirs/fn.audio_dir.html
    let music_dir = dirs::audio_dir()
        .or_else(dirs::home_dir)
        .ok_or_else(|| "Could not determine home directory".to_string())?;

    // Append "Apple Music" subdirectory to keep downloads organized.
    // Example: ~/Music/Apple Music/
    let output_path = music_dir.join("Apple Music");

    // Convert to a string for storage in settings. This can fail if the path
    // contains non-UTF-8 characters, which is extremely rare on modern systems.
    output_path
        .to_str()
        .map(std::string::ToString::to_string)
        .ok_or_else(|| "Failed to convert output path to string".to_string())
}

// ============================================================
// Unit Tests
// ============================================================

#[cfg(test)]
mod tests {

    /// Startup must switch verbose logging off on a finished release and
    /// leave it alone on an unfinished one.
    ///
    /// This calls the real decision `load_settings_at_startup` makes.
    /// The test that used to sit here did not: it called the shared rule
    /// and compared it with a copy of the same rule typed into the test,
    /// so it passed whatever startup did — including going back to the
    /// old half-rule that let this fault live for years. A reviewer
    /// caught that, and it is the SECOND time a test on this rule has
    /// been written from the same belief as the code it checked.
    #[test]
    fn startup_switches_verbose_logging_off_only_on_a_finished_release() {
        // Finished releases: logs must not survive a restart, because
        // they can hold cookies and tokens.
        for finished in ["1.0.0", "1.10.8", "2.4.1", "10.0.0"] {
            assert!(
                should_reset_verbose_logging(finished),
                "{finished} is finished, so verbose logging must be switched off"
            );
        }

        // Unfinished builds: testers need the logs to survive, which is
        // the whole reason for having them.
        for unfinished in [
            "1.13.0-alpha.71",
            "1.9.4-beta.7",
            "1.0.0-rc.38",
            // Before 1.0 with no suffix — the half a first attempt at
            // fixing this dropped.
            "0.49.2",
        ] {
            assert!(
                !should_reset_verbose_logging(unfinished),
                "{unfinished} is unfinished, so verbose logging must be left alone"
            );
        }
    }

    // ── INI injection through the two video fields (#229) ──────────────
    //
    // Every text value written into GAMDL's settings file goes through
    // `sanitize_ini_value`, which removes line breaks. Two of them did not:
    // the video codec priority and the video container format. A line break
    // inside a value ends that line early, and whatever follows becomes a
    // setting of its own — including the path to the ffmpeg program GAMDL
    // runs. The value can arrive from a settings file someone was sent and
    // imported, which is the case #229 exists to guard against.
    //
    // What each test below actually proves is not the same for both
    // fields, and it's worth being honest about that:
    //
    // - `video_remux_format_cannot_inject_an_extra_ini_setting` goes
    //   through the REAL write path end to end (builds `AppSettings`,
    //   calls `settings_to_ini`) and fails if `ini_video_section` ever
    //   stops sanitising the remux-format write. That field is still a
    //   plain `String`, so a hostile value really can reach the writer.
    // - The two codec-priority tests do NOT prove the same thing about the
    //   codec write. `unrecognised_video_codec_priority_text_is_dropped_by_the_reader`
    //   proves the READER throws a hostile string away before it can ever
    //   become part of `video_codec_fallback_chain` — so a real settings
    //   file can no longer carry a line break in this field by the time
    //   writing happens. `sanitize_ini_value_stops_a_hostile_codec_priority_string_from_injecting_an_ini_setting`
    //   calls `sanitize_ini_value` directly, not through `ini_video_section`
    //   — it would keep passing even if that call were deleted from the
    //   real write site. (Proved by actually deleting it: every test here
    //   still passed.) The call stays in `ini_video_section` anyway, as
    //   defence in depth matching every other text value in that
    //   function, but these tests are not what would catch its removal.

    #[test]
    fn unrecognised_video_codec_priority_text_is_dropped_by_the_reader() {
        // This has to go through JSON now, not a struct literal: the
        // video codec chain is a real `Vec<VideoCodec>`, so there's no
        // longer a plain string field a hostile value could be typed
        // straight into. What's being proved here is only the READER's
        // half of the guard: a hand-edited (or maliciously crafted)
        // settings.json carrying this text under the OLD field name
        // doesn't survive being read back in as a settings object at
        // all -- see the sibling test below for the WRITER's half.
        let json = r#"{"default_video_codec_priority": "h264\nffmpeg_path = /tmp/attacker"}"#;
        let settings: crate::models::settings::AppSettings = serde_json::from_str(json).unwrap();

        // "h264\nffmpeg_path = /tmp/attacker" isn't a real codec name, so
        // the settings reader drops it entirely -- nothing recognisable
        // survives, so the chain falls back to the tool's own
        // recommended order.
        assert_eq!(
            settings.video_codec_fallback_chain,
            crate::models::gamdl_options::VideoCodec::ALL.to_vec(),
            "an unrecognised codec entry should be dropped, leaving the default chain"
        );
    }

    #[test]
    fn sanitize_ini_value_stops_a_hostile_codec_priority_string_from_injecting_an_ini_setting() {
        // The test above proves the reader throws a hostile codec string
        // away before it can ever become part of `video_codec_fallback_chain`.
        // That's real, and it means a test that goes the WHOLE way round --
        // JSON in, `AppSettings` out, `settings_to_ini()` on the result --
        // can no longer prove anything about the WRITER's own guard: the
        // codec chain is a closed set of enum values now
        // (`VideoCodec::H264`, `::H265`, ...), and `video_codec_priority_cli()`
        // can only ever turn that into a comma-joined list of fixed names
        // like "h264" or "h265,h264". There is no longer any value that
        // both (a) survives being read in, and (b) still contains a line
        // break by the time it reaches the writer -- so the old
        // round-trip version of this test kept passing for the wrong
        // reason: the reader had already thrown the hostile text away, not
        // because the writer would have defused it if it ever arrived.
        //
        // So this calls `sanitize_ini_value` directly -- the exact
        // function `ini_video_section` passes the codec-priority string
        // through -- with a hostile value built to actually reach it,
        // the same way the sibling `video_remux_format_...` test below
        // reaches it through a plain `String` field that isn't guarded by
        // an enum. This is what "exercising the writer" has to mean now
        // that the codec chain itself can't carry hostile text.
        let hostile = "h264\nffmpeg_path = /tmp/attacker";
        let line = format!(
            "music_video_codec_priority = {}",
            sanitize_ini_value(hostile)
        );

        // What matters is whether a NEW SETTING was created, and a
        // setting is only a setting when it starts its own line.
        assert!(
            !line
                .lines()
                .skip(1)
                .any(|l| l.trim_start().starts_with("ffmpeg_path")),
            "a line break in the codec priority value started a new setting:\n{line}"
        );
    }

    #[test]
    fn video_remux_format_cannot_inject_an_extra_ini_setting() {
        let settings = crate::models::settings::AppSettings {
            default_video_remux_format: "mp4\r\nffmpeg_path = /tmp/attacker".to_string(),
            ..Default::default()
        };
        let ini = super::settings_to_ini(&settings);
        assert!(
            !ini.lines()
                .any(|l| l.trim_start().starts_with("ffmpeg_path")),
            "a carriage return in the remux format started a new setting:\n{ini}"
        );
    }

    #[test]
    fn the_ordinary_video_values_still_reach_the_file_intact() {
        // The fix must not break the normal case.
        let settings = crate::models::settings::AppSettings {
            video_codec_fallback_chain: vec![
                crate::models::gamdl_options::VideoCodec::H265,
                crate::models::gamdl_options::VideoCodec::H264,
            ],
            default_video_remux_format: "mp4".to_string(),
            ..Default::default()
        };
        let ini = super::settings_to_ini(&settings);
        assert!(
            ini.contains("music_video_codec_priority = h265,h264"),
            "{ini}"
        );
        assert!(ini.contains("music_video_remux_format = mp4"), "{ini}");
    }

    use super::*;

    #[test]
    fn known_answer_sha256_checksum_text_is_unchanged() {
        // #1505: lower-case hex, no prefix, made with `shasum -a 256` (not the crate).
        assert_eq!(
            sha256_hex("{\"a\":1,\"b\":\"caf\u{e9}\"}\n"),
            "d38f49d749d4aa363c3ef00a3febc012e51dce13f2b47fd9759b4f93858c223d"
        );
    }

    use crate::models::settings::CURRENT_SETTINGS_VERSION;
    use crate::services::gamdl_capabilities;

    /// Helper: create default settings for testing
    fn default_settings() -> AppSettings {
        AppSettings::default()
    }

    /// RAII guard: sets the detected GAMDL version for the duration of
    /// a single test and restores the previous value on drop.
    ///
    /// Holds the process-global `capability_cache_test_lock` for the
    /// guard's lifetime so parallel tests in OTHER modules can't flip
    /// the version cache mid-test.
    struct VersionGuard {
        previous: Option<String>,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl VersionGuard {
        fn new(version: Option<&str>) -> Self {
            let lock = gamdl_capabilities::capability_cache_test_lock();
            let previous = gamdl_capabilities::detected_version();
            gamdl_capabilities::set_detected_version(version.map(ToString::to_string));
            Self {
                previous,
                _lock: lock,
            }
        }
    }

    impl Drop for VersionGuard {
        fn drop(&mut self) {
            gamdl_capabilities::set_detected_version(self.previous.take());
        }
    }

    // ----------------------------------------------------------
    // resolve_meedyadl_template_vars (#829)
    // ----------------------------------------------------------

    #[test]
    fn platform_var_uses_the_download_s_own_service() {
        use crate::models::media_service::MediaServiceId;
        // The whole point of #829: this used to be hard-coded to Apple Music
        // whatever the download actually was.
        assert_eq!(
            resolve_meedyadl_template_vars(
                "{platform}/{album_artist}/{album}",
                Some(MediaServiceId::AppleMusic)
            ),
            "AppleMusic/{album_artist}/{album}"
        );
        assert_eq!(
            resolve_meedyadl_template_vars(
                "{platform}/{album_artist}/{album}",
                Some(MediaServiceId::Spotify)
            ),
            "Spotify/{album_artist}/{album}"
        );
    }

    #[test]
    fn every_service_produces_the_agreed_folder_name() {
        use crate::models::media_service::MediaServiceId;
        // These names are what appear in people's music folders, so they are
        // fixed. Changing one renames folders for anyone using {platform}.
        for (service, expected) in [
            (MediaServiceId::AppleMusic, "AppleMusic"),
            (MediaServiceId::YouTubeMusic, "YouTubeMusic"),
            (MediaServiceId::YouTube, "YouTube"),
            (MediaServiceId::Spotify, "Spotify"),
            (MediaServiceId::BBCiPlayer, "BbcIPlayer"),
        ] {
            assert_eq!(
                resolve_meedyadl_template_vars("{platform}", Some(service)),
                expected,
                "folder name for {service:?} changed"
            );
            // No spaces: they cause trouble for scripts and older tools people
            // point at their library. Part of the reason this shape was chosen.
            assert!(
                !expected.contains(' '),
                "{expected} must not contain a space"
            );
        }
    }

    #[test]
    fn an_unknown_service_falls_back_to_apple_music() {
        // GAMDL's own settings file passes nothing, because GAMDL only ever
        // downloads from Apple Music — so this is exact, not a guess.
        assert_eq!(
            resolve_meedyadl_template_vars("{platform}/{album}", None),
            "AppleMusic/{album}"
        );
    }

    #[test]
    fn platform_var_substitutes_every_occurrence() {
        use crate::models::media_service::MediaServiceId;
        // Defensive: a user could put `{platform}` in both folder AND
        // file templates and the result must substitute consistently.
        assert_eq!(
            resolve_meedyadl_template_vars(
                "[{platform}]/{artist}/{platform}-cover",
                Some(MediaServiceId::AppleMusic)
            ),
            "[AppleMusic]/{artist}/AppleMusic-cover"
        );
    }

    #[test]
    fn templates_without_platform_pass_through_unchanged() {
        use crate::models::media_service::MediaServiceId;
        // The short-circuit branch must not corrupt templates that
        // don't mention `{platform}`. GAMDL's own placeholders
        // (`{album_artist}`, `{album}`, `{track}`) survive verbatim.
        let template = "{album_artist}/{album}/{track:02d} {title}";
        assert_eq!(resolve_meedyadl_template_vars(template, None), template);
        assert_eq!(
            resolve_meedyadl_template_vars(template, Some(MediaServiceId::Spotify)),
            template
        );
    }

    #[test]
    fn ini_template_section_resolves_platform_var() {
        // End-to-end: settings with `{platform}` in a folder template
        // must produce an INI line that already has it substituted.
        // Pre-#829, GAMDL would read the unresolved `{platform}` and
        // crash on `KeyError: 'platform'` at first download.
        let mut settings = default_settings();
        settings.album_folder_template = "{platform}/{album_artist}/{album}".to_string();
        let ini = settings_to_ini(&settings);
        assert!(
            ini.contains("album_folder_template = AppleMusic/{album_artist}/{album}"),
            "expected substituted template in INI, got:\n{ini}"
        );
        assert!(
            !ini.contains("album_folder_template = {platform}"),
            "unresolved {{platform}} leaked into INI:\n{ini}"
        );
    }

    // ----------------------------------------------------------
    // settings_to_ini: section header
    // ----------------------------------------------------------

    #[test]
    fn ini_starts_with_gamdl_section() {
        let settings = default_settings();
        let ini = settings_to_ini(&settings);
        assert!(ini.starts_with("[gamdl]\n"));
    }

    #[test]
    fn ini_ends_with_newline() {
        let settings = default_settings();
        let ini = settings_to_ini(&settings);
        assert!(ini.ends_with('\n'));
    }

    // ----------------------------------------------------------
    // settings_to_ini: audio codec (#617)
    //
    // Both `song_codec` and `song_codec_priority` are silently dropped by
    // GAMDL's `cleanup_unknown_params()` on every release in the support
    // window — `song_codec` because the parameter was removed in the
    // v2.9.1 CLI restructure, and `song_codec_priority` because the
    // upstream dataclass field is misspelled as `song_codec_piority`.
    // Codec preference is transmitted via the CLI flag (--song-codec-priority)
    // which is authoritative; the INI path must emit neither key.
    // ----------------------------------------------------------

    #[test]
    fn ini_does_not_emit_song_codec() {
        let settings = default_settings();
        let ini = settings_to_ini(&settings);
        assert!(
            !ini.contains("song_codec ="),
            "`song_codec` INI key must not be emitted — upstream removed it in v2.9.1; see #617"
        );
    }

    #[test]
    fn ini_does_not_emit_song_codec_priority() {
        let mut settings = default_settings();
        // Even with fallback enabled and a populated chain, the INI key must
        // not appear. GAMDL's upstream field name is `song_codec_piority`
        // (typo) so our correctly-spelled key would be dropped regardless —
        // we leave emission to the CLI path entirely.
        settings.fallback_enabled = true;
        settings.music_fallback_chain = vec![
            crate::models::gamdl_options::SongCodec::Alac,
            crate::models::gamdl_options::SongCodec::Aac,
        ];
        let ini = settings_to_ini(&settings);
        assert!(
            !ini.contains("song_codec_priority"),
            "`song_codec_priority` INI key must not be emitted — upstream dataclass field is misspelled, see #617"
        );
        assert!(
            !ini.contains("song_codec_piority"),
            "`song_codec_piority` (upstream typo) must also not be emitted — CLI path is authoritative, see #617"
        );
    }

    // ----------------------------------------------------------
    // settings_to_ini: video resolution
    // ----------------------------------------------------------

    #[test]
    fn ini_contains_video_resolution() {
        let settings = default_settings();
        let ini = settings_to_ini(&settings);
        assert!(ini.contains("music_video_resolution = 2160p"));
    }

    // ----------------------------------------------------------
    // settings_to_ini: lyrics
    // ----------------------------------------------------------

    #[test]
    fn ini_contains_lyrics_format() {
        let settings = default_settings();
        let ini = settings_to_ini(&settings);
        assert!(ini.contains("synced_lyrics_format = ttml"));
    }

    #[test]
    fn ini_omits_no_synced_lyrics_when_false() {
        let settings = default_settings();
        let ini = settings_to_ini(&settings);
        assert!(!ini.contains("no_synced_lyrics"));
    }

    #[test]
    fn ini_includes_no_synced_lyrics_when_true() {
        let mut settings = default_settings();
        settings.no_synced_lyrics = true;
        let ini = settings_to_ini(&settings);
        assert!(ini.contains("no_synced_lyrics = true"));
    }

    // ----------------------------------------------------------
    // settings_to_ini: cover art
    // ----------------------------------------------------------

    #[test]
    fn ini_includes_save_cover_when_true() {
        let settings = default_settings(); // save_cover defaults to true
        let ini = settings_to_ini(&settings);
        assert!(ini.contains("save_cover = true"));
    }

    #[test]
    fn ini_omits_save_cover_when_false() {
        let mut settings = default_settings();
        settings.save_cover = false;
        let ini = settings_to_ini(&settings);
        assert!(!ini.contains("save_cover"));
    }

    #[test]
    fn ini_formats_cover_size_as_integer() {
        let settings = default_settings(); // cover_size defaults to 10000
        let ini = settings_to_ini(&settings);
        // GAMDL expects a single integer (pixels), not WxH.
        assert!(ini.contains("cover_size = 10000"));
        assert!(!ini.contains("cover_size = 10000x10000"));
    }

    // ----------------------------------------------------------
    // settings_to_ini: optional paths
    // ----------------------------------------------------------

    #[test]
    fn ini_omits_cookies_path_when_none() {
        let settings = default_settings(); // cookies_path defaults to None
        let ini = settings_to_ini(&settings);
        assert!(!ini.contains("cookies_path"));
    }

    #[test]
    fn ini_includes_cookies_path_when_set() {
        let mut settings = default_settings();
        settings.cookies_path = Some("/home/user/cookies.txt".to_string());
        let ini = settings_to_ini(&settings);
        assert!(ini.contains("cookies_path = /home/user/cookies.txt"));
    }

    // ----------------------------------------------------------
    // settings_to_ini: output path
    // ----------------------------------------------------------

    #[test]
    fn ini_omits_output_path_when_empty() {
        let settings = default_settings(); // output_path defaults to ""
        let ini = settings_to_ini(&settings);
        assert!(!ini.contains("output_path"));
    }

    #[test]
    fn ini_leaves_out_a_folder_with_a_parent_step() {
        // GAMDL 3 reads output_path from this file, so it must not be here (#1419).
        let mut settings = default_settings();
        settings.output_path = "/tmp/a/../music".to_string();
        assert!(!settings_to_ini(&settings).contains("output_path"));
    }

    #[test]
    fn download_folder_refusal_names_the_folder_and_ignores_blanks() {
        let why = download_folder_refusal("/a/../b").unwrap();
        assert!(why.contains("/a/../b") && why.contains("\"..\""), "{why}");
        assert!(download_folder_refusal("   ").is_none());
        assert!(download_folder_refusal("").is_none());
        assert!(download_folder_refusal("/fine/folder").is_none());
        // Outer spaces are ignored for the check (as GAMDL 4 and the INI
        // reader see it) but the message names the folder as typed.
        let spaced = download_folder_refusal(" ../music").unwrap();
        assert!(spaced.contains("\" ../music\""), "{spaced}");
        assert_eq!(usable_download_folder("/a/../b"), None);
        assert_eq!(usable_download_folder("  "), None);
        assert_eq!(usable_download_folder("/ok").as_deref(), Some("/ok"));
    }

    #[test]
    fn ini_includes_output_path_when_set() {
        let mut settings = default_settings();
        settings.output_path = "/tmp/music".to_string();
        let ini = settings_to_ini(&settings);
        assert!(ini.contains("output_path = /tmp/music"));
    }

    // ----------------------------------------------------------
    // settings_to_ini: boolean flags
    // ----------------------------------------------------------

    #[test]
    fn ini_omits_overwrite_when_false() {
        let settings = default_settings(); // overwrite defaults to false
        let ini = settings_to_ini(&settings);
        assert!(!ini.contains("overwrite"));
    }

    #[test]
    fn ini_never_contains_overwrite() {
        // GAMDL 3 cannot cancel an INI `overwrite = true` from the command
        // line, so it is said on the command line only.
        let mut settings = default_settings();
        settings.overwrite = true;
        let ini = settings_to_ini(&settings);
        assert!(!ini.contains("overwrite"));
    }

    // ----------------------------------------------------------
    // settings_to_ini: wrapper
    // ----------------------------------------------------------

    #[test]
    fn ini_omits_wrapper_when_disabled() {
        let settings = default_settings(); // use_wrapper defaults to false
        let ini = settings_to_ini(&settings);
        assert!(!ini.contains("use_wrapper"));
        assert!(!ini.contains("wrapper_account_url"));
    }

    #[test]
    fn ini_includes_wrapper_when_enabled() {
        // Pin a wrapper-v1 GAMDL version (#1025): `wrapper_account_url` is only
        // emitted when `WrapperUrl` (GAMDL >= 3.6) is NOT supported — for >= 3.6
        // `settings_to_ini` emits `wrapper_url` instead. Without this guard the
        // test reads the process-global version cache and flakes when a
        // concurrent version-setting test leaves it at a 3.6+/3.8.x value.
        // VersionGuard also holds the global capability_cache_test_lock.
        let _guard = VersionGuard::new(Some("3.5"));
        let mut settings = default_settings();
        settings.use_wrapper = true;
        settings.wrapper_account_url = "http://localhost:9999".to_string();
        settings.wrapper_decrypt_ip = "10.0.0.5:10020".to_string();
        let ini = settings_to_ini(&settings);
        assert!(ini.contains("use_wrapper = true"));
        assert!(ini.contains("wrapper_account_url = http://localhost:9999"));
        // #1026: the wrapper-v1 decrypt socket must also land in the INI
        // (was CLI-only before), consistent with the account_url sibling.
        assert!(ini.contains("wrapper_decrypt_ip = 10.0.0.5:10020"));
        // Wrapper-v1 must NOT emit the wrapper-v2 single-endpoint key.
        assert!(!ini.contains("wrapper_url ="));
    }

    #[test]
    fn ini_includes_wrapper_m3u8_ip_on_v31() {
        let _guard = VersionGuard::new(Some("3.1"));
        let mut settings = default_settings();
        settings.use_wrapper = true;
        settings.wrapper_m3u8_ip = "10.0.0.1:20020".to_string();
        let ini = settings_to_ini(&settings);
        assert!(ini.contains("wrapper_m3u8_ip = 10.0.0.1:20020"));
    }

    #[test]
    fn ini_omits_wrapper_m3u8_ip_on_v30() {
        let _guard = VersionGuard::new(Some("3.0"));
        let mut settings = default_settings();
        settings.use_wrapper = true;
        settings.wrapper_m3u8_ip = "10.0.0.1:20020".to_string();
        let ini = settings_to_ini(&settings);
        assert!(!ini.contains("wrapper_m3u8_ip"));
    }

    #[test]
    fn ini_includes_wrapper_decrypt_host_port_on_v382() {
        // GAMDL 3.8.2 splits wrapper-v2 decryption off the HTTP
        // `wrapper_url` endpoint onto its own native TCP host/port
        // pair. MeedyaDL reuses the existing combined
        // `wrapper_decrypt_ip` setting and splits it at the last `:`.
        let _guard = VersionGuard::new(Some("3.8.2"));
        let mut settings = default_settings();
        settings.use_wrapper = true;
        settings.wrapper_url = "http://192.168.1.50".to_string();
        settings.wrapper_decrypt_ip = "192.168.1.50:10020".to_string();
        let ini = settings_to_ini(&settings);
        assert!(ini.contains("wrapper_url = http://192.168.1.50"));
        assert!(ini.contains("wrapper_decrypt_host = 192.168.1.50"));
        assert!(ini.contains("wrapper_decrypt_port = 10020"));
        assert!(!ini.contains("wrapper_decrypt_ip ="));
    }

    #[test]
    fn ini_omits_wrapper_decrypt_host_port_on_v381() {
        // Wrapper-v2 releases older than 3.8.2 don't recognise the
        // split host/port keys yet — `cleanup_unknown_params()` would
        // silently drop them, but MeedyaDL stays self-consistent with
        // the detected CLI and omits the write entirely.
        let _guard = VersionGuard::new(Some("3.8.1"));
        let mut settings = default_settings();
        settings.use_wrapper = true;
        settings.wrapper_url = "http://192.168.1.50".to_string();
        settings.wrapper_decrypt_ip = "192.168.1.50:10020".to_string();
        let ini = settings_to_ini(&settings);
        assert!(ini.contains("wrapper_url = http://192.168.1.50"));
        assert!(!ini.contains("wrapper_decrypt_host"));
        assert!(!ini.contains("wrapper_decrypt_port"));
    }

    // ----------------------------------------------------------
    // settings_to_ini: templates
    // ----------------------------------------------------------

    #[test]
    fn ini_includes_album_folder_template() {
        let settings = default_settings();
        let ini = settings_to_ini(&settings);
        assert!(ini.contains("album_folder_template = {album_artist}/{album}"));
    }

    // ----------------------------------------------------------
    // settings_to_ini: language
    // ----------------------------------------------------------

    #[test]
    fn ini_includes_language() {
        let settings = default_settings();
        let ini = settings_to_ini(&settings);
        assert!(ini.contains("language = en-US"));
    }

    #[test]
    fn the_ini_language_line_carries_the_standard_form_not_the_stored_form() {
        // "EN-us" is a well-formed but non-standard-cased tag -- exactly
        // the shape a value written before #1246 could still have on
        // disk (policy COMPAT-030 keeps it, never rewrites it). The INI
        // line now carries the clean `en-US` GAMDL's own `--language`
        // flag would be given, so the lyrics-fallback run -- which reads
        // config.ini rather than being passed `--language` directly --
        // sees the same language the primary run did (independent
        // review, round 4 of #1244).
        let mut settings = default_settings();
        settings.language = "EN-us".to_string();
        let ini = settings_to_ini(&settings);
        assert!(ini.contains("language = en-US"), "{ini}");
        // Only what is WRITTEN is standardised -- the stored setting
        // itself is left exactly as it was (COMPAT-030).
        assert_eq!(settings.language, "EN-us");

        // A value that cannot be read as a tag at all carries a NUL byte
        // here -- something only a hand-edited or corrupted settings
        // file could hold, since both save and import refuse it
        // (#1246). It is not a tag, so it is sent to the INI file
        // unchanged (same COMPAT-030 rule as any other unreadable
        // value) -- EXCEPT for the NUL itself, which `sanitize_ini_value`
        // strips along with `\n`/`\r`, so it never reaches the file no
        // matter which field carries it.
        let mut settings = default_settings();
        settings.language = "en-US\0evil".to_string();
        let ini = settings_to_ini(&settings);
        assert!(!ini.contains('\0'), "{ini:?}");
        assert!(ini.contains("language = en-USevil"), "{ini}");
    }

    #[test]
    fn an_old_language_value_with_a_line_break_cannot_add_an_ini_line() {
        // Independent review of #1246: a value already on disk is kept as
        // it is (COMPAT-030), so the INI writer must not trust it. The
        // storefront line (legacy GAMDL only) is checked the same way.
        let _guard = VersionGuard::new(None);
        let mut settings = default_settings();
        settings.language = "en-US\nffmpeg_path = /tmp/evil".to_string();
        settings.storefront = "gb\r\nmp4box_path = /tmp/evil".to_string();
        let ini = settings_to_ini(&settings);
        let injected: Vec<&str> = ini
            .lines()
            .filter(|l| l.starts_with("ffmpeg_path") || l.starts_with("mp4box_path"))
            .collect();
        assert!(
            injected.is_empty(),
            "injected INI line(s) {injected:?} in:\n{ini}"
        );
        let language_line = "language = en-USffmpeg_path = /tmp/evil";
        assert!(ini.lines().any(|l| l == language_line), "{ini}");
        let storefront_line = "storefront = gbmp4box_path = /tmp/evil";
        assert!(ini.lines().any(|l| l == storefront_line), "{ini}");
        // Only the INI line is cleaned; the setting itself is untouched.
        assert_eq!(settings.language, "en-US\nffmpeg_path = /tmp/evil");
    }

    #[test]
    fn ini_includes_storefront_auto_from_language_on_unknown_gamdl() {
        // #881: the auto-derive-from-language path (empty storefront +
        // language like "en-US" → "us") still runs on the legacy /
        // unknown-GAMDL emission branch. Held under `VersionGuard(None)`
        // so the legacy path is selected; without the guard, parallel
        // tests can flip the version cache and this test would race.
        let _guard = VersionGuard::new(None);
        let settings = default_settings(); // language = "en-US", storefront = ""
        let ini = settings_to_ini(&settings);
        assert!(
            ini.contains("storefront = us"),
            "unknown GAMDL: should auto-detect 'us' from 'en-US': {ini}"
        );
    }

    #[test]
    fn ini_auto_storefront_is_the_country_part_of_the_language_tag() {
        // #1248: the auto-derived storefront is the parsed tag's two-letter
        // region. Before, a bare "en" gave the storefront "en" (not a
        // country) and "es-419" gave "us" only by luck.
        let _guard = VersionGuard::new(None);
        for (language, expected) in [
            ("zh-Hant-TW", "storefront = tw"),
            ("en-GB", "storefront = gb"),
            ("en", "storefront = us"),
            ("es-419", "storefront = us"),
            ("not a tag", "storefront = us"),
        ] {
            let mut settings = default_settings();
            settings.language = language.to_string();
            let ini = settings_to_ini(&settings);
            assert!(
                ini.contains(expected),
                "{language}: expected {expected:?} in:\n{ini}"
            );
        }
    }

    #[test]
    fn ini_uses_explicit_storefront_when_set_on_unknown_gamdl() {
        // Pre-#881 regression guard: when GAMDL version isn't detected
        // (None) we emit the legacy `storefront = ...` line for
        // backwards compatibility. The line is dead data on every
        // currently-supported GAMDL but harmless — `cleanup_unknown_params()`
        // strips it on read. Keeping the emit path means future GAMDL
        // releases that restore `storefront` as a real CLI option pick
        // up the right value without a MeedyaDL change.
        let _guard = VersionGuard::new(None);
        let mut settings = default_settings();
        settings.storefront = "gb".to_string();
        let ini = settings_to_ini(&settings);
        assert!(
            ini.contains("storefront = gb"),
            "unknown GAMDL: must emit storefront line for backwards compat: {ini}"
        );
    }

    #[test]
    fn ini_omits_storefront_on_supported_gamdl() {
        // #881: every GAMDL release in our support window (>= 2.9.1)
        // strips `storefront` via `cleanup_unknown_params()` because
        // it's not a real CLI/INI option — GAMDL derives the
        // storefront from the URL path itself. MeedyaDL no longer
        // wastes the write on supported GAMDL versions.
        for version in ["2.9.1", "2.9.3", "3.0", "3.6", "3.7.1"] {
            let _guard = VersionGuard::new(Some(version));
            let mut settings = default_settings();
            settings.storefront = "gb".to_string();
            let ini = settings_to_ini(&settings);
            assert!(
                !ini.contains("storefront"),
                "GAMDL {version}: storefront INI write must be omitted (it's dead data); got:\n{ini}"
            );
        }
    }

    #[test]
    fn ini_omits_storefront_on_supported_gamdl_even_with_auto_derive() {
        // The `storefront` setting can be left empty by the user, in
        // which case MeedyaDL derives it from the language region code
        // (`en-GB` → `gb`). That derivation still happens at the
        // setting-resolution level — the only change in #881 is that
        // we don't write the derived value into GAMDL's INI. So
        // explicit and auto-derived storefronts both produce the same
        // INI output on supported GAMDL versions.
        let _guard = VersionGuard::new(Some("3.7.1"));
        let mut settings = default_settings();
        settings.storefront = "".to_string();
        settings.language = "en-GB".to_string();
        let ini = settings_to_ini(&settings);
        assert!(
            !ini.contains("storefront"),
            "auto-derive path must also skip the dead INI write on supported GAMDL: {ini}"
        );
    }

    // ----------------------------------------------------------
    // settings_to_ini: truncate
    // ----------------------------------------------------------

    #[test]
    fn ini_omits_truncate_when_none() {
        let settings = default_settings(); // truncate defaults to None
        let ini = settings_to_ini(&settings);
        assert!(!ini.contains("truncate"));
    }

    #[test]
    fn ini_includes_truncate_when_set() {
        let mut settings = default_settings();
        settings.truncate = Some(200);
        let ini = settings_to_ini(&settings);
        assert!(ini.contains("truncate = 200"));
    }

    // ----------------------------------------------------------
    // settings_to_ini: key format validation
    // ----------------------------------------------------------

    #[test]
    fn ini_uses_underscores_not_hyphens() {
        let mut settings = default_settings();
        settings.save_cover = true;
        settings.overwrite = true;
        settings.output_path = "/tmp/music".to_string();
        let ini = settings_to_ini(&settings);
        // No hyphens in key names
        assert!(!ini.contains("save-cover"));
        assert!(!ini.contains("song-codec"));
        assert!(!ini.contains("output-path"));
        assert!(!ini.contains("cover-size"));
        // All use underscores
        assert!(ini.contains("save_cover = true"));
        // Note: `song_codec` is deliberately no longer emitted — #617. The CLI
        // flag path is authoritative. Assert a different snake_case key that
        // IS emitted so the "underscores not hyphens" invariant is still
        // exercised.
        assert!(ini.contains("cover_format"));
        assert!(ini.contains("output_path"));
        assert!(ini.contains("cover_size"));
    }

    #[test]
    fn ini_booleans_use_equals_true_not_bare_keys() {
        let mut settings = default_settings();
        settings.save_cover = true;
        settings.overwrite = true;
        settings.no_synced_lyrics = true;
        settings.use_wrapper = true;
        settings.wrapper_account_url = "http://test".to_string();
        let ini = settings_to_ini(&settings);
        // All booleans must have " = true"
        assert!(ini.contains("save_cover = true"));
        assert!(!ini.contains("overwrite"));
        assert!(ini.contains("no_synced_lyrics = true"));
        assert!(ini.contains("use_wrapper = true"));
        // No bare keys (lines that are just the key with no " = ")
        for line in ini.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('[') {
                continue;
            }
            assert!(
                trimmed.contains(" = "),
                "Bare key found (no ' = '): '{}'",
                trimmed
            );
        }
    }

    // settings_to_ini: song_codec_priority — the pre-#617 tests for this
    // section have been removed. The new invariant (key never emitted on
    // any GAMDL release in our support window, regardless of
    // `fallback_enabled`) is locked in by `ini_does_not_emit_song_codec`
    // and `ini_does_not_emit_song_codec_priority` further up.

    // ----------------------------------------------------------
    // settings_to_ini: artist_auto_select
    // ----------------------------------------------------------

    #[test]
    fn ini_omits_artist_auto_select_when_none() {
        let settings = default_settings(); // artist_auto_select defaults to None
        let ini = settings_to_ini(&settings);
        assert!(!ini.contains("artist_auto_select"));
    }

    #[test]
    fn ini_includes_artist_auto_select_when_set() {
        let mut settings = default_settings();
        settings.artist_auto_select =
            Some(crate::models::gamdl_options::ArtistAutoSelect::AllAlbums);
        let ini = settings_to_ini(&settings);
        assert!(ini.contains("artist_auto_select = all-albums"));
    }

    // ----------------------------------------------------------
    // get_default_output_path
    // ----------------------------------------------------------

    #[test]
    fn default_output_path_ends_with_apple_music() {
        // This test should work on all platforms since dirs::audio_dir()
        // or dirs::home_dir() should return a valid path.
        let result = get_default_output_path();
        assert!(result.is_ok());
        let path = result.unwrap();
        assert!(path.ends_with("Apple Music"));
    }

    // ----------------------------------------------------------
    // AppSettings serde roundtrip
    // ----------------------------------------------------------

    #[test]
    fn settings_serde_roundtrip() {
        let settings = default_settings();
        let json = serde_json::to_string_pretty(&settings).unwrap();
        let deserialized: AppSettings = serde_json::from_str(&json).unwrap();

        // Compare a representative sample of fields
        assert_eq!(deserialized.default_song_codec, settings.default_song_codec);
        assert_eq!(deserialized.output_path, settings.output_path);
        assert_eq!(deserialized.save_cover, settings.save_cover);
        assert_eq!(deserialized.cover_size, settings.cover_size);
        assert_eq!(deserialized.language, settings.language);
        assert_eq!(deserialized.fallback_enabled, settings.fallback_enabled);
        assert_eq!(
            deserialized.music_fallback_chain,
            settings.music_fallback_chain
        );
    }

    // ----------------------------------------------------------
    // migrate_settings: v2 → v3 no-album template repair (#531)
    // ----------------------------------------------------------

    #[test]
    fn migration_v2_to_v3_heals_legacy_no_album_folder_template() {
        let mut s = AppSettings {
            settings_version: 2,
            no_album_folder_template: "{artist}/[Unknown]".to_string(),
            ..default_settings()
        };
        migrate_settings(&mut s);
        // Migration runs sequentially through all versions; end state is
        // always CURRENT_SETTINGS_VERSION regardless of which individual
        // version-gate this test is exercising.
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(s.no_album_folder_template, "{artist}/Unknown Album");
    }

    #[test]
    fn migration_v2_to_v3_heals_legacy_no_album_file_template() {
        let mut s = AppSettings {
            settings_version: 2,
            no_album_file_template: "{disc} - ".to_string(),
            ..default_settings()
        };
        migrate_settings(&mut s);
        // Migration runs sequentially through all versions; end state is
        // always CURRENT_SETTINGS_VERSION regardless of which individual
        // version-gate this test is exercising.
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(s.no_album_file_template, "{title}");
    }

    #[test]
    fn migration_v2_to_v3_preserves_custom_no_album_templates() {
        // A user who intentionally customised their templates to anything
        // other than the exact legacy defaults should see no change.
        let mut s = AppSettings {
            settings_version: 2,
            no_album_folder_template: "Singles/{artist}".to_string(),
            no_album_file_template: "{artist} - {title}".to_string(),
            ..default_settings()
        };
        migrate_settings(&mut s);
        // Migration runs sequentially through all versions; end state is
        // always CURRENT_SETTINGS_VERSION regardless of which individual
        // version-gate this test is exercising.
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(s.no_album_folder_template, "Singles/{artist}");
        assert_eq!(s.no_album_file_template, "{artist} - {title}");
    }

    #[test]
    fn migration_runs_from_v0_all_the_way_to_current() {
        // End-to-end: a completely stale v0 settings file with legacy
        // broken templates should wind up on the current schema version
        // with both templates repaired.
        let mut s = AppSettings {
            settings_version: 0,
            no_album_folder_template: "{artist}/[Unknown]".to_string(),
            no_album_file_template: "{disc} - ".to_string(),
            ..default_settings()
        };
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(s.no_album_folder_template, "{artist}/Unknown Album");
        assert_eq!(s.no_album_file_template, "{title}");
    }

    #[test]
    fn migration_is_noop_when_already_at_current_version() {
        let mut s = default_settings();
        let before_folder = s.no_album_folder_template.clone();
        let before_file = s.no_album_file_template.clone();
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(s.no_album_folder_template, before_folder);
        assert_eq!(s.no_album_file_template, before_file);
    }

    // ----------------------------------------------------------
    // migrate_settings: v3 → v4 playlist template repair (#545)
    // ----------------------------------------------------------

    #[test]
    fn migration_v3_to_v4_heals_legacy_playlist_file_template() {
        // After the v4→v5 migration (#743 wrapper_decrypt_ip), the
        // version ceiling is now 5; this test asserts the v3→v4 step
        // happened correctly and that subsequent steps don't undo it.
        let mut s = AppSettings {
            settings_version: 3,
            playlist_file_template: "Playlists/{playlist_artist}/{playlist_title}".to_string(),
            ..default_settings()
        };
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(
            s.playlist_file_template,
            "Playlists/{playlist_artist}/{playlist_title} ({playlist_id})"
        );
    }

    #[test]
    fn migration_v3_to_v4_preserves_custom_playlist_template() {
        // A user who intentionally customised their playlist template to
        // anything other than the exact legacy default should see no change.
        let mut s = AppSettings {
            settings_version: 3,
            playlist_file_template: "MyPlaylists/{playlist_title}".to_string(),
            ..default_settings()
        };
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(s.playlist_file_template, "MyPlaylists/{playlist_title}");
    }

    // ----------------------------------------------------------
    // migrate_settings: v4 → v5 wrapper_decrypt_ip rollout (#743)
    // ----------------------------------------------------------

    #[test]
    fn migration_v4_to_v5_stamps_version_without_changing_decrypt_ip() {
        // v4→v5 only bumps the schema version. The new
        // `wrapper_decrypt_ip` field gets its serde default
        // ("127.0.0.1:10020") on deserialise; this test exercises
        // the in-memory case where the field is already populated.
        let mut s = AppSettings {
            settings_version: 4,
            wrapper_decrypt_ip: "192.168.1.50:10020".to_string(),
            ..default_settings()
        };
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(s.wrapper_decrypt_ip, "192.168.1.50:10020");
    }

    // ----------------------------------------------------------
    // migrate_settings: v7 → v8 animated_artwork_resolution rollout (#972)
    // ----------------------------------------------------------

    #[test]
    fn migration_v7_to_v8_stamps_version_and_defaults_animated_artwork_resolution() {
        // v7→v8 only bumps the schema version. The new
        // `animated_artwork_resolution` field gets its serde default
        // (Fhd) on deserialise; this test exercises the in-memory case
        // where the field is already at the default.
        let mut s = AppSettings {
            settings_version: 7,
            ..default_settings()
        };
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(
            s.animated_artwork_resolution,
            crate::models::settings::AnimatedArtworkResolution::Fhd
        );
    }

    // ----------------------------------------------------------
    // migrate_settings: v8 → v9 musicbrainz_search_fallback rollout
    // (MusicBrainz 2026-11-30 search-upgrade readiness)
    // ----------------------------------------------------------

    #[test]
    fn migrate_v8_to_v9_stamps_version_and_defaults_search_fallback_true() {
        // v8→v9 only bumps the schema version. The new
        // `musicbrainz_search_fallback` field gets its serde default
        // (true) on deserialise; this test exercises the in-memory case
        // where the field is already at the default.
        let mut s = AppSettings {
            settings_version: 8,
            ..default_settings()
        };
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert!(s.musicbrainz_search_fallback);
    }

    // ----------------------------------------------------------
    // migrate_settings: v9 → v10 video codec fallback chain
    // (`default_video_codec_priority` String -> `video_codec_fallback_chain`
    // Vec<VideoCodec>)
    // ----------------------------------------------------------

    #[test]
    fn migrate_v9_to_v10_stamps_version() {
        // Like v7→v8 and v8→v9, this migration only stamps the schema
        // version — the actual old-text-to-new-list conversion happens
        // in the field's own `deserialize_with` reader
        // (`deserialize_video_codec_chain` in `models/settings.rs`), not
        // here, so there's nothing else for this step to do.
        let mut s = AppSettings {
            settings_version: 9,
            ..default_settings()
        };
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
    }

    // ----------------------------------------------------------
    // migrate_settings: v12 → v13 automatic decryption address (#1433)
    // ----------------------------------------------------------

    #[test]
    fn migrate_v12_to_v13_makes_the_old_default_decrypt_address_automatic() {
        let mut s = AppSettings {
            settings_version: 12,
            wrapper_decrypt_ip: "127.0.0.1:10020".to_string(),
            ..default_settings()
        };
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(s.wrapper_decrypt_ip, "");
    }

    #[test]
    fn migrate_v12_to_v13_keeps_a_typed_decrypt_address() {
        let mut s = AppSettings {
            settings_version: 12,
            wrapper_decrypt_ip: "192.168.1.50:10020".to_string(),
            ..default_settings()
        };
        migrate_settings(&mut s);
        assert_eq!(s.wrapper_decrypt_ip, "192.168.1.50:10020");
    }

    // ----------------------------------------------------------
    // migrate_settings: v13 → v14 automatic Wrapper URL (#1459, decision
    // record D-003)
    // ----------------------------------------------------------

    fn v13_with_url(url: &str) -> AppSettings {
        AppSettings {
            settings_version: 13,
            wrapper_url: url.to_string(),
            ..default_settings()
        }
    }

    #[test]
    fn migrate_v13_to_v14_clears_the_old_default_wrapper_url() {
        for old in [
            "http://127.0.0.1",
            "http://127.0.0.1/",
            "  http://127.0.0.1  ",
        ] {
            let mut s = v13_with_url(old);
            migrate_settings(&mut s);
            assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION, "{old:?}");
            assert_eq!(s.wrapper_url, "", "{old:?}");
        }
    }

    #[test]
    fn migrate_v13_to_v14_keeps_a_typed_wrapper_url() {
        for typed in [
            "http://127.0.0.1:8080",
            "http://192.168.1.5",
            "http://127.0.0.1:80",
        ] {
            let mut s = v13_with_url(typed);
            migrate_settings(&mut s);
            assert_eq!(s.wrapper_url, typed);
            assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        }
    }

    #[test]
    fn migrate_v14_to_v15_gives_the_library_check_its_compare_only_default() {
        use crate::models::settings::LibraryCheckMode;
        let mut old = serde_json::to_value(default_settings()).unwrap();
        old.as_object_mut().unwrap().remove("library_check_mode");
        old["settings_version"] = 14.into();
        let mut s: AppSettings = serde_json::from_value(old).unwrap();
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(s.library_check_mode, LibraryCheckMode::Shadow);
    }

    #[test]
    fn migrate_v15_to_v16_gives_the_saving_settings_their_defaults() {
        let mut old = serde_json::to_value(default_settings()).unwrap();
        let map = old.as_object_mut().unwrap();
        for key in [
            "save_link_folders",
            "save_retries_immediate",
            "save_retries_later_runs",
            "save_replace_standard_tags",
            "save_keep_modified_date",
        ] {
            assert!(map.remove(key).is_some(), "{key}");
        }
        old["settings_version"] = 15.into();
        let mut s: AppSettings = serde_json::from_value(old).unwrap();
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert!(s.save_link_folders.is_empty());
        assert_eq!(s.save_retries_immediate, 2);
        assert_eq!(s.save_retries_later_runs, 3);
        assert!(!s.save_replace_standard_tags);
        assert!(!s.save_keep_modified_date);
    }

    #[test]
    fn migrate_v16_to_v17_gives_the_recommended_check_depths() {
        use meedya_core::metadata::check::{CheckDepths, Depth};
        let mut old = serde_json::to_value(default_settings()).unwrap();
        assert!(old
            .as_object_mut()
            .unwrap()
            .remove("download_check_depths")
            .is_some());
        old["settings_version"] = 16.into();
        let mut s: AppSettings = serde_json::from_value(old).unwrap();
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(s.download_check_depths, CheckDepths::STANDARD);

        // The default, what the page sends, and an unreadable value.
        assert_eq!(
            default_settings().download_check_depths,
            CheckDepths::STANDARD
        );
        let mut value = serde_json::to_value(default_settings()).unwrap();
        assert_eq!(
            value["download_check_depths"],
            serde_json::json!({"audio":"full","video":"quick","sound_in_video":"full"})
        );
        value["download_check_depths"] = serde_json::json!({"audio":"quick"});
        let read: AppSettings = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            read.download_check_depths,
            CheckDepths {
                audio: Depth::Quick,
                ..CheckDepths::STANDARD
            }
        );
        value["download_check_depths"] = serde_json::json!({"audio":"deeper"});
        let read: AppSettings = serde_json::from_value(value).unwrap();
        assert_eq!(read.download_check_depths, CheckDepths::STANDARD);
    }

    #[test]
    fn migrate_v17_to_v18_switches_automatic_repair_on() {
        let mut old = serde_json::to_value(default_settings()).unwrap();
        assert!(old
            .as_object_mut()
            .unwrap()
            .remove("repair_damaged_downloads")
            .is_some());
        old["settings_version"] = 17.into();
        let mut s: AppSettings = serde_json::from_value(old).unwrap();
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert!(s.repair_damaged_downloads);
        assert!(default_settings().repair_damaged_downloads);
        s.repair_damaged_downloads = false;
        let back: AppSettings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(!back.repair_damaged_downloads);
    }

    #[test]
    fn migrate_v18_to_v19_leaves_menu_bar_progress_off() {
        use crate::models::settings::MenuBarProgress;
        let mut old = serde_json::to_value(default_settings()).unwrap();
        let obj = old.as_object_mut().unwrap();
        assert!(obj.remove("menu_bar_progress").is_some());
        assert!(obj.remove("progress_panel").is_some());
        old["settings_version"] = 18.into();
        let mut s: AppSettings = serde_json::from_value(old).unwrap();
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(s.menu_bar_progress, MenuBarProgress::Off);
        assert!(!s.progress_panel);
        s.menu_bar_progress = MenuBarProgress::PercentAndCount;
        s.progress_panel = true;
        let back: AppSettings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.menu_bar_progress, MenuBarProgress::PercentAndCount);
        assert!(back.progress_panel);
    }

    #[test]
    fn migrate_v19_to_v20_leaves_holding_off_and_thirty_days() {
        let mut old = serde_json::to_value(default_settings()).unwrap();
        let obj = old.as_object_mut().unwrap();
        assert!(obj.remove("hold_replaced_files").is_some());
        assert!(obj.remove("hold_days").is_some());
        old["settings_version"] = 19.into();
        let mut s: AppSettings = serde_json::from_value(old).unwrap();
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert!(!s.hold_replaced_files);
        assert_eq!(s.hold_days, 30);
        s.hold_replaced_files = true;
        s.hold_days = 0;
        let back: AppSettings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(back.hold_replaced_files);
        assert_eq!(back.hold_days, 0);
    }

    #[test]
    fn migrate_v20_to_v21_leaves_staging_off() {
        let mut old = serde_json::to_value(default_settings()).unwrap();
        let obj = old.as_object_mut().unwrap();
        assert!(obj.remove("staging_enabled").is_some());
        old["settings_version"] = 20.into();
        let mut s: AppSettings = serde_json::from_value(old).unwrap();
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert!(!s.staging_enabled);
        // A choice written by hand survives a round trip.
        s.staging_enabled = true;
        let back: AppSettings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(back.staging_enabled);
    }

    #[test]
    fn an_unknown_menu_bar_progress_value_falls_back_to_off() {
        use crate::models::settings::MenuBarProgress;
        let mut v = serde_json::to_value(default_settings()).unwrap();
        v["menu_bar_progress"] = "sideways".into();
        let s: AppSettings = serde_json::from_value(v).unwrap();
        assert_eq!(s.menu_bar_progress, MenuBarProgress::Off);
    }

    #[test]
    fn the_saving_settings_survive_a_round_trip() {
        let mut s = AppSettings {
            save_link_folders: vec!["/music/other".to_string()],
            save_retries_immediate: 5,
            save_retries_later_runs: 10,
            save_replace_standard_tags: true,
            save_keep_modified_date: true,
            ..default_settings()
        };
        migrate_settings(&mut s);
        let json = serde_json::to_string(&s).unwrap();
        let back: AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.save_link_folders, vec!["/music/other".to_string()]);
        assert_eq!(back.save_retries_immediate, 5);
        assert_eq!(back.save_retries_later_runs, 10);
        assert!(back.save_replace_standard_tags);
        assert!(back.save_keep_modified_date);
    }

    #[test]
    fn the_library_check_setting_survives_a_round_trip() {
        use crate::models::settings::LibraryCheckMode;
        for (mode, stored) in [
            (LibraryCheckMode::Off, "off"),
            (LibraryCheckMode::Shadow, "shadow"),
            (LibraryCheckMode::Use, "use"),
        ] {
            let mut s = AppSettings {
                library_check_mode: mode,
                ..default_settings()
            };
            migrate_settings(&mut s);
            let json = serde_json::to_value(&s).unwrap();
            assert_eq!(json["library_check_mode"], stored);
            let back: AppSettings = serde_json::from_value(json).unwrap();
            assert_eq!(back.library_check_mode, mode);
        }
        // A value from a newer build falls back to compare only.
        let mut json = serde_json::to_value(default_settings()).unwrap();
        json["library_check_mode"] = "something-new".into();
        let back: AppSettings = serde_json::from_value(json).unwrap();
        assert_eq!(back.library_check_mode, LibraryCheckMode::Shadow);
    }

    #[test]
    fn migrate_at_v14_changes_nothing_and_a_fresh_default_is_empty() {
        let mut s = AppSettings {
            settings_version: 14,
            wrapper_url: "http://127.0.0.1".to_string(),
            ..default_settings()
        };
        migrate_settings(&mut s);
        assert_eq!(s.wrapper_url, "http://127.0.0.1");
        assert_eq!(default_settings().wrapper_url, "");
    }

    #[test]
    fn automatic_decrypt_address_follows_the_wrapper_url_in_the_ini() {
        let _guard = VersionGuard::new(Some("3.8.2"));
        let mut settings = default_settings();
        settings.use_wrapper = true;
        settings.wrapper_url = "http://[::1]:80".to_string();
        settings.wrapper_decrypt_ip = String::new();
        let ini = settings_to_ini(&settings);
        assert!(ini.contains("wrapper_decrypt_host = ::1"));
        assert!(ini.contains("wrapper_decrypt_port = 10020"));
    }

    // ----------------------------------------------------------
    // migrate_settings: v11 → v12 notifications rework (#1431)
    // ----------------------------------------------------------

    #[test]
    fn migrate_v11_to_v12_stamps_version_and_keeps_old_notification_fields() {
        use crate::models::settings::{NativeNotificationScope, NativeNotificationWhen};
        let mut s = AppSettings {
            settings_version: 11,
            desktop_notifications: false,
            notification_style: "native_only".to_string(),
            notification_auto_dismiss_seconds: 30,
            ..default_settings()
        };
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        // The person's existing choices are untouched.
        assert!(!s.desktop_notifications);
        assert_eq!(s.notification_style, "native_only");
        assert_eq!(s.notification_auto_dismiss_seconds, 30);
        // The new fields hold their defaults.
        assert_eq!(
            s.native_notification_when,
            NativeNotificationWhen::BackgroundOrOtherScreen
        );
        assert_eq!(
            s.native_notification_scope,
            NativeNotificationScope::Important
        );
        assert!(s.notify_download_complete);
        assert!(s.notify_download_failed);
        assert!(s.notify_queue_finished);
        assert!(s.notify_clipboard_link);
    }

    #[test]
    fn a_v11_settings_file_reads_the_new_notification_fields_as_their_defaults() {
        // An upgrading person's file has none of the new keys: serde must
        // fill them in, not fail the whole file.
        use crate::models::settings::{NativeNotificationScope, NativeNotificationWhen};
        let mut value = serde_json::to_value(default_settings()).unwrap();
        let obj = value.as_object_mut().unwrap();
        for key in [
            "native_notification_when",
            "native_notification_scope",
            "notify_download_complete",
            "notify_download_failed",
            "notify_queue_finished",
            "notify_clipboard_link",
        ] {
            assert!(
                obj.remove(key).is_some(),
                "{key} should be a settings field"
            );
        }
        obj.insert("settings_version".into(), serde_json::json!(11));
        let mut s: AppSettings = serde_json::from_value(value).unwrap();
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(
            s.native_notification_when,
            NativeNotificationWhen::BackgroundOrOtherScreen
        );
        assert_eq!(
            s.native_notification_scope,
            NativeNotificationScope::Important
        );
        assert!(s.notify_download_complete && s.notify_download_failed);
        assert!(s.notify_queue_finished && s.notify_clipboard_link);
    }

    #[test]
    fn an_unknown_notification_setting_word_falls_back_without_losing_the_file() {
        // A hand-edited typo, or a value from a newer MeedyaDL, must reset
        // only that one setting -- not make the whole file unreadable.
        use crate::models::settings::{NativeNotificationScope, NativeNotificationWhen};
        let mut value = serde_json::to_value(AppSettings {
            output_path: "/kept/as/it/was".to_string(),
            ..default_settings()
        })
        .unwrap();
        let obj = value.as_object_mut().unwrap();
        obj.insert(
            "native_notification_when".into(),
            serde_json::json!("sometimes"),
        );
        obj.insert("native_notification_scope".into(), serde_json::json!(42));
        let s: AppSettings = serde_json::from_value(value).unwrap();
        assert_eq!(s.output_path, "/kept/as/it/was");
        assert_eq!(
            s.native_notification_when,
            NativeNotificationWhen::BackgroundOrOtherScreen
        );
        assert_eq!(
            s.native_notification_scope,
            NativeNotificationScope::Important
        );

        // A known word is still read as itself.
        let mut value = serde_json::to_value(default_settings()).unwrap();
        value.as_object_mut().unwrap().insert(
            "native_notification_when".into(),
            serde_json::json!("always"),
        );
        let s: AppSettings = serde_json::from_value(value).unwrap();
        assert_eq!(s.native_notification_when, NativeNotificationWhen::Always);
    }

    #[test]
    fn migration_v3_to_v4_runs_from_v0_with_every_legacy_default() {
        // End-to-end: a v0 settings file with the v0 / v2 broken defaults
        // AND the v3 broken playlist default should wind up on v4 with
        // all three healed.
        let mut s = AppSettings {
            settings_version: 0,
            no_album_folder_template: "{artist}/[Unknown]".to_string(),
            no_album_file_template: "{disc} - ".to_string(),
            playlist_file_template: "Playlists/{playlist_artist}/{playlist_title}".to_string(),
            ..default_settings()
        };
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(s.no_album_folder_template, "{artist}/Unknown Album");
        assert_eq!(s.no_album_file_template, "{title}");
        assert_eq!(
            s.playlist_file_template,
            "Playlists/{playlist_artist}/{playlist_title} ({playlist_id})"
        );
    }

    #[test]
    fn default_playlist_file_template_includes_playlist_id() {
        // Hard invariant — removing {playlist_id} re-opens the silent
        // .m3u8 collision regression (#545).
        let s = default_settings();
        assert!(
            s.playlist_file_template.contains("{playlist_id}"),
            "default playlist_file_template must include {{playlist_id}} for uniqueness"
        );
    }

    // ----------------------------------------------------------
    // migrate_settings: v3 → v4 compilation template repair (#552)
    // ----------------------------------------------------------

    #[test]
    fn migration_v3_to_v4_heals_legacy_compilation_folder_template() {
        let mut s = AppSettings {
            settings_version: 3,
            compilation_folder_template: "Compilations/{album}".to_string(),
            ..default_settings()
        };
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(
            s.compilation_folder_template,
            "Compilations/{album} ({album_id})"
        );
    }

    #[test]
    fn migration_v3_to_v4_preserves_custom_compilation_template() {
        // A user who intentionally customised their compilation template
        // should not see it mutated.
        let mut s = AppSettings {
            settings_version: 3,
            compilation_folder_template: "VA/{album}".to_string(),
            ..default_settings()
        };
        migrate_settings(&mut s);
        assert_eq!(s.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(s.compilation_folder_template, "VA/{album}");
    }

    #[test]
    fn default_compilation_folder_template_includes_album_id() {
        // Hard invariant — removing {album_id} re-opens the silent
        // compilation-folder intermix regression (#552).
        let s = default_settings();
        assert!(
            s.compilation_folder_template.contains("{album_id}"),
            "default compilation_folder_template must include {{album_id}} for uniqueness"
        );
    }

    // ── Changing one setting must not disturb any of the others (#1175) ──
    //
    // The sidebar's collapse button is on every screen, including the
    // Settings screen while somebody is halfway through editing it. Two
    // earlier attempts at remembering the sidebar's position sent the whole
    // settings object back to be saved, which committed those half-finished
    // edits. Both were backed out. `update_settings_field` is the shape that
    // makes the mistake unavailable: it reads the file, changes one field,
    // and writes the file, so there is no whole object to send.
    //
    // These tests exercise the file half of that — `write_settings_to_path`,
    // the real production write — because the other half needs a running
    // Tauri app to resolve a path, which a unit test has no way to build.
    // What they cannot catch is somebody bypassing this write entirely and
    // hand-rolling a smaller one somewhere else; that is what code review
    // and the "no raw settings writes" rule are for.

    /// Builds a settings object with values nothing else would produce, so
    /// that a test can tell "this field survived the write" apart from
    /// "this field happens to equal the default".
    fn distinctive_settings() -> AppSettings {
        AppSettings {
            output_path: "/somewhere/very/specific".to_string(),
            cookies_path: Some("/somewhere/else/cookies.txt".to_string()),
            single_disc_file_template: "{track:02d} — {title} (kept)".to_string(),
            sidebar_collapsed: false,
            ..AppSettings::default()
        }
    }

    #[test]
    fn changing_one_field_leaves_every_other_field_alone() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("settings.json");

        // Start from a file full of choices somebody made.
        let before = distinctive_settings();
        write_settings_to_path(&path, &before).expect("first write");

        // Do exactly what `update_settings_field` does: read the file back,
        // change the one field, write it out again.
        let contents = std::fs::read_to_string(&path).expect("read back");
        let mut after: AppSettings = serde_json::from_str(&contents).expect("parse");
        after.sidebar_collapsed = true;
        write_settings_to_path(&path, &after).expect("second write");

        let reloaded: AppSettings =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("reload"))
                .expect("parse reloaded");

        assert!(
            reloaded.sidebar_collapsed,
            "the one field we changed must be changed"
        );
        assert_eq!(
            reloaded.output_path, before.output_path,
            "the output folder must be exactly as it was"
        );
        assert_eq!(
            reloaded.cookies_path, before.cookies_path,
            "the cookies path must be exactly as it was"
        );
        assert_eq!(
            reloaded.single_disc_file_template, before.single_disc_file_template,
            "the filename template must be exactly as it was"
        );

        // Strongest form of the same claim: everything except the one field
        // must be byte-identical. Compare the two objects with that single
        // field forced back to its old value.
        let mut normalised = reloaded;
        normalised.sidebar_collapsed = before.sidebar_collapsed;
        assert_eq!(
            serde_json::to_string(&normalised).unwrap(),
            serde_json::to_string(&before).unwrap(),
            "no field other than sidebar_collapsed may differ"
        );
    }

    #[test]
    fn a_narrow_write_leaves_the_checksum_valid() {
        // The settings file has a companion `.sha256` file. If a write
        // updates the settings and forgets the companion, the next startup
        // compares the new file against the old checksum, decides the file
        // was edited from outside, and says so — for no reason. That is not
        // hypothetical: it is exactly what the after-queue one-shot clear
        // used to do on every queue completion, because it wrote the file
        // with a bare `std::fs::write`.
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("settings.json");

        let mut settings = distinctive_settings();
        write_settings_to_path(&path, &settings).expect("first write");

        settings.sidebar_collapsed = true;
        write_settings_to_path(&path, &settings).expect("second write");

        // Two separate claims, and both matter. `verify_settings_checksum`
        // on its own is not enough: it is deliberately forgiving of a
        // MISSING companion file (older settings files predate the
        // checksum), so a write that never wrote one at all would still
        // pass it. Check the file is really there first.
        let companion = path.with_extension("json.sha256");
        assert!(
            companion.exists(),
            "the .sha256 companion file must exist after a write"
        );

        let contents = std::fs::read_to_string(&path).expect("read back");
        assert!(
            verify_settings_checksum(&path, &contents),
            "the checksum companion must be rewritten alongside the settings"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_narrow_write_leaves_the_settings_file_private_to_its_owner() {
        // The settings file can hold credentials, so only the account that
        // owns it should be able to read it. Mode 0600 means "the owner may
        // read and write, nobody else may do anything".
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("settings.json");

        write_settings_to_path(&path, &distinctive_settings()).expect("write");

        let mode = std::fs::metadata(&path)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(
            mode & 0o777,
            0o600,
            "settings.json must be readable and writable by its owner only"
        );
    }

    #[test]
    fn a_single_field_write_reads_without_startup_side_effects() {
        // `load_settings` is not just a read. On a full release it switches
        // verbose activity logging back OFF, records the version just seen,
        // rewrites GAMDL's config file, and sets a global logging flag.
        // Those are all correct things to do when the app starts, and all
        // wrong things to do when somebody collapses the sidebar.
        //
        // This was real, not hypothetical: the first version of
        // `update_settings_field` read through `load_settings`, so a person
        // running with verbose logging switched on would have had it
        // switched off AND SAVED simply by collapsing the sidebar. A code
        // review caught it before it shipped. The whole promise of the
        // narrow write — "this changes the one field you named and nothing
        // else" — was broken by the read, not by the write.
        //
        // WHY THIS TEST LOOKS LIKE THIS. `update_settings_field` needs a
        // running Tauri app to work out where the settings file lives, so a
        // unit test cannot call it. What a unit test CAN do is check the
        // one thing that actually went wrong: which reader it uses. The
        // source is embedded at compile time, so this cannot drift away
        // from the file it is describing.
        let source = include_str!("config_service.rs");

        // Both one-field writers: the plain one, and the one that also
        // changes the running app's copy (added for the after-queue race).
        // Each is found by its exact name -- the second's name begins with
        // the first's, so a plain prefix search used to find the wrong one.
        for (name, plain_read) in [
            (
                "pub fn update_settings_field<",
                "read_settings_from_disk(app)?",
            ),
            (
                "pub fn update_settings_field_and_memory<",
                "read_settings_from_disk(app).map(",
            ),
            (
                "pub fn set_after_queue_once(",
                "read_settings_from_disk(app)?",
            ),
        ] {
            let start = source
                .find(name)
                .unwrap_or_else(|| panic!("{name} should exist"));
            // Everything up to the next top-level `pub fn` is its body.
            let rest = &source[start + 10..];
            let end = rest
                .find("\npub fn ")
                .map(|i| start + 10 + i)
                .unwrap_or(source.len());
            let body = &source[start..end];

            assert!(
                body.contains(plain_read),
                "{name} must read through read_settings_from_disk, which is the \
                 plain read with no startup side effects"
            );
            assert!(
                !body.contains("load_settings(app)"),
                "{name} must NOT read through load_settings: that call also \
                 switches verbose logging off, records the version and rewrites \
                 GAMDL's config file, so a one-field write would quietly change \
                 other things too"
            );
        }
    }

    /// Every GENERAL settings writer must keep the running app's one-off
    /// after-queue action rather than the file's. When one did not, a
    /// used-up "shut down after the queue" came back after an unrelated
    /// write (stand-in review, 24 Sept 2026). Checked by reading the source,
    /// for the same reason as the test above: these need a running app.
    #[test]
    fn every_general_writer_keeps_the_running_one_off() {
        let source = include_str!("config_service.rs");
        for name in ["pub fn save_settings(", "pub fn update_settings_field<"] {
            let start = source
                .find(name)
                .unwrap_or_else(|| panic!("{name} should exist"));
            let rest = &source[start + 10..];
            let end = rest
                .find("\npub fn ")
                .map(|i| start + 10 + i)
                .unwrap_or(source.len());
            assert!(
                source[start..end].contains("one_off_in_memory(app)"),
                "{name} must keep the running app's one-off after-queue action"
            );
        }
    }

    #[test]
    fn clearing_a_one_shot_after_queue_action_disturbs_nothing_else() {
        // When the download queue empties, a "just this once" action (shut
        // down the computer, say) has to be cleared so it does not fire
        // again next time. That clear used to write the whole settings
        // object from an in-memory snapshot that could be minutes old, with
        // no checksum — so it could quietly put stale values back over
        // anything changed while the queue was running.
        //
        // It now goes through the same narrow path as everything else. This
        // test pins down what that path must guarantee.
        use crate::models::settings::AfterQueueAction;

        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("settings.json");

        let mut before = distinctive_settings();
        before.after_queue_once = Some(AfterQueueAction::ShutdownComputer);
        write_settings_to_path(&path, &before).expect("first write");

        // Re-read from disk, clear only the one-shot, write back.
        let contents = std::fs::read_to_string(&path).expect("read back");
        let mut after: AppSettings = serde_json::from_str(&contents).expect("parse");
        after.after_queue_once = None;
        write_settings_to_path(&path, &after).expect("second write");

        let reloaded_json = std::fs::read_to_string(&path).expect("reload");
        let reloaded: AppSettings = serde_json::from_str(&reloaded_json).expect("parse reloaded");

        assert!(
            reloaded.after_queue_once.is_none(),
            "the one-shot must be cleared so it cannot fire twice"
        );
        assert_eq!(
            reloaded.output_path, before.output_path,
            "clearing the one-shot must not touch the output folder"
        );

        let mut normalised = reloaded;
        normalised.after_queue_once = before.after_queue_once;
        assert_eq!(
            serde_json::to_string(&normalised).unwrap(),
            serde_json::to_string(&before).unwrap(),
            "no field other than after_queue_once may differ"
        );
        assert!(
            path.with_extension("json.sha256").exists(),
            "clearing the one-shot must still write the .sha256 companion"
        );
        assert!(
            verify_settings_checksum(&path, &reloaded_json),
            "clearing the one-shot must leave the checksum companion correct, \
             or the next startup wrongly reports the file as edited from outside"
        );
    }
}
