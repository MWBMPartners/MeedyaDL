// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Update checking IPC commands.
// Exposes the update_checker service to the frontend for checking
// component versions, upgrading GAMDL, and dismissing update notifications.
//
// ## Architecture
//
// The update system checks multiple components for available updates:
//   1. **GAMDL** - Checked against PyPI (https://pypi.org/pypi/gamdl/json)
//   2. **App** - Checked against GitHub releases (future: Tauri updater)
//   3. **Python** - Checked against python-build-standalone releases
//
// The frontend calls `check_all_updates()` on app startup (if the user has
// `auto_check_updates` enabled in settings) and when the user manually
// triggers an update check from the settings or About page.
//
// GAMDL upgrades are performed in-place via `pip install --upgrade gamdl`
// using the managed Python runtime. App updates will use Tauri's built-in
// updater in a future release.
//
// ## Frontend Mapping (src/lib/tauri-commands.ts)
//
// | Rust Command            | TypeScript Function         | Line |
// |-------------------------|-----------------------------|------|
// | check_all_updates       | checkAllUpdates()           | ~152 |
// | upgrade_gamdl           | upgradeGamdl()              | ~157 |
// | check_component_update  | checkComponentUpdate(name)  | ~162 |
//
// ## References
//
// - Tauri IPC commands: https://v2.tauri.app/develop/calling-rust/
// - PyPI JSON API: https://wiki.python.org/moin/PyPIJSON

// AppHandle for accessing the managed Python runtime path (needed for
// version detection) and app configuration (for installed version comparison).
use tauri::AppHandle;
// Emitter trait for sending events to the frontend (used for download progress).
use tauri::Emitter;

// config_service: loads user settings (including the chosen update channel)
// from the app data directory.
use crate::models::settings::UpdateChannel;
use crate::services::app_install_kind::{self, InstallKind};
use crate::services::config_service;
// update_checker module contains the core update checking logic.
// ComponentUpdate: per-component update status (name, current version,
//   latest version, whether an update is available).
// UpdateCheckResult: aggregated result containing a list of ComponentUpdates
//   and a top-level `has_updates` flag for quick checking.
use crate::services::gamdl_install::InstallOutcome;
use crate::services::update_checker::{self, ComponentUpdate, UpdateCheckResult};
use crate::utils::activity_log::emit_app_log;

/// Checks for updates to all application components.
///
/// **Frontend caller:** `checkAllUpdates()` in `src/lib/tauri-commands.ts`
///
/// Returns the combined update status for GAMDL, the app, Python,
/// and external tools. Non-fatal errors (e.g., network timeout for one
/// component) are included in the result per-component rather than
/// failing the entire check.
///
/// The frontend calls this:
/// - On app startup, if `auto_check_updates` is enabled in settings
/// - When the user manually clicks "Check for Updates" in the settings page
///
/// # Arguments
/// * `app` - Tauri `AppHandle` for accessing installed versions and Python path.
///
/// # Returns
/// * `Ok(UpdateCheckResult)` - Aggregated update status for all components.
///   The `has_updates` field provides a quick boolean check.
///   The `components` field contains per-component details including
///   current version, latest version, and whether an update is available.
///
/// # Errors
/// This function is infallible in practice -- individual component check failures
/// are captured per-component in the result rather than failing the entire operation.
/// Returns `Result` to satisfy the Tauri IPC command signature convention.
///
/// # Logging
/// Logs which components have updates available, or "all up to date"
/// if no updates are found.
#[tauri::command]
pub async fn check_all_updates(app: AppHandle) -> Result<UpdateCheckResult, String> {
    // Rate limit: max 1 update check per minute
    crate::utils::rate_limiter::check_rate_limit("check_all_updates", 1, 60)?;

    log::info!("Checking for updates...");
    emit_app_log(&app, "Checking for updates…");
    // Load settings to check the user's pre-release preference and channel.
    // If settings cannot be read, fall back to finished releases only.
    let settings = config_service::load_settings(&app).unwrap_or_default();

    // Somebody on any channel other than the finished one needs the list
    // of releases, because the "newest release" address GitHub offers
    // skips unfinished builds entirely.
    //
    // This used to also read a setting called `check_pre_releases`, put
    // there by a switch in Settings labelled "Include Pre-Release
    // Versions". That switch could not change the answer in any
    // configuration — see the note where it used to sit in the Settings
    // screen — so it has been removed, and this is worked out from the
    // chosen channel alone. The stored setting is left in place so an
    // existing settings file still loads; nothing reads it now.
    let include_prereleases = settings.update_channel != UpdateChannel::Stable;

    // check_all_updates() runs every component check one after another
    // (not at the same time — see the module doc in update_checker.rs)
    // and aggregates the results. Individual check failures are
    // captured per-component rather than failing the entire operation.
    let result = update_checker::check_all_updates(
        &app,
        include_prereleases,
        settings.update_channel,
        settings.dev_access_enabled,
    )
    .await;

    // Log the result for debugging — list components with available updates
    if result.has_updates {
        let names = result
            .components
            .iter()
            .filter(|c| c.update_available)
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        log::info!("Updates available for: {names}");
        emit_app_log(&app, &format!("Updates available: {names}"));
    } else {
        log::info!("All components are up to date");
        emit_app_log(&app, "All components up to date");
    }

    Ok(result)
}

