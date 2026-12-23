// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License.
//
// IPC surface for the .meedyabundle profile export/import format
// (#876 P2 + P3 + P5).
//
// P2 (this commit): the `export_profile` command — opens a save
// dialog, builds the bundle from the current install's state, writes
// it. Granular content selection via `ExportProfileOptions`.
//
// P3 lands the `import_profile` command + the import wizard
// component (multi-step React flow). The Settings UI gets BOTH
// Export and Import buttons (per maintainer note: "allow the user
// to manually import a .meedyabundle file in Settings" — covered
// here by the Settings-driven path; P5 adds the first-launch
// auto-detect convenience flow).
//
// Credentials encryption (P4) is NOT in this commit. The
// `include_credentials` flag is accepted for forward compatibility
// but currently routes to a stub that adds an empty placeholder.
// P4 will wire AES-256-GCM + PBKDF2 + password entry behind that
// flag without changing the IPC shape.

use std::path::PathBuf;

use dirs as dirs_crate;
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

use crate::services::profile_bundle::credentials::{
    decrypt_credentials, encrypt_credentials, EncryptedCredentials, KdfParams,
};
use crate::services::profile_bundle::{
    entry, BundleMeta, BundleReader, BundleSection, BundleWriter,
};
use crate::utils::activity_log::emit_app_log;

/// Frontend-supplied options controlling which OPTIONAL sections the
/// bundle should include. The REQUIRED `settings.json` +
/// `settings.json.sha256` are always present.
///
/// Defaults are conservative: queue + history included (small,
/// commonly wanted), everything else opt-in.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ExportProfileOptions {
    #[serde(default = "default_true")]
    pub include_queue: bool,
    #[serde(default = "default_true")]
    pub include_history: bool,
    /// Include the SQLite download index (#875 EPIC A foundation).
    /// When `true` and the DB exists, the entire `meedyadl.db` file
    /// is embedded — the receiving install gets the full indexed
    /// download record + activity log without needing to re-ingest.
    #[serde(default)]
    pub include_database: bool,
    /// Embed cookies + MusicKit + web-player-token credentials,
    /// encrypted at rest under [`Self::credentials_password`]
    /// (#876 P4). Bundle is rejected with a clear error if this
    /// is set but the password is empty/None.
    #[serde(default)]
    pub include_credentials: bool,
    /// Password supplied by the user via the export modal. Used
    /// to derive the encryption key (PBKDF2-HMAC-SHA256). Stored
    /// neither on disk nor in memory beyond this call — the
    /// frontend never re-sends it.
    #[serde(default)]
    pub credentials_password: Option<String>,
    /// Include the on-disk JSONL activity-log files. Opt-in
    /// because the forensic record can be MBs.
    #[serde(default)]
    pub include_activity_log: bool,
    /// Include every `manifest.meedyadl` under the configured
    /// output directory. Opt-in because a 50,000-track library's
    /// manifest set is substantial.
    #[serde(default)]
    pub include_manifests: bool,
    /// Optional free-form note set by the user (e.g.,
    /// "Pre-MacBook-Pro replacement export, 2026-05-25").
    #[serde(default)]
    pub note: Option<String>,
}

/// Serde default that makes an omitted flag mean `true`
/// (`#[serde(default = "default_true")]`).
/// See: https://serde.rs/attr-default.html
fn default_true() -> bool {
    true
}

/// Result returned to the frontend on a successful export.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ExportProfileResult {
    /// Absolute path the bundle was written to.
    pub path: String,
    /// Size of the resulting `.meedyabundle` file, in bytes.
    pub size_bytes: u64,
    /// List of optional section names that were actually included.
    pub sections: Vec<String>,
}

