// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// System information IPC commands.
// Provides the frontend with platform detection and directory path resolution
// so the UI can adapt its theme and display platform-appropriate content.
//
// ## Architecture
//
// These commands expose system-level information that the frontend needs
// at startup to configure itself correctly. They are among the first IPC
// calls made when the React app initializes:
//   1. `getPlatformInfo()` -> determines which CSS theme to load
//   2. `getAppDataDir()` -> used for displaying paths in the settings page
//
// Both commands are lightweight (no I/O, no network) and return immediately.
//
// ## Frontend Mapping (src/lib/tauri-commands.ts)
//
// | Rust Command       | TypeScript Function  | Line |
// |--------------------|----------------------|------|
// | get_platform_info  | getPlatformInfo()    | ~27  |
// | get_app_data_dir   | getAppDataDir()      | ~32  |
//
// ## References
//
// - Tauri IPC commands: https://v2.tauri.app/develop/calling-rust/
// - Rust std::env::consts: https://doc.rust-lang.org/std/env/consts/index.html

// serde::Serialize is required for PlatformInfo which is returned to the frontend.
use serde::Serialize;
// AppHandle is needed by get_app_data_dir() to resolve the platform-specific
// application data directory via Tauri's path resolver.
use tauri::AppHandle;

// Platform utilities module providing app data directory resolution
// and other platform-specific path helpers.
use crate::utils::platform;

/// Platform information returned to the frontend for theme selection
/// and platform-specific UI adaptations.
///
/// The frontend uses this at startup to:
/// - Load the correct platform CSS theme (macOS Liquid Glass, Windows Mica, Linux GTK)
/// - Show platform-appropriate instructions and UI elements
/// - Display system info in the About page
///
/// Implements `Serialize` for Tauri IPC serialization to JSON.
/// Maps to the `PlatformInfo` TypeScript interface in `src/types/index.ts`.
#[derive(Debug, Clone, Serialize)]
pub struct PlatformInfo {
    /// Operating system name: "macos", "windows", or "linux".
    /// Used as the key for theme selection in the frontend's platform provider.
    pub platform: String,
    /// CPU architecture string from `std::env::consts::ARCH`.
    /// Common values: "aarch64" (Apple Silicon / ARM64), "`x86_64`" (Intel/AMD 64-bit).
    /// Used for display purposes and dependency download URL resolution.
    pub arch: String,
    /// Raw Rust target OS constant from `std::env::consts::OS`.
    /// Same as `platform` for known OSes, but kept separate for
    /// debugging and display in the About page.
    pub os_type: String,
}

/// Returns information about the current platform and architecture.
///
/// **Frontend caller:** `getPlatformInfo()` in `src/lib/tauri-commands.ts`
///
/// The frontend uses this to:
/// - Load the correct platform CSS theme (macOS Liquid Glass, Windows Mica, etc.)
/// - Show platform-appropriate instructions (e.g., different cookie export steps)
/// - Display the correct architecture in the About page
///
/// This is a synchronous command (no `async`, no `AppHandle`) because all
/// information comes from compile-time constants (`std::env::consts`).
/// It returns instantly with no I/O overhead.
///
/// # Returns
/// `PlatformInfo` - Always succeeds (no Result wrapper needed since
/// `std::env::consts` values are always available).
/// Note: Commands that don't return `Result<T, String>` can still be
/// called from the frontend — Tauri wraps them in a Result automatically.
/// See: <https://v2.tauri.app/develop/calling-rust/#return-types>
#[tauri::command]
#[must_use]
pub fn get_platform_info() -> PlatformInfo {
    PlatformInfo {
        // Map Rust OS constants to our frontend platform identifiers.
        // std::env::consts::OS returns the target OS at compile time:
        // "macos", "windows", "linux", "freebsd", etc.
        // See: https://doc.rust-lang.org/std/env/consts/constant.OS.html
        platform: match std::env::consts::OS {
            "macos" => "macos".to_string(),
            "windows" => "windows".to_string(),
            // All non-macOS, non-Windows platforms fall back to the Linux theme.
            // This covers Linux, FreeBSD, and other Unix-like systems.
            _ => "linux".to_string(),
        },
        // CPU architecture identifier from std::env::consts::ARCH.
        // Common values: "x86_64", "aarch64", "x86".
        // See: https://doc.rust-lang.org/std/env/consts/constant.ARCH.html
        arch: std::env::consts::ARCH.to_string(),
        // Raw OS type for debugging/display — same constant but unmapped
        os_type: std::env::consts::OS.to_string(),
    }
}