/// Upgrades GAMDL to the latest compatible version via pip.
///
/// **Frontend caller:** `upgradeGamdl(targetVersion?)` in `src/lib/tauri-commands.ts`
///
/// Runs `pip install --upgrade gamdl` using the managed Python runtime.
/// This reuses the same `install_gamdl()` service function used during
/// initial setup — pip's `--upgrade` flag handles both fresh installs
/// and upgrades seamlessly.
///
/// This is a long-running operation (network download + pip install).
/// The frontend shows a loading/progress indicator while awaiting the result.
///
/// # Arguments
/// * `app` - Tauri `AppHandle` for locating the Python/pip binaries.
/// * `target_version` - When `Some`, install exactly this version. The
///   frontend passes the latest PyPI version when the user is upgrading
///   to an above-ceiling "Untested" release (amber warning badge in the
///   Updates page) — pinning bypasses the bounded support-window spec
///   so the install actually lands on the version the banner advertised.
///   When `None`, the bounded spec is used (routine "Upgrade" clicks on
///   tested updates, cap-at-`maximum_tested_version`).
///
/// # Returns
/// * `Ok(InstallOutcome)` - Installed, or the person must be asked first.
/// * `Err(String)` - pip upgrade failure message (network error, dependency conflict, etc.).
///
/// # Errors
/// Returns an error if the pip upgrade subprocess fails (network timeout,
/// dependency conflict, disk full, missing Python runtime, etc.).
#[tauri::command]
pub async fn upgrade_gamdl(
    app: AppHandle,
    target_version: Option<String>,
    accept_unchecked: Option<bool>,
) -> Result<InstallOutcome, String> {
    if let Some(target) = target_version.as_deref() {
        log::info!("Upgrading GAMDL to explicit target v{target}...");
        emit_app_log(&app, &format!("Upgrading GAMDL to v{target}…"));
    } else {
        log::info!("Upgrading GAMDL...");
        emit_app_log(&app, "Upgrading GAMDL…");
    }
    match crate::services::gamdl_service::install_gamdl(
        &app,
        target_version.as_deref(),
        accept_unchecked.unwrap_or(false),
    )
    .await
    {
        Ok(outcome) => {
            if let InstallOutcome::Installed { version } = &outcome {
                log::info!("GAMDL upgraded to {version}");
                emit_app_log(&app, &format!("GAMDL upgraded to v{version}"));
            }
            Ok(outcome)
        }
        Err(err) => {
            // Echo the failure into the activity log (the Rust log file
            // already has it via `install_gamdl`'s logging). Without this,
            // a failed Upgrade click in the UI vanishes from the in-app
            // diagnostics — users had to dig through the OS log file to
            // find the pip stderr that caused the toast.
            log::warn!("GAMDL upgrade failed: {err}");
            emit_app_log(&app, &format!("GAMDL upgrade failed: {err}"));
            Err(err)
        }
    }
}

/// Upgrades votify (the Spotify engine) to a version inside — or an
/// explicit above-ceiling target outside — MeedyaDL's validated support
/// window.
///
/// **Frontend caller:** `upgradeVotify(targetVersion?)` in `src/lib/tauri-commands.ts`
///
/// Mirrors `upgrade_gamdl()`'s shape exactly (A4): `target_version = None`
/// (routine "Upgrade" click) resolves to the bounded
/// `votify_capabilities::pip_version_spec()`, so a plain upgrade can never
/// silently land on an unaudited release even if it's the newest thing on
/// PyPI. `target_version = Some(v)` is used only when the user has
/// consciously opted into installing an above-ceiling "Untested" release
/// surfaced by the Updates page.
///
/// # Errors
/// Returns an error if the pip upgrade subprocess fails (network timeout,
/// dependency conflict, disk full, missing Python runtime, etc.).
#[tauri::command]
pub async fn upgrade_votify(
    app: AppHandle,
    target_version: Option<String>,
) -> Result<String, String> {
    if let Some(target) = target_version.as_deref() {
        log::info!("Upgrading votify to explicit target v{target}...");
        emit_app_log(&app, &format!("Upgrading votify to v{target}…"));
    } else {
        log::info!("Upgrading votify...");
        emit_app_log(&app, "Upgrading votify…");
    }
    match crate::services::spotify_service::install_votify(&app, target_version.as_deref()).await {
        Ok(version) => {
            log::info!("votify upgraded to {version}");
            emit_app_log(&app, &format!("votify upgraded to v{version}"));
            Ok(version)
        }
        Err(err) => {
            log::warn!("votify upgrade failed: {err}");
            emit_app_log(&app, &format!("votify upgrade failed: {err}"));
            Err(err)
        }
    }
}