/// Export the current install's profile to a `.meedyabundle` file
/// (#876 P2). Opens a native save dialog, builds the bundle, writes
/// it, emits a `[System]` activity-log line.
#[tauri::command]
pub async fn export_profile(
    app: AppHandle,
    options: ExportProfileOptions,
) -> Result<ExportProfileResult, String> {
    let app_data_dir = crate::utils::platform::get_app_data_dir(&app);
    let crate_version = env!("CARGO_PKG_VERSION");

    let mut meta = BundleMeta::new_for_export(crate_version);
    meta.note = options.note.clone();
    let mut writer = BundleWriter::new(meta);

    // settings.json + sha256 sidecar — REQUIRED.
    //
    // Security (F4): when credentials are NOT also being embedded
    // (encrypted, under a user-set password), the plaintext settings.json
    // entry must not carry cleartext secrets (AcoustID key, wrapper
    // URLs, MusicKit team/key IDs) or the operator's account name baked
    // into paths — otherwise the bundle leaks in cleartext exactly what
    // "include credentials" is supposed to gate behind a password.
    // Reuses the diagnostic-bundle composer's redaction (#572) as the
    // single source of truth for "what counts as sensitive" in a
    // settings snapshot. When credentials ARE included, the raw file is
    // embedded as before (the user has already opted into exporting
    // secrets and set an encryption password for the dedicated
    // credentials section).
    let (settings_bytes, sha256_hex) = if options.include_credentials {
        let settings_path = app_data_dir.join("settings.json");
        let bytes = std::fs::read(&settings_path)
            .map_err(|e| format!("Failed to read settings.json: {e}"))?;
        let sha256_path = app_data_dir.join("settings.json.sha256");
        let hex = std::fs::read_to_string(&sha256_path).unwrap_or_default();
        (bytes, hex.trim().to_string())
    } else {
        let redacted = crate::services::diagnostic_bundle::collect_redacted_settings(&app)
            .map_err(|e| format!("Failed to read settings.json: {e}"))?;
        let hex = {
            use sha2::{Digest, Sha256};
            let mut hasher = Sha256::new();
            hasher.update(redacted.as_bytes());
            crate::utils::archive::hex_lower(&hasher.finalize())
        };
        (redacted.into_bytes(), hex)
    };
    writer.add_settings(settings_bytes, sha256_hex);

    // queue.json — OPTIONAL, default ON.
    if options.include_queue {
        if let Ok(bytes) = std::fs::read(app_data_dir.join("queue.json")) {
            writer.add_optional_file(entry::QUEUE, bytes);
            writer.declare_section(BundleSection::Queue);
        }
    }

    // history.json — OPTIONAL, default ON.
    if options.include_history {
        if let Ok(bytes) = std::fs::read(app_data_dir.join("history.json")) {
            writer.add_optional_file(entry::HISTORY, bytes);
            writer.declare_section(BundleSection::History);
        }
    }

    // SQLite database — OPTIONAL, default OFF (#875 M5 + #876 P6).
    if options.include_database {
        let db_path = app_data_dir.join("meedyadl.db");
        if db_path.exists() {
            if let Err(e) = writer.add_database_from_disk(&db_path) {
                log::warn!("export_profile: failed to embed DB (continuing without): {e}");
            }
        }
    }

    // Activity-log JSONL files — OPTIONAL, default OFF.
    if options.include_activity_log {
        let log_dir = app_data_dir.join("logs");
        if let Ok(entries) = std::fs::read_dir(&log_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                let name = match p.file_name().and_then(|n| n.to_str()) {
                    Some(n) if n.starts_with("activity-") && n.ends_with(".log") => n.to_string(),
                    _ => continue,
                };
                if let Ok(bytes) = std::fs::read(&p) {
                    writer
                        .add_optional_file(format!("{}{name}", entry::ACTIVITY_LOG_PREFIX), bytes);
                }
            }
            writer.declare_section(BundleSection::ActivityLog);
        }
    }

    // Manifests — OPTIONAL, default OFF (can be huge).
    if options.include_manifests {
        let settings = crate::services::config_service::load_settings(&app)?;
        let root = std::path::Path::new(&settings.output_path);
        if root.is_dir() {
            collect_manifests_into_bundle(root, &mut writer);
        }
    }

    // Credentials encryption (#876 P4).
    //
    // Collects whatever credentials the install has wired up
    // (cookies file content + MusicKit JWT private key + the
    // web-player developer token from the keychain), serialises to
    // a JSON blob, and AES-256-GCM-encrypts it under a PBKDF2-
    // derived key from the user-supplied password. Two files are
    // added to the archive: `credentials.encrypted` (ciphertext +
    // 16-byte GCM tag) and `credentials.kdf-params.json` (salt +
    // nonce + iteration count).
    //
    // The password is **never persisted** — it only exists for the
    // lifetime of this function call. If the user forgets it the
    // credentials are unrecoverable; the rest of the bundle still
    // imports cleanly and the user re-imports cookies / re-enters
    // MusicKit on the new install.
    if options.include_credentials {
        // No password (or an empty one) refuses. Written without a stand-in
        // empty string, so no fixed value can ever reach the encryption.
        let Some(password) = options
            .credentials_password
            .as_deref()
            .filter(|p| !p.is_empty())
        else {
            return Err(
                "Credentials cannot be included without a password — set a password in the export dialog.".to_string(),
            );
        };
        // On a blocking thread: reading the saved keys may wait for the
        // secure store.
        let blob_app = app.clone();
        let collected = tokio::task::spawn_blocking(move || collect_credentials_blob(&blob_app))
            .await
            .map_err(|e| format!("The saved-key task stopped unexpectedly: {e}"))?;
        match collected {
            Ok(plaintext) if !plaintext.is_empty() => {
                let encrypted = encrypt_credentials(password, &plaintext)
                    .map_err(|e| format!("Failed to encrypt credentials: {e}"))?;
                let EncryptedCredentials {
                    ciphertext,
                    kdf_params,
                } = encrypted;
                let kdf_json = serde_json::to_vec(&kdf_params)
                    .map_err(|e| format!("Failed to serialise credentials KDF params: {e}"))?;
                writer.add_optional_file(entry::CREDENTIALS, ciphertext);
                writer.add_optional_file(entry::CREDENTIALS_KDF, kdf_json);
                writer.declare_section(BundleSection::Credentials);
            }
            Ok(_) => {
                log::info!(
                    "export_profile: include_credentials=true but install has no credentials to embed (no cookies, no MusicKit private key, no web-player token). Skipping section."
                );
            }
            Err(e) => {
                log::warn!(
                    "export_profile: failed to collect credentials blob (skipping section): {e}"
                );
            }
        }
    }

    // Snapshot the section list BEFORE consuming the writer so we
    // can return it to the frontend.
    let sections: Vec<String> = writer
        .meta()
        .contents
        .iter()
        .map(|s| s.as_str().to_string())
        .collect();

    let bytes = writer
        .finalize_to_bytes()
        .map_err(|e| format!("Failed to seal bundle: {e}"))?;

    // Native save dialog.
    let default_name = format!(
        "MeedyaDL-{}-{}.meedyabundle",
        crate_version,
        crate::utils::time_compat::ymd(crate::utils::time_compat::now_utc())
    );
    let file_path = app
        .dialog()
        .file()
        .add_filter("MeedyaDL Bundle", &["meedyabundle"])
        .set_file_name(&default_name)
        .blocking_save_file();

    match file_path {
        Some(p) => {
            let resolved: PathBuf = p
                .as_path()
                .ok_or_else(|| "Failed to resolve bundle path".to_string())?
                .to_path_buf();
            std::fs::write(&resolved, &bytes)
                .map_err(|e| format!("Failed to write bundle: {e}"))?;
            let size_bytes = bytes.len() as u64;
            let path_str = resolved.to_string_lossy().to_string();
            let filename = resolved
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("MeedyaDL.meedyabundle")
                .to_string();
            log::info!(
                "Profile bundle exported to {} ({} bytes, sections: {})",
                filename,
                size_bytes,
                sections.join(", ")
            );
            emit_app_log(
                &app,
                &format!(
                    "Profile bundle exported to {filename} ({} bytes; sections: {})",
                    format_size(size_bytes),
                    if sections.is_empty() {
                        "settings only".to_string()
                    } else {
                        sections.join(", ")
                    },
                ),
            );
            Ok(ExportProfileResult {
                path: path_str,
                size_bytes,
                sections,
            })
        }
        None => Err("Export cancelled".to_string()),
    }
}