/// Returns the absolute path to the application's data directory.
///
/// **Frontend caller:** `getAppDataDir()` in `src/lib/tauri-commands.ts`
///
/// This is the self-contained directory where Python, GAMDL, tools,
/// and settings are stored. The path varies by platform:
/// - macOS: `~/Library/Application Support/com.meedyasuite.meedyadl/`
/// - Windows: `%APPDATA%/com.meedyasuite.meedyadl/`
/// - Linux: `~/.local/share/com.meedyasuite.meedyadl/`
///
/// The frontend uses this path for:
/// - Displaying the data directory location in the settings page
/// - Showing the user where their downloads and tools are stored
///
/// # Arguments
/// * `app` - Tauri `AppHandle`, needed for Tauri's path resolver which
///   provides the platform-appropriate app data directory.
///
/// # Errors
///
/// Returns `Err(String)` if the resolved app data path contains non-UTF-8
/// characters (extremely rare on modern systems).
///
/// # Returns
/// * `Ok(String)` - The absolute path as a UTF-8 string.
/// * `Err(String)` - If the path contains non-UTF-8 characters
///   (extremely rare on modern systems).
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri IPC commands require owned parameters
pub fn get_app_data_dir(app: AppHandle) -> Result<String, String> {
    // Resolve the app data directory using our platform utility.
    // This wraps Tauri's `app.path().app_data_dir()` with fallback logic.
    let dir = platform::get_app_data_dir(&app);

    // Convert PathBuf to String for JSON serialization.
    // PathBuf::to_str() returns None if the path is not valid UTF-8,
    // which is theoretically possible on some Unix systems but extremely rare.
    dir.to_str()
        .map(std::string::ToString::to_string)
        .ok_or_else(|| "Failed to convert app data path to string".to_string())
}

/// Platform configuration entry from engines.toml for the frontend.
///
/// Contains only the fields the frontend needs for URL detection and
/// icon rendering — not the full engine/install configuration.
#[derive(serde::Serialize)]
pub struct FrontendPlatformConfig {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    pub url_patterns: Vec<String>,
    pub enabled: bool,
}

/// Returns the platform configuration from engines.toml.
///
/// Parses the compiled-in engines.toml and returns all platform entries
/// so the frontend can detect platforms from URLs and render icons
/// without hardcoding the list.
///
/// **Frontend caller:** `getPlatformConfig()` in `src/lib/tauri-commands.ts`
#[tauri::command]
pub fn get_platform_config() -> Vec<FrontendPlatformConfig> {
    let toml_str = include_str!("../../engines.toml");
    let parsed: toml::Value = match toml::from_str(toml_str) {
        Ok(v) => v,
        Err(e) => {
            log::warn!("Failed to parse engines.toml for platform config: {e}");
            return vec![];
        }
    };

    let Some(platforms) = parsed.get("platforms").and_then(|p| p.as_table()) else {
        return vec![];
    };

    platforms
        .iter()
        .filter_map(|(id, def)| {
            let name = def.get("name")?.as_str()?.to_string();
            let enabled = def.get("enabled")?.as_bool().unwrap_or(false);
            let icon = def
                .get("icon")
                .and_then(|v| v.as_str())
                .map(std::string::ToString::to_string);
            let url_patterns = def
                .get("url_patterns")?
                .as_array()?
                .iter()
                .filter_map(|v| v.as_str().map(std::string::ToString::to_string))
                .collect();

            Some(FrontendPlatformConfig {
                id: id.clone(),
                name,
                icon,
                url_patterns,
                enabled,
            })
        })
        .collect()
}

/// Returns the full engine and platform configuration from engines.toml.
///
/// Loads the compiled-in engines.toml via the EngineRegistry and returns
/// all engines and platforms so the frontend can display engine info,
/// resolve which engine handles a given platform, and show dependency status.
///
/// **Frontend caller:** `getEngineConfig()` in `src/lib/tauri-commands.ts`
#[tauri::command]
pub fn get_engine_config() -> crate::services::engine_registry::EngineConfig {
    let registry = crate::services::engine_registry::EngineRegistry::load();
    crate::services::engine_registry::EngineConfig::from(&registry)
}

/// Detects which media service a URL belongs to.
///
/// Uses `MediaServiceId::from_url()` to match the URL against known service
/// domains. Returns the service ID string if recognised, or `None` if the
/// URL doesn't match any supported service.
///
/// **Frontend caller:** `detectService(url)` in `src/lib/tauri-commands.ts`
///
/// **Reserved for future use (D-132, #1160):** the page works out the service itself (url-parser.ts) because it needs the answer while the user is still typing. Kept for anything that cannot do that locally.
#[tauri::command]
pub fn detect_service(url: String) -> Option<crate::models::media_service::MediaServiceId> {
    crate::models::media_service::MediaServiceId::from_url(&url)
}