/// Packages that must never be upgraded through the generic, unbounded
/// [`upgrade_pip_engine`] route because they have a bounded route of their
/// own. Pure, for testing.
fn refuses_unbounded_upgrade(package: &str) -> bool {
    // votify is bounded too (#1584): the tested range and its own checked
    // list, through `upgrade_votify`.
    let package = package.trim();
    package.eq_ignore_ascii_case("gamdl") || package.eq_ignore_ascii_case("votify")
}

/// Upgrades any pip-based engine to the latest version.
///
/// **Frontend caller:** `upgradePipEngine(package)` in `src/lib/tauri-commands.ts`
///
/// Uses `pip install --upgrade` to update the package. Works for any pip
/// engine without its own validated version window: yt-dlp, ofscraper, etc.
/// GAMDL has its own dedicated route (`upgrade_gamdl()`), which keeps it
/// inside the tested versions, so it is refused here (see
/// `refuses_unbounded_upgrade`). votify's dedicated command is
/// `upgrade_votify()`; the frontend should prefer it so its version bound
/// is enforced.
///
/// # Security (#985)
/// `package` is attacker-influenceable IPC input. Two independent layers
/// guard the `pip install --upgrade <package>` subprocess call: (1) this
/// function rejects any package that isn't declared as a known engine's
/// `pip_package` in `engines.toml` (the single source of truth for which
/// packages MeedyaDL is meant to manage); (2)
/// `pip_engine_service::install_pip_engine` independently rejects anything
/// that isn't a syntactically bare PyPI package name (no URLs, VCS refs,
/// paths, or CLI flags), as defence in depth in case an engine registry
/// entry is ever misconfigured.
///
/// See: <https://v2.tauri.app/develop/calling-rust/#commands>
#[tauri::command]
pub async fn upgrade_pip_engine(app: AppHandle, package: String) -> Result<String, String> {
    // Layer 1: only allow packages that a known engine actually declares.
    // This is the registry-driven allowlist — `pip_package` values come
    // from the compiled-in engines.toml, not from user/IPC input.
    let registry = crate::services::engine_registry::EngineRegistry::load();
    let is_known_engine_package = registry
        .engines
        .values()
        .any(|engine| engine.pip_package.as_deref() == Some(package.as_str()));
    if !is_known_engine_package {
        let msg = format!(
            "Refusing to upgrade '{package}': it is not a pip_package declared by any \
             engine in engines.toml."
        );
        log::warn!("{msg}");
        emit_app_log(&app, &msg);
        return Err(msg);
    }

    // GAMDL is declared in engines.toml, so it passes the allowlist above,
    // but this route installs with no version limit at all
    // (`pip install --upgrade gamdl`). That skips the tested range, the
    // known-bad list, the per-platform ceilings and the refusal of a
    // major release this build cannot start (GAMDL 4.x) — the last of
    // which would leave every download failing. GAMDL has its own update
    // route (`upgrade_gamdl` → `gamdl_service::install_gamdl`), which
    // applies all of them; the app never sends GAMDL here, so refusing it
    // costs nothing and closes the gap (found in review, 2 Nov 2026).
    if refuses_unbounded_upgrade(&package) {
        let msg = format!(
            "Refusing to upgrade '{package}' here: it has its own update route, which keeps it \
             within the versions this build can use."
        );
        log::warn!("{msg}");
        emit_app_log(&app, &msg);
        return Err(msg);
    }

    log::info!("Upgrading {package}...");
    emit_app_log(&app, &format!("Upgrading {package}…"));
    match crate::services::pip_engine_service::install_pip_engine(&app, &package).await {
        Ok(version) => {
            log::info!("{package} upgraded to {version}");
            emit_app_log(&app, &format!("{package} upgraded to v{version}"));
            Ok(version)
        }
        Err(e) => {
            log::error!("Failed to upgrade {package}: {e}");
            emit_app_log(&app, &format!("Failed to upgrade {package}: {e}"));
            Err(e)
        }
    }
}