/// Recursively walk `root` (depth-limited via the existing fs_walk
/// helper) and add every `manifest.meedyadl` we find to the bundle,
/// preserving the relative path under `manifests/`.
fn collect_manifests_into_bundle(root: &std::path::Path, writer: &mut BundleWriter) {
    let mut count = 0;
    let _ = crate::utils::fs_walk::walk_dir_depth(root, 10, |path| {
        if !path.is_file() {
            return None;
        }
        let name = path.file_name().and_then(|n| n.to_str())?;
        if name != "manifest.meedyadl" && name != ".meedyadl" {
            return None;
        }
        let rel = path.strip_prefix(root).ok()?;
        let archive_path = format!("{}{}", entry::MANIFESTS_PREFIX, rel.to_string_lossy());
        let bytes = std::fs::read(path).ok()?;
        writer.add_optional_file(archive_path, bytes);
        count += 1;
        None::<()>
    });
    if count > 0 {
        writer.declare_section(BundleSection::Manifests);
        log::info!("export_profile: included {count} manifest file(s)");
    }
}

// ============================================================
// P5 — first-launch auto-detect
// ============================================================

/// A `.meedyabundle` file the first-launch wizard discovered on
/// disk, with its preview metadata already fetched. The wizard
/// uses this to render "Found 2 bundles, restore one?" with the
/// version + export-time + section list shown per row.
#[derive(Debug, Clone, serde::Serialize)]
pub struct DiscoveredBundle {
    pub path: String,
    pub size_bytes: u64,
    pub summary: ProfileBundleSummary,
}

/// Scan well-known per-user folders for `.meedyabundle` files
/// (#876 P5). Called by the setup wizard's WelcomeStep on first
/// launch. Returns at most 5 most-recently-modified results so the
/// UI doesn't have to deal with a long list.
///
/// Locations searched:
///   * The OS-standard Downloads folder
///   * The OS-standard Desktop folder
///   * The user's home directory (top level only, no recursion)
///
/// Errors on individual locations are swallowed — a missing
/// Downloads folder shouldn't block the scan. The depth is
/// intentionally shallow (1 level inside each location, no
/// recursion) because users typically drop the bundle directly in
/// Downloads or Desktop.
#[tauri::command]
pub async fn scan_for_bundles() -> Result<Vec<DiscoveredBundle>, String> {
    let candidates = collect_scan_locations();
    let mut found: Vec<(PathBuf, std::time::SystemTime, u64)> = Vec::new();
    for dir in candidates {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) != Some("meedyabundle") {
                continue;
            }
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let mtime = meta
                .modified()
                .unwrap_or_else(|_| std::time::SystemTime::now());
            found.push((p, mtime, meta.len()));
        }
    }
    // Newest first, capped at 5. `sort_by_key` with `Reverse` is the
    // clippy-preferred form when the closure's body is just a `cmp`
    // on a single field — `cargo clippy -- -D warnings` enforces
    // `clippy::unnecessary_sort_by` from Rust 1.96+.
    found.sort_by_key(|b| std::cmp::Reverse(b.1));
    found.truncate(5);

    let mut out = Vec::with_capacity(found.len());
    for (path, _mtime, size) in found {
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(_) => continue,
        };
        let reader = match BundleReader::from_bytes(bytes) {
            Ok(r) => r,
            Err(_) => continue, // corrupt / wrong-version bundle — skip
        };
        let m = reader.meta().clone();
        let produced_by_this_app = m.is_produced_by_this_app();
        out.push(DiscoveredBundle {
            path: path.to_string_lossy().to_string(),
            size_bytes: size,
            summary: ProfileBundleSummary {
                bundle_version: m.bundle_version,
                producer: m.producer,
                producer_version: m.producer_version,
                producer_platform: m.producer_platform,
                exported_at: m.exported_at,
                exported_by: m.exported_by,
                note: m.note,
                sections: m.contents.iter().map(|s| s.as_str().to_string()).collect(),
                source_path: path.to_string_lossy().to_string(),
                produced_by_this_app,
            },
        });
    }
    Ok(out)
}

/// Resolve the set of directories `scan_for_bundles` walks. Pulled
/// into its own helper so unit-test scaffolding can substitute its
/// own list (if we ever add a test harness that doesn't depend on
/// the real Downloads folder).
fn collect_scan_locations() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(p) = dirs_crate::download_dir() {
        dirs.push(p);
    }
    if let Some(p) = dirs_crate::desktop_dir() {
        dirs.push(p);
    }
    if let Some(p) = dirs_crate::home_dir() {
        dirs.push(p);
    }
    dirs
}

/// JSON-shaped credentials blob persisted inside the encrypted
/// `credentials.encrypted` archive entry. Three OPTIONAL fields —
/// the install may have any subset of them populated. Fields
/// missing from the blob (`None`) on import mean "don't touch the
/// existing keychain entry on this install" so re-importing a
/// partial bundle doesn't accidentally clear other credentials.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct CredentialsBlobV1 {
    /// Raw content of the Netscape-format cookies file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cookies_file: Option<String>,
    /// MusicKit private key (PEM PKCS8) from the keychain. The
    /// public team_id / key_id IDs travel inside settings.json,
    /// not here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    musickit_private_key: Option<String>,
    /// Web-player developer token from the keychain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    webplayer_developer_token: Option<String>,
}

/// Read the install's credentials from disk and the saved keys and
/// JSON-serialise them. Returns `Ok(Vec::new())` (empty blob)
/// when the install has no credentials at all — caller can
/// short-circuit without adding the credentials section.
fn collect_credentials_blob(app: &AppHandle) -> Result<Vec<u8>, String> {
    let settings = crate::services::config_service::load_settings(app)?;
    let mut blob = CredentialsBlobV1::default();

    if let Some(ref cookies_path) = settings.cookies_path {
        if let Ok(contents) = std::fs::read_to_string(cookies_path) {
            if !contents.trim().is_empty() {
                blob.cookies_file = Some(contents);
            }
        }
    }

    if let Ok(Some(pem)) = crate::services::apple_music_api::get_private_key_from_keychain() {
        if !pem.trim().is_empty() {
            blob.musickit_private_key = Some(pem);
        }
    }

    if let Ok(Some(token)) = crate::services::apple_music_api::get_webplayer_token_from_keychain() {
        if !token.trim().is_empty() {
            blob.webplayer_developer_token = Some(token);
        }
    }

    if blob.cookies_file.is_none()
        && blob.musickit_private_key.is_none()
        && blob.webplayer_developer_token.is_none()
    {
        return Ok(Vec::new());
    }
    serde_json::to_vec(&blob).map_err(|e| format!("Failed to serialise credentials blob: {e}"))
}

