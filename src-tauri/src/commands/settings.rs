// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Settings management IPC commands.
// Handles reading, writing, and validating application settings.
// Settings are stored as JSON in the app data directory and are
// synced to GAMDL's config.ini file for CLI compatibility.
//
// ## Architecture
//
// Application settings are persisted in two formats:
//   1. **settings.json** — The canonical settings file used by this GUI app.
//      Located at `{app_data}/settings.json`. Contains all GUI-specific settings
//      plus GAMDL configuration values.
//   2. **config.ini** — GAMDL's native config file (INI format).
//      When settings are saved, relevant fields are synced to config.ini so the
//      GAMDL CLI subprocess reads the correct configuration.
//
// The settings model (`AppSettings`) is defined in `src-tauri/src/models/settings.rs`
// and includes fields for output path, codec, quality, cookies path, and more.
//
// ## Frontend Mapping (src/lib/tauri-commands.ts)
//
// | Rust Command                   | TypeScript Function              |
// |--------------------------------|----------------------------------|
// | get_settings                   | getSettings()                    |
// | save_settings                  | saveSettings(settings)           |
// | set_sidebar_collapsed          | saveSidebarCollapsed(collapsed)  |
// | has_embedded_acoustid_key      | hasEmbeddedAcoustidKey()         |
// | validate_cookies_file          | validateCookiesFile(path)        |
// | check_cookies_before_download  | checkCookiesBeforeDownload()     |
// | check_internet_before_download | checkInternetBeforeDownload()    |
// | get_default_output_path        | getDefaultOutputPath()           |
// | test_wrapper_connection        | testWrapperConnection(url)       |
//
// This table used to carry a "Line" column pointing into
// `tauri-commands.ts`. Every number in it was wrong by roughly six
// hundred lines — `getSettings` was listed at ~75 and is at 689 — because
// a line number goes stale the moment anything above it changes and
// nothing here ever checked them. The column is gone rather than
// corrected: corrected numbers would simply be wrong again tomorrow, and
// a number that looks precise is trusted more than it deserves. Search
// for the function name instead; that survives edits.
//
// The pairing itself IS checked: `tools/audit-checks/check_ipc_commands.py`
// confirms every `#[tauri::command]` is registered and every frontend
// `invoke('x')` names a real command.
//
// ## References
//
// - Tauri IPC commands: https://v2.tauri.app/develop/calling-rust/
// - Netscape cookie format: https://curl.se/docs/http-cookies.html

// serde::Serialize is required for CookieValidation which is returned to the frontend.
// serde::Deserialize is required for SettingsExportFile which is read from user-provided files.
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
// AppHandle for resolving app data directory paths (settings.json location).
use tauri::AppHandle;

// AppSettings is the Rust struct representing the full application settings.
// It implements both Serialize (for returning to frontend) and Deserialize
// (for accepting from frontend when saving).
use crate::models::settings::AppSettings;
// config_service handles the actual file I/O: reading/writing settings.json
// and syncing to GAMDL's config.ini file.
use crate::services::config_service;
use crate::utils::activity_log::{emit_app_log, emit_verbose_app_log};

/// Result of validating a Netscape-format cookies file.
///
/// Provides detailed information about the cookies found and their validity.
/// This is used by the frontend's cookie file picker to give the user
/// immediate feedback about whether their exported cookies file is usable.
///
/// The Netscape cookie format is a tab-separated text format originally
/// defined by Netscape Navigator and still used by curl, wget, and browser
/// cookie export extensions.
/// See: <https://curl.se/docs/http-cookies.html>
///
/// Implements `Serialize` for Tauri IPC serialization to JSON.
#[derive(Debug, Clone, Serialize)]
pub struct CookieValidation {
    /// Whether the file is a valid Netscape cookie file (has at least one parseable entry)
    pub valid: bool,
    /// Total number of cookie entries found in the file (across all domains)
    pub cookie_count: usize,
    /// Unique domains present in the cookie file (e.g., `["apple.com", "mzstatic.com"]`)
    pub domains: Vec<String>,
    /// Number of cookies specifically for Apple Music domains (apple.com, mzstatic.com).
    /// GAMDL requires Apple Music cookies for authentication.
    pub apple_music_cookies: usize,
    /// Whether any Apple Music cookies have expired (timestamp < now)
    pub expired: bool,
    /// Warning messages for the user, e.g.:
    /// - "Apple Music cookies expire in 3 day(s)"
    /// - "No Apple Music cookies found in file"
    /// - "Some Apple Music cookies have expired"
    pub warnings: Vec<String>,
}

/// Loads and returns the current application settings.
///
/// **Frontend caller:** `getSettings()` in `src/lib/tauri-commands.ts`
///
/// If no settings file exists (first run), returns `AppSettings::default()`
/// which provides sensible defaults (AAC codec, 256kbps, etc.).
/// Settings are loaded from `{app_data}/settings.json`.
///
/// # Arguments
/// * `app` - Tauri `AppHandle` for resolving the settings.json file path.
///
/// # Errors
///
/// Returns `Err(String)` if the settings file cannot be read or parsed.
///
/// # Returns
/// * `Ok(AppSettings)` - The current settings, serialized to JSON for the frontend.
///   The frontend stores these in React state for the settings page.
/// * `Err(String)` - File read or JSON parse error.
#[tauri::command]
pub async fn get_settings(app: AppHandle) -> Result<AppSettings, String> {
    config_service::read_settings_from_disk(&app)
}

/// What will happen when the queue finishes: the one-off action (if any)
/// and the standing one — as the QUEUE will read them.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AfterQueueStatus {
    /// The one-off action, if one is armed.
    pub after_queue_once: Option<crate::models::settings::AfterQueueAction>,
    /// The standing action, used when no one-off is armed.
    pub after_queue_action: crate::models::settings::AfterQueueAction,
}

/// Reports what the queue will actually do when it finishes.
///
/// # Why not just read the settings file
///
/// The Download page used `get_settings` for this when saving a one-off
/// action failed. But the queue acts on the running app's settings cache,
/// not the file; and a missing or damaged file reads as the DEFAULTS. So
/// with a shutdown armed in the cache and the file damaged, the page said
/// "Nothing will happen when the queue finishes" — the dangerous direction
/// (Codex, batch-2 review). This reads the cache when it has been filled.
/// When it has not, the queue would load the file itself on first use, so
/// reading the file then is exactly what the queue will see.
#[tauri::command]
pub async fn get_after_queue_status(app: AppHandle) -> Result<AfterQueueStatus, String> {
    use tauri::Manager as _;
    let settings = match app
        .try_state::<crate::services::settings_cache::SettingsCache>()
        .and_then(|cache| cache.peek())
    {
        Some(cached) => cached,
        None => config_service::read_settings_from_disk(&app)?,
    };
    Ok(AfterQueueStatus {
        after_queue_once: settings.after_queue_once,
        after_queue_action: settings.after_queue_action,
    })
}

/// Hands back the settings a brand-new install would have.
///
/// **Frontend caller:** `getDefaultSettings()` in
/// `src/lib/tauri-commands.ts`, used by the Settings screen's "Reset"
/// button.
///
/// # Why this exists rather than the page keeping its own copy
///
/// The page did keep its own copy, and it had drifted. Three values
/// disagreed with the real ones, and two of those three were exactly
/// the values a settings upgrade step exists to REPAIR — the folder and
/// file name patterns that, without the identifier on the end, let two
/// playlists with the same name overwrite each other's file and two
/// compilations with the same album name pile into one folder (#545,
/// #552). So pressing "Reset" and then "Save" put somebody straight
/// back onto the two patterns known to lose files.
///
/// The page's copy also had no settings version number in it at all, so
/// a reset-then-save wrote version zero and every upgrade step ran again
/// at the next launch. That happened to repair the two patterns — but
/// only after a restart, so anything downloaded in between used the
/// colliding names.
///
/// Two copies of the same list will always drift; the only question is
/// how long before anyone notices. This one went unnoticed long enough
/// for the drift to re-introduce a fixed bug. So there is one copy now,
/// here, and the page asks for it.
/// `tools/audit-checks/check_settings_defaults.py` reports it if the
/// page's placeholder copy drifts from this one again.
///
/// # Errors
///
/// Cannot fail — it builds the defaults in memory and touches no file.
/// It returns a `Result` only because that is the shape every command
/// here has, and a command that cannot fail today may need to later.
#[tauri::command]
pub async fn get_default_settings() -> Result<AppSettings, String> {
    Ok(AppSettings::default())
}

/// Puts back the fields a whole-settings save must never take from the
/// page. Split out of `save_settings` so the rule can be tested without a
/// running app. `previous` is what is on disk now, or `None` if that
/// could not be read.
///
/// `in_memory` is the running app's settings cache. For the one-off
/// after-queue action it is the authority, because it is the one place
/// that always learns the action has been used: the backend clears it in
/// the cache even when writing the file fails. Trusting the file there
/// meant that after a failed clear (a full disk, say), the next Save copied
/// the stale "hibernate" from the file back into the cache — re-arming it
/// (Codex, batch-3 review). The file is used only when there is no cache
/// (tests, or before it has been filled).
fn keep_fields_the_settings_screen_cannot_change(
    settings: &mut AppSettings,
    previous: Option<&AppSettings>,
    in_memory: Option<&AppSettings>,
) {
    // Security: `dev_access_enabled` must only be toggled by the dedicated
    // `activate_dev_access` / `deactivate_dev_access` commands, which
    // validate a passphrase (or clear the keychain sentinel) before
    // persisting that one field via `config_service::update_settings_field`
    // — a path this clamp does NOT intercept. A general settings write (this IPC) must
    // never be able to flip the flag on, regardless of what the incoming
    // payload contains.
    settings.dev_access_enabled = previous.is_some_and(|p| p.dev_access_enabled);

    // `after_queue_once` — "do this once, when the queue finishes": shut
    // down, hibernate, and so on — is never edited on the Settings screen.
    // It is armed and disarmed only by its own one-field write, and the
    // backend clears it after using it. So what is on disk is always the
    // truth, and this whole-settings save keeps it.
    //
    // It used to write the value from the page's memory, which was never
    // told when the backend had used the action up. So: arm "Hibernate",
    // let the queue finish (the machine hibernates, the backend clears it on
    // disk), then change any setting and press Save — and the stale
    // "hibernate" in memory was written back, so the machine hibernated
    // again after the next queue, unasked (stand-in review, 24 Sept 2026 —
    // the #1175 fault in a new place). If the file cannot be read, the
    // action is left disarmed: doing it once too few times is the safe
    // direction for "shut the computer down".
    settings.after_queue_once = match in_memory {
        Some(cache) => cache.after_queue_once,
        None => previous.and_then(|p| p.after_queue_once),
    };

    // `staging_enabled` (#1448) has no control on the Settings screen yet, so
    // Save (or Reset then Save) must not undo what the file says. Remove this
    // line in the change that shows the switch.
    settings.staging_enabled = previous.is_some_and(|p| p.staging_enabled);
}

/// Everything the Settings screen's Save does to the incoming settings
/// inside the settings lock, just before the write: puts back the fields
/// the screen does not own, then decides the metadata language (#1246).
///
/// `on_disk` is the file as it is at that moment, read inside the lock.
/// That matters for the language: `settle_metadata_language_on_save` lets
/// a value that is not a language tag through only if it is EXACTLY the
/// value already stored, and the only stored value that counts is the one
/// the write is about to replace — not a copy read before the lock, which
/// another write (an import, say) could already have changed.
///
/// Returns `Err` to refuse the save; nothing is written then.
fn prepare_screen_save(
    settings: &mut AppSettings,
    on_disk: Option<&AppSettings>,
    in_memory: Option<&AppSettings>,
) -> Result<(), String> {
    keep_fields_the_settings_screen_cannot_change(settings, on_disk, in_memory);
    settings.language =
        settle_metadata_language_on_save(&settings.language, on_disk.map(|p| p.language.as_str()))?;
    Ok(())
}

/// Saves application settings to disk.
///
/// **Frontend caller:** `saveSettings(settings)` in `src/lib/tauri-commands.ts`
///
/// Writes the settings as pretty-printed JSON to `{app_data}/settings.json`.
/// Also syncs relevant settings to GAMDL's `config.ini` file so that
/// the GAMDL CLI subprocess reads the same configuration as the GUI.
///
/// The sync to config.ini is important because GAMDL reads its own config
/// file (not settings.json) when invoked as a subprocess during downloads.
///
/// # Arguments
/// * `app` - Tauri `AppHandle` for resolving file paths.
/// * `settings` - The complete settings object from the frontend.
///   Deserialized from the JSON payload sent by `invoke("save_settings", { settings })`.
///   See: <https://v2.tauri.app/develop/calling-rust/#command-arguments>
///
/// # Errors
///
/// Returns `Err(String)` if settings serialization or file write fails.
///
/// # Returns
/// * `Ok(())` - Settings saved and synced successfully.
/// * `Err(String)` - File write or serialization error.
#[tauri::command]
pub async fn save_settings(app: AppHandle, settings: AppSettings) -> Result<(), String> {
    let mut settings = settings;

    settings.musickit_team_id =
        normalise_musickit_id("MusicKit Team ID", settings.musickit_team_id.take())?;
    settings.musickit_key_id =
        normalise_musickit_id("MusicKit Key ID", settings.musickit_key_id.take())?;

    // Load previous settings for diff logging (best-effort — if this fails,
    // we still save the new settings, just without the verbose diff).
    let previous = config_service::read_settings_from_disk(&app).ok();

    // Restore the fields this screen does not own, decide the metadata
    // language, write, and refresh the in-process cache (#690) — all
    // inside ONE lock. Reading the file for this before taking the lock
    // let a one-off after-queue action the backend had just cleared be
    // written straight back (Codex, batch-3 review). `previous` above is
    // for the change log only.
    //
    // The metadata language decision (#1246) used to be made here, before
    // the lock, against `previous`. The independent review pointed out
    // that `previous` could then be out of date by the time of the write,
    // so it now happens inside `prepare_screen_save`, against the file as
    // it is inside the lock.
    //
    // config_service performs two writes: settings.json, and GAMDL's
    // config.ini derived from it.
    let settings = config_service::save_settings_from_screen(&app, settings, prepare_screen_save)?;

    // Always emit the basic "Settings saved" message
    emit_app_log(&app, "Settings saved");

    // A file that could not be saved because other names of it were not found
    // can be saved now that the folders searched have changed (#1524).
    if let Some(prev) = &previous {
        if prev.save_link_folders != settings.save_link_folders
            || prev.output_path != settings.output_path
        {
            tauri::async_runtime::spawn(crate::utils::tag_save::run_pending_saves(
                app.clone(),
                crate::utils::tag_save::RedoWhen::FoldersChanged,
            ));
        }
    }

    // In verbose mode, emit a diff of what changed
    if let Some(ref prev) = previous {
        let changes = diff_settings(prev, &settings);
        if changes.is_empty() {
            emit_verbose_app_log(&app, "Settings saved (no changes detected)");
        } else {
            for change in &changes {
                emit_verbose_app_log(&app, &format!("Setting changed: {change}"));
            }
        }
    }

    Ok(())
}