/// Returns the update status for a specific component by name.
///
/// **Frontend caller:** `checkComponentUpdate(name)` in `src/lib/tauri-commands.ts`
///
/// Useful for checking a single component without the frontend needing
/// to parse the full `UpdateCheckResult`. Currently this still runs all
/// checks internally (via `check_all_updates`) and filters the result,
/// so it doesn't save network calls — but it simplifies the frontend API.
///
/// # Arguments
/// * `app` - Tauri `AppHandle` for version detection.
/// * `name` - Component name to look up. Uses case-insensitive substring
///   matching, so "gamdl", "GAMDL", or "Gamdl" all work. Valid values:
///   - `"gamdl"` - The GAMDL Python package
///   - `"app"` - This desktop application
///   - `"python"` - The managed Python runtime
///
/// # Returns
/// * `Ok(ComponentUpdate)` - Update status for the matched component.
/// * `Err(String)` - If no component name matches the given string.
///
/// # Errors
/// Returns an error if no component name matches the given search string
/// (case-insensitive substring match).
///
/// # Note
/// The name matching uses `contains()` rather than exact equality, so
/// "gamdl" would also match a hypothetical "gamdl-extras" component.
/// This is intentional for flexibility but could be tightened if needed.
#[tauri::command]
pub async fn check_component_update(
    app: AppHandle,
    name: String,
) -> Result<ComponentUpdate, String> {
    // Load settings for the pre-release preference, then run all update checks
    // (currently no way to check individual components independently)
    let settings = config_service::load_settings(&app).unwrap_or_default();
    let include_prereleases = settings.update_channel != UpdateChannel::Stable;
    let result = update_checker::check_all_updates(
        &app,
        include_prereleases,
        settings.update_channel,
        settings.dev_access_enabled,
    )
    .await;

    // Find the component whose name contains the search string (case-insensitive).
    // into_iter() consumes the Vec, avoiding cloning the ComponentUpdate structs.
    result
        .components
        .into_iter()
        .find(|c| c.name.to_lowercase().contains(&name.to_lowercase()))
        .ok_or_else(|| format!("Unknown component: {name}"))
}