/// Restore the credentials blob into the install: cookies file
/// gets written to `anchor_settings.cookies_path` (or a default
/// `{app_data}/cookies.txt` if unset), private key + web-player
/// token get saved again in the store in use. Called by the
/// import path on the user's confirmation of the credentials
/// section.
///
/// `anchor_settings` MUST be the PRE-IMPORT settings snapshot (F1) —
/// never a fresh settings load, which by the time credentials are
/// restored may already reflect the just-imported settings.json.
fn restore_credentials_blob(
    app: &AppHandle,
    json_bytes: &[u8],
    anchor_settings: &crate::models::settings::AppSettings,
) -> Result<(), String> {
    let blob: CredentialsBlobV1 = serde_json::from_slice(json_bytes)
        .map_err(|e| format!("Bundle credentials JSON malformed: {e}"))?;

    if let Some(content) = blob.cookies_file {
        let path: PathBuf = match anchor_settings.cookies_path.as_deref() {
            Some(p) if !p.is_empty() => PathBuf::from(p),
            _ => crate::utils::platform::get_app_data_dir(app).join("cookies.txt"),
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        // Private: the cookies are a signed-in Apple Music session.
        crate::utils::atomic_write::atomic_write_private(
            &path,
            content.as_bytes(),
            "cookies file",
        )?;
    }

    if let Some(pem) = blob.musickit_private_key {
        crate::services::apple_music_api::store_private_key_in_keychain(&pem)?;
    }

    if let Some(token) = blob.webplayer_developer_token {
        crate::services::apple_music_api::store_webplayer_token_in_keychain(&token)?;
    }

    Ok(())
}

/// Decides which of a restored profile's settings are kept and which are
/// this machine's, and checks what it keeps.
///
/// Three things, in an order that matters:
///
/// 1. The bundle's Apple Music identifiers are read FIRST, because step
///    two replaces them.
/// 2. The shared list runs — the same one the ordinary settings import
///    uses, which keeps every path and credential that belongs to this
///    machine rather than to whoever made the bundle.
/// 3. Two values are then put back deliberately: the download folder
///    stays as this install has it, because a bundle is a restore onto a
///    machine that already has its own folders; and the Apple Music
///    identifiers come from the bundle, because its key does too and a
///    key without its matching identifiers does not work.
///
/// The identifiers are checked here, not left to the save. A reviewer
/// found this route going through a save that does no checking, beneath
/// a comment claiming it did.
///
/// Two details worth keeping, both noted by that reviewer as useful
/// things earlier comment deletions had taken with them:
///
/// * The identifiers that matter are the TOP-LEVEL pair. There are
///   per-service copies of the same names which nothing reads — an
///   earlier attempt at this edited those and therefore did nothing.
/// * A bundle export replaces the account name in file paths with a
///   placeholder, which is part of why the download folder is taken
///   from this install rather than from the bundle.
///
/// **Why this is a function at all.** The sequence lived inline, and its
/// test reimplemented it — so the test passed against a version of the
/// real code that did nothing, which is exactly the fault it was written
/// to catch. A reviewer pointed that out. Both now call this.
///
/// # What it deliberately does NOT do
///
/// It does not check whether the bundle contains a key. Restore the
/// settings without the credentials and the bundle's identifiers arrive
/// beside the key already installed. That is the person choosing one and
/// not the other; every attempt to be cleverer about it produced a worse
/// fault than the one it fixed.
fn apply_bundle_settings_rules(
    imported: &mut crate::models::settings::AppSettings,
    pre_import: &crate::models::settings::AppSettings,
) -> Result<(), String> {
    // 1. Before the shared list can replace them.
    let bundle_team_id = imported.musickit_team_id.clone();
    let bundle_key_id = imported.musickit_key_id.clone();

    // 2.
    crate::commands::settings::preserve_local_only_settings(imported, pre_import);

    // 3.
    imported.output_path = pre_import.output_path.clone();
    imported.musickit_team_id =
        crate::commands::settings::normalise_musickit_id("MusicKit Team ID", bundle_team_id)?;
    imported.musickit_key_id =
        crate::commands::settings::normalise_musickit_id("MusicKit Key ID", bundle_key_id)?;

    Ok(())
}

/// Turns a byte count into short text for the activity log, for example
/// `1.50 MB`. Uses 1024-based units; below 1 KB it says `N bytes`.
fn format_size(bytes: u64) -> String {
    // One kilobyte, counted the 1024 way.
    const KB: u64 = 1024;
    // One megabyte, counted the 1024 way.
    const MB: u64 = 1024 * 1024;
    if bytes >= MB {
        format!("{:.2} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.2} KB", bytes as f64 / KB as f64)
    } else {
        format!("{bytes} bytes")
    }
}

// ============================================================
// P3 — import flow (peek + import)
// ============================================================

/// Lightweight summary of a bundle's metadata + present sections.
/// Returned by [`peek_profile_bundle`] so the import wizard can
/// show the user what's about to be imported before they confirm.
///
/// Mirrors the brand-wide [`BundleMeta`] schema: the `producer` /
/// `producer_version` / `producer_platform` fields identify the
/// MeedyaSuite app that wrote the bundle. The frontend uses
/// `producer` to surface a "this bundle was produced by a
/// different app" warning if it doesn't match our `PRODUCER_ID`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ProfileBundleSummary {
    pub bundle_version: u32,
    pub producer: String,
    pub producer_version: String,
    pub producer_platform: String,
    pub exported_at: String,
    pub exported_by: Option<String>,
    pub note: Option<String>,
    /// OPTIONAL sections present in the bundle, in the canonical
    /// snake_case names (matches `BundleSection::as_str()`).
    pub sections: Vec<String>,
    /// Resolved absolute path of the inspected bundle. Echoed back
    /// so the frontend can pass it to `import_profile` without
    /// re-prompting.
    pub source_path: String,
    /// Whether the bundle's producer matches this app's
    /// [`crate::services::profile_bundle::PRODUCER_ID`]. The import
    /// wizard renders a warning if false (importing a bundle from
    /// MeedyaConverter into MeedyaDL would silently skip every
    /// section because the names don't overlap — better to flag it
    /// loudly).
    pub produced_by_this_app: bool,
}