/// Saves trimmed activity log entries to a session log file.
///
/// Called by the frontend when the activity log is trimmed (exceeds MAX_ENTRIES).
/// Entries are appended to `{app_data_dir}/logs/session-{date}.log` to preserve
/// debugging data that would otherwise be lost from the in-memory log.
///
/// **Frontend caller:** `saveSessionLog(entries)` in `src/lib/tauri-commands.ts`
#[tauri::command]
pub fn save_session_log(app: tauri::AppHandle, entries: Vec<String>) -> Result<(), String> {
    use std::io::Write;

    let log_dir = crate::utils::platform::get_app_data_dir(&app).join("logs");
    std::fs::create_dir_all(&log_dir).map_err(|e| format!("Failed to create log dir: {e}"))?;

    let date = crate::utils::time_compat::ymd(crate::utils::time_compat::now_local_or_utc());
    let session_file = log_dir.join(format!("session-{date}.log"));

    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&session_file)
        .map_err(|e| format!("Failed to open session log: {e}"))?;

    for entry in &entries {
        writeln!(file, "{entry}").map_err(|e| format!("Failed to write session log: {e}"))?;
    }

    log::debug!(
        "Saved {} trimmed activity log entries to {}",
        entries.len(),
        session_file.display()
    );
    Ok(())
}

/// Sends the Settings screen's test notification (#834, reworked #1431).
///
/// Takes the two values currently ON SCREEN -- the System Notifications
/// switch and the Notification Style -- so the person can test a choice
/// before saving it. Ignores whether they are looking at MeedyaDL (they
/// are; they just pressed the button) and never merges or skips a repeat.
/// Returns a plain sentence when nothing was sent and why.
///
/// `async` so it runs off the main thread: asking the window system about
/// the window from the main thread's own command handler can wait on
/// itself on some systems.
///
/// **Frontend caller:** `testDesktopNotification()` in `src/lib/tauri-commands.ts`.
#[tauri::command]
pub async fn test_desktop_notification(
    app: tauri::AppHandle,
    desktop_notifications: bool,
    notification_style: String,
) -> Result<(), String> {
    crate::services::download_queue::test_desktop_notification(
        &app,
        desktop_notifications,
        &notification_style,
    )
}

/// The page's half of the one notification rule (#1431).
///
/// The page calls this as it shows a message. The backend reads the SAVED
/// settings, asks whether the person is looking at MeedyaDL, applies
/// `notification_service::decide`, sends the system notification when the
/// rule says so, and answers whether it did and whether the page should
/// still show its own copy. A failure to send is logged only, never
/// returned as an error -- so a failing system can never set off another
/// error message (and another, and another).
///
/// **Frontend caller:** `notifySystem()` in `src/lib/tauri-commands.ts`.
#[tauri::command]
pub async fn notify_system(
    app: tauri::AppHandle,
    kind: crate::services::notification_service::NotifyKind,
    title: String,
    body: String,
) -> crate::services::notification_service::NotifySystemAnswer {
    crate::services::notification_service::notify_system_for_page(&app, kind, &title, &body)
}

/// Facts about how this copy of MeedyaDL shows notifications, for the
/// Settings > Advanced > Diagnostics readout (#834, reworked #1431).
///
/// Read-only. On desktop systems the notification plugin cannot tell
/// whether notifications are allowed (it always says yes), so this no
/// longer pretends to; it shows the facts that do explain a missing
/// notification instead.
///
/// **Frontend caller:** `getNotificationDiagnostics()` in `src/lib/tauri-commands.ts`.
#[tauri::command]
pub fn get_notification_diagnostics(app: tauri::AppHandle) -> NotificationDiagnostics {
    // `load_settings` returns `Result<AppSettings, String>`; on a load
    // failure we fall back to the safe defaults so the diagnostics
    // panel still renders something useful (and the user can see that
    // settings.json failed to load via the surfaced error elsewhere).
    let settings = crate::services::config_service::load_settings(&app).unwrap_or_default();
    NotificationDiagnostics {
        desktop_notifications_enabled: settings.desktop_notifications,
        notification_style: settings.notification_style,
        platform: std::env::consts::OS.to_string(),
        // The same test the notification plugin uses to decide that a macOS
        // development build posts as Terminal.
        development_build: tauri::is_dev(),
        app_identity: app.config().identifier.clone(),
        // The plugin only uses that identity on Windows when MeedyaDL is
        // not running straight from a build folder.
        app_identity_in_use: !tauri::utils::platform::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|d| d.display().to_string()))
            .is_some_and(|dir| crate::services::notification_service::runs_from_build_folder(&dir)),
    }
}