/// Downloads and installs a `MeedyaDL` app update from GitHub Releases.
///
/// **Frontend caller:** `downloadAndInstallAppUpdate(tag)` in `src/lib/tauri-commands.ts`
///
/// Uses the Tauri updater plugin's Rust API (`UpdaterExt`) to download a
/// signed update binary from a specific GitHub release tag. The updater
/// verifies the binary's cryptographic signature before applying the update.
///
/// The endpoint URL is constructed dynamically from the tag to support both
/// stable and pre-release channels:
///   `https://github.com/{MeedyaSuite,MWBMPartners}/MeedyaDL/releases/download/{tag}/latest.json`
///
/// During the download, progress events are emitted to the frontend:
///   - `app-update-progress` with `{ event: "started", total }` — download started
///   - `app-update-progress` with `{ event: "progress", chunk_length }` — chunk received
///   - `app-update-progress` with `{ event: "finished" }` — download complete
///
/// After the download completes and the update is applied, the user should
/// restart the application (via `relaunch()` from `@tauri-apps/plugin-process`)
/// to load the new version.
///
/// # Arguments
/// * `app` - Tauri `AppHandle` for accessing the updater plugin
/// * `tag` - Git tag of the release to install (e.g., "v0.3.7")
///
/// # Returns
/// * `Ok(String)` - Success message indicating the update was installed
/// * `Err(String)` - Error message if download, verification, or installation failed
///
/// # Errors
/// Returns an error if:
/// - The endpoint URL cannot be parsed.
/// - The updater builder fails to initialize.
/// - The `latest.json` manifest cannot be downloaded or parsed.
/// - No update is found at the specified release tag.
/// - The update binary download, signature verification, or installation fails.
///
/// # Prerequisites
/// - The release must contain a `latest.json` manifest and signed update artifacts
/// - The app must be built with a `TAURI_SIGNING_PRIVATE_KEY` for signature generation
/// - The public key must be configured in `tauri.conf.json` → `plugins.updater.pubkey`
#[tauri::command]
pub async fn download_and_install_app_update(
    app: AppHandle,
    tag: String,
) -> Result<String, String> {
    // Rate limit: max 1 app update install per minute
    crate::utils::rate_limiter::check_rate_limit("download_and_install_app_update", 1, 60)?;

    // Import UpdaterExt at the top of the function body to satisfy
    // clippy::items_after_statements (items must precede statements).
    // `UpdaterExt` trait provides `updater_builder()` on the AppHandle.
    use tauri_plugin_updater::UpdaterExt;

    log::info!("Downloading app update from tag: {tag}");
    emit_app_log(&app, &format!("Downloading app update {tag}…"));

    // Channel guard: refuse to install a release whose channel is less
    // stable than the user's subscribed channel. This is the enforcement
    // point for "option 2" channel safety — even if a cross-channel URL
    // is constructed elsewhere (e.g., via deep link or a stale cache),
    // the installer won't cross the stability boundary.
    //
    // Users can change channel from Settings > General > Updates, which
    // legitimately moves them up or down the ladder; that is an explicit
    // action, not an accidental install.
    {
        let settings = config_service::load_settings(&app).unwrap_or_default();
        let tag_channel = UpdateChannel::from_tag(&tag);
        if tag_channel < settings.update_channel {
            let msg = format!(
                "Refusing to install {tag}: it belongs to the '{tag_channel:?}' channel, \
                 but this install is subscribed to '{:?}'. \
                 Change your update channel in Settings > General > Updates if you want \
                 to move to a less-stable channel.",
                settings.update_channel
            );
            log::warn!("{msg}");
            emit_app_log(&app, &msg);
            return Err(msg);
        }
    }

    // macOS pre-flight: verify the app directory is writable before attempting
    // the update. The Tauri updater replaces the .app bundle in-place, which
    // fails silently with a generic error when the directory is read-only
    // (e.g., running from a mounted DMG, or /Applications without write access).
    #[cfg(target_os = "macos")]
    {
        if let Ok(exe_path) = std::env::current_exe() {
            // On macOS, the executable is at MeedyaDL.app/Contents/MacOS/MeedyaDL.
            // The updater replaces the entire .app bundle, so we need write access
            // to the directory containing the .app (typically /Applications/).
            if let Some(app_dir) = exe_path
                .parent() // MacOS/
                .and_then(|p| p.parent()) // Contents/
                .and_then(|p| p.parent()) // MeedyaDL.app/
                .and_then(|p| p.parent())
            // /Applications/ (or wherever the .app lives)
            {
                let metadata = std::fs::metadata(app_dir);
                let is_writable = metadata
                    .as_ref()
                    .map(|m| !m.permissions().readonly())
                    .unwrap_or(false);

                if !is_writable {
                    let msg = format!(
                        "Cannot update: the app directory \"{}\" is not writable. \
                         If you are running MeedyaDL from a disk image (.dmg), \
                         drag it to your Applications folder first and relaunch.",
                        app_dir.display()
                    );
                    log::warn!("{msg}");
                    emit_app_log(&app, &msg);
                    return Err(msg);
                }

                log::debug!(
                    "Pre-flight: app directory is writable ({})",
                    app_dir.display()
                );
            }
        }
    }

    // Construct the endpoint URL for the specific release tag.
    // Each GitHub Release contains a `latest.json` manifest that describes
    // the available update binaries and their signatures for each platform.
    // Try the current home first, then the planned one (see
    // `update_checker::APP_REPO_SLUGS`); the Tauri updater tries endpoints in order.
    let endpoints = crate::services::update_checker::APP_REPO_SLUGS
        .iter()
        .map(|slug| {
            format!("https://github.com/{slug}/releases/download/{tag}/latest.json")
                .parse::<url::Url>()
                .map_err(|e: url::ParseError| format!("Invalid endpoint URL: {e}"))
        })
        .collect::<Result<Vec<_>, String>>()?;

    // Install the TLS crypto provider here, once, rather than relying on the
    // updater plugin doing it inside its own check(). Installing twice is
    // harmless: the second attempt is refused and ignored.
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut builder = app
        .updater_builder()
        .endpoints(endpoints)
        .map_err(|e| format!("Failed to set updater endpoints: {e}"))?
        // The plugin shares MeedyaDL's copy of reqwest, whose default is the
        // system TLS stack. Keep the updater on rustls, as it has always been.
        // Applies to the manifest check and the download.
        .configure_client(reqwest::ClientBuilder::tls_backend_rustls);

    // A copy installed from the Arch Linux package asks for exactly the Arch
    // entry and nothing else. Every other install asks as it always has.
    let install_kind = InstallKind::current();
    let (updater_os, updater_arch) = update_checker::updater_os_arch();
    if let Some(key) = app_install_kind::updater_key(updater_os, updater_arch, install_kind) {
        builder = builder.target(key);
    }
    let updater = builder
        .build()
        .map_err(|e| format!("Failed to build updater: {e}"))?;

    // Check if an update is available at the specified endpoint.
    // This downloads and parses the `latest.json` manifest.
    let update: Option<tauri_plugin_updater::Update> = updater.check().await.map_err(|e| {
        let msg = format!("Failed to check for update: {e}");
        log::error!("{msg}");
        emit_app_log(&app, &msg);
        categorize_update_error(&e.to_string())
    })?;

    let Some(update) = update else {
        let msg = format!(
            "No update found for this platform at tag {tag}. \
             The release may not include a build for your system yet."
        );
        log::warn!("{msg}");
        emit_app_log(&app, &msg);
        return Err(msg);
    };

    log::info!(
        "Update found: {} -> {}",
        update.current_version,
        update.version
    );

    // An Arch-package copy is downloaded through the add-on (which checks the
    // signature) but installed by MeedyaDL with the system's package tool. The
    // add-on's own install step is never used for it.
    if install_kind == InstallKind::Pacman {
        return install_pacman_update(&app, &update).await;
    }

    // Clone the app handle for use in the progress callback closures.
    let app_for_progress = app.clone();

    // Download and install the update with progress reporting.
    // The download callback is called for each chunk received, allowing
    // the frontend to display a progress bar. Explicit closure parameter
    // types are required for Rust type inference.
    update
        .download_and_install(
            // Progress callback: called for each downloaded chunk
            move |chunk_length: usize, content_length: Option<u64>| {
                // Emit a progress event to the frontend for the download progress bar.
                // `content_length` is the total download size (if known from Content-Length header).
                // `chunk_length` is the number of bytes in this chunk.
                let _ = app_for_progress.emit(
                    "app-update-progress",
                    serde_json::json!({
                        "event": "progress",
                        "chunk_length": chunk_length,
                        "content_length": content_length,
                    }),
                );
            },
            // Finished callback: called when the download is complete
            || {
                log::info!("App update download complete, installing...");
            },
        )
        .await
        .map_err(|e| {
            let msg = format!("Failed to download and install update: {e}");
            log::error!("{msg}");
            emit_app_log(&app, &msg);
            categorize_update_error(&e.to_string())
        })?;

    log::info!("App update installed successfully. Restart required.");
    emit_app_log(&app, "App update installed — restart required");

    // Emit a final "finished" event so the frontend can show a "Restart Now" button
    let _ = app.emit(
        "app-update-progress",
        serde_json::json!({ "event": "finished" }),
    );

    Ok("Update installed successfully. Restart the application to apply.".to_string())
}