/// Open a `.meedyabundle` for inspection without extracting anything.
/// Used by the import wizard's first step to show metadata + the
/// section checklist before the user confirms.
#[tauri::command]
pub async fn peek_profile_bundle(
    path: Option<String>,
    app: AppHandle,
) -> Result<ProfileBundleSummary, String> {
    let resolved = match path {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => {
            // No path supplied — open a native picker.
            let picked = app
                .dialog()
                .file()
                .add_filter("MeedyaDL Bundle", &["meedyabundle"])
                .blocking_pick_file();
            match picked {
                Some(fp) => fp
                    .as_path()
                    .ok_or_else(|| "Failed to resolve bundle path".to_string())?
                    .to_path_buf(),
                None => return Err("Import cancelled".to_string()),
            }
        }
    };

    let bytes = std::fs::read(&resolved).map_err(|e| format!("Failed to read bundle file: {e}"))?;
    let reader =
        BundleReader::from_bytes(bytes).map_err(|e| format!("Failed to open bundle: {e}"))?;
    let meta = reader.meta().clone();
    let produced_by_this_app = meta.is_produced_by_this_app();

    Ok(ProfileBundleSummary {
        bundle_version: meta.bundle_version,
        producer: meta.producer,
        producer_version: meta.producer_version,
        producer_platform: meta.producer_platform,
        exported_at: meta.exported_at,
        exported_by: meta.exported_by,
        note: meta.note,
        sections: meta
            .contents
            .iter()
            .map(|s| s.as_str().to_string())
            .collect(),
        source_path: resolved.to_string_lossy().to_string(),
        produced_by_this_app,
    })
}

/// Conflict-resolution choice for sections that have an existing
/// equivalent in the destination install. **Settings** is always
/// `Replace` (we don't merge JSON schema-blindly). For other
/// sections the user picks per-section.
#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportConflictAction {
    /// Don't touch the existing file. The bundle's payload is
    /// ignored for this section.
    Skip,
    /// Overwrite the existing file with the bundle's payload.
    Replace,
}

/// Options for `import_profile`. Mirrors the per-section structure
/// of `ExportProfileOptions` but each switch is a
/// [`ImportConflictAction`] so the user can choose Skip vs Replace
/// per section.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ImportProfileOptions {
    /// Path to the bundle file. Required — call
    /// `peek_profile_bundle` first to surface this from the picker.
    pub source_path: String,
    /// Always `Replace` for settings; the field exists for shape
    /// symmetry with the rest of the section toggles.
    #[serde(default = "default_replace")]
    pub settings: ImportConflictAction,
    #[serde(default = "default_skip")]
    pub queue: ImportConflictAction,
    #[serde(default = "default_skip")]
    pub history: ImportConflictAction,
    #[serde(default = "default_skip")]
    pub database: ImportConflictAction,
    #[serde(default = "default_skip")]
    pub activity_log: ImportConflictAction,
    #[serde(default = "default_skip")]
    pub manifests: ImportConflictAction,
    /// When set + the bundle has credentials, the user-supplied
    /// password is used to decrypt them + the keychain is updated
    /// (#876 P4). When credentials are present and the action is
    /// Replace but the password is missing/wrong the import
    /// returns a typed error so the frontend can re-prompt.
    #[serde(default = "default_skip")]
    pub credentials: ImportConflictAction,
    /// Password for credential decryption. Only inspected when
    /// `credentials == Replace` and the bundle declares a
    /// Credentials section.
    #[serde(default)]
    pub credentials_password: Option<String>,
}

/// Serde default for a conflict choice: leave the existing item alone.
/// See: https://serde.rs/attr-default.html
fn default_skip() -> ImportConflictAction {
    ImportConflictAction::Skip
}
/// Serde default for a conflict choice: replace the existing item.
/// See: https://serde.rs/attr-default.html
fn default_replace() -> ImportConflictAction {
    ImportConflictAction::Replace
}

/// Per-section result returned by `import_profile`. Lets the
/// frontend show "restored 3 sections, skipped 2".
#[derive(Debug, Clone, serde::Serialize)]
pub struct ImportProfileResult {
    pub settings_restored: bool,
    pub queue_restored: bool,
    pub history_restored: bool,
    pub database_restored: bool,
    pub activity_log_files_restored: usize,
    pub manifests_restored: usize,
    /// True when the bundle declared credentials but P4 hasn't
    /// landed yet — the frontend shows a warning that credentials
    /// were skipped.
    pub credentials_skipped_p4: bool,
}