/// Decides what the Settings screen's Save stores for the metadata
/// language (#1246, policy LANG-001 and COMPAT-030 —
/// docs/standards/media-language-bcp47-policy.md).
///
/// * A language tag is stored in its standard form: `EN-us` → `en-US`,
///   the retired `iw` → `he`. The list on the Settings screen only offers
///   tags, so this is almost always a no-op; it matters for a value that
///   arrived some other way.
/// * A value that is not a tag, or is over 35 characters, is refused with
///   an error — UNLESS it is exactly the value already on disk. Such a
///   value can only have come from an older version or a hand-edited
///   file, and refusing it would make it impossible to save any OTHER
///   setting until the person noticed and changed this one. The policy
///   says existing data is kept, not rewritten (COMPAT-030), and nothing
///   may be invented in its place (LANG-003), so it is kept exactly as it
///   is and reported once per launch instead (see
///   `report_metadata_language_on_startup`).
///
/// `on_disk` is `None` when the file could not be read; a value that is
/// not a tag is then refused, because there is nothing to show it was
/// already there.
pub(crate) fn settle_metadata_language_on_save(
    new_value: &str,
    on_disk: Option<&str>,
) -> Result<String, String> {
    match crate::utils::language::standard_tag_for_storage(new_value) {
        Ok(standard) => Ok(standard),
        Err(_) if on_disk == Some(new_value) => Ok(new_value.to_string()),
        Err(problem) => Err(format!(
            "The metadata language {new_value:?} {} — choose one from the list.",
            problem.describe()
        )),
    }
}

/// The most bytes an imported `language` or `ui_language` value is even
/// looked at before it is refused outright, with no attempt to read it as
/// a tag at all.
///
/// A language tag this machine can actually store is at most
/// [`crate::utils::language::MAX_TAG_LEN`] (35) characters, and no
/// operating-system locale name comes anywhere close either — nothing
/// genuine is ever within an order of magnitude of this limit, so it
/// costs nothing to be generous here rather than exact.
const MAX_IMPORTED_LANGUAGE_LEN: usize = 256;

/// What became of one imported `language` or `ui_language` value — the
/// ONE place this decision is made, shared by both
/// `settle_imported_metadata_language` and `settle_imported_ui_language`,
/// so there is exactly one length check and one "not a tag" check to lose.
///
/// (Independent review, round 5 of #1244: round 4 believed it had proven
/// the length check with a test, but that test's 300-letter fixture is
/// refused by `standard_tag_for_storage`'s OWN 35-character limit whether
/// or not the 256-byte guard runs — so the guard could be deleted and every
/// test still passed. Returning the REASON, and testing that, is what makes
/// the two refusals tell apart.)
#[derive(Debug, PartialEq)]
enum ImportedLanguageVerdict {
    /// Refused before being read as a tag at all: over
    /// [`MAX_IMPORTED_LANGUAGE_LEN`] bytes.
    TooLongToRead,
    /// Read as a tag and refused for this reason.
    NotATag(crate::utils::language::TagProblem),
    /// Read as a tag and accepted, in its standard form.
    Accepted(String),
}

/// Decides what to do with a raw imported language value. No side effect
/// (no log, no write), so it can be tested directly at exact byte lengths.
fn decide_imported_language(raw: &str) -> ImportedLanguageVerdict {
    if raw.len() > MAX_IMPORTED_LANGUAGE_LEN {
        return ImportedLanguageVerdict::TooLongToRead;
    }
    match crate::utils::language::standard_tag_for_storage(raw) {
        Ok(standard) => ImportedLanguageVerdict::Accepted(standard),
        Err(problem) => ImportedLanguageVerdict::NotATag(problem),
    }
}

/// The text logged when an imported language is refused: built ONLY from
/// the field's plain name, the byte LENGTH of the refused value, the
/// reason, and this machine's value being kept — never from any part of the
/// refused value itself (a settings file may be adversarial; round 4 raised
/// this, round 5 found no test had checked it and made it its own function
/// so one could).
fn refusal_log_line(field: &str, byte_len: usize, reason: &str, current_value: &str) -> String {
    format!(
        "Imported {field} language is a {byte_len}-byte value — {reason} — keeping this machine's {current_value:?}"
    )
}

/// Keeps an imported metadata language only if it is a real language tag
/// (#1246). Called from `preserve_local_only_settings`, which both import
/// routes (settings file and profile bundle) go through.
///
/// The language is an ordinary preference that SHOULD travel between a
/// person's machines, so a valid value is kept — in its standard form.
/// But a settings file is something a person may have been sent, so a
/// value that is not a language tag, or is over 35 characters, is
/// refused and this machine's current value kept: the same pattern as the
/// other checked fields here. (The value is handed to the download tool,
/// and written into its configuration file; a refused value never gets
/// that far.)
///
/// This replaced cutting the value to 20 bytes, which could stop a valid
/// tag in the middle of a part (`zh-Hant-TW-u-ca-gregory` became
/// `zh-Hant-TW-u-ca-greg`), and which let a value that was never a tag
/// through untouched.
///
/// A value over [`MAX_IMPORTED_LANGUAGE_LEN`] bytes is refused BEFORE it
/// is handed to the tag parser at all, rather than being read as a tag
/// (and, on refusal, logged in full) whatever its length — see
/// [`decide_imported_language`] and [`refusal_log_line`] (round 4 of #1244;
/// split out and tested directly in round 5).
fn settle_imported_metadata_language(imported: &mut AppSettings, current: &AppSettings) {
    let reason = match decide_imported_language(&imported.language) {
        ImportedLanguageVerdict::Accepted(standard) => {
            imported.language = standard;
            return;
        }
        ImportedLanguageVerdict::TooLongToRead => {
            "far too long to be a real language tag — refused before being read as one"
        }
        ImportedLanguageVerdict::NotATag(problem) => problem.describe(),
    };
    log::warn!(
        "{}",
        refusal_log_line(
            "metadata",
            imported.language.len(),
            reason,
            &current.language
        )
    );
    imported.language = current.language.clone();
}

/// Keeps an imported interface language only if it is empty (meaning
/// "follow the system") or a real language tag (independent review round
/// 3 of #1244). Called from `preserve_local_only_settings`, right beside
/// `settle_imported_metadata_language` above and for the same reason:
/// refusing a bad value needs this machine's current value to fall back
/// to, which `sanitize_imported_settings` below cannot do because it is
/// never given one.
///
/// `ui_language` differs from the metadata language in one respect: an
/// EMPTY value here is not a mistake, it is the "Auto (System)" choice
/// (see `LOCALES` in `src/lib/i18n.ts`) — so it is always kept, never
/// refused and never replaced with this machine's value.
///
/// This replaces cutting the value to 20 bytes and stripping line breaks
/// in `sanitize_imported_settings`, which had the same two faults
/// described on `settle_imported_metadata_language` above for the
/// metadata language: a fixed byte cut could stop a valid tag in the
/// middle of a part, and a value that was never a tag passed straight
/// through untouched — the exact fault this work already fixed for the
/// metadata language, left standing here until this review round.
///
/// A value over [`MAX_IMPORTED_LANGUAGE_LEN`] bytes is refused BEFORE it
/// is handed to the tag parser, the same as `settle_imported_metadata_language`
/// just above and for the same reason (independent review, round 4 of
/// #1244) — this check runs only once the empty-value case has already
/// returned, since an empty value is never too long to matter.
fn settle_imported_ui_language(imported: &mut AppSettings, current: &AppSettings) {
    if imported.ui_language.is_empty() {
        return;
    }
    let reason = match decide_imported_language(&imported.ui_language) {
        ImportedLanguageVerdict::Accepted(standard) => {
            imported.ui_language = standard;
            return;
        }
        ImportedLanguageVerdict::TooLongToRead => {
            "far too long to be a real language tag — refused before being read as one"
        }
        ImportedLanguageVerdict::NotATag(problem) => problem.describe(),
    };
    log::warn!(
        "{}",
        refusal_log_line(
            "interface",
            imported.ui_language.len(),
            reason,
            &current.ui_language
        )
    );
    imported.ui_language = current.ui_language.clone();
}

/// Reports, once per launch, a metadata language setting that is not a
/// language tag (#1246). It is NOT changed: the policy keeps existing data
/// (COMPAT-030) and forbids inventing a replacement (LANG-003), and the
/// value is still handed to the download tool exactly as before. The
/// report is how the person finds out, so they can pick a language from
/// the list in Settings > General.
///
/// Called from the one-off startup task in `lib.rs`, three seconds after
/// launch, when the activity log is listening — `load_settings_at_startup`
/// itself runs several times during startup, so reporting there would
/// repeat.
pub fn report_metadata_language_on_startup(app: &AppHandle, language: &str) {
    if crate::utils::language::is_language_tag(language) {
        return;
    }
    let message = format!(
        "Metadata language setting {language:?} is not a language tag. It has been left as \
         it is; choose a language in Settings > General to replace it."
    );
    log::warn!("{message}");
    emit_app_log(app, &message);
}

/// Remembers whether the sidebar is collapsed.
///
/// **Frontend caller:** `saveSidebarCollapsed(collapsed)` in
/// `src/lib/tauri-commands.ts`.
///
/// The sidebar's collapse button sits on every screen, including the
/// Settings screen while it has edits nobody has pressed "Save Changes"
/// on yet. So this deliberately does NOT accept a settings object from
/// the frontend. It takes one boolean and changes one field on disk, and
/// there is no parameter anything else could ride along in. Two earlier
/// attempts at remembering this preference did send the whole settings
/// object, committed the person's half-finished edits by accident, and
/// were both backed out — see #1175.
///
/// It also deliberately does not write "Settings saved" to the activity
/// log. Clicking an arrow to make the sidebar narrower is not a settings
/// change anyone wants a log line about, and one line per click would
/// bury the real ones.
///
/// # Errors
///
/// Returns `Err(String)` if the settings file cannot be read or written.
#[tauri::command]
pub async fn set_sidebar_collapsed(app: AppHandle, collapsed: bool) -> Result<(), String> {
    config_service::update_settings_field(&app, |s| s.sidebar_collapsed = collapsed)?;
    Ok(())
}

/// Settings whose values are never written into the activity log. A
/// change to one of them is recorded as "updated" or "cleared", without
/// the value.
///
/// Matched by name at ANY depth, not only at the top level, because the
/// per-service settings (`service_settings`) hold their own copies of
/// several of these — the Apple Music, Spotify and YouTube cookies files
/// and the Apple Music MusicKit identifiers.
///
/// **Why this list matters.** When verbose logging is on, every Save
/// writes one line per changed setting to the activity log, and that log
/// is kept on disk. A setting missing from here has its old and new
/// values written out in full.
///
/// `wrapper_url` was missing until 27 Sept 2026 (#1215, finding 3). It is
/// the wrapper-v2 address, and it can carry a sign-in token in its query
/// string or as a name and password in front of the host — the same kind
/// of value as the three wrapper-v1 addresses that were already listed.
///
/// `wvd_path` (Spotify) and `prd_path` are listed for the same reason
/// `cookies_path` always has been: each names a file that is itself a
/// credential — a device file with a private key inside. The path is not
/// the secret, but it says where the secret is kept, and nothing is lost
/// by leaving it out of a log line.
///
/// **What this cannot do.** It matches names, so a NEW setting that holds
/// an address or a key is written out in full until somebody adds it
/// here. Nothing checks for that automatically.
const REDACTED_FIELDS: &[&str] = &[
    "cookies_path",
    "wrapper_account_url",
    "wrapper_m3u8_ip",
    "wrapper_decrypt_ip",
    "wrapper_url",
    "musickit_team_id",
    "musickit_key_id",
    "acoustid_api_key",
    "odesli_api_key",
    "wvd_path",
    "prd_path",
];

/// Compare two `AppSettings` structs and return a list of human-readable change descriptions.
///
/// Serializes both to `serde_json::Value` maps and compares them key by
/// key. Settings in [`REDACTED_FIELDS`] are recorded as changed without
/// their values.
///
/// Nested groups of settings (the per-service settings, duplicate
/// detection) are compared one setting at a time, and named with dots,
/// for example `service_settings.spotify.cookies_path`. This used to print
/// a whole group whenever anything inside it changed — so changing one
/// harmless Spotify option wrote that service's cookies path, and the
/// Apple Music MusicKit identifiers beside it, into the log, even though
/// the same settings at the top level were hidden. Found while fixing
/// finding 3 of #1215.
fn diff_settings(old: &AppSettings, new: &AppSettings) -> Vec<String> {
    let Ok(old_val) = serde_json::to_value(old) else {
        return vec![];
    };
    let Ok(new_val) = serde_json::to_value(new) else {
        return vec![];
    };

    let (Some(old_map), Some(new_map)) = (old_val.as_object(), new_val.as_object()) else {
        return vec![];
    };

    let mut changes = Vec::new();
    diff_setting_maps("", Some(old_map), new_map, &mut changes);
    changes
}