/// Downloads an update for an Arch-package copy and installs it with the
/// system's package tool (#1504, D-138).
///
/// The download goes through the update add-on, which refuses the file unless
/// its signature matches our key. The install step is ours: the file is kept in
/// a private folder in the app's cache and handed to `pacman -U` through the
/// graphical password prompt (`pkexec`), as an argument list, never a shell
/// line. If the prompt is missing, refused, or the package tool is busy, the
/// file is kept and the person gets one plain message with the command to run.
async fn install_pacman_update(
    app: &AppHandle,
    update: &tauri_plugin_updater::Update,
) -> Result<String, String> {
    use tauri::Manager;

    let app_for_progress = app.clone();
    let bytes = update
        .download(
            move |chunk_length: usize, content_length: Option<u64>| {
                let _ = app_for_progress.emit(
                    "app-update-progress",
                    serde_json::json!({
                        "event": "progress",
                        "chunk_length": chunk_length,
                        "content_length": content_length,
                    }),
                );
            },
            || log::info!("Arch package download complete"),
        )
        .await
        .map_err(|e| {
            let msg = format!("Failed to download update: {e}");
            log::error!("{msg}");
            emit_app_log(app, &msg);
            categorize_update_error(&e.to_string())
        })?;

    if !app_install_kind::looks_like_zstd(&bytes) {
        let msg = "Update failed: the downloaded file is not an Arch package. \
                   Try again later, or download it from the release page."
            .to_string();
        log::error!("{msg}");
        emit_app_log(app, &msg);
        return Err(msg);
    }

    // A private folder in the app's cache, readable only by this user.
    let dir = app
        .path()
        .app_cache_dir()
        .map_err(|e| format!("Update failed: no place to keep the file ({e})"))?
        .join("updates");
    create_private_dir(&dir)
        .map_err(|e| format!("Update failed: could not prepare {} ({e})", dir.display()))?;
    let file = dir.join(app_install_kind::package_file_name(&update.version));
    std::fs::write(&file, &bytes)
        .map_err(|e| format!("Update failed: could not save the file ({e})"))?;

    let manual = app_install_kind::manual_install_message(&file);
    let pacman = std::path::Path::new(app_install_kind::PACMAN_PATH);
    if !crate::services::dependency_manager::is_trusted_binary(pacman) {
        emit_app_log(app, &manual);
        return Err(manual);
    }
    let Some(pkexec) = crate::services::dependency_manager::find_pkexec().await else {
        emit_app_log(app, &manual);
        return Err(manual);
    };

    log::info!("Installing the Arch package update with the system package tool");
    let status = tokio::process::Command::new(&pkexec)
        .arg(app_install_kind::PACMAN_PATH)
        .args(app_install_kind::pacman_install_args(&file))
        .status()
        .await;
    match status {
        Ok(s) if s.success() => {
            emit_app_log(app, "App update installed — restart required");
            let _ = app.emit(
                "app-update-progress",
                serde_json::json!({ "event": "finished" }),
            );
            Ok("Update installed successfully. Restart the application to apply.".to_string())
        }
        other => {
            log::warn!("pacman -U did not finish: {other:?}");
            emit_app_log(app, &manual);
            Err(manual)
        }
    }
}