/// The notification diagnostics readout (#834, reworked #1431).
#[derive(serde::Serialize)]
pub struct NotificationDiagnostics {
    /// Mirrors `AppSettings::desktop_notifications` (saved value).
    pub desktop_notifications_enabled: bool,
    /// Mirrors `AppSettings::notification_style` — one of
    /// `in_app_only`, `native_and_in_app`, `native_only`.
    pub notification_style: String,
    /// Current build's target OS — `macos`, `windows`, `linux`, etc.
    pub platform: String,
    /// Whether this is a development build. On macOS a development build
    /// posts its notifications as Terminal, not as MeedyaDL, so they are
    /// governed by Terminal's notification settings.
    pub development_build: bool,
    /// The identity MeedyaDL's notifications are filed under on Windows,
    /// which groups them by it in its notification settings.
    pub app_identity: String,
    /// Whether that identity is actually used. `false` when MeedyaDL runs
    /// straight from a build folder: Windows then files its notifications
    /// under PowerShell.
    pub app_identity_in_use: bool,
}

/// Runs the output-directory integrity scan (#537 chunk B).
///
/// Walks the user's configured `output_path` (loaded from settings)
/// looking for historic damage from pre-v1.6 broken builds:
/// `-.mp4`/`-.jpg` empty-tag filenames, `[Unknown]/` folder
/// segments, and zero-byte fixed-name covers. Returns the structured
/// report so the Settings → Advanced → Diagnostics panel can render
/// a per-issue list to the user.
///
/// User-initiated only (button in the Diagnostics panel). No
/// startup auto-run yet — that's gated behind a feature flag in the
/// #537 spec and lands after this MVP is proven on real user data.
///
/// Runs synchronously under `spawn_blocking` because the walk can
/// take several seconds on libraries with 1000+ albums — we don't
/// want to block Tauri's async runtime for the duration.
///
/// **Frontend caller:** `runIntegrityScan()` in `src/lib/tauri-commands.ts`.
#[tauri::command]
pub async fn run_integrity_scan(
    app: tauri::AppHandle,
) -> Result<crate::services::integrity_scan::IntegrityScanReport, String> {
    let settings = crate::services::config_service::load_settings(&app).unwrap_or_default();
    let output_path = if settings.output_path.is_empty() {
        // Empty output_path means the user is using the default
        // (resolved per-platform at download time). Fall back to the
        // user's Music dir so the scan still has a concrete root on
        // a fresh install. `dirs::audio_dir` returns
        // `~/Music` on macOS/Linux and `Music` under the user
        // profile on Windows. If even that resolves to None (very
        // unusual — happens on locked-down kiosk setups) we bail
        // with an actionable error.
        dirs::audio_dir().ok_or_else(|| {
            "No output path configured and the OS doesn't expose a default \
             Music directory. Set Output Path in Settings → Download → Tools \
             and try again."
                .to_string()
        })?
    } else {
        std::path::PathBuf::from(&settings.output_path)
    };

    // `spawn_blocking` because the walk is purely synchronous file I/O
    // and can take seconds on big libraries — blocking the runtime
    // would freeze every other IPC for the duration.
    let report =
        tokio::task::spawn_blocking(move || crate::services::integrity_scan::scan(&output_path))
            .await
            .map_err(|e| format!("Integrity scan task panicked: {e}"))?;

    // Activity-log breadcrumb so the user has a record of when they
    // ran the scan and what it found. The full per-issue list goes
    // to the frontend modal; here we just summarise.
    let degenerate = report.degenerate_name_count();
    let zero_byte = report.zero_byte_cover_count();
    let summary = if degenerate == 0 && zero_byte == 0 {
        format!(
            "Integrity scan: {} file(s) walked, no issues found.",
            report.files_walked
        )
    } else {
        format!(
            "Integrity scan: {} file(s) walked, {} degenerate name(s), \
             {} zero-byte cover(s). See Settings → Advanced → Diagnostics \
             for the full list.",
            report.files_walked, degenerate, zero_byte
        )
    };
    crate::utils::activity_log::emit_app_log(&app, &summary);

    Ok(report)
}