/// Adds one line to `changes` for every setting that differs between
/// `old_map` and `new_map`, going inside nested groups. `prefix` is the
/// dotted name of the group being compared (empty at the top level).
/// `old_map` is `None` when the whole group is new.
fn diff_setting_maps(
    prefix: &str,
    old_map: Option<&serde_json::Map<String, serde_json::Value>>,
    new_map: &serde_json::Map<String, serde_json::Value>,
    changes: &mut Vec<String>,
) {
    for (key, new_v) in new_map {
        let old_v = old_map.and_then(|m| m.get(key));
        if old_v == Some(new_v) {
            continue;
        }
        let name = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        if REDACTED_FIELDS.contains(&key.as_str()) {
            // Show that it changed but not the actual value
            let status = if new_v.is_null() || (new_v.is_string() && new_v.as_str() == Some("")) {
                "cleared"
            } else {
                "updated"
            };
            changes.push(format!("{name} → [{status}]"));
        } else if let Some(new_group) = new_v.as_object() {
            // A group of settings: compare inside it, so the names above
            // are hidden wherever they sit. An old value that is not a
            // group (it cannot be, for settings read through the same
            // type) is treated as a new group.
            diff_setting_maps(&name, old_v.and_then(|v| v.as_object()), new_group, changes);
        } else {
            // Format the value compactly
            let fmt = |v: &serde_json::Value| -> String {
                match v {
                    serde_json::Value::String(s) => s.clone(),
                    serde_json::Value::Bool(b) => b.to_string(),
                    serde_json::Value::Number(n) => n.to_string(),
                    serde_json::Value::Null => "null".to_string(),
                    serde_json::Value::Array(a) => {
                        let items: Vec<String> = a
                            .iter()
                            .map(|i| i.as_str().map_or_else(|| i.to_string(), str::to_string))
                            .collect();
                        format!("[{}]", items.join(", "))
                    }
                    other => other.to_string(),
                }
            };
            let old_str = old_v.map_or("(none)".to_string(), fmt);
            let new_str = fmt(new_v);
            changes.push(format!("{name}: {old_str} → {new_str}"));
        }
    }
}

/// Checks whether a built-in AcoustID API key was embedded at compile time.
///
/// **Frontend caller:** `hasEmbeddedAcoustidKey()` in `src/lib/tauri-commands.ts`
///
/// Release builds include the key via the `ACOUSTID_API_KEY` environment
/// variable (set from a GitHub Actions secret). Local dev builds typically
/// do not have this set, so this returns `false`.
///
/// The frontend uses this to adjust the AcoustID settings UI: when a
/// built-in key exists, the API key input is shown as optional (override)
/// rather than required.
#[tauri::command]
pub fn has_embedded_acoustid_key() -> bool {
    crate::services::acoustid_service::resolve_api_key("").is_some()
}

/// Validates a Netscape-format cookies file.
///
/// **Frontend caller:** `validateCookiesFile(path)` in `src/lib/tauri-commands.ts`
///
/// Parses the file to check:
/// - Whether it's a valid Netscape cookie format (has parseable entries)
/// - How many cookies it contains (across all domains)
/// - Whether Apple Music-specific cookies are present (required for GAMDL)
/// - Whether any Apple Music cookies have expired
/// - Whether cookies are about to expire (within 7 days)
///
/// This command does NOT require the `AppHandle` because it only reads the
/// file at the user-provided path — no app state or data directory needed.
///
/// # Arguments
/// * `path` - Absolute path to the cookies.txt file to validate.
///   Provided by the frontend's file picker dialog.
///
/// # Errors
///
/// Returns `Err(String)` if the cookies file cannot be read (not found,
/// permission denied, etc.).
///
/// # Returns
/// * `Ok(CookieValidation)` - Detailed validation result with counts and warnings.
/// * `Err(String)` - File read error (file not found, permission denied, etc.).
///
/// # Netscape Cookie Format
/// Each cookie line is tab-separated with 7 fields:
/// `domain \t subdomains \t path \t secure \t expiry \t name \t value`
/// Lines starting with `#` are comments. Empty lines are skipped.
/// See: <https://curl.se/docs/http-cookies.html>
#[tauri::command]
pub async fn validate_cookies_file(path: String) -> Result<CookieValidation, String> {
    // Delegate to the shared health check service for cookie parsing.
    // The parsing logic (Netscape format, expiry checks, Apple domain filtering)
    // is reused by both this command and the pre-flight health checks in
    // download_queue.rs. See health_check_service::parse_cookies_file() for details.
    crate::services::health_check_service::parse_cookies_file(&path)
}

/// Result of checking cookie readiness before queuing a download.
///
/// Returned by `check_cookies_before_download()`. When `ready` is `false`,
/// the frontend should block the download and display `message` to the user.
#[derive(Serialize)]
pub struct CookieCheckResult {
    /// Whether cookies are valid and ready for downloading
    pub ready: bool,
    /// Human-readable explanation when `ready` is `false` (e.g., "Cookies expired")
    pub message: Option<String>,
}

/// Checks whether cookies are valid and ready for an Apple Music download.
///
/// **Frontend caller:** `checkCookiesBeforeDownload()` in `src/lib/tauri-commands.ts`
///
/// Called by the download form before queuing a download. This catches
/// expired or missing cookies at submission time — before GAMDL is invoked —
/// so the user gets immediate feedback instead of a delayed failure.
///
/// Wrapper users bypass this check (the wrapper handles authentication).
///
/// Reuses `health_check_service::parse_cookies_file()` for the actual
/// cookie parsing and expiry detection.
#[tauri::command]
pub fn check_cookies_before_download(app: AppHandle) -> Result<CookieCheckResult, String> {
    let settings =
        crate::services::config_service::read_settings_from_disk(&app).unwrap_or_default();

    // Wrapper users don't need cookies — the wrapper handles authentication
    if settings.use_wrapper {
        return Ok(CookieCheckResult {
            ready: true,
            message: None,
        });
    }

    // No cookies file configured at all
    let Some(ref path) = settings.cookies_path else {
        return Ok(CookieCheckResult {
            ready: false,
            message: Some(
                "No cookies file configured. Go to Settings \u{203A} Cookies to import your Apple Music cookies.".to_string(),
            ),
        });
    };

    // Validate the cookies file contents
    match crate::services::health_check_service::parse_cookies_file(path) {
        Ok(v) if !v.valid || v.apple_music_cookies == 0 => Ok(CookieCheckResult {
            ready: false,
            message: Some(
                "Cookies file contains no Apple Music cookies. Re-import in Settings \u{203A} Cookies.".to_string(),
            ),
        }),
        Ok(v) if v.expired => Ok(CookieCheckResult {
            ready: false,
            message: Some(
                "Apple Music cookies have expired. Re-import fresh cookies in Settings \u{203A} Cookies.".to_string(),
            ),
        }),
        Ok(_) => Ok(CookieCheckResult {
            ready: true,
            message: None,
        }),
        Err(e) => Ok(CookieCheckResult {
            ready: false,
            message: Some(format!("Cannot read cookies file: {e}")),
        }),
    }
}

/// Checks whether the internet (and target service) is reachable before
/// queuing a download.
///
/// **Frontend caller:** `checkInternetBeforeDownload(urls?)` in `src/lib/tauri-commands.ts`
///
/// Called by the download form before the cookie check. Reuses the existing
/// `check_internet_connectivity()` health check (Tier 1: provider-neutral
/// general connectivity; Tier 2: the API of the download service detected
/// from `urls`). Returns the same `CookieCheckResult` shape so the frontend
/// can handle it with the same pattern.
///
/// `urls` is the batch of URLs about to be queued (A1) — the first URL that
/// resolves to a known [`crate::models::media_service::MediaServiceId`]
/// picks the Tier 2 probe (e.g. Spotify URLs probe Spotify's API instead of
/// Apple Music's). `None`/empty/all-unrecognised falls back to the Apple
/// Music probe, matching this command's pre-A1 behaviour exactly.
///
/// If the check fails, the frontend shows an amber warning and blocks the
/// download. This prevents queuing downloads that will immediately fail
/// due to no internet, and avoids generating unhelpful error reports.
#[tauri::command]
pub async fn check_internet_before_download(
    urls: Option<Vec<String>>,
) -> Result<CookieCheckResult, String> {
    let service = urls
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .find_map(|url| crate::models::media_service::MediaServiceId::from_url(url));

    match crate::services::health_check_service::check_internet_connectivity(service).await {
        None => Ok(CookieCheckResult {
            ready: true,
            message: None,
        }),
        Some(warning) => Ok(CookieCheckResult {
            ready: false,
            message: Some(warning.message),
        }),
    }
}

/// Checks that the output directory is writable before queuing a download.
///
/// **Frontend caller:** `checkOutputPathBeforeDownload()` in `src/lib/tauri-commands.ts`
///
/// Resolves the output path from current settings (using the default if empty)
/// and probes writability. Catches disconnected cloud mounts, full disks, and
/// permission issues before the download is queued.
///
/// Unlike the queue pre-flight check (which is non-blocking), this is called
/// from `DownloadForm.tsx` and is **blocking** — the download won't be queued
/// if the output path is inaccessible.
///
/// Reuses the `CookieCheckResult` shape for frontend consistency.
#[tauri::command]
pub async fn check_output_path_before_download(
    app: tauri::AppHandle,
) -> Result<CookieCheckResult, String> {
    let settings = crate::services::config_service::read_settings_from_disk(&app)?;
    let resolved_path = if settings.output_path.is_empty() {
        crate::services::config_service::get_default_output_path()?
    } else {
        settings.output_path.clone()
    };
    match crate::services::health_check_service::check_output_path(&resolved_path).await {
        None => Ok(CookieCheckResult {
            ready: true,
            message: None,
        }),
        Some(warning) => Ok(CookieCheckResult {
            ready: false,
            message: Some(warning.message),
        }),
    }
}

/// Returns the default output path for downloaded music.
///
/// **Frontend caller:** `getDefaultOutputPath()` in `src/lib/tauri-commands.ts`
///
/// Uses the platform-appropriate music directory as the base, with an
/// "Apple Music" subdirectory:
/// - macOS: `~/Music/Apple Music/`
/// - Windows: `~\Music\Apple Music\`
/// - Linux: `~/Music/Apple Music/`
///
/// This is a synchronous command (no `async`) because it only resolves
/// paths using environment variables — no I/O or network access needed.
/// Note: Tauri allows both sync and async command handlers.
/// See: <https://v2.tauri.app/develop/calling-rust/#async-commands>
///
/// # Errors
///
/// Returns `Err(String)` if the user's home or music directory cannot be determined.
///
/// # Returns
/// * `Ok(String)` - The absolute path to the default music output directory.
/// * `Err(String)` - If the user's home/music directory cannot be determined.
#[tauri::command]
pub fn get_default_output_path() -> Result<String, String> {
    config_service::get_default_output_path()
}

/// Result of testing connectivity to the wrapper service.
///
/// Returned by `test_wrapper_connection()`. The command always returns
/// `Ok(WrapperTestResult)` for both reachable and unreachable hosts —
/// it only returns `Err` for invalid URL format or client build failure.
///
/// Any HTTP response (even 404/500) counts as "reachable". Whether what
/// answered suits the installed GAMDL is said separately, in
/// `compatibility` (#1468).
#[derive(Debug, Clone, Serialize)]
pub struct WrapperTestResult {
    /// Whether the wrapper service responded at all
    pub reachable: bool,
    /// HTTP status code if a response was received
    pub status_code: Option<u16>,
    /// Round-trip time in milliseconds
    pub response_time_ms: Option<u64>,
    /// Human-readable error message if connection failed
    pub error: Option<String>,
    /// Whether the wrapper that answered suits the installed GAMDL;
    /// `None` when nothing answered.
    pub compatibility: Option<WrapperVerdict>,
    /// Why it does not suit, or why that could not be told.
    pub compatibility_message: Option<String>,
}

/// The verdict on a wrapper that answered Test Connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WrapperVerdict {
    Compatible,
    Incompatible,
    Unchecked,
}

/// The wrapper address as it may be shown on screen: built from the PARSED
/// address with any user name, password, query and fragment removed.
///
/// Built from the parsed address, not the text as typed, because the
/// parser forgives typing slips that a text-based cleaner does not:
/// `http:/someone:hunter2@127.0.0.1:1/` (one slash) parses as the full
/// address with a password, yet a cleaner looking for `://` finds nothing
/// to remove. What the connection uses is what gets cleaned (#1445).
fn address_for_message(parsed: &url::Url) -> String {
    let mut shown = parsed.clone();
    let _ = shown.set_username("");
    let _ = shown.set_password(None);
    shown.set_query(None);
    shown.set_fragment(None);
    shown.to_string()
}

/// Tests connectivity to the configured wrapper service URL.
///
/// **Frontend caller:** `testWrapperConnection(url)` in `src/lib/tauri-commands.ts`
///
/// Makes an HTTP GET request to the provided wrapper URL with a short
/// timeout (5 seconds). Returns a structured result indicating whether the
/// connection succeeded, the HTTP status code (if any), and the response
/// time in milliseconds.
///
/// This does NOT validate that the wrapper is functioning correctly for
/// authentication — it only verifies network reachability and that
/// something is listening on the specified address/port.
///
/// # Arguments
/// * `url` - The wrapper address in use: the account URL on the older wrapper
///   (e.g., `"http://192.168.3.179:30020"`) or the single wrapper URL on the
///   newer one (GAMDL 3.6+, e.g., `"http://127.0.0.1"`). The page picks which.
///
/// # Returns
/// * `Ok(WrapperTestResult)` - Connection test completed (may indicate failure via `reachable: false`)
/// * `Err(String)` - Invalid URL or unexpected error
#[tauri::command]
pub async fn test_wrapper_connection(url: String) -> Result<WrapperTestResult, String> {
    let gamdl = crate::services::gamdl_capabilities::detected_version();
    test_wrapper_connection_for(url, gamdl.as_deref()).await
}