/// Creates the folder (and its parents) readable only by this user.
fn create_private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        // An older folder may have been made with looser rights.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

/// Categorizes an update error into a user-friendly message with actionable guidance.
///
/// The Tauri updater plugin can fail for many reasons — network issues, signature
/// mismatches, filesystem permissions, etc. Raw error messages from reqwest or
/// the OS are often cryptic. This function inspects the error text and returns
/// a clearer message that helps the user understand what went wrong and what to do.
fn categorize_update_error(error: &str) -> String {
    let lower = error.to_lowercase();

    if lower.contains("permission denied") || lower.contains("read-only") || lower.contains("eperm")
    {
        "Update failed: permission denied. Try moving MeedyaDL to your Applications folder, \
         or check that you have write access to the app directory."
            .to_string()
    } else if lower.contains("network")
        || lower.contains("timeout")
        || lower.contains("timed out")
        || lower.contains("connection")
        || lower.contains("dns")
        || lower.contains("could not resolve")
    {
        format!(
            "Update failed: network error ({error}). Check your internet connection and try again."
        )
    } else if lower.contains("signature") || lower.contains("verify") {
        format!(
            "Update failed: signature verification error ({error}). \
             The update file may be corrupted. Try again, or download manually from the release page."
        )
    } else if lower.contains("no such file") || lower.contains("not found") || lower.contains("404")
    {
        format!(
            "Update failed: release assets not found ({error}). \
             The build for your platform may not be ready yet. Try again later."
        )
    } else {
        format!("Update failed: {error}")
    }
}

/// What the app looked like at the previous launch, so the frontend can
/// decide whether to say "here is what changed".
///
/// # Why this is a command of its own rather than a settings field
///
/// The settings file does hold a "last seen version". It is not usable
/// for this: startup writes the current version over it before the page
/// has loaded, so by the time the page asks, the stored "previous"
/// version is the version it is already running. The two were always
/// equal, the upgrade screen's condition was never true, and it never
/// appeared once — on any build, since it was written. Issue #387.
///
/// So the real previous version is kept in memory for the run, and this
/// hands it over along with the current version and whether this build
/// is a finished release, which is the other half of the decision
/// (issue #216).
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchVersionInfo {
    /// The version running now.
    pub current_version: String,
    /// The version running at the previous launch.
    ///
    /// Empty string means a fresh install — there was no previous
    /// version. `null` means settings have not been read yet this run,
    /// so nobody knows; the caller should wait rather than guess.
    pub previous_version: Option<String>,
    /// Is this an unfinished build — an alpha, a beta, a release
    /// candidate, or anything before 1.0? See `utils::version`.
    pub is_unfinished_build: bool,
    /// True when the app has just been upgraded (or downgraded) since
    /// the previous launch.
    ///
    /// False on a fresh install and false when the version has not
    /// changed, so the caller does not have to work out the difference
    /// between "no previous version" and "same version" itself — a
    /// distinction that is easy to get wrong and would show a
    /// "what changed" screen to somebody who has changed nothing.
    pub is_first_launch_after_upgrade: bool,
}

/// Has the app changed version since the previous launch?
///
/// Split out from the command so it can be tested, because the command
/// itself needs a running app. Tests call THIS — the real thing — rather
/// than a second copy of the same reasoning. A test written from the
/// same belief as the code it checks cannot ever contradict it, and this
/// project has been bitten by exactly that more than once.
fn is_first_launch_after_upgrade(previous_version: Option<&str>, current_version: &str) -> bool {
    match previous_version {
        // A fresh install. Nothing changed for this person, because
        // there was no "before".
        Some("") => false,
        Some(previous) => previous != current_version,
        // Settings have not been read yet this run, so nobody knows.
        // Say no: showing nothing is always recoverable, showing the
        // wrong thing to somebody who did not upgrade is not.
        None => false,
    }
}

/// Tells the page which version is running now, which one ran last time, and
/// whether this is an unfinished build (any version before 1.0, or one with a
/// `-` suffix such as alpha, beta or release candidate).
///
/// The page uses it to show the first-launch notice after an upgrade. The
/// previous version comes from memory because startup has already overwritten
/// the stored value by the time the page asks (#387).
///
/// See: <https://v2.tauri.app/develop/calling-rust/#commands>
#[tauri::command]
pub fn get_launch_version_info(app: AppHandle) -> LaunchVersionInfo {
    let current_version = app.package_info().version.to_string();
    let previous_version = config_service::get_version_at_last_launch();

    LaunchVersionInfo {
        is_unfinished_build: crate::utils::version::is_unfinished_build(&current_version),
        is_first_launch_after_upgrade: is_first_launch_after_upgrade(
            previous_version.as_deref(),
            &current_version,
        ),
        current_version,
        previous_version,
    }
}