/// Import a `.meedyabundle` into the current install (#876 P3).
///
/// Per-section behaviour is controlled by [`ImportProfileOptions`].
/// Settings is always restored when present in the bundle (the
/// shape symmetry exists for future P4-credential interaction).
/// Manifests + activity-log files are written back to their
/// expected locations (output dir + logs dir). The SQLite
/// database is restored via the M5 helper.
///
/// The caller is responsible for ensuring the app's background
/// tasks (queue processor, activity-log writer) won't trip over
/// in-flight writes during restore — the import wizard surfaces
/// this with a "restart MeedyaDL to apply" toast on completion.
#[tauri::command]
pub async fn import_profile(
    app: AppHandle,
    options: ImportProfileOptions,
) -> Result<ImportProfileResult, String> {
    let app_data_dir = crate::utils::platform::get_app_data_dir(&app);
    let bytes = std::fs::read(&options.source_path)
        .map_err(|e| format!("Failed to read bundle file: {e}"))?;
    let mut reader =
        BundleReader::from_bytes(bytes).map_err(|e| format!("Failed to open bundle: {e}"))?;

    // Security (F1): snapshot the CURRENT (pre-import) settings BEFORE
    // any bundle content is written to disk. A bundle's settings.json is
    // attacker-controllable (a crafted export, a tampered file shared
    // out-of-band, or a legitimate export from a compromised install).
    // Every later restore step in this function that needs a filesystem
    // anchor (the manifests root, the credentials cookies destination)
    // uses THIS snapshot — never a fresh settings load, which after the
    // Settings section below runs would read back whatever was just
    // imported. Anchoring to attacker-supplied `output_path` /
    // `cookies_path` would turn "restore my settings" into an
    // arbitrary-file-write primitive.
    let pre_import_settings =
        crate::services::config_service::load_settings(&app).unwrap_or_default();

    let mut result = ImportProfileResult {
        settings_restored: false,
        queue_restored: false,
        history_restored: false,
        database_restored: false,
        activity_log_files_restored: 0,
        manifests_restored: 0,
        credentials_skipped_p4: false,
    };

    // Settings (REQUIRED entry; restore by default).
    //
    // Security (F1): the bundle's settings.json used to be written to
    // disk VERBATIM. Fix: parse + run it through the same sanitiser
    // `import_settings` (commands/settings.rs) uses for JSON settings
    // imports, then forcibly clamp every security-sensitive field back
    // to the PRE-IMPORT snapshot captured above — a bundle may bring
    // preferences, but never tool paths, the dev-access flag, wrapper
    // endpoints, or the write-anchor paths (`cookies_path`,
    // `output_path`). Persisted via the standard `save_settings` path
    // (regenerates the sha256 sidecar + config.ini + 0600 permissions)
    // instead of trusting the bundle's raw bytes/sidecar.
    if matches!(options.settings, ImportConflictAction::Replace) {
        if let Some(settings_bytes) = reader
            .read_entry(entry::SETTINGS)
            .map_err(|e| format!("Failed to read settings.json from bundle: {e}"))?
        {
            let mut imported: crate::models::settings::AppSettings =
                serde_json::from_slice(&settings_bytes)
                    .map_err(|e| format!("Bundle settings.json is malformed: {e}"))?;
            crate::commands::settings::sanitize_imported_settings(&mut imported);
            // Everything that must never arrive from somebody else's file
            // is clamped to what this install already had — through the
            // SAME function the ordinary settings import uses.
            //
            // This used to be its own shorter list, written out by hand
            // here. It had already fallen behind: it did not mention the
            // MediaInfo path, the PlayReady device file, the per-service
            // paths (one of which is a program the Spotify engine loads),
            // or where the activity log is written. So a bundle could set
            // all of those while an ordinary settings file could not —
            // the same door, left open beside the one that was locked.
            //
            // A reviewer found it. Two lists guarding the same thing is
            // the arrangement that produced the gap; there is now one.

            // One function, called here and by its test, so the test
            // cannot pass against a broken version of this.
            apply_bundle_settings_rules(&mut imported, &pre_import_settings)?;

            crate::services::config_service::save_settings(&app, &imported)
                .map_err(|e| format!("Failed to write settings.json: {e}"))?;
            result.settings_restored = true;
        }
    }

    // Queue.
    if matches!(options.queue, ImportConflictAction::Replace)
        && reader.meta().has(BundleSection::Queue)
    {
        if let Some(bytes) = reader
            .read_entry(entry::QUEUE)
            .map_err(|e| format!("Failed to read queue.json: {e}"))?
        {
            std::fs::write(app_data_dir.join("queue.json"), &bytes)
                .map_err(|e| format!("Failed to write queue.json: {e}"))?;
            result.queue_restored = true;
        }
    }

    // History.
    if matches!(options.history, ImportConflictAction::Replace)
        && reader.meta().has(BundleSection::History)
    {
        if let Some(bytes) = reader
            .read_entry(entry::HISTORY)
            .map_err(|e| format!("Failed to read history.json: {e}"))?
        {
            write_history(&app_data_dir, &bytes)
                .map_err(|e| format!("Failed to write history.json: {e}"))?;
            result.history_restored = true;
        }
    }

    // SQLite database (#875 M5 helper).
    if matches!(options.database, ImportConflictAction::Replace)
        && reader.meta().has(BundleSection::Database)
    {
        let dest = app_data_dir.join("meedyadl.db");
        match reader.extract_database_to(&dest) {
            Ok(true) => {
                result.database_restored = true;
            }
            Ok(false) => {} // Bundle declared section but entry missing — silent skip.
            Err(e) => {
                return Err(format!("Failed to restore database: {e}"));
            }
        }
    }

    // Activity-log JSONL files.
    if matches!(options.activity_log, ImportConflictAction::Replace)
        && reader.meta().has(BundleSection::ActivityLog)
    {
        let log_dir = app_data_dir.join("logs");
        std::fs::create_dir_all(&log_dir).ok();
        let names = collect_archive_entries_with_prefix(&mut reader, entry::ACTIVITY_LOG_PREFIX);
        for name in names {
            if let Some(bytes) = reader
                .read_entry(&name)
                .map_err(|e| format!("Failed to read {name}: {e}"))?
            {
                let basename = name
                    .strip_prefix(entry::ACTIVITY_LOG_PREFIX)
                    .unwrap_or(&name);
                // Zip-Slip defence: skip entries that would escape log_dir.
                let Some(dest) = safe_bundle_dest(&log_dir, basename) else {
                    log::warn!(
                        "Skipping profile-bundle activity-log entry with unsafe path: {basename}"
                    );
                    continue;
                };
                std::fs::write(&dest, &bytes)
                    .map_err(|e| format!("Failed to write activity-log file: {e}"))?;
                result.activity_log_files_restored += 1;
            }
        }
    }

    // Manifests.
    if matches!(options.manifests, ImportConflictAction::Replace)
        && reader.meta().has(BundleSection::Manifests)
    {
        // Security (F1): anchor to the PRE-IMPORT output path, not a
        // fresh settings load — by this point in the function,
        // settings.json on disk may already reflect the just-imported
        // (sanitised, but still bundle-influenced) settings, and
        // `output_path` must stay locked to what THIS install had
        // configured before the import started.
        let root = std::path::PathBuf::from(&pre_import_settings.output_path);
        if !root.exists() {
            std::fs::create_dir_all(&root).ok();
        }
        let names = collect_archive_entries_with_prefix(&mut reader, entry::MANIFESTS_PREFIX);
        for name in names {
            if let Some(bytes) = reader
                .read_entry(&name)
                .map_err(|e| format!("Failed to read {name}: {e}"))?
            {
                let rel = name.strip_prefix(entry::MANIFESTS_PREFIX).unwrap_or(&name);
                // Zip-Slip defence: skip entries that would escape the output root.
                let Some(dest) = safe_bundle_dest(&root, rel) else {
                    log::warn!("Skipping profile-bundle manifest entry with unsafe path: {rel}");
                    continue;
                };
                // Only download records may be restored here. A crafted
                // bundle must never be able to replace a music file, and a
                // link (shortcut) already on disk must never be written
                // through.
                if !is_manifest_file_name(rel) {
                    log::warn!("Skipping profile-bundle entry that is not a manifest: {rel}");
                    continue;
                }
                if std::fs::symlink_metadata(&dest)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false)
                {
                    log::warn!("Skipping profile-bundle manifest over a link: {rel}");
                    continue;
                }
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent).ok();
                }
                std::fs::write(&dest, &bytes)
                    .map_err(|e| format!("Failed to write {}: {e}", dest.display()))?;
                result.manifests_restored += 1;
            }
        }
    }

    // Credentials decryption + restore (#876 P4).
    if matches!(options.credentials, ImportConflictAction::Replace)
        && reader.meta().has(BundleSection::Credentials)
    {
        // No password (or an empty one) refuses. Written without a stand-in
        // empty string, so no fixed value can ever reach the encryption.
        let Some(password) = options
            .credentials_password
            .as_deref()
            .filter(|p| !p.is_empty())
        else {
            return Err(
                "Bundle contains credentials but no password was supplied — set the password and retry the import.".to_string(),
            );
        };
        let ciphertext = reader
            .read_entry(entry::CREDENTIALS)
            .map_err(|e| format!("Failed to read credentials.encrypted: {e}"))?
            .ok_or_else(|| {
                "Bundle declared a credentials section but credentials.encrypted is missing"
                    .to_string()
            })?;
        let kdf_bytes = reader
            .read_entry(entry::CREDENTIALS_KDF)
            .map_err(|e| format!("Failed to read credentials.kdf-params.json: {e}"))?
            .ok_or_else(|| {
                "Bundle declared a credentials section but credentials.kdf-params.json is missing"
                    .to_string()
            })?;
        let kdf_params: KdfParams = serde_json::from_slice(&kdf_bytes)
            .map_err(|e| format!("Bundle KDF params malformed: {e}"))?;
        let plaintext = decrypt_credentials(password, &ciphertext, &kdf_params)
            .map_err(|e| match e {
                crate::services::profile_bundle::credentials::CredentialError::AuthenticationFailed => {
                    "Wrong password (or the bundle's credentials are corrupted).".to_string()
                }
                other => format!("Failed to decrypt credentials: {other}"),
            })?;
        // On a blocking thread: saving the keys may wait for the secure
        // store.
        let restore_app = app.clone();
        let anchor = pre_import_settings.clone();
        tokio::task::spawn_blocking(move || {
            restore_credentials_blob(&restore_app, &plaintext, &anchor)
        })
        .await
        .map_err(|e| format!("The saved-key task stopped unexpectedly: {e}"))??;

        // P4 success path — clear the "skipped" flag (default false) so
        // the frontend doesn't show the misleading "skipped" toast.
        result.credentials_skipped_p4 = false;
    }

    emit_app_log(
        &app,
        &format!(
            "Profile bundle imported: settings={}, queue={}, history={}, database={}, activity_log_files={}, manifests={}, credentials_skipped_p4={}",
            result.settings_restored,
            result.queue_restored,
            result.history_restored,
            result.database_restored,
            result.activity_log_files_restored,
            result.manifests_restored,
            result.credentials_skipped_p4,
        ),
    );

    Ok(result)
}