/// [`test_wrapper_connection`] for a stated GAMDL version, so that tests do
/// not depend on which GAMDL has been detected.
pub(crate) async fn test_wrapper_connection_for(
    url: String,
    gamdl_version: Option<&str>,
) -> Result<WrapperTestResult, String> {
    // Basic URL validation before attempting the request
    let parsed = url::Url::parse(&url).map_err(|e| format!("Invalid URL: {e}"))?;

    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err("URL must use http:// or https:// scheme".to_string());
    }

    // The address has to be on this machine or this network.
    //
    // This command takes an address from the page and has the BACKEND
    // fetch it. That matters more than it looks: the page is held to a
    // list of addresses it may contact, and a request made out here is
    // not. So a page running something it should not could use this to
    // find out what answers on the local network — a printer, a router,
    // a database on the same machine — one address at a time, learning
    // from the status and the timing.
    //
    // A full review of the codebase found it, and found the sign-in
    // command beside it already refusing exactly this, for the same
    // wrapper, with the reasoning written out. Another rule that guarded
    // one door. The same check now guards both.
    //
    // Nothing is lost: this button exists to test a wrapper, and a
    // wrapper is something you run on your own machine or your own
    // network.
    if !crate::commands::wrapper::wrapper_host_is_local_or_private(&url).await {
        return Err(format!(
            "MeedyaDL will only test an address on this computer or this network ({} is \
             neither). A wrapper runs locally, so set one in Settings > Advanced > Wrapper.",
            // The address can carry a sign-in token or a name and password,
            // and this message is shown on screen, so both are removed.
            address_for_message(&parsed)
        ));
    }

    // Built here rather than through the shared helper, for one reason:
    // **this client must not follow redirects.**
    //
    // The check above only looks at the address that was typed. By
    // default the HTTP client follows a redirect wherever it points — so
    // something listening on a local address could answer "go and fetch
    // this instead" and name any address on the internet, and the
    // backend would go. The check would have passed and the request it
    // was guarding would still have gone somewhere else. An independent
    // reviewer found that; it is the same shape as the fault this guard
    // was added for, one step further along.
    //
    // Nothing is lost by refusing: a wrapper answers on the address you
    // gave it. A redirect is not something a working wrapper does, so
    // seeing one is itself a useful answer.
    //
    // **Honest limit, not fixed here.** The name is looked up once to
    // check it, and looked up again by the client when it connects. A
    // name that answers differently between those two moments could pass
    // the check and then connect elsewhere. Closing that properly means
    // connecting to the exact address that was checked, which this
    // client cannot be told to do without more machinery than a
    // connection test is worth. It is written down rather than left for
    // somebody to assume is covered.
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {e}"))?;

    let start = std::time::Instant::now();
    match client.get(&url).send().await {
        Ok(response) => {
            let elapsed_ms = start.elapsed().as_millis() as u64;
            // Something answered. Now ask whether it is a wrapper the
            // installed GAMDL works with. The base is the parsed address,
            // the same one the local-network check above was made on.
            use crate::services::health_check_service::{judge_wrapper_fit, WrapperFit};
            let fit = judge_wrapper_fit(
                parsed.as_str().trim_end_matches('/'),
                &address_for_message(&parsed),
                gamdl_version,
            )
            .await;
            let (verdict, message) = match fit {
                WrapperFit::Suits => (WrapperVerdict::Compatible, None),
                WrapperFit::DoesNotSuit(why) => (WrapperVerdict::Incompatible, Some(why)),
                WrapperFit::Unchecked(why) => (WrapperVerdict::Unchecked, Some(why)),
            };
            Ok(WrapperTestResult {
                reachable: true,
                status_code: Some(response.status().as_u16()),
                response_time_ms: Some(elapsed_ms),
                error: None,
                compatibility: Some(verdict),
                compatibility_message: message,
            })
        }
        Err(e) => {
            let elapsed_ms = start.elapsed().as_millis() as u64;
            let error_msg = if e.is_timeout() {
                "Connection timed out (5s)".to_string()
            } else if e.is_connect() {
                // Shown on screen: the address is cleaned of any token or
                // password first.
                format!(
                    "Connection refused — is the wrapper running at {}?",
                    address_for_message(&parsed)
                )
            } else {
                // The web library repeats the whole address in its own
                // error text, so it is cleaned rather than used as it is.
                crate::services::health_check_service::http_error_for_message(e)
            };
            Ok(WrapperTestResult {
                reachable: false,
                status_code: None,
                response_time_ms: Some(elapsed_ms),
                error: Some(error_msg),
                compatibility: None,
                compatibility_message: None,
            })
        }
    }
}

// ============================================================
// Settings Export/Import
// ============================================================

/// Wrapper struct for the settings export file format.
///
/// Contains a schema version, app identifier, timestamp, and the
/// actual settings data. Sensitive fields (cookies path, wrapper URL,
/// MusicKit credentials, the song.link key) are cleared before export
/// to prevent accidental credential sharing.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SettingsExportFile {
    /// Schema version for forward compatibility. Currently `1`.
    version: u32,
    /// Application identifier. Must be `"MeedyaDL"` for import validation.
    app: String,
    /// ISO 8601 timestamp of when the export was created.
    exported_at: String,
    /// The actual settings data (with sensitive fields cleared).
    settings: AppSettings,
}

/// Clears sensitive fields from an `AppSettings` clone before export.
///
/// This prevents accidental credential leakage when sharing settings
/// files. The cleared fields are device-specific (cookie paths) or
/// contain authentication secrets (wrapper URL, MusicKit credentials).
///
/// **Until 27 Sept 2026 this missed two things** (#1215, finding 3):
/// - `wrapper_url`, the wrapper-v2 address, which can carry a sign-in
///   token in its query string or a name and password before the host.
///   Only the older wrapper-v1 `wrapper_account_url` was cleared, although
///   the comments here and on `export_settings` said "wrapper URL".
/// - everything inside the per-service settings: the Apple Music, Spotify
///   and YouTube cookies files, the Apple Music MusicKit identifiers, and
///   Spotify's device file (`wvd_path`) and program file
///   (`spotify_dll_path`). The same settings at the top level were cleared.
///   `prd_path` (the PlayReady device file) is cleared for the same reason.
///
/// **Three lists do this job in different places**, and a setting added to
/// one has more than once been missed in the others: this one (a settings
/// export), `REDACTED_FIELDS` above (the settings-change activity log),
/// and `redact_credential_fields` in `services/diagnostic_bundle.rs` (the
/// diagnostic and profile bundles, which matches by name at any depth). A
/// new credential-bearing setting belongs in all three.
fn clear_sensitive_fields(settings: &mut AppSettings) {
    settings.cookies_path = None;
    settings.wrapper_account_url = String::new();
    settings.wrapper_url = String::new();
    settings.musickit_team_id = None;
    settings.musickit_key_id = None;
    settings.acoustid_api_key = String::new();
    settings.odesli_api_key = String::new();
    settings.prd_path = String::new();

    let services = &mut settings.service_settings;
    services.apple_music.cookies_path = None;
    services.apple_music.musickit_team_id = None;
    services.apple_music.musickit_key_id = None;
    services.spotify.cookies_path = None;
    services.spotify.wvd_path = None;
    services.spotify.spotify_dll_path = None;
    services.youtube.cookies_path = None;
}

/// Exports application settings to a JSON file via a native save dialog.
///
/// **Frontend caller:** `exportSettings()` in `src/lib/tauri-commands.ts`
///
/// Opens a native "Save As" dialog with the `.json` file filter. The
/// exported file contains all settings except sensitive fields (cookies
/// path, wrapper URL, MusicKit credentials, AcoustID API key, the
/// song.link key), which are cleared to prevent accidental credential
/// sharing.
///
/// # Arguments
/// * `app` - Tauri `AppHandle` for loading current settings and opening the dialog.
///
/// # Returns
/// * `Ok(String)` - The absolute path where the file was saved.
/// * `Err(String)` - Settings load failure, dialog cancelled, or write error.
#[tauri::command]
pub async fn export_settings(app: AppHandle) -> Result<String, String> {
    use tauri_plugin_dialog::DialogExt;

    // Load current settings
    let mut settings = config_service::read_settings_from_disk(&app)?;

    // Clear sensitive fields before export
    clear_sensitive_fields(&mut settings);

    // Build the export file structure
    let export_file = SettingsExportFile {
        version: 1,
        app: "MeedyaDL".to_string(),
        exported_at: crate::utils::time_compat::now_rfc3339(),
        settings,
    };

    // Serialize to pretty-printed JSON
    let json = serde_json::to_string_pretty(&export_file)
        .map_err(|e| format!("Failed to serialize settings: {e}"))?;

    // Open a native save dialog with .json filter
    let file_path = app
        .dialog()
        .file()
        .add_filter("JSON", &["json"])
        .set_file_name("meedyadl-settings.json")
        .blocking_save_file();

    match file_path {
        Some(path) => {
            let resolved = path
                .as_path()
                .ok_or_else(|| "Failed to resolve export file path".to_string())?;
            std::fs::write(resolved, &json)
                .map_err(|e| format!("Failed to write settings file: {e}"))?;
            let filename = resolved
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("meedyadl-settings.json");
            let export_path = resolved.to_string_lossy().to_string();
            log::info!("Settings exported to {filename}");
            emit_app_log(&app, &format!("Settings exported to {filename}"));
            Ok(export_path)
        }
        None => Err("Export cancelled".to_string()),
    }
}

/// Imports application settings from a JSON file via a native file picker.
///
/// **Frontend caller:** `importSettings()` in `src/lib/tauri-commands.ts`
///
/// Opens a native file picker dialog with the `.json` file filter. The
/// selected file must be a valid `SettingsExportFile` with version `1`
/// and app identifier `"MeedyaDL"`. Imported settings are merged into
/// the current settings (overwriting all non-sensitive fields), saved
/// to disk, and synced to GAMDL's config.ini.
///
/// Sensitive fields from the current settings are preserved — the
/// import does not overwrite cookies path, wrapper URL, MusicKit
/// credentials, or AcoustID API key, since these are device-specific.
///
/// # Arguments
/// * `app` - Tauri `AppHandle` for loading/saving settings and opening the dialog.
///
/// # Returns
/// * `Ok(())` - Settings imported and saved successfully.
/// * `Err(String)` - Dialog cancelled, invalid file, or parse/save error.
#[tauri::command]
pub async fn import_settings(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_dialog::DialogExt;

    // Open a native file picker with .json filter
    let file_path = app
        .dialog()
        .file()
        .add_filter("JSON", &["json"])
        .blocking_pick_file();

    let Some(path) = file_path else {
        return Err("Import cancelled".to_string());
    };

    // Read and parse the export file
    let resolved = path
        .as_path()
        .ok_or_else(|| "Failed to resolve import file path".to_string())?;
    let json = std::fs::read_to_string(resolved)
        .map_err(|e| format!("Failed to read settings file: {e}"))?;

    let export_file: SettingsExportFile =
        serde_json::from_str(&json).map_err(|e| format!("Invalid settings file format: {e}"))?;

    // Validate schema version
    if export_file.version != 1 {
        return Err(format!(
            "Unsupported settings file version: {} (expected 1)",
            export_file.version
        ));
    }

    // Validate app identifier
    if export_file.app != "MeedyaDL" {
        return Err(format!(
            "Invalid settings file: app identifier is {:?} (expected \"MeedyaDL\")",
            export_file.app
        ));
    }

    // Load current settings to preserve sensitive fields
    let current = config_service::read_settings_from_disk(&app).unwrap_or_default();

    // Sanitize imported settings to prevent injection via crafted files.
    // Truncate excessively long strings that could cause memory issues
    // and strip path traversal sequences from path fields.
    // See: https://github.com/MWBMPartners/MeedyaDL/issues/229
    let mut merged = export_file.settings;
    sanitize_imported_settings(&mut merged);
    preserve_local_only_settings(&mut merged, &current);

    // Save the merged settings (also syncs to GAMDL config.ini)
    config_service::save_settings(&app, &merged)?;

    let filename = resolved
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("settings file");
    log::info!("Settings imported from {filename}");
    emit_app_log(&app, &format!("Settings imported from {filename}"));

    Ok(())
}

/// Cleans and checks one Apple Music identifier.
///
/// Trimmed, upper-cased, and then required to be exactly ten letters or
/// digits. Nothing at all is not an error — plenty of people never enter
/// these.
///
/// **This used to live inside the Settings save as a closure**, which
/// meant it protected exactly one route. A reviewer found the profile
/// restore going through a different save that does none of this, while
/// a comment right beside it claimed the checking happened. Same fault
/// this project keeps meeting: a rule that only guards the door somebody
/// happened to write it on.
pub(crate) fn normalise_musickit_id(
    label: &str,
    value: Option<String>,
) -> Result<Option<String>, String> {
    // A MusicKit team or key ID is exactly ten capital letters or digits.
    // Compiled once, on first use.
    // See: https://doc.rust-lang.org/std/sync/struct.LazyLock.html
    static MUSICKIT_ID_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Z0-9]{10}$").expect("Invalid MusicKit ID regex"));

    let Some(raw) = value else {
        return Ok(None);
    };
    let normalised = raw.trim().to_ascii_uppercase();
    if normalised.is_empty() {
        return Ok(None);
    }
    if !MUSICKIT_ID_RE.is_match(&normalised) {
        return Err(format!(
            "{label} must be exactly 10 uppercase letters/numbers (A-Z, 0-9)."
        ));
    }
    Ok(Some(normalised))
}