#[cfg(test)]
mod launch_version_tests {
    use super::*;

    #[test]
    fn an_upgrade_counts_as_an_upgrade() {
        assert!(is_first_launch_after_upgrade(Some("1.10.7"), "1.10.8"));
        assert!(is_first_launch_after_upgrade(
            Some("1.13.0-alpha.70"),
            "1.13.0-alpha.71"
        ));
    }

    #[test]
    fn going_back_to_an_older_version_counts_too() {
        // Somebody who takes the offered way back from an unfinished
        // build to the last finished one has also changed version, and
        // should be told what that changed.
        assert!(is_first_launch_after_upgrade(
            Some("1.13.0-alpha.71"),
            "1.10.8"
        ));
    }

    #[test]
    fn the_same_version_twice_is_not_an_upgrade() {
        assert!(!is_first_launch_after_upgrade(Some("1.10.8"), "1.10.8"));
    }

    #[test]
    fn a_fresh_install_is_not_an_upgrade() {
        // The empty string is how "there was no previous version" is
        // recorded. Somebody opening the app for the first time has not
        // upgraded from anything, and must not be shown a list of what
        // changed since a version they never ran.
        assert!(!is_first_launch_after_upgrade(Some(""), "1.10.8"));
    }

    #[test]
    fn not_knowing_yet_is_not_an_upgrade() {
        // Settings not read yet. This is the one case where guessing
        // wrong is visible to the user, so it says no.
        assert!(!is_first_launch_after_upgrade(None, "1.10.8"));
    }
}

#[cfg(test)]
mod unbounded_upgrade_tests {
    use super::refuses_unbounded_upgrade;

    #[test]
    fn gamdl_and_votify_are_never_upgraded_without_their_version_limits() {
        for name in ["gamdl", "GAMDL", " gamdl ", "votify", " Votify "] {
            assert!(refuses_unbounded_upgrade(name), "{name}");
        }
        for name in ["yt-dlp", "gamdl-extra"] {
            assert!(!refuses_unbounded_upgrade(name), "{name}");
        }
    }
}

#[cfg(test)]
mod tls_stack_tests {
    /// Sharing reqwest with the updater plugin must not move it off rustls.
    #[test]
    fn the_updater_asks_for_rustls() {
        let source = include_str!("updates.rs");
        let code = source.split("mod tls_stack_tests").next().unwrap_or("");
        assert_eq!(code.matches(".updater_builder()").count(), 1);
        assert!(code.contains(".configure_client(reqwest::ClientBuilder::tls_backend_rustls)"));
        // The crypto provider is installed by us, before the updater is built.
        let install = code.find("rustls::crypto::ring::default_provider().install_default()");
        let build = code.find(".updater_builder()");
        assert!(install.is_some() && install < build);
    }

    /// An Arch-package copy is installed by MeedyaDL itself: the add-on's own
    /// install step must never be reached for it (#1504).
    #[test]
    fn the_pacman_route_never_uses_the_add_ons_installer() {
        let source = include_str!("updates.rs");
        let code = source.split("mod tls_stack_tests").next().unwrap_or("");
        let start = code
            .find("async fn install_pacman_update")
            .expect("pacman route exists");
        let end = code[start..]
            .find("fn create_private_dir")
            .map(|e| start + e)
            .expect("end marker");
        let route = &code[start..end];
        assert!(route.contains(".download("));
        assert!(!route.contains("download_and_install"));
        assert!(!route.contains(".install("));
        assert!(!route.contains("\"sh\""), "no shell");
        // The caller returns into it before the add-on's own install runs.
        let call = code.find("install_pacman_update(&app, &update)").unwrap();
        let add_on = code.find(".download_and_install(").unwrap();
        assert!(call < add_on);
    }

    /// Our own requests stay on the system TLS stack over HTTP/1.1.
    #[test]
    fn reqwest_features_keep_the_old_protocol_choices() {
        let manifest = include_str!("../../Cargo.toml");
        let line = manifest
            .lines()
            .find(|l| l.starts_with("reqwest = "))
            .unwrap_or("");
        assert!(line.contains("default-features = false"));
        assert!(line.contains("\"native-tls-no-alpn\""));
        assert!(!line.contains("\"http2\""));
        assert!(!line.contains("\"native-tls\""));
    }
}