/// Replaces the history with a bundle's, under the history's lock, so a
/// change being made to it at that moment cannot put the old list back.
fn write_history(app_data_dir: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let _held = crate::services::history_service::hold_history();
    std::fs::write(app_data_dir.join("history.json"), bytes)
}

/// Zip-Slip defence for profile-bundle restore.
///
/// A `.meedyabundle` is a ZIP-family archive whose entry names are fully
/// attacker-controllable, and MeedyaDL auto-discovers bundles from the
/// Downloads folder / OS file-association / drag-drop. The restore loops
/// join each entry's suffix onto a destination root (`{output_path}/` for
/// manifests, `{app_data}/logs/` for activity logs). Without a containment
/// check, an entry named `../../../../.zshrc` (or an absolute path) would
/// let a crafted bundle write arbitrary files outside the intended root —
/// arbitrary file write / code execution.
///
/// This returns the safe joined path, or `None` when `rel` is absolute or
/// contains any `..` component (either of which escapes `base`). Callers
/// must skip `None` entries. Only `Normal` and `CurDir` components are
/// permitted; `ParentDir`, `RootDir`, and `Prefix` are all rejected.
fn safe_bundle_dest(base: &std::path::Path, rel: &str) -> Option<std::path::PathBuf> {
    let rel_path = std::path::Path::new(rel);
    for component in rel_path.components() {
        match component {
            std::path::Component::Normal(_) | std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    Some(base.join(rel_path))
}

/// True only when the last part of `rel` is a MeedyaDL download record
/// (`manifest.meedyadl`, or the older hidden `.meedyadl`). The manifests
/// section of a bundle may hold nothing else.
fn is_manifest_file_name(rel: &str) -> bool {
    if rel.ends_with('/') || rel.ends_with('\\') {
        return false;
    }
    std::path::Path::new(rel)
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n == "manifest.meedyadl" || n == ".meedyadl")
        .unwrap_or(false)
}

/// Helper: enumerate every entry name in the open archive that
/// starts with `prefix`. Used by the activity-log + manifests
/// restore loops which deal with N files under a single section
/// directory.
fn collect_archive_entries_with_prefix(reader: &mut BundleReader, prefix: &str) -> Vec<String> {
    reader.file_names_starting_with(prefix).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_bundles_history_is_written_only_under_the_historys_lock() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("history.json");
        std::fs::write(&file, "live").unwrap();
        let held = crate::services::history_service::hold_history();
        std::thread::scope(|scope| {
            let import = scope.spawn(|| write_history(dir.path(), b"imported"));
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "live");
            drop(held);
            import.join().unwrap().unwrap();
        });
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "imported");
    }

    #[test]
    fn only_manifest_files_may_be_restored_from_a_bundle() {
        use super::is_manifest_file_name;
        assert!(is_manifest_file_name("Artist/Album/manifest.meedyadl"));
        assert!(is_manifest_file_name("manifest.meedyadl"));
        assert!(is_manifest_file_name("Artist/Album/.meedyadl"));
        assert!(!is_manifest_file_name("Artist/Album/01 Song.m4a"));
        assert!(!is_manifest_file_name("Artist/Album/manifest.meedyadl.m4a"));
        assert!(!is_manifest_file_name("Artist/manifest.meedyadl/"));
        assert!(!is_manifest_file_name(""));
    }

    #[test]
    fn a_restored_profile_keeps_its_apple_music_identifiers_with_its_key() {
        // Calls the SAME function the import calls. The previous version
        // of this test wrote out the sequence itself, so it passed
        // against a real version that did nothing — which is the fault
        // it existed to catch. A reviewer said so plainly.
        let mut imported = crate::models::settings::AppSettings {
            musickit_team_id: Some("BUNDLETEAM".to_string()),
            musickit_key_id: Some("BUNDLEKEY1".to_string()),
            output_path: "/Users/them/Music".to_string(),
            cookies_path: Some("/Users/them/cookies.txt".to_string()),
            ..Default::default()
        };
        let local = crate::models::settings::AppSettings {
            musickit_team_id: Some("LOCALTEAM1".to_string()),
            musickit_key_id: Some("LOCALKEY12".to_string()),
            output_path: "/Users/me/Music".to_string(),
            cookies_path: Some("/Users/me/cookies.txt".to_string()),
            ..Default::default()
        };

        apply_bundle_settings_rules(&mut imported, &local).expect("valid identifiers");

        // From the bundle, because the key it restores belongs with them.
        assert_eq!(imported.musickit_team_id, Some("BUNDLETEAM".to_string()));
        assert_eq!(imported.musickit_key_id, Some("BUNDLEKEY1".to_string()));
        // From this machine, because a bundle is restored onto an install
        // that already has its own folders and its own cookies.
        assert_eq!(imported.output_path, "/Users/me/Music");
        assert_eq!(imported.cookies_path, local.cookies_path);
    }

    #[test]
    fn a_malformed_key_identifier_stops_the_restore_too() {
        // The reviewer's own note on the previous tests: every one of
        // them supplied a valid Key ID, so all three would still pass if
        // the checking of that second field were dropped and it were
        // simply assigned. One of the two is not covered by testing the
        // other.
        let mut imported = crate::models::settings::AppSettings {
            musickit_team_id: Some("ABCDE12345".to_string()),
            musickit_key_id: Some("nope".to_string()),
            ..Default::default()
        };
        let err = apply_bundle_settings_rules(
            &mut imported,
            &crate::models::settings::AppSettings::default(),
        )
        .expect_err("a malformed key identifier must stop the restore");
        assert!(
            err.contains("Key ID"),
            "the message should name which one is wrong, got: {err}"
        );
    }

    #[test]
    fn a_malformed_identifier_in_a_bundle_stops_the_restore() {
        // Checked here rather than left to the save: a reviewer found
        // this route going through a save that does no checking, under a
        // comment claiming it did.
        let mut imported = crate::models::settings::AppSettings {
            musickit_team_id: Some("NOT A VALID ONE".to_string()),
            ..Default::default()
        };
        let local = crate::models::settings::AppSettings::default();

        let err = apply_bundle_settings_rules(&mut imported, &local)
            .expect_err("a malformed identifier must stop the restore");
        assert!(
            err.contains("10 uppercase letters/numbers"),
            "the message should say what is wrong, got: {err}"
        );
    }

    #[test]
    fn an_identifier_is_tidied_the_same_way_the_settings_screen_tidies_it() {
        let mut imported = crate::models::settings::AppSettings {
            musickit_team_id: Some("  abcde12345  ".to_string()),
            ..Default::default()
        };
        apply_bundle_settings_rules(
            &mut imported,
            &crate::models::settings::AppSettings::default(),
        )
        .expect("valid once tidied");
        assert_eq!(imported.musickit_team_id, Some("ABCDE12345".to_string()));
    }

    use super::*;

    #[test]
    fn safe_bundle_dest_allows_plain_and_nested_names() {
        let base = std::path::Path::new("/tmp/base");
        assert_eq!(
            safe_bundle_dest(base, "manifest.meedyadl"),
            Some(base.join("manifest.meedyadl"))
        );
        assert_eq!(
            safe_bundle_dest(base, "Artist/Album/manifest.meedyadl"),
            Some(base.join("Artist/Album/manifest.meedyadl"))
        );
        // A leading `./` is harmless and normalises within base.
        assert_eq!(
            safe_bundle_dest(base, "./a.json"),
            Some(base.join("./a.json"))
        );
    }

    #[test]
    fn safe_bundle_dest_rejects_parent_traversal() {
        let base = std::path::Path::new("/tmp/base");
        assert_eq!(safe_bundle_dest(base, "../escape.json"), None);
        assert_eq!(safe_bundle_dest(base, "a/../../escape.json"), None);
        assert_eq!(safe_bundle_dest(base, "../../.zshrc"), None);
    }

    #[test]
    fn safe_bundle_dest_rejects_absolute_paths() {
        let base = std::path::Path::new("/tmp/base");
        assert_eq!(safe_bundle_dest(base, "/etc/passwd"), None);
        // Windows-style absolute/prefix components are also rejected on the
        // platforms that parse them; on unix these parse as Normal segments,
        // which stay contained, so we only assert the unix-absolute case here.
    }

    #[test]
    fn format_size_buckets_correctly() {
        assert_eq!(format_size(500), "500 bytes");
        assert_eq!(format_size(1024), "1.00 KB");
        assert_eq!(format_size(1024 * 1024), "1.00 MB");
        assert_eq!(format_size(2 * 1024 * 1024 + 512 * 1024), "2.50 MB");
    }
}