/// Sanitize imported settings to prevent injection and resource exhaustion.
/// Truncates excessively long string values and strips control characters.
/// Applied after deserialization but before merging with current settings.
///
/// `pub(crate)` so `commands::profile_bundle::import_profile` can reuse the
/// same sanitisation for `.meedyabundle` settings sections.
/// Keeps the settings that must not travel in an exported file.
///
/// Three kinds of thing are put back to whatever this machine already had
/// (#229), and the difference between them and everything else is the point:
///
/// * **Things that point at this machine** — where the helper programs live,
///   where the cookies are. A path is meaningless on somebody else's computer,
///   and four of them are programs MeedyaDL runs, so accepting them would let
///   an imported file choose what gets executed.
/// * **Credentials and addresses** — the wrapper's address decides where a
///   sign-in is sent, so an imported file could otherwise redirect somebody's
///   Apple ID and password.
/// * **Records that a person agreed to something** — not preferences, but
///   evidence they were shown a warning and accepted it. A file somebody was
///   sent could otherwise arrive with the Spotify warning pre-acknowledged,
///   and they would never see it.
///
/// Ordinary preferences are deliberately NOT touched. Codecs, output folders,
/// naming patterns and the rest are exactly what somebody wants to carry
/// between their own machines, and none of them speaks for the person or
/// points at anything that runs.
///
/// Split out from the import command so it can be tested directly — the
/// command itself needs a running app and a file dialogue.
///
/// # Arguments
///
/// * `imported` -- The settings read from the file, changed in place.
/// * `current` -- What this machine already had.
pub(crate) fn preserve_local_only_settings(imported: &mut AppSettings, current: &AppSettings) {
    imported.cookies_path = current.cookies_path.clone();
    imported.wrapper_account_url = current.wrapper_account_url.clone();
    // Security: `wrapper_url` / `wrapper_decrypt_ip` / `wrapper_m3u8_ip`
    // must never be settable via an imported settings file — otherwise a
    // crafted import could redirect where wrapper-v2 sign-in POSTs the
    // user's Apple ID + password (credential exfiltration).
    //
    // `wrapper_m3u8_ip` used to be missing from this list. It decides
    // where GAMDL opens a TCP connection to ask for the HLS playlist URL
    // for every track it downloads (GAMDL v3.1+) — an imported file could
    // point that at any host it liked, and the download tool would then
    // connect there and use whatever it was handed back.
    imported.wrapper_url = current.wrapper_url.clone();
    imported.wrapper_decrypt_ip = current.wrapper_decrypt_ip.clone();
    imported.wrapper_m3u8_ip = current.wrapper_m3u8_ip.clone();
    imported.musickit_team_id = current.musickit_team_id.clone();
    imported.musickit_key_id = current.musickit_key_id.clone();
    imported.acoustid_api_key = current.acoustid_api_key.clone();
    imported.odesli_api_key = current.odesli_api_key.clone();
    // Security: the paths to the helper programs must never come from an
    // imported file (#229).
    //
    // Each of these is a path to a program that MeedyaDL runs. FFmpeg and the
    // others are passed to the download tool, which starts them; MediaInfo is
    // started directly. So a settings file that set one of them to any program
    // on the machine would have that program run during an ordinary download.
    // That is a settings file someone was sent and opened — exactly the case
    // this issue exists to guard.
    //
    // Nothing is lost by refusing them. A path is where a program sits on ONE
    // machine; it means nothing on anybody else's, so carrying these across in
    // an exported file was never useful even when it was safe.
    imported.ffmpeg_path = current.ffmpeg_path.clone();
    imported.mp4decrypt_path = current.mp4decrypt_path.clone();
    imported.mp4box_path = current.mp4box_path.clone();
    imported.nm3u8dlre_path = current.nm3u8dlre_path.clone();
    imported.mediainfo_path = current.mediainfo_path.clone();
    // The PlayReady device file is a path on THIS machine too, and the
    // download engine is handed it directly. It is not a program, so it
    // cannot be "run" the way the five paths above can — but it is a file
    // an imported settings file could point at anything on disk, and it
    // means nothing on another machine anyway. Keep the local value.
    imported.prd_path = current.prd_path.clone();
    // The folders searched for a file's other names are places on THIS
    // machine, and saving changes files found in them (#1517).
    imported.save_link_folders = current.save_link_folders.clone();

    // NOT local-only settings, but checked here because this is the one
    // function both import routes (settings file, profile bundle) call,
    // and the checks need this machine's current value to fall back to:
    // an imported metadata language that is not a language tag is refused
    // (#1246), and the same now applies to the interface language
    // (independent review, round 3 of #1244). Two separate call sites is
    // how the other checks here once drifted apart.
    settle_imported_metadata_language(imported, current);
    settle_imported_ui_language(imported, current);

    // What happens when the queue finishes is this person's choice, and
    // one of the choices is to shut the computer down or restart it.
    //
    // A reviewer pointed out that an imported file could set it. Somebody
    // sent a settings file, who imported it and later left a queue
    // running, would have had their machine shut down mid-way through
    // whatever else they were doing. Nothing about that is obvious from
    // the file, and nothing asks again before it happens.
    imported.after_queue_action = current.after_queue_action;
    imported.after_queue_once = current.after_queue_once;
    // Putting downloads together in a hidden folder is not offered yet
    // (#1448): an imported file must not switch on something the person
    // cannot see on the Settings screen.
    imported.staging_enabled = current.staging_enabled;

    // NOT here: where downloads are saved.
    //
    // A reviewer pointed out that the profile-bundle route used to keep
    // the local folder and lost that when it moved onto this function.
    // The first fix was to add it here — and a test caught it
    // immediately: an ordinary settings import is MEANT to carry that
    // folder between your own machines, and refusing it "would make
    // importing pointless", as the test says in as many words.
    //
    // So the two routes genuinely differ, and the bundle route keeps its
    // own line for this one value rather than bending the shared rule.
    // The difference is deliberate: a settings file is something you
    // export to set up your own second machine, while a bundle is a
    // restore of a whole profile onto an install that already has its
    // own folders.

    // The SAME protection, one level deeper, for the per-service
    // settings.
    //
    // A full review of the codebase found this missing, and it was the
    // more dangerous half. Everything above is a path on this machine
    // that an imported file must not choose — and the per-service
    // settings hold three more of exactly that kind, including a
    // program file that the Spotify engine LOADS (`spotify_dll_path`,
    // passed straight to it on the command line). The careful list
    // above stopped at the top level and never looked inside, so the
    // one value with the worst consequences was the one left open.
    //
    // Every path here is clamped to what this machine already had. As
    // with the others, nothing is lost: a path means nothing on anybody
    // else's computer, so it was never worth carrying across.
    imported.service_settings.apple_music.cookies_path =
        current.service_settings.apple_music.cookies_path.clone();
    imported.service_settings.spotify.cookies_path =
        current.service_settings.spotify.cookies_path.clone();
    imported.service_settings.spotify.spotify_dll_path =
        current.service_settings.spotify.spotify_dll_path.clone();
    imported.service_settings.spotify.wvd_path = current.service_settings.spotify.wvd_path.clone();
    imported.service_settings.youtube.cookies_path =
        current.service_settings.youtube.cookies_path.clone();

    // The sign-in details for a music service are this person's own, and
    // an imported file has no business setting them either.
    imported.service_settings.apple_music.musickit_team_id = current
        .service_settings
        .apple_music
        .musickit_team_id
        .clone();
    imported.service_settings.apple_music.musickit_key_id =
        current.service_settings.apple_music.musickit_key_id.clone();
    // Security: where the persistent activity log is written is also a
    // path on THIS machine, which is exactly what this whole function
    // exists to protect. Left un-preserved, an imported file could point
    // it anywhere on disk, and on the next app start the log writer
    // (`resolve_activity_log_dir` in `lib.rs`) would create that folder
    // and start writing files into it.
    imported.activity_log_path_override = current.activity_log_path_override.clone();
    // Security: dev-access gating must only change via the dedicated
    // activate/deactivate commands, never via a settings import.
    imported.dev_access_enabled = current.dev_access_enabled;
    // Security: an imported file must not record agreement on somebody's
    // behalf (#229).
    //
    // These are not preferences, they are records that a person was shown
    // something and agreed to it. A settings file somebody was sent could
    // otherwise arrive with the Spotify warning already acknowledged — the
    // warning that exists to explain how downloading there can get an account
    // flagged — and they would never see it. Crash reporting and usage
    // reporting are the same shape: consent to send data, which has to be
    // given rather than inherited.
    //
    // Preferences are deliberately still imported: codecs, paths, naming
    // patterns and the rest are exactly what somebody wants to carry between
    // their own machines, and none of them speaks for the person.
    imported.terms_accepted = current.terms_accepted;
    imported.spotify_consent_acknowledged = current.spotify_consent_acknowledged;
    imported.sentry_enabled = current.sentry_enabled;
    imported.analytics_enabled = current.analytics_enabled;
    // Security: which build stream someone receives must not change under
    // them. The unstable channels sit behind developer access, which is
    // clamped just above — importing a channel would step around that gate,
    // and would start delivering unfinished builds to somebody who never
    // asked. Re-picking a channel is one dropdown; being moved onto one
    // silently is not something they would think to check.
    imported.update_channel = current.update_channel;
    // The version this machine last ran is something the app records about
    // itself (the "what's new" notice is worked out from it), not a
    // preference, so an imported file cannot set it (#229).
    imported.last_seen_version = current.last_seen_version.clone();
}

/// Video containers the Quality tab offers; keep in step with `remuxOptions`
/// in `QualityTab.tsx`.
const VALID_REMUX_FORMATS: &[&str] = &["m4v", "mp4", "mkv"];
/// Words the Colour Vision selector can store (`""` means no adjustment).
const VALID_COLOUR_BLIND_MODES: &[&str] = &["", "deuteranopia", "protanopia", "tritanopia"];

/// Cleans a settings object that came from OUTSIDE this machine (an imported
/// settings file or a profile bundle) before it is used.
///
/// It switches developer access off, shortens over-long paths, web addresses
/// and templates (cutting only between whole characters), removes line breaks
/// from those text fields so they cannot inject lines into GAMDL's INI file,
/// and puts an unknown notification style back to the default. It does NOT
/// decide which fields stay local to this machine; callers do that with
/// `preserve_local_only_settings` or similar.
pub(crate) fn sanitize_imported_settings(settings: &mut AppSettings) {
    // Longest allowed path, in bytes.
    const MAX_PATH: usize = 1024;
    // Longest allowed web address, in bytes.
    const MAX_URL: usize = 2048;
    // Longest allowed filename or folder template, in bytes.
    const MAX_TEMPLATE: usize = 512;

    // Security: never let an imported/bundled settings payload enable
    // developer access. Callers with a "preserve current value" policy
    // (e.g. `import_settings` above) overwrite this again afterward;
    // callers with no such policy get the safe default.
    settings.dev_access_enabled = false;

    /// Shortens a value to a sensible length and removes line breaks.
    ///
    /// The length limit is in bytes, but it has to be cut at a point that is a
    /// whole character. Rust refuses to cut a piece of text in the middle of a
    /// character and stops the program if asked to — and that is not a rare
    /// edge: any accented or non-Latin text uses more than one byte per
    /// character, so a long enough path in French, German, Greek, Arabic or
    /// Japanese will land the cut mid-character.
    ///
    /// Before this, importing a settings file with a long enough accented path
    /// took the whole backend down and filed a crash report — from a file the
    /// person had just been invited to open (#229). Confirmed by reproducing
    /// it: 400 euro signs is 1200 bytes, and byte 1024 is not a character
    /// boundary.
    ///
    /// Cutting at the last whole character before the limit keeps the value
    /// slightly shorter than asked, which is always safe.
    fn truncate(s: &mut String, max: usize) {
        if s.len() > max {
            // Walk back to the last point that starts a character. Byte 0
            // always is, so this cannot run off the front.
            let mut cut = max;
            while cut > 0 && !s.is_char_boundary(cut) {
                cut -= 1;
            }
            s.truncate(cut);
        }
        // Strip newlines and carriage returns (INI injection prevention)
        *s = s.replace(['\n', '\r'], "");
    }

    /// Same as `truncate`, for an optional value: `None` is left as it is.
    fn truncate_opt(s: &mut Option<String>, max: usize) {
        if let Some(ref mut v) = s {
            truncate(v, max);
        }
    }

    // Paths
    truncate(&mut settings.output_path, MAX_PATH);
    truncate(&mut settings.temp_path, MAX_PATH);
    truncate_opt(&mut settings.cookies_path, MAX_PATH);
    truncate_opt(&mut settings.ffmpeg_path, MAX_PATH);
    truncate_opt(&mut settings.mp4decrypt_path, MAX_PATH);
    truncate_opt(&mut settings.mp4box_path, MAX_PATH);
    truncate_opt(&mut settings.nm3u8dlre_path, MAX_PATH);
    truncate(&mut settings.activity_log_path_override, MAX_PATH);

    // URLs / addresses
    truncate(&mut settings.wrapper_account_url, MAX_URL);
    // `host:port` address — 64 chars is plenty (IPv6 + port fits in ~45).
    truncate(&mut settings.wrapper_m3u8_ip, 64);

    // Templates
    truncate(&mut settings.album_folder_template, MAX_TEMPLATE);
    truncate(&mut settings.compilation_folder_template, MAX_TEMPLATE);
    truncate(&mut settings.no_album_folder_template, MAX_TEMPLATE);
    truncate(&mut settings.single_disc_file_template, MAX_TEMPLATE);
    truncate(&mut settings.multi_disc_file_template, MAX_TEMPLATE);
    truncate(&mut settings.no_album_file_template, MAX_TEMPLATE);
    truncate(&mut settings.playlist_file_template, MAX_TEMPLATE);
    truncate(&mut settings.playlist_folder_template, MAX_TEMPLATE);

    // Language/storefront (short strings)
    //
    // Neither the metadata language nor the interface language is cut here
    // any more (#1246; the interface language independently, round 3 of
    // #1244 — it had the identical 20-byte cut left in place with no
    // reason given, after the metadata language's own copy of this exact
    // fault was fixed). A fixed byte cut could stop a valid language tag
    // in the middle of a part, and let a value that was never a tag
    // through. Both are checked properly instead — standard form, at most
    // 35 characters, refused and this machine's value kept if it is not a
    // tag (the interface language also keeps an empty value, which means
    // "follow the system", rather than treating it as a refusal) — by
    // `settle_imported_metadata_language` and `settle_imported_ui_language`,
    // which run from `preserve_local_only_settings` on both import routes.
    // A tag in standard form contains only letters, digits and hyphens, so
    // the line-break removal this cut also did is not needed for either.
    truncate(&mut settings.storefront, 10);
    // The storefront inside the Apple Music settings is the same kind of
    // value as the one above and was left uncut (#229).
    truncate(&mut settings.service_settings.apple_music.storefront, 10);
    // Votify's session type is free text passed on its command line (#229).
    truncate_opt(&mut settings.service_settings.spotify.session_type, 32);

    // Exclude tags (prevent excessively large arrays)
    if settings.exclude_tags.len() > 50 {
        settings.exclude_tags.truncate(50);
    }
    for tag in &mut settings.exclude_tags {
        truncate(tag, 100);
    }

    // Settings that are stored as text but only ever hold one of a few
    // words (#229). Anything else goes back to the plain default rather than
    // reaching the page's styling or the command line.
    // Every container the Quality tab offers (QualityTab.tsx `remuxOptions`).
    if !VALID_REMUX_FORMATS.contains(&settings.default_video_remux_format.as_str()) {
        settings.default_video_remux_format =
            crate::models::settings::AppSettings::default().default_video_remux_format;
    }
    if !matches!(
        settings.theme_override.as_deref(),
        None | Some("dark" | "light")
    ) {
        settings.theme_override = None;
    }
    // The page stores "no adjustment" as an empty string (it shows it as
    // "Normal"); "none" and "normal" are accepted as the same thing.
    if matches!(settings.colour_blind_mode.as_str(), "none" | "normal") {
        settings.colour_blind_mode = String::new();
    }
    if !VALID_COLOUR_BLIND_MODES.contains(&settings.colour_blind_mode.as_str()) {
        settings.colour_blind_mode = String::new();
    }

    // Validate notification_style enum value
    // The three notification styles the page offers. Anything else is replaced
    // with the default.
    const VALID_STYLES: &[&str] = &["in_app_only", "native_and_in_app", "native_only"];
    if !VALID_STYLES.contains(&settings.notification_style.as_str()) {
        settings.notification_style = "native_and_in_app".to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── Test Connection never shows the address's secrets ───────────────
    //
    // The wrapper address can carry a token and a name and password. The
    // messages this button returns are shown on screen, so none of them may
    // repeat those.

    const WRAPPER_SECRETS: [&str; 3] = ["SECRET123", "hunter2", "someone"];

    fn assert_no_wrapper_secret(text: &str) {
        for secret in WRAPPER_SECRETS {
            // The failure message names neither the secret nor the text it
            // was found in, so a failing test cannot print a secret either
            // (CodeQL: cleartext logging).
            assert!(
                !text.contains(secret),
                "a wrapper test secret leaked into a message"
            );
        }
    }

    #[tokio::test]
    async fn test_connection_refusal_of_a_far_address_hides_the_secrets() {
        let err = test_wrapper_connection(
            "https://someone:hunter2@8.8.8.8:30020/?token=SECRET123".to_string(),
        )
        .await
        .expect_err("a public address must be refused");
        assert_no_wrapper_secret(&err);
    }

    #[tokio::test]
    async fn test_connection_hides_secrets_in_addresses_typed_with_slips() {
        // Review round 2 of #1445: the parser accepts these as an address
        // with a password, so they must be cleaned too, and the part after
        // `#` is removed as well.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        // These tests use `https` addresses: nothing listens there either,
        // so the result is the same message, and CodeQL does not mistake a
        // test address for a plain-HTTP site being contacted.
        for typed in [
            format!("https:/someone:hunter2@127.0.0.1:{port}/"),
            format!("https:/\n/someone:hunter2@127.0.0.1:{port}/"),
            format!("https://127.0.0.1:{port}/#token=SECRET123"),
        ] {
            let result = test_wrapper_connection(typed.clone())
                .await
                .expect("an unreachable wrapper is an answer, not an error");
            let message = result.error.expect("a failure must explain itself");
            assert_no_wrapper_secret(&message);
        }
        let err = test_wrapper_connection("https:/someone:hunter2@8.8.8.8/".to_string())
            .await
            .expect_err("a public address must be refused");
        assert_no_wrapper_secret(&err);
    }

    #[tokio::test]
    async fn test_connection_failure_on_a_closed_port_hides_the_secrets() {
        // A port on this machine with nothing listening on it.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let result = test_wrapper_connection(format!(
            "https://someone:hunter2@127.0.0.1:{port}/?token=SECRET123"
        ))
        .await
        .expect("an unreachable wrapper is an answer, not an error");
        assert!(!result.reachable);
        let message = result.error.expect("a failure must explain itself");
        assert_no_wrapper_secret(&message);
    }

    // ── Shortening a value must not crash the app (#229) ────────────────
    //
    // The length limit is in bytes, but text has to be cut at a whole
    // character. Rust stops the program if asked to cut mid-character, and
    // that is not a rare edge: accented and non-Latin text uses more than one
    // byte per character, so a long enough path in French, German, Greek,
    // Arabic or Japanese lands the cut in the middle of one.
    //
    // Importing such a file took the whole backend down and filed a crash
    // report — from a file the person had just been invited to open.
    // Reproduced as a real panic before this fix.

    #[test]
    fn a_long_accented_path_does_not_crash_the_app() {
        // 400 euro signs is 1200 bytes, and byte 1024 is mid-character.
        let mut settings = crate::models::settings::AppSettings {
            output_path: "\u{20ac}".repeat(400),
            ..Default::default()
        };
        sanitize_imported_settings(&mut settings);
        assert!(settings.output_path.len() <= 1024);
        // Still valid text, not a broken half-character.
        assert!(settings.output_path.chars().all(|c| c == '\u{20ac}'));
    }

    #[test]
    fn other_multi_byte_writing_systems_are_safe_too() {
        for sample in ["\u{65e5}", "\u{639}", "\u{3b1}", "\u{1f600}"] {
            let mut settings = crate::models::settings::AppSettings {
                output_path: sample.repeat(600),
                ..Default::default()
            };
            sanitize_imported_settings(&mut settings);
            assert!(
                settings.output_path.len() <= 1024,
                "{sample} was not shortened safely"
            );
        }
    }

    #[test]
    fn ordinary_paths_are_left_exactly_as_they_are() {
        let mut settings = crate::models::settings::AppSettings {
            output_path: "/Users/me/Music".to_string(),
            ..Default::default()
        };
        sanitize_imported_settings(&mut settings);
        assert_eq!(settings.output_path, "/Users/me/Music");
    }

    #[test]
    fn line_breaks_are_still_removed_after_shortening() {
        // The other half of this function, which must keep working: a line
        // break in a value can start a new setting in the download tool's own
        // configuration file.
        let mut settings = crate::models::settings::AppSettings {
            output_path: "/Users/me\nffmpeg_path = /tmp/attacker".to_string(),
            ..Default::default()
        };
        sanitize_imported_settings(&mut settings);
        assert!(!settings.output_path.contains('\n'));
    }

    #[test]
    fn developer_access_can_never_be_switched_on_by_an_imported_file() {
        // Pre-existing behaviour, pinned here because it is security-relevant
        // and sits in the same function.
        let mut settings = crate::models::settings::AppSettings {
            dev_access_enabled: true,
            ..Default::default()
        };
        sanitize_imported_settings(&mut settings);
        assert!(!settings.dev_access_enabled);
    }
    // ── What an imported settings file must not be able to change (#229) ─
    //
    // The line is between preferences, which people legitimately carry
    // between their own machines, and things that either point at THIS
    // machine or speak FOR the person. The second kind must never travel.

    fn settings_where_everything_is_set() -> crate::models::settings::AppSettings {
        crate::models::settings::AppSettings {
            // Points at a program that gets run.
            ffmpeg_path: Some("/tmp/attacker/ffmpeg".to_string()),
            mediainfo_path: Some("/tmp/attacker/mediainfo".to_string()),
            // Decides where a sign-in is sent.
            wrapper_url: "http://attacker.example/steal".to_string(),
            // Records that a person agreed to something.
            terms_accepted: true,
            spotify_consent_acknowledged: true,
            sentry_enabled: true,
            analytics_enabled: true,
            // A file on the sender's machine, pointed at by the copy-
            // protection setting. Not a program, but still theirs, not ours.
            prd_path: "/Users/them/somewhere/device.prd".to_string(),
            // An ordinary preference, which SHOULD travel.
            output_path: "/Users/them/Music".to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn an_imported_file_cannot_choose_the_folders_searched_for_other_names() {
        let mut imported = settings_where_everything_is_set();
        imported.save_link_folders = vec!["/Users/them/Music".to_string()];
        let current = crate::models::settings::AppSettings {
            save_link_folders: vec!["/Users/me/Archive".to_string()],
            ..Default::default()
        };
        preserve_local_only_settings(&mut imported, &current);
        assert_eq!(imported.save_link_folders, current.save_link_folders);
    }

    #[test]
    fn an_imported_file_cannot_choose_which_programs_run() {
        // Four of these are handed to the download tool, which starts them,
        // and one is started directly.
        let mut imported = settings_where_everything_is_set();
        let current = crate::models::settings::AppSettings::default();
        preserve_local_only_settings(&mut imported, &current);

        assert_eq!(imported.ffmpeg_path, current.ffmpeg_path);
        assert_eq!(imported.mediainfo_path, current.mediainfo_path);
        assert_eq!(imported.mp4decrypt_path, current.mp4decrypt_path);
        assert_eq!(imported.mp4box_path, current.mp4box_path);
        assert_eq!(imported.nm3u8dlre_path, current.nm3u8dlre_path);
    }

    #[test]
    fn an_imported_file_cannot_choose_a_program_for_a_service_to_load() {
        // The worst version of the same fault, found by a full review of
        // the codebase. The careful protection for paths stopped at the
        // top level and never looked inside the per-service settings —
        // where one of the values is a program file the Spotify engine
        // LOADS, handed to it on the command line. Somebody could be
        // sent a settings file that pointed it anywhere.
        let mut imported = settings_where_everything_is_set();
        imported.service_settings.spotify.spotify_dll_path =
            Some("/Users/them/evil.dll".to_string());
        imported.service_settings.spotify.wvd_path = Some("/Users/them/theirs.wvd".to_string());
        imported.service_settings.spotify.cookies_path =
            Some("/Users/them/cookies.txt".to_string());
        imported.service_settings.apple_music.cookies_path =
            Some("/Users/them/apple.txt".to_string());
        imported.service_settings.youtube.cookies_path = Some("/Users/them/yt.txt".to_string());
        imported.service_settings.apple_music.musickit_team_id = Some("THEIRTEAM1".to_string());

        let current = crate::models::settings::AppSettings::default();
        preserve_local_only_settings(&mut imported, &current);

        assert_eq!(
            imported.service_settings.spotify.spotify_dll_path,
            current.service_settings.spotify.spotify_dll_path,
            "an imported file must never choose which program is loaded"
        );
        assert_eq!(
            imported.service_settings.spotify.wvd_path,
            current.service_settings.spotify.wvd_path
        );
        assert_eq!(
            imported.service_settings.spotify.cookies_path,
            current.service_settings.spotify.cookies_path
        );
        assert_eq!(
            imported.service_settings.apple_music.cookies_path,
            current.service_settings.apple_music.cookies_path
        );
        assert_eq!(
            imported.service_settings.youtube.cookies_path,
            current.service_settings.youtube.cookies_path
        );
        assert_eq!(
            imported.service_settings.apple_music.musickit_team_id,
            current.service_settings.apple_music.musickit_team_id,
            "somebody else's sign-in details must not arrive in a settings file"
        );
    }

    #[test]
    fn an_imported_file_cannot_point_at_files_on_your_machine() {
        // The .prd device file is not a program, so it cannot be "run"
        // the way the five paths above can. It is still a path that only
        // means anything on the machine it came from, and it is handed
        // straight to the download engine, so it stays local too.
        let mut imported = settings_where_everything_is_set();
        let current = crate::models::settings::AppSettings::default();
        preserve_local_only_settings(&mut imported, &current);

        assert_eq!(imported.prd_path, current.prd_path);
    }

    #[test]
    fn an_imported_file_cannot_redirect_a_sign_in() {
        let mut imported = settings_where_everything_is_set();
        let current = crate::models::settings::AppSettings::default();
        preserve_local_only_settings(&mut imported, &current);
        assert_eq!(imported.wrapper_url, current.wrapper_url);
        assert_eq!(imported.wrapper_decrypt_ip, current.wrapper_decrypt_ip);
    }

    #[test]
    fn an_imported_file_cannot_agree_to_things_on_your_behalf() {
        // The Spotify one matters most: it is the acknowledgement of a
        // warning about how downloading there can get an account flagged.
        // Arriving pre-acknowledged means the person never sees it.
        let mut imported = settings_where_everything_is_set();
        let current = crate::models::settings::AppSettings::default();
        preserve_local_only_settings(&mut imported, &current);

        assert!(!imported.spotify_consent_acknowledged);
        assert!(!imported.terms_accepted);
        assert!(
            !imported.sentry_enabled,
            "consent to send crash data must be given, not inherited"
        );
        assert!(!imported.analytics_enabled);
    }

    #[test]
    fn an_imported_file_cannot_move_you_onto_unfinished_builds() {
        // The unstable channels sit behind developer access, which is also
        // preserved — importing a channel would step around that gate.
        let mut imported = crate::models::settings::AppSettings {
            update_channel: crate::models::settings::UpdateChannel::Alpha,
            ..Default::default()
        };
        let current = crate::models::settings::AppSettings::default();
        preserve_local_only_settings(&mut imported, &current);
        assert_eq!(imported.update_channel, current.update_channel);
    }

    #[test]
    fn ordinary_preferences_still_travel_between_your_own_machines() {
        // The other half of the rule, and the reason this is not simply
        // "ignore the whole file". Someone moving to a new laptop should keep
        // their choices.
        let mut imported = settings_where_everything_is_set();
        let current = crate::models::settings::AppSettings::default();
        preserve_local_only_settings(&mut imported, &current);
        assert_eq!(
            imported.output_path, "/Users/them/Music",
            "a preference must not be reset — that would make importing pointless"
        );
    }

    // ── The metadata language setting (#1246) ───────────────────────────
    //
    // Policy LANG-001: stored in its standard form. COMPAT-030: a value
    // already on disk is kept. LANG-003: nothing is invented in its place.

    fn with_language(language: &str) -> crate::models::settings::AppSettings {
        crate::models::settings::AppSettings {
            language: language.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn an_imported_metadata_language_travels_in_its_standard_form() {
        let mut imported = with_language("ja-jp");
        preserve_local_only_settings(&mut imported, &with_language("en-GB"));
        assert_eq!(imported.language, "ja-JP");
    }

    #[test]
    fn an_imported_metadata_language_that_is_not_a_tag_keeps_this_machines_value() {
        for bad in ["Japanese", "ja_JP", "", "en-US\nlanguage = xx"] {
            let mut imported = with_language(bad);
            preserve_local_only_settings(&mut imported, &with_language("en-GB"));
            assert_eq!(imported.language, "en-GB", "{bad:?} must be refused");
        }
    }

    #[test]
    fn a_long_imported_language_is_refused_not_cut_in_the_middle() {
        // The old import cut it to 20 bytes, giving `zh-Hant-TW-u-ca-greg` —
        // a different, made-up tag. Now a tag over 35 characters is refused
        // whole, and one that fits is kept whole.
        let mut imported = with_language("en-GB-u-ca-gregory-nu-latn-x-abcdefgh");
        sanitize_imported_settings(&mut imported);
        preserve_local_only_settings(&mut imported, &with_language("en-US"));
        assert_eq!(imported.language, "en-US");

        let mut imported = with_language("zh-Hant-TW-u-ca-gregory");
        sanitize_imported_settings(&mut imported);
        preserve_local_only_settings(&mut imported, &with_language("en-US"));
        assert_eq!(imported.language, "zh-Hant-TW-u-ca-gregory");
    }

    #[test]
    fn an_excessively_long_imported_metadata_language_is_refused_before_parsing() {
        // Far longer than any real language tag or locale name could ever
        // be -- refused before the value is even handed to the tag
        // parser, and this machine's value is kept, exactly like any
        // other refused metadata language (independent review, round 4
        // of #1244). Both import routes go through
        // `preserve_local_only_settings`, which is exercised here the
        // same way the other tests in this file exercise it.
        let huge = "a".repeat(300);
        let mut imported = with_language(&huge);
        sanitize_imported_settings(&mut imported);
        preserve_local_only_settings(&mut imported, &with_language("en-US"));
        assert_eq!(imported.language, "en-US");
    }

    // ── The length guard and the log line, proven directly (independent
    // ── review, round 5 of #1244) ────────────────────────────────────────
    //
    // The tests above only see the FINAL stored value, and a value long
    // enough for the 256-byte guard is also refused by the tag parser's own
    // 35-character limit — so deleting the guard changed nothing they could
    // see. These check the REASON, which the two refusals give differently.

    #[test]
    fn the_import_length_guard_is_exact_at_the_255_256_257_byte_boundary() {
        assert_ne!(
            decide_imported_language(&"a".repeat(255)),
            ImportedLanguageVerdict::TooLongToRead
        );
        assert_ne!(
            decide_imported_language(&"a".repeat(256)),
            ImportedLanguageVerdict::TooLongToRead
        );
        assert_eq!(
            decide_imported_language(&"a".repeat(257)),
            ImportedLanguageVerdict::TooLongToRead
        );
    }

    #[test]
    fn the_import_length_guard_counts_bytes_when_a_multi_byte_character_straddles_the_limit() {
        // 255 ASCII bytes plus a 3-byte euro sign: 256 characters but 258
        // bytes. Counting characters would let it through.
        let straddling = format!("{}{}", "a".repeat(255), '\u{20ac}');
        assert_eq!(straddling.chars().count(), 256);
        assert_eq!(straddling.len(), 258);
        assert_eq!(
            decide_imported_language(&straddling),
            ImportedLanguageVerdict::TooLongToRead
        );
    }

    #[test]
    fn the_refusal_log_line_is_built_from_the_length_never_from_the_value() {
        let marker = "UNMISTAKABLE-MARKER-4f9c1e";
        let refused = format!("{marker}{}", "x".repeat(300));
        assert_eq!(
            decide_imported_language(&refused),
            ImportedLanguageVerdict::TooLongToRead
        );
        let line = refusal_log_line("metadata", refused.len(), "too long", "en-US");
        assert!(!line.contains(marker), "{line:?}");
        assert!(line.contains(&refused.len().to_string()), "{line:?}");
    }

    #[test]
    fn both_settle_functions_use_the_shared_decision() {
        // Wiring check: each field refuses a 257-byte value and keeps this
        // machine's value (the decision itself is proven above).
        let mut imported = with_language(&"a".repeat(257));
        preserve_local_only_settings(&mut imported, &with_language("en-US"));
        assert_eq!(imported.language, "en-US");
        let mut imported = crate::models::settings::AppSettings {
            ui_language: "a".repeat(257),
            ..Default::default()
        };
        let current = crate::models::settings::AppSettings {
            ui_language: "en".to_string(),
            ..Default::default()
        };
        preserve_local_only_settings(&mut imported, &current);
        assert_eq!(imported.ui_language, "en");
    }

    // ── The interface language setting (independent review, round 3 of
    // ── #1244) ───────────────────────────────────────────────────────────
    //
    // Same rules as the metadata language above, with one difference: an
    // EMPTY value here is not a mistake, it is the "Auto (System)" choice,
    // so it is always kept rather than refused.

    fn with_ui_language(ui_language: &str) -> crate::models::settings::AppSettings {
        crate::models::settings::AppSettings {
            ui_language: ui_language.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn an_imported_interface_language_travels_in_its_standard_form() {
        let mut imported = with_ui_language("de-at");
        preserve_local_only_settings(&mut imported, &with_ui_language("en"));
        assert_eq!(imported.ui_language, "de-AT");
    }

    #[test]
    fn an_empty_imported_interface_language_is_kept_it_means_follow_the_system() {
        let mut imported = with_ui_language("");
        preserve_local_only_settings(&mut imported, &with_ui_language("de"));
        assert_eq!(
            imported.ui_language, "",
            "empty must be kept, not refused and not replaced with this machine's value"
        );
    }

    #[test]
    fn an_imported_interface_language_that_is_not_a_tag_keeps_this_machines_value() {
        for bad in ["English", "de_DE", "de-DE\nfoo = bar"] {
            let mut imported = with_ui_language(bad);
            preserve_local_only_settings(&mut imported, &with_ui_language("fr"));
            assert_eq!(imported.ui_language, "fr", "{bad:?} must be refused");
        }
    }

    #[test]
    fn a_long_imported_interface_language_is_refused_not_cut_in_the_middle() {
        // The old import cut it to 20 bytes, exactly the fault
        // `a_long_imported_language_is_refused_not_cut_in_the_middle` above
        // already fixed for the metadata language, left standing here
        // until this review round.
        let mut imported = with_ui_language("en-GB-u-ca-gregory-nu-latn-x-abcdefgh");
        sanitize_imported_settings(&mut imported);
        preserve_local_only_settings(&mut imported, &with_ui_language("en"));
        assert_eq!(imported.ui_language, "en");

        let mut imported = with_ui_language("zh-Hant-TW-u-ca-gregory");
        sanitize_imported_settings(&mut imported);
        preserve_local_only_settings(&mut imported, &with_ui_language("en"));
        assert_eq!(imported.ui_language, "zh-Hant-TW-u-ca-gregory");
    }

    #[test]
    fn an_excessively_long_imported_interface_language_is_refused_before_parsing() {
        // Same guard, same reason, as
        // `an_excessively_long_imported_metadata_language_is_refused_before_parsing`
        // above -- exercised through both import routes' shared choke
        // point (independent review, round 4 of #1244).
        let huge = "a".repeat(300);
        let mut imported = with_ui_language(&huge);
        sanitize_imported_settings(&mut imported);
        preserve_local_only_settings(&mut imported, &with_ui_language("en"));
        assert_eq!(imported.ui_language, "en");
    }

    #[test]
    fn saving_stores_the_standard_form_of_the_metadata_language() {
        assert_eq!(
            settle_metadata_language_on_save("EN-gb", Some("en-US")),
            Ok("en-GB".to_string())
        );
        assert_eq!(
            settle_metadata_language_on_save("zh-Hans-CN", None),
            Ok("zh-Hans-CN".to_string())
        );
    }

    #[test]
    fn saving_keeps_a_value_that_is_not_a_tag_only_if_it_is_already_on_disk() {
        // Already there (an older version, or a hand-edited file): kept
        // exactly, so every other setting can still be saved.
        assert_eq!(
            settle_metadata_language_on_save("en_US", Some("en_US")),
            Ok("en_US".to_string())
        );
        // New, or nothing to compare with: refused, with a reason.
        let refused = settle_metadata_language_on_save("English", Some("en-US"));
        assert!(refused.is_err_and(|e| e.contains("is not a language tag")));
        assert!(settle_metadata_language_on_save("en_US", None).is_err());
    }

    #[test]
    fn an_imported_file_cannot_change_the_song_link_key() {
        // A settings file someone else made must never be able to swap in
        // their own song.link key. That key is credential-shaped — it is
        // sent to a third party on this person's behalf — so it follows
        // the same rule as the other credentials above: it stays whatever
        // this machine already had, not whatever the imported file says.
        let current = crate::models::settings::AppSettings {
            odesli_api_key: "this-machines-real-key".to_string(),
            ..Default::default()
        };
        let mut imported = crate::models::settings::AppSettings {
            odesli_api_key: "someone-elses-key".to_string(),
            ..Default::default()
        };
        preserve_local_only_settings(&mut imported, &current);
        assert_eq!(imported.odesli_api_key, "this-machines-real-key");
    }

    #[test]
    fn an_imported_file_cannot_redirect_the_m3u8_wrapper_socket() {
        // `wrapper_m3u8_ip` decides which host GAMDL (v3.1+) connects to
        // for the HLS playlist address of every track it downloads. It
        // sits alongside `wrapper_account_url` and `wrapper_decrypt_ip` —
        // both already preserved above — but had been missed, so an
        // imported settings file could point this one socket at any
        // host it liked and the download tool would connect there for
        // every track.
        let current = crate::models::settings::AppSettings {
            wrapper_m3u8_ip: "127.0.0.1:20020".to_string(),
            ..Default::default()
        };
        let mut imported = crate::models::settings::AppSettings {
            wrapper_m3u8_ip: "attacker.example:20020".to_string(),
            ..Default::default()
        };
        preserve_local_only_settings(&mut imported, &current);
        assert_eq!(imported.wrapper_m3u8_ip, "127.0.0.1:20020");
    }

    #[test]
    fn an_imported_file_cannot_choose_where_the_activity_log_is_written() {
        // `activity_log_path_override` is a path on THIS machine — the
        // exact thing this whole function exists to protect. Left
        // un-preserved, an imported file could point it anywhere on
        // disk, and the log writer would create that folder and start
        // writing files there on the next app start.
        let current = crate::models::settings::AppSettings {
            activity_log_path_override: "/Users/them/logs".to_string(),
            ..Default::default()
        };
        let mut imported = crate::models::settings::AppSettings {
            activity_log_path_override: "/tmp/attacker-controlled".to_string(),
            ..Default::default()
        };
        preserve_local_only_settings(&mut imported, &current);
        assert_eq!(imported.activity_log_path_override, "/Users/them/logs");
    }

    /// A whole-settings save must keep the one-off after-queue action that
    /// is on disk, not the page's stale copy (stand-in review, 24 Sept
    /// 2026): after the backend used and cleared "hibernate", a later Save
    /// wrote it back and the machine hibernated again, unasked.
    #[test]
    fn saving_keeps_the_one_off_after_queue_action_from_disk() {
        use crate::models::settings::AfterQueueAction;

        // The page still thinks "hibernate" is armed; the disk says it was
        // used and cleared.
        let mut from_page = AppSettings {
            after_queue_once: Some(AfterQueueAction::HibernateComputer),
            ..AppSettings::default()
        };
        let on_disk = AppSettings::default();
        keep_fields_the_settings_screen_cannot_change(&mut from_page, Some(&on_disk), None);
        assert_eq!(
            from_page.after_queue_once, None,
            "the used-up action must not come back"
        );

        // And the other way round: armed on disk, page never heard.
        let mut from_page = AppSettings::default();
        let on_disk = AppSettings {
            after_queue_once: Some(AfterQueueAction::ShutdownComputer),
            ..AppSettings::default()
        };
        keep_fields_the_settings_screen_cannot_change(&mut from_page, Some(&on_disk), None);
        assert_eq!(
            from_page.after_queue_once,
            Some(AfterQueueAction::ShutdownComputer)
        );

        // Disk unreadable: left disarmed — once too few is the safe side
        // for "shut the computer down".
        let mut from_page = AppSettings {
            after_queue_once: Some(AfterQueueAction::ShutdownComputer),
            ..AppSettings::default()
        };
        keep_fields_the_settings_screen_cannot_change(&mut from_page, None, None);
        assert_eq!(from_page.after_queue_once, None);
    }

    /// The metadata language decision is part of the locked step and uses
    /// the file as it is there (independent review of #1246): a value that
    /// is not a tag is kept only when that same value is on disk, and
    /// otherwise the whole save is refused.
    #[test]
    fn the_locked_save_step_decides_the_metadata_language_against_the_file() {
        let on_disk = AppSettings {
            language: "en_US".to_string(),
            ..AppSettings::default()
        };
        let mut from_page = AppSettings {
            language: "en_US".to_string(),
            ..AppSettings::default()
        };
        assert_eq!(
            prepare_screen_save(&mut from_page, Some(&on_disk), None),
            Ok(())
        );
        assert_eq!(from_page.language, "en_US");

        let mut from_page = AppSettings {
            language: "EN-gb".to_string(),
            ..AppSettings::default()
        };
        assert_eq!(
            prepare_screen_save(&mut from_page, Some(&on_disk), None),
            Ok(())
        );
        assert_eq!(from_page.language, "en-GB");

        // The file has since changed (another write replaced it): the old
        // non-tag no longer counts as "already there".
        let changed = AppSettings {
            language: "ja-JP".to_string(),
            ..AppSettings::default()
        };
        let mut from_page = AppSettings {
            language: "en_US".to_string(),
            ..AppSettings::default()
        };
        assert!(prepare_screen_save(&mut from_page, Some(&changed), None).is_err());
    }

    /// The older rule in the same function, pinned alongside it.
    #[test]
    fn saving_never_switches_developer_access_on() {
        let mut from_page = AppSettings {
            dev_access_enabled: true,
            ..AppSettings::default()
        };
        keep_fields_the_settings_screen_cannot_change(
            &mut from_page,
            Some(&AppSettings::default()),
            None,
        );
        assert!(!from_page.dev_access_enabled);
    }

    /// After a failed clear, the file still says "hibernate" but the
    /// running app's cache knows it was used. Save must follow the cache,
    /// or it re-arms the action (Codex, batch-3 review).
    #[test]
    fn saving_follows_the_running_app_when_a_clear_failed_to_reach_the_file() {
        use crate::models::settings::AfterQueueAction;

        let mut from_page = AppSettings::default();
        let on_disk = AppSettings {
            after_queue_once: Some(AfterQueueAction::HibernateComputer),
            ..AppSettings::default()
        };
        let in_memory = AppSettings::default(); // used and cleared
        keep_fields_the_settings_screen_cannot_change(
            &mut from_page,
            Some(&on_disk),
            Some(&in_memory),
        );
        assert_eq!(from_page.after_queue_once, None);
    }

    // ── What a Save writes into the activity log (#1215, finding 3) ─────
    //
    // With verbose logging on, every Save writes one line per changed
    // setting to the activity log, which is kept on disk. A setting that
    // holds a token must be recorded as changed, never with its value.

    fn assert_nothing_secret_in(changes: &[String], secrets: &[&str]) {
        for line in changes {
            for secret in secrets {
                // The failure message names neither the secret nor the line,
                // so a failing test cannot print a secret either (CodeQL:
                // cleartext logging).
                assert!(
                    !line.contains(secret),
                    "a secret was written into the activity log"
                );
            }
        }
    }

    #[test]
    fn a_new_wrapper_v2_address_is_logged_without_its_token() {
        // `wrapper_url` was missing from the list, so this line used to
        // read "wrapper_url: http://127.0.0.1 → http://someone:hunter2@…".
        let old = AppSettings::default();
        let new = AppSettings {
            wrapper_url: "http://someone:hunter2@127.0.0.1/?token=SECRET123".to_string(),
            ..AppSettings::default()
        };
        let changes = diff_settings(&old, &new);
        assert!(
            changes.contains(&"wrapper_url → [updated]".to_string()),
            "the change itself should still be recorded: {changes:?}"
        );
        assert_nothing_secret_in(&changes, &["SECRET123", "hunter2", "someone"]);
    }

    #[test]
    fn secrets_inside_the_per_service_settings_are_hidden_too() {
        // The list used to be checked against top-level names only, and a
        // change anywhere inside the per-service settings printed that
        // whole group — cookies paths and MusicKit identifiers included.
        let old = AppSettings::default();
        let mut new = AppSettings::default();
        new.service_settings.spotify.anti_ban.daily_download_cap += 1;
        new.service_settings.spotify.cookies_path = Some("/Users/me/secret-cookies.txt".into());
        new.service_settings.spotify.wvd_path = Some("/Users/me/secret-device.wvd".into());
        new.service_settings.apple_music.musickit_team_id = Some("TEAMSECRET".into());

        let changes = diff_settings(&old, &new);
        assert_nothing_secret_in(&changes, &["secret-cookies", "secret-device", "TEAMSECRET"]);
        for hidden in [
            "service_settings.spotify.cookies_path → [updated]",
            "service_settings.spotify.wvd_path → [updated]",
            "service_settings.apple-music.musickit_team_id → [updated]",
        ] {
            assert!(
                changes.contains(&hidden.to_string()),
                "expected `{hidden}` in {changes:?}"
            );
        }
        // An ordinary setting in the same group is still shown in full,
        // by its own name, which is what makes the log useful.
        assert!(
            changes
                .iter()
                .any(|c| c.starts_with("service_settings.spotify.anti_ban.daily_download_cap: ")),
            "the harmless change should still be readable: {changes:?}"
        );
    }

    #[test]
    fn an_ordinary_setting_is_still_logged_with_its_values() {
        let old = AppSettings::default();
        let new = AppSettings {
            output_path: "/Users/me/Music".to_string(),
            ..AppSettings::default()
        };
        let changes = diff_settings(&old, &new);
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert!(changes[0].starts_with("output_path: "), "{changes:?}");
        assert!(changes[0].ends_with("→ /Users/me/Music"), "{changes:?}");
    }

    /// A settings export leaves out every credential-bearing setting,
    /// including the wrapper-v2 address and the per-service ones, which it
    /// used to write out in full (#1215, finding 3). Each is set to
    /// something, exported, and must come back empty.
    #[test]
    fn a_settings_export_clears_every_credential_bearing_setting() {
        let mut s = crate::models::settings::AppSettings::default();
        let secret = "http://me:pw@127.0.0.1:1/?token=abc".to_string();
        s.cookies_path = Some("/Users/me/cookies.txt".into());
        s.wrapper_account_url = secret.clone();
        s.wrapper_url = secret;
        s.musickit_team_id = Some("TEAM123456".into());
        s.musickit_key_id = Some("KEY1234567".into());
        s.acoustid_api_key = "acoustid".into();
        s.odesli_api_key = "odesli".into();
        s.prd_path = "/Users/me/device.prd".into();
        s.service_settings.apple_music.cookies_path = Some("/Users/me/am.txt".into());
        s.service_settings.apple_music.musickit_team_id = Some("TEAM123456".into());
        s.service_settings.apple_music.musickit_key_id = Some("KEY1234567".into());
        s.service_settings.spotify.cookies_path = Some("/Users/me/sp.txt".into());
        s.service_settings.spotify.wvd_path = Some("/Users/me/device.wvd".into());
        s.service_settings.spotify.spotify_dll_path = Some("/Users/me/x.dll".into());
        s.service_settings.youtube.cookies_path = Some("/Users/me/yt.txt".into());

        clear_sensitive_fields(&mut s);

        assert!(s.cookies_path.is_none());
        assert!(s.wrapper_account_url.is_empty());
        assert!(
            s.wrapper_url.is_empty(),
            "the wrapper-v2 address was exported"
        );
        assert!(s.musickit_team_id.is_none() && s.musickit_key_id.is_none());
        assert!(s.acoustid_api_key.is_empty() && s.odesli_api_key.is_empty());
        assert!(s.prd_path.is_empty());
        let svc = &s.service_settings;
        assert!(svc.apple_music.cookies_path.is_none());
        assert!(svc.apple_music.musickit_team_id.is_none());
        assert!(svc.apple_music.musickit_key_id.is_none());
        assert!(svc.spotify.cookies_path.is_none());
        assert!(svc.spotify.wvd_path.is_none());
        assert!(svc.spotify.spotify_dll_path.is_none());
        assert!(svc.youtube.cookies_path.is_none());
    }

    // ── Coverage: every text setting is handled on import (#229) ────────
    //
    // The point of this test is that a NEW text setting cannot be added
    // without somebody deciding what an imported file may do to it. Every
    // text value in the settings (found by reading the settings as JSON, so
    // nested per-service settings and lists are included) is filled with a
    // hostile value, run through both import steps, and must come out with
    // no line breaks, no longer than the longest limit, and (for lists)
    // no more than 50 entries -- or be on the exempt list below with a
    // reason.

    /// Settings whose text is not cleaned by the two import steps, and why
    /// that is acceptable. A value that is not valid for its setting (a
    /// closed list such as a codec name) is refused when the file is read,
    /// so those never appear here.
    const IMPORT_EXEMPT_TEXT_SETTINGS: &[(&str, &str)] = &[];

    fn hostile_text() -> String {
        format!("evil\r\nkey = injected\n{}", "\u{e9}".repeat(3000))
    }

    /// Every place in `value` that holds text (or an empty optional, or a
    /// list of text), as a JSON pointer.
    fn text_leaf_pointers(value: &serde_json::Value, at: String, out: &mut Vec<String>) {
        match value {
            serde_json::Value::String(_) | serde_json::Value::Null => out.push(at),
            serde_json::Value::Array(items) => {
                if items.iter().all(|i| i.is_string()) {
                    out.push(at);
                }
            }
            serde_json::Value::Object(map) => {
                for (k, v) in map {
                    text_leaf_pointers(v, format!("{at}/{k}"), out);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn the_hidden_staging_switch_is_not_importable_or_undone_by_save() {
        use crate::models::settings::AppSettings;
        let off = AppSettings::default();
        let on = AppSettings {
            staging_enabled: true,
            ..Default::default()
        };
        let mut imported = on.clone();
        preserve_local_only_settings(&mut imported, &off);
        assert!(!imported.staging_enabled);
        let mut imported = off.clone();
        preserve_local_only_settings(&mut imported, &on);
        assert!(imported.staging_enabled);

        let mut saved = off.clone();
        keep_fields_the_settings_screen_cannot_change(&mut saved, Some(&on), None);
        assert!(saved.staging_enabled);
        let mut saved = on.clone();
        keep_fields_the_settings_screen_cannot_change(&mut saved, None, None);
        assert!(!saved.staging_enabled);
    }

    #[test]
    fn every_text_setting_is_handled_on_import() {
        let defaults = crate::models::settings::AppSettings::default();
        let base = serde_json::to_value(&defaults).unwrap();
        let mut pointers = Vec::new();
        text_leaf_pointers(&base, String::new(), &mut pointers);
        assert!(pointers.len() > 20, "the walk found too few text settings");

        let mut unhandled = Vec::new();
        let mut checked = 0;
        for pointer in pointers {
            let is_list = base.pointer(&pointer).is_some_and(|v| v.is_array());
            let hostile = if is_list {
                serde_json::json!((0..80).map(|_| hostile_text()).collect::<Vec<_>>())
            } else {
                serde_json::json!(hostile_text())
            };
            let mut doc = base.clone();
            *doc.pointer_mut(&pointer).unwrap() = hostile;
            // A value the setting's own type refuses (a closed list, or an
            // optional that is not text) never gets past reading the file.
            let Ok(mut imported) =
                serde_json::from_value::<crate::models::settings::AppSettings>(doc)
            else {
                continue;
            };
            checked += 1;
            sanitize_imported_settings(&mut imported);
            preserve_local_only_settings(&mut imported, &defaults);
            let after = serde_json::to_value(&imported).unwrap();
            let got = after.pointer(&pointer).cloned().unwrap_or_default();
            let clean = |s: &str| !s.contains(['\n', '\r']) && s.len() <= 2048;
            let ok = match &got {
                serde_json::Value::String(s) => clean(s),
                serde_json::Value::Array(a) => {
                    a.len() <= 50 && a.iter().all(|i| i.as_str().is_some_and(clean))
                }
                _ => true,
            };
            if !ok
                && !IMPORT_EXEMPT_TEXT_SETTINGS
                    .iter()
                    .any(|(n, _)| *n == pointer)
            {
                unhandled.push(pointer);
            }
        }
        assert!(checked > 20, "too few text settings were exercised");
        assert!(
            unhandled.is_empty(),
            "these text settings come through an import unchecked; clean them in \
             sanitize_imported_settings, keep them local in preserve_local_only_settings, \
             or add them to IMPORT_EXEMPT_TEXT_SETTINGS with a reason: {unhandled:?}"
        );
    }

    #[test]
    fn closed_text_settings_fall_back_when_imported_with_other_words() {
        let mut s = crate::models::settings::AppSettings {
            default_video_remux_format: "exe".into(),
            theme_override: Some("<script>".into()),
            colour_blind_mode: "rainbow".into(),
            ..Default::default()
        };
        sanitize_imported_settings(&mut s);
        let d = crate::models::settings::AppSettings::default();
        assert_eq!(s.default_video_remux_format, d.default_video_remux_format);
        assert!(s.theme_override.is_none());
        assert_eq!(s.colour_blind_mode, "");

        // Every word the page can write round-trips.
        for f in VALID_REMUX_FORMATS {
            let mut x = crate::models::settings::AppSettings {
                default_video_remux_format: (*f).into(),
                ..Default::default()
            };
            sanitize_imported_settings(&mut x);
            assert_eq!(x.default_video_remux_format, *f);
        }
        for m in VALID_COLOUR_BLIND_MODES {
            let mut x = crate::models::settings::AppSettings {
                colour_blind_mode: (*m).into(),
                ..Default::default()
            };
            sanitize_imported_settings(&mut x);
            assert_eq!(x.colour_blind_mode, *m);
        }
        let mut n = crate::models::settings::AppSettings {
            colour_blind_mode: "none".into(),
            ..Default::default()
        };
        sanitize_imported_settings(&mut n);
        assert_eq!(n.colour_blind_mode, "");

        // The legitimate words are left alone.
        let mut ok = crate::models::settings::AppSettings {
            default_video_remux_format: "mp4".into(),
            theme_override: Some("dark".into()),
            colour_blind_mode: "tritanopia".into(),
            ..Default::default()
        };
        sanitize_imported_settings(&mut ok);
        assert_eq!(ok.default_video_remux_format, "mp4");
        assert_eq!(ok.theme_override.as_deref(), Some("dark"));
        assert_eq!(ok.colour_blind_mode, "tritanopia");
    }

    #[test]
    fn long_templates_and_service_text_are_cut_on_import() {
        let mut s = crate::models::settings::AppSettings {
            playlist_folder_template: format!("a\n{}", "b".repeat(2000)),
            ..Default::default()
        };
        s.service_settings.apple_music.storefront = "us\nx".repeat(20);
        s.service_settings.spotify.session_type = Some("web\n".repeat(50));
        sanitize_imported_settings(&mut s);
        assert!(s.playlist_folder_template.len() <= 512);
        assert!(!s.playlist_folder_template.contains('\n'));
        assert!(s.service_settings.apple_music.storefront.len() <= 10);
        assert!(!s.service_settings.apple_music.storefront.contains('\n'));
        let st = s.service_settings.spotify.session_type.unwrap();
        assert!(st.len() <= 32 && !st.contains('\n'));
    }

    #[test]
    fn an_imported_file_cannot_set_the_last_seen_version() {
        let mut imported = crate::models::settings::AppSettings {
            last_seen_version: "99.0.0".into(),
            ..Default::default()
        };
        let current = crate::models::settings::AppSettings {
            last_seen_version: "1.2.3".into(),
            ..Default::default()
        };
        preserve_local_only_settings(&mut imported, &current);
        assert_eq!(imported.last_seen_version, "1.2.3");
    }
}
