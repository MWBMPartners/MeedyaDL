// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Dependency manager service.
// Downloads, installs, and manages external tool dependencies required
// by GAMDL: FFmpeg, mp4decrypt, N_m3u8DL-RE, and MP4Box (all required).
// Each tool is downloaded from its official release source and installed
// to {app_data}/tools/{tool_name}/.
//
// ## Architecture Overview
//
// External tools are binary dependencies that GAMDL invokes as subprocesses
// during the download pipeline. This service handles their lifecycle:
//
// ```
// Setup Wizard UI --> install_tool("ffmpeg")
//                        |
//                     get_tool_download_url() --> platform-specific URL
//                        |
//                     archive::download_and_extract_verified() --> {app_data}/tools/ffmpeg/
//                        |
//                     find_binary_recursive() --> locate binary in extracted dir
//                        |
//                     set_executable() + get_tool_version() --> verify working
// ```
//
// ## Tool Inventory
//
// | Tool        | Required | Source                        | Purpose                     |
// |-------------|----------|-------------------------------|-----------------------------|
// | FFmpeg      | Yes      | BtbN/FFmpeg-Builds, evermeet  | Audio/video remuxing        |
// | mp4decrypt  | Yes      | Bento4 SDK                    | DRM decryption              |
// | N_m3u8DL-RE | Yes      | nilaoda/N_m3u8DL-RE           | HLS/DASH stream downloading |
// | MP4Box      | Yes      | GPAC project                  | MP4 muxing and remuxing     |
//
// ## Cross-Platform URL Selection
//
// Each tool has a dedicated URL resolver function (get_ffmpeg_url, etc.) that
// maps (OS, architecture) to the correct pre-built binary archive URL. The
// functions handle platform-specific quirks (e.g., macOS FFmpeg from evermeet.cx,
// MP4Box requiring Homebrew on macOS).
//
// ## References
//
// - Reqwest HTTP client for downloads: https://docs.rs/reqwest/latest/reqwest/
// - FFmpeg builds: https://github.com/BtbN/FFmpeg-Builds (Linux/Windows), https://evermeet.cx/ffmpeg/ (macOS)
// - Bento4 (mp4decrypt): https://www.bento4.com/
// - N_m3u8DL-RE: https://github.com/nilaoda/N_m3u8DL-RE
// - GPAC (MP4Box): https://gpac.io/
// - Tokio async filesystem operations: https://docs.rs/tokio/latest/tokio/fs/

use base64::Engine;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use tauri::AppHandle;

// `archive` provides download_and_extract_verified() for streaming HTTP download + archive extraction,
// and set_executable() for chmod +x on Unix systems.
// `platform` provides get_tools_dir() for resolving the {app_data}/tools/ directory.
use crate::utils::{archive, platform};

// ============================================================
// Tool version requirements (compiled from tool-versions.toml)
// ============================================================

/// The tool-versions.toml file, compiled into the binary at build time.
/// This avoids runtime file I/O and ensures version requirements always
/// match the application version.
const TOOL_VERSIONS_TOML: &str = include_str!("../../tool-versions.toml");

/// Parsed version requirement for a single tool from tool-versions.toml.
#[derive(Debug, serde::Deserialize)]
struct ToolVersionConfig {
    minimum_version: String,
    binary_name: String,
    version_flag: String,
}

/// Loads the tool version config for a specific tool from the compiled TOML.
fn load_tool_version_config(tool_id: &str) -> Option<ToolVersionConfig> {
    let config: toml::Value = toml::from_str(TOOL_VERSIONS_TOML).ok()?;
    let tool_table = config.get(tool_id)?;
    toml::from_str(&toml::to_string(tool_table).ok()?).ok()
}

/// Configuration for the fallback tool mirror repository.
/// Parsed from the [mirror] section of tool-versions.toml.
///
/// The mirror hosts pre-built binaries with standardized naming at a GitHub
/// repository. When primary upstream sources fail (404, URL changes, etc.),
/// the dependency manager queries this repo's releases for matching assets.
#[derive(Debug, serde::Deserialize)]
struct MirrorConfig {
    /// GitHub repository in "owner/name" format (e.g., "MeedyaSuite/MeedyaSuite-tools")
    github_repo: String,
    /// Release tag to query for downloadable assets (e.g., "latest")
    release_tag: String,
}

/// Loads the mirror repository configuration from the compiled TOML.
///
/// Returns `None` if the [mirror] section is missing or malformed,
/// which disables mirror fallback silently.
fn load_mirror_config() -> Option<MirrorConfig> {
    let config: toml::Value = toml::from_str(TOOL_VERSIONS_TOML).ok()?;
    let mirror_table = config.get("mirror")?;
    toml::from_str(&toml::to_string(mirror_table).ok()?).ok()
}

/// Loads a pinned SHA-256 hash for a specific mirror asset filename, from
/// the compiled `tool-versions.toml`'s optional `[mirror.asset_hashes]`
/// table (#987).
///
/// Returns `None` when the table is absent, malformed, or simply doesn't
/// list this asset — every one of those cases means "unverified",
/// preserving pre-#987 behaviour (mirror downloads proceed without
/// checksum verification unless explicitly pinned).
fn load_mirror_asset_hash(asset_filename: &str) -> Option<String> {
    let hash = parse_mirror_asset_hash(TOOL_VERSIONS_TOML, asset_filename);
    if let Some(ref h) = hash {
        log::info!("Found pinned SHA-256 for mirror asset '{asset_filename}': {h}");
    }
    hash
}

/// Pure parsing core for [`load_mirror_asset_hash()`], factored out so it
/// can be unit tested against inline TOML fixtures without depending on
/// the compiled `tool-versions.toml` file.
///
/// Filename matching is case-insensitive (mirror asset names are produced
/// by CI tooling and casing can vary by platform/runner).
fn parse_mirror_asset_hash(toml_src: &str, asset_filename: &str) -> Option<String> {
    let config: toml::Value = toml::from_str(toml_src).ok()?;
    let hashes_table = config.get("mirror")?.get("asset_hashes")?.as_table()?;
    let target_lower = asset_filename.to_lowercase();
    hashes_table.iter().find_map(|(key, value)| {
        if key.to_lowercase() == target_lower {
            value.as_str().map(str::to_string)
        } else {
            None
        }
    })
}

/// A pinned Windows GPAC NSIS installer URL + expected SHA-256, parsed
/// from the compiled `tool-versions.toml`'s optional
/// `[gpac.windows_installer]` table (#987).
struct GpacWindowsInstallerPin {
    url: String,
    sha256: String,
    /// The GPAC version the pinned installer contains, if the pin says.
    /// Optional, and used only by the update check: a copy from GPAC's own
    /// installer can only ever be "updated" to exactly this version, since
    /// the installer downloads this one fixed file. See
    /// [`gpac_pinned_version_for_this_platform`].
    version: Option<String>,
}

/// Loads the pinned Windows GPAC NSIS installer configuration, if present.
///
/// Returns `None` when the `[gpac.windows_installer]` section is absent
/// (the default) or malformed — in both cases `install_mp4box_windows()`
/// skips straight to the mirror fallback rather than executing an
/// unverifiable download.
fn load_gpac_windows_installer_pin() -> Option<GpacWindowsInstallerPin> {
    parse_gpac_installer_pin(TOOL_VERSIONS_TOML, "windows_installer")
}

/// The same lookup for macOS: `[gpac.macos_installer]`.
///
/// Absent by default, exactly like the Windows one, and absent means the
/// upstream installer is refused rather than downloaded unchecked.
fn load_gpac_macos_installer_pin() -> Option<GpacWindowsInstallerPin> {
    parse_gpac_installer_pin(TOOL_VERSIONS_TOML, "macos_installer")
}

/// The same lookup for Linux: `[gpac.linux_installer]`.
fn load_gpac_linux_installer_pin() -> Option<GpacWindowsInstallerPin> {
    parse_gpac_installer_pin(TOOL_VERSIONS_TOML, "linux_installer")
}

/// Pure parsing core for [`load_gpac_windows_installer_pin()`], factored
/// out for unit testing against inline TOML fixtures.
///
/// Requires both `url` to be non-empty AND `sha256` to look like a
/// well-formed SHA-256 hex digest (exactly 64 hex characters) — anything
/// short of that is treated as "not configured" (with a `log::warn!` so a
/// typo'd pin doesn't fail silently) rather than passed through to the
/// downloader, since a malformed hash could never successfully verify
/// anyway.
fn parse_gpac_installer_pin(toml_src: &str, section: &str) -> Option<GpacWindowsInstallerPin> {
    let config: toml::Value = toml::from_str(toml_src).ok()?;
    let table = config.get("gpac")?.get(section)?;

    let url = table.get("url")?.as_str()?.to_string();
    let sha256 = table.get("sha256")?.as_str()?.to_lowercase();

    if url.is_empty() {
        log::warn!("[gpac.{section}] is present but 'url' is empty — ignoring pin");
        return None;
    }
    if sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        log::warn!(
            "[gpac.{section}] 'sha256' is not a well-formed 64-character hex digest — ignoring pin"
        );
        return None;
    }

    let version = table
        .get("version")
        .and_then(|v| v.as_str())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());

    Some(GpacWindowsInstallerPin {
        url,
        sha256,
        version,
    })
}

/// The version the GPAC installer pinned for THIS operating system
/// contains, or `None` when there is no pin or the pin does not say.
///
/// # Why the update check needs this
///
/// A copy of MP4Box from GPAC's own installer used to be compared against
/// GPAC's latest GitHub release. But the installer never downloads "the
/// latest": it downloads the one fixed, checksum-verified file pinned in
/// `tool-versions.toml`. So with a pin at 2.6.0 and GPAC at 2.8, the page
/// would offer 2.8 for ever, and every Update would reinstall 2.6.0 — the
/// "same bytes again" mistake #273 warns against above all (Codex, batch-5
/// review, finding 2). The right thing to compare against is the pinned
/// version. It cannot happen today, since every pin is commented out.
pub(crate) fn gpac_pinned_version_for_this_platform() -> Option<String> {
    let pin = match std::env::consts::OS {
        "windows" => load_gpac_windows_installer_pin(),
        "macos" => load_gpac_macos_installer_pin(),
        "linux" => load_gpac_linux_installer_pin(),
        _ => None,
    }?;
    pin.version
}

// ============================================================
// Update-check support (issue #273)
// ============================================================
//
// MeedyaDL checked only two of its five required helper programmes for
// updates — FFmpeg and N_m3u8DL-RE — and FFmpeg's own check could never
// find one anyway, because it was comparing against BtbN's release tag,
// and that tag is the literal word "latest" with no number in it at all.
// The functions below give the other three (mp4decrypt, MP4Box,
// MediaInfo) a real check, and replace FFmpeg's broken one with a
// build-date comparison — see `check_ffmpeg_update()` in
// `update_checker.rs` for why a date, not a version number, is the only
// honest thing to compare FFmpeg against.

/// Who owns an installed copy of a helper programme — the gate every
/// update check added for issue #273 uses before proposing a "newer version
/// available".
///
/// # Three answers, not two
///
/// This used to be a yes/no, `is_meedyadl_managed()`, and "no" covered two
/// very different situations: a copy we KNOW belongs to something else (a
/// package manager, or one found on the system), and a copy whose owner
/// nobody recorded (no `.source` file at all, or an unreadable one). Both
/// were skipped with nothing on screen — so an old copy with no marker,
/// such as an MP4Box from the macOS `.pkg` route before it wrote one, was
/// never checked and never said so (Codex, batch-5 review, finding 5).
/// Both are still left untouched; only the unknown one now says it could
/// not be checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolOwnership {
    /// MeedyaDL downloaded this copy itself (`.source` is exactly "managed").
    MeedyaDl,
    /// Known to belong to something else: a package-manager reference
    /// (`"homebrew:ffmpeg"`, `"apt:gpac"`, …) or the generic `"system"`.
    /// Offering our own reinstall would fight whatever keeps it current.
    SomethingElse,
    /// Nobody recorded who installed it: no `.source` file, an unreadable
    /// one, or an empty one. Left alone — replacing a copy we cannot place
    /// could be unwanted — but reported as "could not check".
    Unknown,
}

/// Reads the `.source` marker `install_tool()` and `copy_and_verify_mp4box()`
/// write. See [`ToolOwnership`].
pub(crate) fn tool_ownership(app: &AppHandle, tool_id: &str) -> ToolOwnership {
    let marker = std::fs::read_to_string(get_tool_dir(app, tool_id).join(".source")).ok();
    ownership_from_marker(marker.as_deref())
}

/// Pure core of [`tool_ownership()`], split out so the rule can be unit
/// tested without touching a real file.
///
/// "Something else" needs positive evidence: the word "system", or a
/// marker naming a real package manager and a safe package name. Anything
/// else — a damaged marker such as "manag", or one written by some future
/// version — is UNKNOWN, not "someone else's". It used to be the other way
/// round, so an unplaceable copy was skipped in silence rather than shown
/// as "could not check" (Codex, batch-5 review round 2).
fn ownership_from_marker(marker: Option<&str>) -> ToolOwnership {
    match marker.map(str::trim) {
        Some("managed") => ToolOwnership::MeedyaDl,
        Some("system") => ToolOwnership::SomethingElse,
        Some(m) if crate::services::package_manager::PackageRef::parse_marker(m).is_some() => {
            ToolOwnership::SomethingElse
        }
        _ => ToolOwnership::Unknown,
    }
}

/// Reads the installed version of a helper programme, keeping the reason
/// when it could not be read.
///
/// `Ok(None)` means there is no copy at all. `Err(reason)` means a copy
/// IS there but running it to ask its version failed — no permission to
/// run it, the wrong kind of file for this computer, and so on. Callers
/// used to write `get_tool_version(..).await.ok()`, which turned that
/// failure into `None`, which every check then read as "not installed" —
/// so a copy that could not even start was reported as nothing to update,
/// with nothing on screen (Codex, batch-5 review, finding 3).
pub(crate) async fn read_installed_version(
    app: &AppHandle,
    tool_id: &str,
) -> Result<Option<String>, String> {
    read_version_in(&get_tool_dir(app, tool_id), tool_id).await
}

/// [`read_installed_version`] for a tool folder given by path rather than
/// found through the app. Split out so the "keep the working copy" logic
/// (see [`working_copy_backup_dir`]) can be tested against a temporary
/// folder, with no running app.
async fn read_version_in(tool_dir: &Path, tool_id: &str) -> Result<Option<String>, String> {
    let binary = tool_binary_path_in(tool_dir, tool_id);
    if !binary.exists() {
        return Ok(None);
    }
    get_tool_version(&binary, tool_id).await.map(Some)
}

/// Normalises the MeedyaSuite mirror's Bento4 (mp4decrypt) version string
/// into the dotted form MeedyaDL's own locally-installed-version reader
/// would produce, so the two sides of a comparison actually look alike.
///
/// The mirror's `versions.json` records mp4decrypt's version with
/// hyphens throughout, e.g. `"1-6-0-641"` — that's the literal fragment
/// of Bento4's own SDK archive directory name (`Bento4-SDK-1-6-0-641.<os>`),
/// carried straight through because hyphens survive a filesystem-safe
/// name better than dots do. MeedyaDL's own reading of an *installed*
/// mp4decrypt, by contrast, comes from running the binary and only ever
/// yields three dotted numbers with no build number at all (see
/// `MP4DECRYPT_RE`, which doesn't capture one) — so without this step,
/// `"1-6-0-641"` and `"1.6.0"` would never compare as related versions at
/// all, let alone correctly.
///
/// Converts the first three hyphen-separated numeric segments to dotted
/// form and keeps anything after the third as a hyphenated suffix, e.g.
/// `"1-6-0-641"` -> `"1.6.0-641"`. Left completely unchanged when the
/// input doesn't look like this shape — already dotted, or fewer than
/// three all-numeric hyphen segments — so an unexpected future format in
/// the mirror's file degrades to "compared literally" (which `is_newer()`
/// still handles safely) rather than being silently mangled.
pub(crate) fn normalize_bento4_version(raw: &str) -> String {
    let parts: Vec<&str> = raw.split('-').collect();
    let looks_like_bento4_shape = parts.len() >= 3
        && parts
            .iter()
            .take(3)
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    if !looks_like_bento4_shape {
        return raw.to_string();
    }
    let base = parts[..3].join(".");
    if parts.len() > 3 {
        format!("{base}-{}", parts[3..].join("-"))
    } else {
        base
    }
}

/// Strips the mirror's leading `v` from a MediaInfo version string
/// (`"v26.05"` -> `"26.05"`) so it matches the bare `"26.01"`-shaped
/// string MeedyaDL's own installed-version reader produces (see
/// `MEDIAINFO_RE`, which never captures the `v`). Unlike mp4decrypt,
/// MediaInfo's mirror entry needs no other reshaping — it's already
/// dotted major.minor with no build-number suffix to preserve.
pub(crate) fn normalize_mediainfo_version(raw: &str) -> String {
    raw.trim_start_matches('v').to_string()
}

/// Fetches the MeedyaSuite/MeedyaSuite-tools mirror repository's
/// `versions.json` — the file the mirror itself uses to record which
/// version of each tool it currently holds.
///
/// Used to check mp4decrypt and MediaInfo for updates. Both are
/// distributed EXCLUSIVELY through this mirror (see `get_mp4decrypt_url()`
/// and `get_mediainfo_url()`'s doc comments — neither has a normal
/// versioned upstream release MeedyaDL can download from directly), so
/// the mirror's own record of what it holds is the only meaningful
/// "latest version" to compare an installed copy against. Comparing
/// against the *upstream* project instead (Bento4's own site, MediaArea's
/// own GitHub releases) would be actively misleading: the mirror is
/// frequently a release or two behind upstream, so that comparison would
/// routinely say "update available" when installing it would fetch the
/// exact bytes already on disk — precisely the mistake this feature
/// exists to avoid (see the "one thing to avoid above all" note in the
/// project's issue #273).
///
/// Uses the GitHub Contents API (rather than guessing the mirror's
/// default branch name for a raw.githubusercontent.com URL) so this
/// keeps working even if that branch is ever renamed.
pub(crate) async fn fetch_mirror_versions() -> Result<serde_json::Value, String> {
    // One update check reads this file for FFmpeg, mp4decrypt, MediaInfo
    // and MP4Box. It used to be fetched afresh for each — two to four
    // requests a check, against GitHub's allowance for requests made
    // without signing in, which is small (batch-5 review, finding 6). A
    // successful read is now kept for a few minutes and reused.
    //
    // Only a SUCCESS is kept. A failure is never cached, so a blip does
    // not turn into minutes of "could not check".
    //
    // Why a time limit rather than "once per check": the check runs in
    // several places that do not share state, and threading a copy
    // through all of them would touch far more code than the problem is
    // worth. Five minutes is well past the length of one check, and
    // update checks are already limited to one a minute.
    //
    // This store is for update CHECKS only. Anything that records an
    // identity for good — the FFmpeg install's build date — reads fresh
    // instead. An earlier version of this comment said the worst case was
    // "a mirror change arriving five minutes late"; that was only true for
    // checks. Recorded at install time, a stale date became permanent and
    // later produced a false update offer (Codex, batch-5 review,
    // finding 6).
    //
    // Even a fresh read cannot promise the date belongs to the exact bytes
    // just downloaded: the mirror could publish between the download and
    // this read. That window is seconds wide and existed before the store.
    /// How long one download of the mirror's `versions.json` is reused before it is
    /// fetched again (five minutes), so several tool checks in a row make one request.
    const MIRROR_VERSIONS_REUSE_FOR: std::time::Duration = std::time::Duration::from_secs(300);
    /// The last copy of the mirror's `versions.json` and when it was read. `None`
    /// until the first read. A `Mutex` because several checks can run at once.
    ///
    /// See: https://doc.rust-lang.org/std/sync/struct.Mutex.html
    static CACHED: std::sync::Mutex<Option<(std::time::Instant, serde_json::Value)>> =
        std::sync::Mutex::new(None);
    if let Ok(guard) = CACHED.lock() {
        if let Some((when, value)) = guard.as_ref() {
            if when.elapsed() < MIRROR_VERSIONS_REUSE_FOR {
                return Ok(value.clone());
            }
        }
    }
    // The lock is released before the network request below: holding a
    // standard lock across an `.await` could block the async runtime.
    let fresh = fetch_mirror_versions_uncached().await?;
    if let Ok(mut guard) = CACHED.lock() {
        *guard = Some((std::time::Instant::now(), fresh.clone()));
    }
    Ok(fresh)
}

/// The actual request behind [`fetch_mirror_versions`], which keeps a
/// successful result for a few minutes.
async fn fetch_mirror_versions_uncached() -> Result<serde_json::Value, String> {
    let mirror = load_mirror_config().ok_or_else(|| {
        "Mirror not configured in tool-versions.toml — cannot check its versions.json".to_string()
    })?;

    let url = format!(
        "https://api.github.com/repos/{}/contents/versions.json",
        mirror.github_repo
    );
    let client = crate::utils::http_client::build_simple(15)?;
    let response = client
        .get(&url)
        .header("User-Agent", crate::utils::http_client::APP_USER_AGENT)
        .header("Accept", "application/vnd.github.v3+json")
        .send()
        .await
        .map_err(|e| format!("Failed to reach the mirror's versions.json: {e}"))?;

    if !response.status().is_success() {
        return Err(format!(
            "GitHub returned HTTP {} for {}/versions.json",
            response.status(),
            mirror.github_repo
        ));
    }

    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse the GitHub contents response: {e}"))?;

    let encoded = body
        .get("content")
        .and_then(|v| v.as_str())
        .ok_or("GitHub's response had no 'content' field for versions.json")?;

    // The Contents API wraps its base64 payload at ~60 characters/line;
    // the decoder rejects embedded newlines, so strip all whitespace first.
    let cleaned: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(cleaned)
        .map_err(|e| format!("versions.json content was not valid base64: {e}"))?;

    serde_json::from_slice(&decoded)
        .map_err(|e| format!("The mirror's versions.json was not valid JSON: {e}"))
}

/// Which source a tool's binary actually came from when
/// [`download_tool_with_fallback()`] succeeds.
///
/// Every other tool ignores this — it exists so FFmpeg's caller in
/// `install_tool()` can record which of FFmpeg's three real sources
/// (BtbN on Linux/Windows, evermeet.cx on macOS, or this mirror as the
/// fallback for either) actually supplied the running copy, because the
/// update check needs to ask that SAME source whether it now has
/// something newer — asking a different source would be comparing two
/// independently-built copies that happen to share a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolInstallSource {
    /// The tool's own primary/official source succeeded.
    Primary,
    /// The primary source failed and the MeedyaSuite/MeedyaSuite-tools
    /// mirror was used instead.
    Mirror,
}

/// What MeedyaDL recorded about a FFmpeg install at the moment it was
/// installed: which of the three sources it came from, and how old that
/// build was according to that source at the time.
///
/// Written by `install_tool()` right after a successful FFmpeg install to
/// `{tool_dir}/.ffmpeg-build-info.json`, and read back by
/// `update_checker::check_ffmpeg_update()`.
///
/// `build_date` is `None` when the install succeeded but the follow-up
/// network call to record the build date failed (a real possibility —
/// it's a best-effort extra request, not something that should ever fail
/// the install itself). A missing date means "we cannot check this copy
/// for updates", which the update checker says so plainly rather than
/// quietly treating as "no update found".
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct FfmpegBuildInfo {
    /// `"btbn"`, `"evermeet"`, or `"mirror"` — see [`ToolInstallSource`].
    pub source: String,
    /// RFC 3339 timestamp of the build this copy came from, if it could
    /// be determined at install time.
    pub build_date: Option<String>,
}

/// Path to the FFmpeg build-info marker described by [`FfmpegBuildInfo`].
pub(crate) fn ffmpeg_build_info_path(app: &AppHandle) -> PathBuf {
    get_tool_dir(app, "ffmpeg").join(".ffmpeg-build-info.json")
}

/// Fetches "how old is the build this source currently offers, right
/// now" for one of FFmpeg's three possible sources.
///
/// This is the read half of the FFmpeg update check: FFmpeg has no
/// ordinary version number that means the same thing across all three
/// sources (BtbN's release is permanently tagged the literal word
/// "latest"; evermeet.cx's own version number tracks which upstream
/// FFmpeg *release* a build packages, not when MeedyaDL's specific copy
/// of it was built), so the only honest signal available is a date —
/// compared only against a later reading of the SAME source, never
/// across sources, since BtbN and evermeet.cx build FFmpeg completely
/// independently of each other.
///
/// `fresh` matters only for the mirror. The install passes `true`: the date
/// it records becomes the permanent identity of the copy just installed,
/// so it must never come from the five-minute store of the mirror's
/// versions file — a store read before the mirror published a new build
/// would stamp the NEW build with the OLD date, and a later check would
/// then offer that same build as an update (Codex, batch-5 review,
/// finding 6). The update check passes `false`, where a few minutes' delay
/// is harmless.
pub(crate) async fn fetch_ffmpeg_source_build_date(
    source: &str,
    fresh: bool,
) -> Result<time::OffsetDateTime, String> {
    match source {
        "btbn" => fetch_btbn_ffmpeg_build_date().await,
        "evermeet" => fetch_evermeet_ffmpeg_build_date().await,
        "mirror" => fetch_mirror_ffmpeg_build_date(fresh).await,
        other => Err(format!(
            "'{other}' is not a recognised FFmpeg source — cannot look up its build date"
        )),
    }
}

/// BtbN/FFmpeg-Builds publishes every Linux/Windows build under the same
/// permanent tag, `latest`, with its assets replaced each time — but the
/// release object's own `published_at` field updates with each rebuild
/// (confirmed live on 2026-09-23: the release named "Latest Auto-Build
/// (2026-09-23 14:55)" reported `published_at` from the same day), so
/// that field is a trustworthy build date even though the tag itself
/// never changes.
async fn fetch_btbn_ffmpeg_build_date() -> Result<time::OffsetDateTime, String> {
    let client = crate::utils::http_client::build_simple(15)?;
    let response = client
        .get("https://api.github.com/repos/BtbN/FFmpeg-Builds/releases/tags/latest")
        .header("User-Agent", crate::utils::http_client::APP_USER_AGENT)
        .send()
        .await
        .map_err(|e| format!("BtbN FFmpeg build-date lookup failed: {e}"))?;

    if !response.status().is_success() {
        return Err(format!(
            "BtbN FFmpeg build-date lookup returned HTTP {}",
            response.status()
        ));
    }

    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse BtbN's release response: {e}"))?;

    let published_at = body
        .get("published_at")
        .and_then(|v| v.as_str())
        .ok_or("BtbN's release response had no published_at field")?;

    crate::utils::time_compat::parse_rfc3339(published_at)
        .and_then(crate::utils::time_compat::to_utc)
        .ok_or_else(|| format!("Could not parse BtbN's published_at '{published_at}'"))
}

/// evermeet.cx doesn't publish a JSON date field for its "release" build
/// (its `info/ffmpeg/release` endpoint gives a version number but no
/// date), so this reads the `Last-Modified` header off the exact URL
/// FFmpeg is actually downloaded from — `getrelease/zip`, which redirects
/// through to the real hosting server. Confirmed live on 2026-09-23: that
/// header reported the same date (18 September 2026) as the build's own
/// RSS feed entry, so it's a trustworthy stand-in for "when was this
/// build made" without needing to parse the feed's XML.
async fn fetch_evermeet_ffmpeg_build_date() -> Result<time::OffsetDateTime, String> {
    // No User-Agent header here, matching every other evermeet.cx request
    // this app already makes (the actual FFmpeg download in
    // `archive::download_file()` sends none either, and evermeet.cx has
    // never required one).
    let client = crate::utils::http_client::build_simple(15)?;
    let response = client
        .head("https://evermeet.cx/ffmpeg/getrelease/zip")
        .send()
        .await
        .map_err(|e| format!("evermeet.cx build-date lookup failed: {e}"))?;

    if !response.status().is_success() {
        return Err(format!(
            "evermeet.cx build-date lookup returned HTTP {}",
            response.status()
        ));
    }

    let header = response
        .headers()
        .get(reqwest::header::LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .ok_or("evermeet.cx's response had no Last-Modified header")?;

    crate::utils::time_compat::parse_rfc2822(header)
        .and_then(crate::utils::time_compat::to_utc)
        .ok_or_else(|| format!("Could not parse evermeet.cx's Last-Modified '{header}'"))
}

/// Does the mirror record a build DATE for the FFmpeg it serves to this
/// operating system?
///
/// The mirror's `versions.json` has two FFmpeg entries. `"ffmpeg"` is the
/// date of the Linux/Windows build (`"2026-09-23T15:14:33Z"`, checked live
/// on 24 Sept 2026). `"ffmpeg_macos_arm"` is the Mac build's entry — and it
/// holds a version NUMBER (`"9"`), not a date. A build's age cannot be
/// worked out from a version number, so for a Mac the honest answer to
/// "how old is the mirror's FFmpeg?" is "the mirror does not say".
///
/// This used to go unasked: a Mac copy from the mirror was dated using the
/// Linux/Windows build's entry, both at install and at every update check
/// — a comparison between two things that have nothing to do with the
/// copy on the Mac (batch-5 review, finding 3). It only looked right
/// because both builds happen to be refreshed together.
///
/// One rule, used by both the install and the update check, so the two
/// cannot disagree.
pub(crate) fn mirror_records_ffmpeg_build_date_for(os: &str) -> bool {
    os != "macos"
}

/// The mirror's own `versions.json` records FFmpeg's Linux/Windows entry as
/// an RFC 3339 timestamp already (confirmed live on 2026-09-23:
/// `"2026-09-22T13:38:08Z"`) — the simplest of the three sources to read,
/// since no reshaping is needed at all. On a Mac this refuses: see
/// [`mirror_records_ffmpeg_build_date_for`].
async fn fetch_mirror_ffmpeg_build_date(fresh: bool) -> Result<time::OffsetDateTime, String> {
    if !mirror_records_ffmpeg_build_date_for(std::env::consts::OS) {
        return Err(
            "The mirror records a version number, not a build date, for its macOS FFmpeg — \
             its age cannot be compared"
                .to_string(),
        );
    }
    let versions = if fresh {
        fetch_mirror_versions_uncached().await?
    } else {
        fetch_mirror_versions().await?
    };
    let raw = versions
        .get("ffmpeg")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or("The mirror's versions.json has no 'ffmpeg' entry")?;

    crate::utils::time_compat::parse_rfc3339(raw)
        .and_then(crate::utils::time_compat::to_utc)
        .ok_or_else(|| format!("Could not parse the mirror's ffmpeg build date '{raw}'"))
}

// Regex caches.
//
// Compiling a regex involves parsing the pattern + building an NFA, costing
// hundreds of microseconds. Tool-version probing runs at every startup and
// on every "Check for updates" click, so per-call compilation is wasted
// work that adds up across a session. Each pattern is compiled once via
// `LazyLock` and reused for the rest of the process lifetime — same shape
// as `apple_music_api::parse_apple_music_url` and `process::ERROR_PREFIX_REGEX`.
//
// All patterns are static literals with no user input, so `.expect()` on
// `Regex::new` only fires on developer typos at boot — never at runtime.
static VERSION_TUPLE_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(\d+)\.(\d+)(?:\.(\d+))?").expect("static regex"));
static SEMVER_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(\d+\.\d+(?:\.\d+)?)").expect("static regex"));
static MP4BOX_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?:GPAC|version)\s+(\d+\.\d+(?:\.\d+)?)").expect("static regex")
});
static MP4DECRYPT_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"Bento4 Version (\d+\.\d+\.\d+)").expect("static regex"));
static NM3U8DL_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"v?(\d+\.\d+\.\d+)").expect("static regex"));
static MEDIAINFO_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"v(\d+\.\d+)").expect("static regex"));

/// Parses a version string into (major, minor, patch) components.
///
/// Handles various formats:
///   - "6.1.2" → (6, 1, 2)
///   - "5.0" → (5, 0, 0)
///   - "2.4-DEV" → (2, 4, 0)
///   - "N-112479-..." → None (`FFmpeg` nightly builds without numeric version)
fn parse_version_tuple(version_str: &str) -> Option<(u32, u32, u32)> {
    let caps = VERSION_TUPLE_RE.captures(version_str)?;

    let major: u32 = caps.get(1)?.as_str().parse().ok()?;
    let minor: u32 = caps.get(2)?.as_str().parse().ok()?;
    let patch: u32 = caps
        .get(3)
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0);

    Some((major, minor, patch))
}

/// Extracts a version number from a tool's version output.
///
/// Each tool has a different version output format. This function applies
/// tool-specific parsing to extract the semver-like version.
///
/// Examples:
///   - `FFmpeg`: "ffmpeg version 6.1.2-..." → "6.1.2"
///   - `FFmpeg` nightly: "ffmpeg version N-112479-..." → skipped (returns None)
///   - `MP4Box`: "`MP4Box` - GPAC version 2.4-DEV-rev18-..." → "2.4"
///   - mp4decrypt: "mp4decrypt version 1.6.0.641" → "1.6.0"
///   - N_m3u8DL-RE: "N_m3u8DL-RE version 0.5.1-beta" → "0.5.1"
fn extract_version_from_output(output: &str, tool_id: &str) -> Option<String> {
    let first_line = output.lines().next()?.trim();

    match tool_id {
        // ffprobe, FFmpeg's companion, prints the same banner with its own
        // name ("ffprobe version 6.1.2 ..."). It is read by the same rule,
        // so a nightly ffprobe counts as a real reading exactly as a
        // nightly ffmpeg does: the generic rule below would have read
        // "ffprobe version N-112479-..." as no version at all, and the
        // keep-or-restore step would then have refused every nightly build.
        "ffmpeg" | "ffprobe" => {
            // FFmpeg: "ffmpeg version 6.1.2-..." or "ffmpeg version N-112479-..."
            // Skip nightly builds starting with "N-" (no numeric version)
            let after_version = first_line.strip_prefix(&format!("{tool_id} version "))?;
            if after_version.starts_with('N') {
                // Nightly build — can't reliably compare, accept as compatible
                return Some("nightly".to_string());
            }
            Some(SEMVER_RE.find(after_version)?.as_str().to_string())
        }
        "mp4box" => {
            // MP4Box: "MP4Box - GPAC version 2.4-DEV..." or "GPAC version 2.4..."
            let caps = MP4BOX_RE.captures(first_line)?;
            Some(caps.get(1)?.as_str().to_string())
        }
        "mp4decrypt" => {
            // mp4decrypt has no --version flag. When run with no args, outputs:
            //   MP4 Decrypter - Version 1.4
            //   (Bento4 Version 1.6.0.0)
            // Extract the Bento4 version from the full output.
            let caps = MP4DECRYPT_RE.captures(output)?;
            Some(caps.get(1)?.as_str().to_string())
        }
        "nm3u8dlre" => {
            // N_m3u8DL-RE: "N_m3u8DL-RE version 0.5.1-beta" or just "v0.5.1-beta"
            let caps = NM3U8DL_RE.captures(first_line)?;
            Some(caps.get(1)?.as_str().to_string())
        }
        "mediainfo" => {
            // MediaInfo: "MediaInfo Command line,\nMediaInfoLib - v26.01"
            // The version is on the second line, but first_line may be the first.
            // Try to find "v{major}.{minor}" anywhere in the output.
            let caps = MEDIAINFO_RE.captures(output)?;
            Some(caps.get(1)?.as_str().to_string())
        }
        _ => {
            // Generic: try to find any version-like pattern
            Some(SEMVER_RE.find(first_line)?.as_str().to_string())
        }
    }
}

/// Checks if a detected version meets the minimum requirement.
///
/// Compares major.minor.patch tuples. Returns true if detected >= minimum.
/// Also returns true for special "nightly" versions (assumed to be bleeding edge).
fn meets_minimum_version(detected_version: &str, minimum_version: &str) -> bool {
    // Nightly/dev builds are assumed to be recent enough
    if detected_version == "nightly" || detected_version.contains("DEV") {
        return true;
    }

    let Some(detected) = parse_version_tuple(detected_version) else {
        return false; // Can't parse → assume incompatible
    };

    let Some(minimum) = parse_version_tuple(minimum_version) else {
        return true; // Can't parse minimum → accept anything
    };

    // Compare: major, then minor, then patch
    detected >= minimum
}

/// Checks if Rosetta 2 is available on macOS for running `x86_64` binaries
/// on Apple Silicon.
///
/// Returns `true` on non-macOS platforms or on Intel Macs (where Rosetta
/// isn't needed). Returns `false` only on Apple Silicon without Rosetta 2.
///
/// Detection method: checks for the Rosetta 2 runtime file at
/// `/Library/Apple/usr/share/rosetta/rosetta`, which is created when
/// Rosetta 2 is installed (either manually or auto-prompted by macOS).
fn is_rosetta2_available() -> bool {
    // Not macOS → Rosetta 2 is irrelevant
    if cfg!(not(target_os = "macos")) {
        return true;
    }

    // Intel Mac → no need for Rosetta 2
    if std::env::consts::ARCH != "aarch64" {
        return true;
    }

    // Apple Silicon → check if Rosetta 2 runtime is installed
    std::path::Path::new("/Library/Apple/usr/share/rosetta/rosetta").exists()
}

/// The ordered absolute directories to probe for a system package-manager
/// (Homebrew, MacPorts, apt/dnf, snap, Linuxbrew) install, on top of the
/// inherited PATH. Needed because a Finder-launched macOS `.app` inherits
/// launchd's minimal `/usr/bin:/bin:/usr/sbin:/sbin` (no `/opt/homebrew/bin`),
/// so a bare `which` misses Homebrew tools. Windows returns empty — Choco/Scoop
/// shims live on PATH and are covered by `where`.
pub(crate) fn system_tool_search_dirs() -> Vec<PathBuf> {
    let base: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/opt/homebrew/bin", // Homebrew (Apple Silicon)
            "/usr/local/bin",    // Homebrew (Intel) / manual
            "/opt/local/bin",    // MacPorts
            "/usr/bin",
            "/bin",
            "/usr/sbin",
        ]
    } else if cfg!(target_os = "linux") {
        &[
            "/usr/local/bin",
            "/usr/bin",
            "/bin",
            "/snap/bin",
            "/home/linuxbrew/.linuxbrew/bin", // Linuxbrew (multi-user)
        ]
    } else {
        &[]
    };
    // `mut` is only exercised by the Linux-only per-user Linuxbrew push below;
    // on macOS/Windows that cfg block is compiled out, so allow unused_mut there
    // (keep the lint active on Linux, where the mutation is real).
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut dirs: Vec<PathBuf> = base.iter().map(PathBuf::from).collect();
    // Per-user Linuxbrew (~/.linuxbrew/bin), Linux only. Reading our own HOME
    // (not a subprocess env) preserves the zero-`Command::env` invariant.
    #[cfg(target_os = "linux")]
    if let Ok(home) = std::env::var("HOME") {
        let per_user = PathBuf::from(home).join(".linuxbrew/bin");
        if per_user.is_absolute() {
            dirs.push(per_user);
        }
    }
    dirs
}

/// Defence-in-depth: on Unix, rejects a candidate whose resolved target (or its
/// containing directory) is world-writable — so detection never adopts a binary
/// an unprivileged process could have planted. Homebrew/system dirs are not
/// world-writable, so legitimate installs pass. Always `true` on Windows.
#[cfg(unix)]
pub(crate) fn is_trusted_binary(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let world_writable =
        |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.permissions().mode() & 0o002 != 0);
    !world_writable(&real) && real.parent().is_none_or(|parent| !world_writable(parent))
}

/// Non-Unix version of `is_trusted_binary`: there are no file permission bits to
/// check here, so every candidate is accepted. (The Unix version rejects
/// world-writable files and folders.)
#[cfg(not(unix))]
pub(crate) fn is_trusted_binary(_path: &Path) -> bool {
    true
}

/// Searches for a tool in the system PATH and returns its path and version
/// if found and compatible with the minimum version requirement.
///
/// Uses `which` (Unix) or `where` (Windows) to locate the binary in PATH, then
/// falls back to probing [`system_tool_search_dirs`] directly (Homebrew,
/// MacPorts, Linuxbrew, snap, base dirs) so a Finder-launched macOS app with a
/// minimal PATH still finds `brew install`ed tools. All candidates are absolute,
/// existing, and [`is_trusted_binary`].
///
/// # Returns
/// * `Some((path, version))` if the tool is found and version could be detected
/// * `None` if the tool is not found or version detection fails
pub async fn find_system_tool(tool_id: &str) -> Option<(PathBuf, String)> {
    let config = load_tool_version_config(tool_id)?;

    // Use `which` on Unix, `where` on Windows to search PATH
    let which_cmd = if cfg!(target_os = "windows") {
        "where"
    } else {
        "which"
    };

    let output = tokio::process::Command::new(which_cmd)
        .arg(&config.binary_name)
        .output()
        .await
        .ok()?;

    let path = if output.status.success() {
        // Parse the first line of output as the binary path.
        let path_str = String::from_utf8_lossy(&output.stdout)
            .trim()
            .lines()
            .next()
            .unwrap_or("")
            .to_string();
        let p = PathBuf::from(&path_str);
        // Require an absolute, existing, trusted path (reject a relative or
        // world-writable `which`/`where` result).
        if p.is_absolute() && p.exists() && is_trusted_binary(&p) {
            Some(p)
        } else {
            None
        }
    } else {
        None
    };

    // If not on the inherited PATH — minimal for a Finder-launched macOS app,
    // so `which` misses Homebrew — probe the known package-manager install dirs
    // directly (Homebrew, MacPorts, Linuxbrew, snap, base dirs).
    let path = path.or_else(|| {
        system_tool_search_dirs().into_iter().find_map(|dir| {
            let candidate = dir.join(&config.binary_name);
            (candidate.exists() && is_trusted_binary(&candidate)).then_some(candidate)
        })
    });

    let path = path?;

    // Get the version using the tool's version flag.
    //
    // Within VERSION_PROBE_LIMIT, and the programme is stopped if it runs
    // past it (kill_on_drop). This search runs while an install, or the
    // status check's adoption step, holds the one-install-at-a-time claim
    // (claim_tool_install). With no limit, a system copy that hung when
    // asked for its version held that claim until the app was restarted,
    // so every later install of that tool was refused as "already being
    // installed" (Codex, review of ef9a5941). A copy that does not answer
    // in time is treated as not found: nothing is adopted.
    let version_output = tokio::time::timeout(
        VERSION_PROBE_LIMIT,
        tokio::process::Command::new(&path)
            .arg(&config.version_flag)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;

    // Combine stdout and stderr (some tools output version to stderr)
    let stdout = String::from_utf8_lossy(&version_output.stdout);
    let stderr = String::from_utf8_lossy(&version_output.stderr);
    let combined = if stdout.trim().is_empty() {
        stderr.to_string()
    } else {
        stdout.to_string()
    };

    // Extract a version string from the output
    let version = extract_version_from_output(&combined, tool_id)?;

    log::info!(
        "Found system {} at {} (version {})",
        tool_id,
        path.display(),
        version
    );

    Some((path, version))
}

/// Detects an existing compatible system/package-manager install of `tool_id`
/// and adopts it IN PLACE — writing the `.external-path` reference pointer + the
/// `.source` marker (no copy), exactly like `install_tool`'s system tier — so
/// both the wizard status and every runtime consumer (which resolve via
/// `get_tool_binary_path`) see it WITHOUT the user having to click Install.
///
/// This closes the #1081 gap where detection only ran on an explicit install.
/// It adopts the version as found and deliberately does NOT trigger a
/// `brew upgrade` (that stays an explicit, install-time action). Returns
/// `(path, source_label)` on success; `None` if no compatible, trusted system
/// binary exists (in which case the caller falls back to the download pipeline).
pub async fn adopt_system_tool_if_available(
    app: &AppHandle,
    tool_id: &str,
) -> Option<(PathBuf, String)> {
    // Not while this tool is being installed. Mid-install its folder can be
    // briefly empty (the working copy set aside, the new one not yet in
    // place), which looks exactly like "not installed" to the status check
    // that calls this, and writing a pointer into it then would collide
    // with the install. The install reports its own result when it ends.
    let _installing = claim_tool_install(tool_id)?;
    let (system_path, system_version) = find_system_tool(tool_id).await?;

    // Defence-in-depth: never adopt a world-writable binary.
    if !is_trusted_binary(&system_path) {
        log::warn!(
            "Skipping world-writable system {tool_id} at {}",
            system_path.display()
        );
        return None;
    }

    // Minimum-version gate (mirrors install_tool's system tier).
    let config = load_tool_version_config(tool_id);
    let is_compatible = config
        .as_ref()
        .is_none_or(|c| meets_minimum_version(&system_version, &c.minimum_version));
    if !is_compatible {
        return None;
    }

    // Provenance: attribute to the owning package manager when possible
    // (Homebrew formula, pipx venv, dpkg/rpm package, …), else a generic
    // "system" marker. Status-time adoption is detection only and never
    // triggers a package-manager upgrade.
    let source = crate::services::package_manager::detect_owner(&system_path)
        .await
        .map(|r| r.to_marker())
        .unwrap_or_else(|| "system".to_string());

    // Adopt in place: reference pointer + source marker, no copy.
    let tool_dir = get_tool_dir(app, tool_id);
    std::fs::create_dir_all(&tool_dir).ok()?;
    std::fs::write(
        tool_dir.join(".external-path"),
        system_path.to_string_lossy().as_bytes(),
    )
    .ok()?;
    std::fs::write(tool_dir.join(".source"), &source).ok();

    log::info!(
        "Adopted system {tool_id} in place from {} ({source})",
        system_path.display()
    );
    Some((system_path, source))
}

// ============================================================
// GitHub API resolution + mirror fallback infrastructure
// ============================================================

/// How to pick one asset out of a GitHub release.
#[derive(Debug, Clone, Copy)]
enum AssetMatch<'a> {
    /// The asset's file name contains this text (first match wins).
    Contains(&'a str),
    /// The asset's file name is exactly this text.
    Exact(&'a str),
}

/// One asset of a GitHub release: where to get it, what it is called, and
/// the SHA-256 fingerprint GitHub itself computed for it (`digest`), if any.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GithubAsset {
    url: String,
    name: String,
    /// Lowercase 64-character hex, or `None` when GitHub gave none (older
    /// uploads have `"digest": null`).
    sha256: Option<String>,
}

/// Reads the SHA-256 fingerprint GitHub attaches to a release asset.
///
/// GitHub reports it as `"digest": "sha256:<64 hex>"`. A missing field, a
/// `null`, another algorithm or a malformed value all give `None`, so a
/// caller can never mistake "no fingerprint" for "fingerprint not needed".
fn parse_github_digest(asset: &serde_json::Value) -> Option<String> {
    let raw = asset.get("digest")?.as_str()?;
    let hex = raw.strip_prefix("sha256:")?;
    archive::normalise_sha256(hex).ok()
}

/// Picks one asset from a release's `assets` array (pure, so it can be
/// tested against saved JSON).
fn pick_asset(
    assets: &[serde_json::Value],
    wanted: AssetMatch<'_>,
    context: &str,
) -> Result<GithubAsset, String> {
    for asset in assets {
        let name = asset["name"].as_str().unwrap_or("");
        let hit = match wanted {
            AssetMatch::Contains(text) => name.contains(text),
            AssetMatch::Exact(text) => name == text,
        };
        if hit {
            let url = asset["browser_download_url"]
                .as_str()
                .ok_or("Missing download URL in GitHub release asset")?
                .to_string();
            return Ok(GithubAsset {
                url,
                name: name.to_string(),
                sha256: parse_github_digest(asset),
            });
        }
    }
    Err(format!(
        "No asset matching '{:?}' in {}. Available: {:?}",
        wanted,
        context,
        assets
            .iter()
            .filter_map(|a| a["name"].as_str())
            .collect::<Vec<_>>()
    ))
}

/// Queries a GitHub repository's release for an asset, in ONE request that
/// also yields the asset's published SHA-256 fingerprint.
///
/// Used by every download whose source is a GitHub release (BtbN FFmpeg,
/// N_m3u8DL-RE, rclone and the MeedyaSuite-tools mirror).
///
/// # Arguments
/// * `repo` - GitHub repo in "owner/name" format (e.g., "nilaoda/N_m3u8DL-RE")
/// * `tag` - Release tag ("latest" uses the /releases/latest endpoint)
/// * `wanted` - Which asset to pick
///
/// # Errors
/// If the API call fails or no matching asset is found.
async fn resolve_github_release_asset(
    repo: &str,
    tag: &str,
    wanted: AssetMatch<'_>,
) -> Result<GithubAsset, String> {
    resolve_github_release_asset_inner(repo, tag, wanted)
        .await
        .map_err(ResolveFailure::into_message)
}

/// Why asking GitHub's release answer failed. A refusal because of the
/// anonymous rate limit is told apart from every other failure, because only
/// that one may be answered from the release's checksum file (#1547).
#[derive(Debug)]
enum ResolveFailure {
    /// GitHub refused because too many anonymous requests came from this address.
    RateLimited(String),
    /// Anything else (no network, bad answer, no such asset).
    Other(String),
}

impl ResolveFailure {
    fn into_message(self) -> String {
        match self {
            ResolveFailure::RateLimited(m) | ResolveFailure::Other(m) => m,
        }
    }
}

/// Is a FAILED GitHub answer the rate-limit refusal? HTTP 429, HTTP 403, or
/// the `x-ratelimit-remaining` header saying 0. Only ever asked about a
/// response that was not a success (a success with 0 remaining is fine).
fn is_rate_limited(status: u16, remaining_header: Option<&str>) -> bool {
    status == 429 || status == 403 || remaining_header.is_some_and(|r| r.trim() == "0")
}

/// The failure for a non-success answer, rate-limit or not.
fn failure_for_status(response: &reqwest::Response, what: String) -> ResolveFailure {
    let remaining = response
        .headers()
        .get("x-ratelimit-remaining")
        .and_then(|v| v.to_str().ok());
    if is_rate_limited(response.status().as_u16(), remaining) {
        ResolveFailure::RateLimited(what)
    } else {
        ResolveFailure::Other(what)
    }
}

async fn resolve_github_release_asset_inner(
    repo: &str,
    tag: &str,
    wanted: AssetMatch<'_>,
) -> Result<GithubAsset, ResolveFailure> {
    // Use /releases/tags/{tag} for deterministic resolution. The /releases/latest
    // endpoint returns the "most recently created" release, which may differ from
    // the release explicitly tagged "latest" when a repo has multiple releases.
    // /tags/ ensures we always get the exact tag we asked for.
    //
    // Exception: upstream repos (non-mirror) that use "latest" as a convention
    // for "newest release" without an actual "latest" tag need the /releases/latest
    // endpoint. We detect this by trying /tags/ first and falling back.
    // A User-Agent header is required by the GitHub API (returns 403 without it).
    // 15-second timeout prevents indefinite stalls on unresponsive GitHub API.
    let client = crate::utils::http_client::build_simple(15).map_err(ResolveFailure::Other)?;

    // Try /releases/tags/{tag} first (deterministic, exact tag match).
    // Fall back to /releases/latest if the tag doesn't exist as an explicit tag
    // (e.g., upstream repos that use "latest" as a GitHub convention, not a git tag).
    let tag_url = format!("https://api.github.com/repos/{repo}/releases/tags/{tag}");
    let response = client
        .get(&tag_url)
        .header("User-Agent", crate::utils::http_client::APP_USER_AGENT)
        .send()
        .await
        .map_err(|e| ResolveFailure::Other(format!("GitHub API request failed for {repo}: {e}")))?;

    let release: serde_json::Value = if response.status().as_u16() == 404 && tag == "latest" {
        // Tag "latest" doesn't exist as a git tag — fall back to /releases/latest
        log::debug!("No 'latest' tag in {repo}, falling back to /releases/latest");
        let fallback_url = format!("https://api.github.com/repos/{repo}/releases/latest");
        let fallback_resp = client
            .get(&fallback_url)
            .header("User-Agent", crate::utils::http_client::APP_USER_AGENT)
            .send()
            .await
            .map_err(|e| {
                ResolveFailure::Other(format!(
                    "GitHub API fallback request failed for {repo}: {e}"
                ))
            })?;
        if !fallback_resp.status().is_success() {
            return Err(failure_for_status(
                &fallback_resp,
                format!(
                    "GitHub API returned HTTP {} for {}/releases/latest",
                    fallback_resp.status(),
                    repo
                ),
            ));
        }
        fallback_resp.json().await.map_err(|e| {
            ResolveFailure::Other(format!(
                "Failed to parse GitHub release JSON from {repo}: {e}"
            ))
        })?
    } else if !response.status().is_success() {
        return Err(failure_for_status(
            &response,
            format!(
                "GitHub API returned HTTP {} for {}/releases/tags/{}",
                response.status(),
                repo,
                tag
            ),
        ));
    } else {
        response.json().await.map_err(|e| {
            ResolveFailure::Other(format!(
                "Failed to parse GitHub release JSON from {repo}: {e}"
            ))
        })?
    };

    let assets = release["assets"]
        .as_array()
        .ok_or_else(|| ResolveFailure::Other(format!("No assets in {repo}/releases/{tag}")))?;

    pick_asset(assets, wanted, &format!("{repo}/releases/{tag}")).map_err(ResolveFailure::Other)
}

/// One line of a release's checksum file: the 64-character fingerprint
/// (lowercase) and the exact file name it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ChecksumEntry {
    sha256: String,
    name: String,
}

/// Reads a checksum file (`<64 hex>  <file name>` per line, as BtbN's
/// `checksums.sha256` and the mirror's `SHA256SUMS`) STRICTLY (#1547).
///
/// Blank lines are skipped. Any other line that is not a 64-character hex
/// fingerprint, white space, an optional `*` and a plain file name (letters,
/// digits, `.`, `_`, `-`, `+` only, so the name can never change the address
/// it is put into) refuses the whole file: a file that cannot be read with
/// certainty is not used for a safety check. Upper- or lowercase hex is
/// accepted. A name that appears twice is refused too.
fn parse_checksum_file(text: &str) -> Result<Vec<ChecksumEntry>, String> {
    let mut entries: Vec<ChecksumEntry> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let bad = || {
            format!("The checksum list is not in the expected form (line {}), so MeedyaDL did not use it.", n + 1)
        };
        let (hex, rest) = line.split_at_checked(64).ok_or_else(bad)?;
        let sha256 = archive::normalise_sha256(hex).map_err(|_| bad())?;
        // Between the fingerprint and the name: one or more spaces, and an
        // optional `*` (binary-mode marker).
        let after = rest.trim_start_matches(' ');
        if after.len() == rest.len() {
            return Err(bad());
        }
        let name = after.strip_prefix('*').unwrap_or(after);
        let plain = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'));
        if !plain {
            return Err(bad());
        }
        if entries.iter().any(|e| e.name == name) {
            return Err(format!(
                "The checksum list names {name} more than once, so MeedyaDL did not use it."
            ));
        }
        entries.push(ChecksumEntry {
            sha256,
            name: name.to_string(),
        });
    }
    Ok(entries)
}

/// Picks the ONE entry of a checksum file that matches `wanted`. None, or
/// more than one, is refused: a fingerprint is never guessed.
fn pick_checksum_entry(text: &str, wanted: AssetMatch<'_>) -> Result<ChecksumEntry, String> {
    let entries = parse_checksum_file(text)?;
    let mut hits = entries.into_iter().filter(|e| match wanted {
        AssetMatch::Contains(t) => e.name.contains(t),
        AssetMatch::Exact(t) => e.name == t,
    });
    match (hits.next(), hits.next()) {
        (Some(one), None) => Ok(one),
        (None, _) => Err(format!(
            "The checksum list has no entry for {wanted:?}, so MeedyaDL did not use that download."
        )),
        (Some(_), Some(_)) => Err(format!(
            "The checksum list has more than one entry for {wanted:?}, so MeedyaDL did not use that download."
        )),
    }
}

/// Like [`resolve_github_release_asset`], but when GitHub refuses because of
/// its anonymous rate limit, reads the SAME release's checksum file
/// (`sums_file`) through the plain release-download address (no API, no such
/// limit) and builds the answer from that (#1547). The fingerprint is still
/// an exact 64-hex value for the asset's exact file name, and is never taken
/// from anywhere but the same release. Any other failure is returned as it
/// was.
async fn resolve_asset_with_checksum_fallback(
    repo: &str,
    tag: &str,
    wanted: AssetMatch<'_>,
    sums_file: &str,
) -> Result<GithubAsset, String> {
    match resolve_github_release_asset_inner(repo, tag, wanted).await {
        Ok(asset) => Ok(asset),
        Err(ResolveFailure::Other(m)) => Err(m),
        Err(ResolveFailure::RateLimited(m)) => {
            log::warn!(
                "GitHub's request limit was reached for {repo}; reading the release's {sums_file} instead"
            );
            asset_from_checksum_file(repo, tag, wanted, sums_file)
                .await
                .map_err(|e| format!("{m}\nDetails: the checksum-list fallback also failed: {e}"))
        }
    }
}

/// The most a checksum file may be (a normal one is a few kilobytes).
const MAX_CHECKSUM_FILE_BYTES: usize = 1024 * 1024;

async fn asset_from_checksum_file(
    repo: &str,
    tag: &str,
    wanted: AssetMatch<'_>,
    sums_file: &str,
) -> Result<GithubAsset, String> {
    let base = format!("https://github.com/{repo}/releases/download/{tag}");
    let client = crate::utils::http_client::build_simple(15)?;
    let response = client
        .get(format!("{base}/{sums_file}"))
        .header("User-Agent", crate::utils::http_client::APP_USER_AGENT)
        .send()
        .await
        .map_err(|e| format!("could not read {sums_file} from {repo}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "HTTP {} for {sums_file} from {repo}",
            response.status()
        ));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|e| format!("could not read {sums_file} from {repo}: {e}"))?;
    if bytes.len() > MAX_CHECKSUM_FILE_BYTES {
        return Err(format!("{sums_file} from {repo} is unexpectedly large"));
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| format!("{sums_file} from {repo} is not plain text"))?;
    let entry = pick_checksum_entry(text, wanted)?;
    Ok(GithubAsset {
        url: format!("{base}/{}", entry.name),
        name: entry.name,
        sha256: Some(entry.sha256),
    })
}

/// Returns the standardized mirror asset name prefix for a tool
/// on the current platform.
///
/// Mirror assets follow the convention: `{tool_id}-{os}-{arch}`
/// The file extension varies (.zip for Windows, .tar.gz for Unix).
fn get_mirror_asset_prefix(tool_id: &str) -> Result<String, String> {
    let os_name = match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "macos",
        "linux" => "linux",
        other => return Err(format!("Unsupported OS for mirror: {other}")),
    };
    let arch = std::env::consts::ARCH; // "x86_64" or "aarch64"

    Ok(format!("{tool_id}-{os_name}-{arch}"))
}

/// Queries the mirror repository for a tool's download URL.
///
/// The mirror at `MeedyaSuite/MeedyaSuite-tools` hosts pre-built binaries
/// with standardized naming. This function queries the repo's GitHub
/// Releases API to find the matching asset for the current platform.
///
/// This is used as a fallback when the primary upstream download source
/// fails (e.g., due to URL changes, server downtime, or naming convention
/// changes in upstream projects).
async fn get_mirror_download_url(tool_id: &str) -> Result<ToolDownload, String> {
    let mirror = load_mirror_config().ok_or(
        "Mirror not configured in tool-versions.toml. \
         Cannot fall back to mirror downloads.",
    )?;

    let asset_prefix = get_mirror_asset_prefix(tool_id)?;

    log::info!(
        "Querying mirror {}/releases/{} for asset matching '{}'",
        mirror.github_repo,
        mirror.release_tag,
        asset_prefix
    );

    // Query the mirror repo's release for our platform-specific asset. The
    // same answer carries the asset's SHA-256 fingerprint.
    let asset = resolve_asset_with_checksum_fallback(
        &mirror.github_repo,
        &mirror.release_tag,
        AssetMatch::Contains(&asset_prefix),
        "SHA256SUMS",
    )
    .await?;

    // Determine archive format from the matched filename extension.
    // Uses the honest `detect_archive_format_from_url()` (#981) instead of
    // the old "anything non-.zip is .tar.gz" guess, which silently
    // mislabeled `.tar.xz` assets (e.g. BtbN's Linux FFmpeg build) and fed
    // XZ bytes into the gzip decoder.
    let format = archive::detect_archive_format_from_url(&asset.name).unwrap_or_else(|| {
        log::warn!(
            "Unrecognised archive extension on mirror asset '{}' — assuming tar.gz",
            asset.name
        );
        archive::ArchiveFormat::TarGz
    });

    // The fingerprint: GitHub's own, and the optional pin in
    // tool-versions.toml (#987). If both exist they must agree.
    let pin = load_mirror_asset_hash(&asset.name);
    let sha256 = combine_fingerprints(asset.sha256.as_deref(), pin.as_deref(), &asset.name)?;

    log::info!("Mirror resolved: {asset_prefix} → {}", asset.url);
    Ok(ToolDownload {
        url: asset.url,
        format,
        sha256,
    })
}

/// A download that is allowed to proceed: where it is, what it is, and the
/// SHA-256 fingerprint it must match. There is no way to build one without
/// a fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ToolDownload {
    url: String,
    format: archive::ArchiveFormat,
    sha256: String,
}

/// Settles which fingerprint to use when there may be two (GitHub's and a
/// pin in `tool-versions.toml`). Both present and different, or neither
/// present, is refused.
fn combine_fingerprints(
    github: Option<&str>,
    pin: Option<&str>,
    asset_name: &str,
) -> Result<String, String> {
    let github = github.and_then(|h| archive::normalise_sha256(h).ok());
    let pin = match pin {
        Some(p) => Some(archive::normalise_sha256(p).map_err(|_| {
            format!("The pinned fingerprint for {asset_name} is damaged, so MeedyaDL did not use that download.")
        })?),
        None => None,
    };
    match (github, pin) {
        (Some(g), Some(p)) if g != p => Err(format!(
            "The download {asset_name} does not match the fingerprint MeedyaDL has pinned for it, so MeedyaDL did not use it.\nDetails: GitHub says {g}, pin says {p}"
        )),
        (Some(h), _) | (None, Some(h)) => Ok(h),
        (None, None) => Err(format!(
            "No published fingerprint was available for {asset_name}, so MeedyaDL did not use that download."
        )),
    }
}

/// Why a helper programme is being installed. The Updates page says
/// `Update`; first-time setup, Install and Reinstall say `InstallOrRepair`.
///
/// # Why the installer has to be told
///
/// The Update button and the Install/Reinstall buttons run the same
/// installer, and only an UPDATE must never quietly come from the
/// MeedyaSuite mirror (see [`may_fall_back_to_mirror`]). The first attempt
/// at that rule (192d18bc) tried to GUESS which it was from the state of
/// the copy on disk, and got it wrong both ways (stand-in review, 24 Sept
/// 2026): every BtbN FFmpeg reports its version as the word "nightly", so
/// it read as "broken" and the rule never applied to the very case it was
/// written for; and an MP4Box with no origin record, which the Updates
/// page tells you to reinstall, had that Reinstall refused every time,
/// with a message that was not true. Being told cannot be wrong that way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallPurpose {
    /// First install, Install, Reinstall, or a repair.
    InstallOrRepair,
    /// The Update button on the Updates page.
    Update,
}

/// May an install fall back to the mirror when the programme's own source
/// cannot be used?
///
/// # Why an update is different
///
/// Each update check compares the installed copy against a SPECIFIC source —
/// N_m3u8DL-RE against its GitHub releases, a BtbN or evermeet.cx FFmpeg
/// against that same site, a GPAC-installed MP4Box against GPAC's pinned
/// installer. The mirror can hold the same version or an older one. So a
/// blip at the checked source used to turn "Update" into "reinstall the
/// same bytes, or older ones" — and the check then offered the update again,
/// for ever. That is the one mistake issue #273 says to avoid above all
/// (Codex, batch-5 review, finding 1, blocking).
///
/// So an update may fall back to the mirror only when the mirror IS the
/// source the check compared against. Otherwise it stops, and the current
/// copy is left as it was. Install, Reinstall and repairs still fall back
/// as before: there, any working copy beats none, and getting the same
/// bytes again is exactly what a Reinstall asks for.
fn may_fall_back_to_mirror(purpose: InstallPurpose, mirror_is_checked_source: bool) -> bool {
    match purpose {
        InstallPurpose::InstallOrRepair => true,
        InstallPurpose::Update => mirror_is_checked_source,
    }
}

/// May this install adopt a copy already installed elsewhere on the system
/// (install_tool_for, Step 0)? Never for an update — see the comment there.
fn may_adopt_a_system_copy(purpose: InstallPurpose) -> bool {
    purpose == InstallPurpose::InstallOrRepair
}

/// Is the mirror the source the update check compares `tool_id` against?
/// Asked only for an update. See [`may_fall_back_to_mirror`].
///
/// mp4decrypt and MediaInfo come only from the mirror. A FFmpeg copy is
/// checked against the source recorded when it was installed. (MP4Box is
/// handled by its own route; see install_mp4box_with_fallback.)
///
/// What this does NOT promise: that an update comes from the very source
/// that was checked. For FFmpeg the installer still tries its own main
/// source FIRST, even for a copy checked against the mirror. On Linux and
/// Windows that is harmless — the mirror copies BtbN's builds, so BtbN's is
/// the same age or newer. On a Mac the main source is evermeet.cx, not
/// BtbN, so that reasoning does not hold there — but a Mac FFmpeg from the
/// mirror is reported as "could not check", so it is never offered an
/// update in the first place.
fn mirror_is_checked_source(app: &AppHandle, tool_id: &str) -> bool {
    match tool_id {
        "mp4decrypt" | "mediainfo" => true,
        "ffmpeg" => std::fs::read_to_string(ffmpeg_build_info_path(app))
            .ok()
            .and_then(|s| serde_json::from_str::<FfmpegBuildInfo>(&s).ok())
            .is_some_and(|info| info.source == "mirror"),
        _ => false,
    }
}

/// The message when an update is refused rather than taken from the
/// mirror. Plain words: what happened, that nothing was changed, and why.
fn update_refused_message(tool_id: &str, main_source_error: &str) -> String {
    let name = tool_display_name(tool_id);
    format!(
        "{name} was not updated: the source MeedyaDL checks for {name} updates could not be \
         used ({}). Your current copy has been left as it was. MeedyaDL does not take an \
         update from its backup download source instead, because that source can hold the \
         same version you already have, or an older one. To reinstall {name} anyway, use \
         Settings > Tools.",
        crate::utils::text::truncate_str(main_source_error.trim(), 200)
    )
}

/// The name a person knows ("N_m3u8DL-RE"), not the internal id
/// ("nm3u8dlre"), for messages; falls back to whatever it was given.
fn tool_display_name(tool_id: &str) -> &str {
    TOOLS
        .iter()
        .find(|t| t.id == tool_id)
        .map_or(tool_id, |t| t.name)
}

/// Downloads a tool's archive and extracts it to the tool directory,
/// with automatic fallback to the mirror repository if the primary
/// upstream source fails.
///
/// Resolution order:
///   1. Primary upstream source (hardcoded URL or upstream GitHub API)
///   2. MeedyaSuite/MeedyaSuite-tools mirror repository (fallback)
///
/// ## Stage-and-swap (#996)
///
/// Downloads extract into a *sibling staging directory*
/// (`{tool_dir}.staging`), never directly into `tool_dir`. The real
/// `tool_dir` is only touched — via [`promote_staged_install`] — once a
/// download has fully succeeded. Previously this function deleted
/// `tool_dir` *before* attempting any download, so a reinstall that failed
/// on both primary and mirror (e.g. the #981 Linux x86_64 tar.xz bug,
/// where primary can never extract) destroyed the user's previously
/// working installation, leaving GAMDL unable to run at all. Under
/// stage-and-swap, a total failure leaves `tool_dir` byte-for-byte
/// unchanged.
///
/// Stage-and-swap only protects against a download that FAILS. A download
/// that succeeds but gives a copy that will not start on this computer is
/// dealt with by `keep_old_at` — see [`working_copy_backup_dir`] (#1225).
///
/// # Arguments
/// * `tool_id` - The tool identifier (e.g., "ffmpeg")
/// * `tool_dir` - The target installation directory
/// * `keep_old_at` - Where to set the copy being replaced aside, instead of
///   deleting it, when that copy runs. Passed straight to
///   [`promote_staged_install`].
async fn download_tool_with_fallback(
    tool_id: &str,
    tool_dir: &std::path::Path,
    allow_mirror: bool,
    keep_old_at: Option<&Path>,
) -> Result<ToolInstallSource, String> {
    // Sibling staging directory — never the real tool_dir. Named
    // `{tool_dir}.staging` so it lives alongside (not inside) the real
    // install and can't collide with a legitimate tool subdirectory.
    let staging = tool_dir.with_file_name(format!(
        "{}.staging",
        tool_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("tool")
    ));
    // Clear out any leftover staging dir from a prior crashed/interrupted
    // attempt, then create a fresh one.
    std::fs::remove_dir_all(&staging).ok();
    std::fs::create_dir_all(&staging)
        .map_err(|e| format!("Failed to create staging directory: {e}"))?;

    // Try primary upstream source, extracting into staging (not tool_dir).
    // A daily-rebuilt source (BtbN's `latest`) can change between looking
    // up its fingerprint and downloading, so a fingerprint mismatch is
    // retried ONCE with a fresh look-up before giving up.
    let mut primary_error = String::new();
    for attempt in 1..=2 {
        match get_tool_download_url(tool_id).await {
            Ok(dl) => {
                log::info!("Downloading {tool_id} from primary source: {}", dl.url);
                match archive::download_and_extract_verified(
                    &dl.url, &staging, dl.format, &dl.sha256,
                )
                .await
                {
                    Ok(()) => {
                        return promote_staged_install(&staging, tool_dir, keep_old_at)
                            .map(|()| ToolInstallSource::Primary);
                    }
                    Err(e) => {
                        log::warn!("Primary download failed for {tool_id}: {e}");
                        let retry = attempt == 1 && archive::is_checksum_mismatch(&e);
                        primary_error = e;
                        if retry {
                            std::fs::remove_dir_all(&staging).ok();
                            std::fs::create_dir_all(&staging).map_err(|e| {
                                format!("Failed to recreate staging directory: {e}")
                            })?;
                            continue;
                        }
                    }
                }
            }
            Err(e) => {
                log::warn!("Primary URL resolution failed for {tool_id}: {e}");
                primary_error = e;
            }
        }
        break;
    }

    // Primary failed. If this is an update the mirror cannot honestly
    // serve, stop here — see may_fall_back_to_mirror. tool_dir is
    // untouched: the primary attempt only ever wrote into staging.
    if !allow_mirror {
        std::fs::remove_dir_all(&staging).ok();
        return Err(update_refused_message(tool_id, &primary_error));
    }

    // Primary failed — reset staging (tool_dir is untouched) and try mirror.
    std::fs::remove_dir_all(&staging).ok();
    std::fs::create_dir_all(&staging)
        .map_err(|e| format!("Failed to recreate staging directory: {e}"))?;

    log::info!("Trying mirror fallback for {tool_id}...");
    match get_mirror_download_url(tool_id).await {
        Ok(mirror) => {
            log::info!("Downloading {tool_id} from mirror: {}", mirror.url);
            match archive::download_and_extract_verified(
                &mirror.url,
                &staging,
                mirror.format,
                &mirror.sha256,
            )
            .await
            {
                Ok(()) => promote_staged_install(&staging, tool_dir, keep_old_at)
                    .map(|()| ToolInstallSource::Mirror),
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&staging);
                    Err(format!(
                        "All download sources failed for {tool_id}.\n  Primary: {primary_error}\n  Mirror: {e}"
                    ))
                }
            }
        }
        Err(mirror_err) => {
            let _ = std::fs::remove_dir_all(&staging);
            Err(format!(
                "All download sources failed for {tool_id}.\n  Primary: {primary_error}\n  Mirror: {mirror_err}"
            ))
        }
    }
}

/// Atomically-ish swaps a freshly-staged install into place (#996).
///
/// Two-step so it works on Windows, where renaming onto an existing
/// directory fails: move the old `tool_dir` aside, move `staging` into
/// `tool_dir`'s place, then (usually) delete the old dir. If the final
/// rename fails (e.g. cross-device on some exotic setup), the old dir is
/// best-effort restored so the user isn't left with neither.
///
/// # Where the old copy goes
///
/// * `keep_old_at` is `None`: to the throwaway `{tool_dir}.old`, deleted as
///   soon as the swap is done. Used when the copy being replaced does not
///   run (or there is none), and by MP4Box's mirror route, which checks the
///   new copy runs BEFORE it swaps.
/// * `keep_old_at` is `Some(backup)`: to `backup`, and LEFT there. The
///   caller keeps it until the new copy has been shown to run, and puts it
///   back if it does not — see [`working_copy_backup_dir`] (#1225). This
///   used to be the only place the working copy was thrown away, before
///   anyone had asked the new copy whether it starts.
///
/// # Arguments
/// * `staging` - The sibling staging directory containing the fresh install
/// * `tool_dir` - The real installation directory to replace
/// * `keep_old_at` - Where to keep the copy being replaced, if it is kept
///
/// # Errors
///
/// Returns `Err(String)` if the old install can't be moved aside or the
/// staged install can't be promoted. In both cases the function tries to
/// leave the filesystem in a recoverable state (old install restored when
/// possible) rather than a half-swapped one. When the old copy is being
/// kept, it is never deleted here: if it cannot be moved it stays exactly
/// where it is and nothing is swapped.
fn promote_staged_install(
    staging: &std::path::Path,
    tool_dir: &std::path::Path,
    keep_old_at: Option<&Path>,
) -> Result<(), String> {
    let aside = keep_old_at.map_or_else(
        || {
            tool_dir.with_file_name(format!(
                "{}.old",
                tool_dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("tool")
            ))
        },
        Path::to_path_buf,
    );
    // Only what THIS call moved aside is ever moved back below — never a
    // folder that merely happens to be sitting at `aside`.
    let mut moved_aside = false;
    if tool_dir.exists() {
        if keep_old_at.is_some() {
            if let Err(e) = set_working_copy_aside(tool_dir, &aside) {
                std::fs::remove_dir_all(staging).ok();
                let tool_id = tool_dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("tool");
                return Err(could_not_set_aside_message(tool_id, &e));
            }
            moved_aside = true;
        } else {
            if aside.exists() {
                std::fs::remove_dir_all(&aside).ok();
            }
            match std::fs::rename(tool_dir, &aside) {
                Ok(()) => moved_aside = true,
                Err(_) => std::fs::remove_dir_all(tool_dir).map_err(|e| {
                    format!(
                        "Failed to move aside existing install {}: {e}",
                        tool_dir.display()
                    )
                })?,
            }
        }
    }
    if let Some(parent) = tool_dir.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    std::fs::rename(staging, tool_dir).map_err(|e| {
        if moved_aside {
            let _ = std::fs::rename(&aside, tool_dir);
        }
        format!(
            "Failed to promote staged install {}: {e}",
            tool_dir.display()
        )
    })?;
    if keep_old_at.is_none() {
        let _ = std::fs::remove_dir_all(&aside);
    }
    Ok(())
}

// ============================================================
// Keeping a working copy while a new one goes in (#1225)
// ============================================================
//
// Installing a tool over a copy that already worked used to throw the
// working copy away the moment the new files were unpacked — before
// anyone had asked the new copy whether it even starts. The version check
// came afterwards, and a failure there was accepted and reported as
// "installed". So a new copy that downloaded and unpacked perfectly but
// would not run on this computer (a missing library, the wrong kind of
// processor) replaced one that did. MP4Box's update route had already
// learned not to do this; every other tool, and every Install or
// Reinstall, had not.
//
// Now, when the copy in place runs, it is set aside to
// `{tool}.update-backup` instead of being deleted, and only thrown away
// once the new copy is fully in place — binary found and made runnable,
// FFmpeg's companions and records written, the `.source` record written —
// AND reports a real version (for FFmpeg, its ffprobe too, when the
// set-aside copy's ffprobe works: see "FFmpeg's ffprobe" below).
// Otherwise the new copy is removed and the set-aside one put back.
// `install_tool_for` does this for every tool; the only routes it leaves
// alone are MP4Box's two update routes, which already did the same thing
// their own way (see install_mp4box_with_fallback).
//
// # Set aside at the swap, not before the download
//
// MP4Box's update route moves the folder aside BEFORE it starts, and the
// issue suggested doing the same here. That was rejected for the ordinary
// tools, for two reasons. The download can take minutes, and moving the
// folder first would leave the tool missing for all of that time — a
// download running in the queue meanwhile would fail for want of FFmpeg.
// And the installer READS the current folder before it replaces it: the
// `.source` record (should the package manager be asked to update this
// copy?) and FFmpeg's build record (may an update fall back to the
// mirror?). With the folder already gone, both questions would quietly
// get the wrong answer. So the copy is set aside at exactly the moment
// the old code deleted it — inside the swap (promote_staged_install), or
// just before a system copy is adopted — and nowhere earlier.
//
// MP4Box's Install/Reinstall route is the exception: its platform
// installers delete the folder themselves, deep inside, so there it is
// set aside before they run (as its update route already does).
//
// # When the copy in place does not run
//
// Nothing is kept: there is nothing worth going back to. That is the
// first-install case too, and it behaves exactly as before — including
// accepting a new copy that does not report a version, because refusing
// it would leave the person with nothing at all instead of something that
// may yet work. That case is logged as a warning.
//
// # What this cannot do
//
// It cannot undo a change made OUTSIDE MeedyaDL's own folders. A Reinstall
// of a tool that belongs to a package manager may ask that manager to
// update it (install_tool_for, Step 0), and putting MeedyaDL's pointer to
// that copy back does not put the manager's old version back. The message
// then says the restored copy does not start either, rather than claiming
// all is well.

/// Where a tool's working copy waits while a new copy is put in place:
/// `{tool}.update-backup`, beside the tool's own folder.
///
/// The same name MP4Box's update route has always used, so a copy left
/// behind by either route is found and dealt with by both.
fn working_copy_backup_dir(tool_dir: &Path) -> PathBuf {
    tool_dir.with_file_name(format!(
        "{}.update-backup",
        tool_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("tool")
    ))
}

/// Moves a tool's folder to `backup`. Having nothing to move is not an
/// error.
///
/// Never deletes anything: if the folder cannot be moved (on Windows, for
/// example, while the programme inside it is running) it stays exactly
/// where it is and the caller stops. It also refuses to move onto a folder
/// already at `backup` — that one may be the only working copy, and on
/// Windows the move would fail anyway.
fn set_working_copy_aside(tool_dir: &Path, backup: &Path) -> std::io::Result<()> {
    if !tool_dir.exists() {
        return Ok(());
    }
    if backup.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{} is already there", backup.display()),
        ));
    }
    std::fs::rename(tool_dir, backup)
}

/// Puts a set-aside copy back in place, first removing whatever is there
/// now. If that removal fails, the set-aside copy is left untouched, so it
/// is never lost.
fn put_working_copy_back(tool_dir: &Path, backup: &Path) -> std::io::Result<()> {
    if tool_dir.exists() {
        std::fs::remove_dir_all(tool_dir)?;
    }
    std::fs::rename(backup, tool_dir)
}

/// Settles a copy an earlier install set aside and never finished with —
/// the app was closed part-way, say, or clean-up failed — before a new
/// install starts. The rule is the one update_mp4box_keeping_the_old_copy
/// uses: whichever copy runs wins.
///
/// * The copy in place runs → the set-aside one is stale: remove it.
/// * The copy in place does not run (or is not there at all) → the
///   set-aside one is the better bet: put it back.
fn resolve_leftover_working_copy(
    tool_dir: &Path,
    backup: &Path,
    copy_in_place_runs: bool,
) -> std::io::Result<()> {
    if copy_in_place_runs {
        std::fs::remove_dir_all(backup)
    } else {
        put_working_copy_back(tool_dir, backup)
    }
}

/// Tools with an install, reinstall or update running right now.
///
/// Two at once for the SAME tool could lose its only working copy. Both
/// use the same `{tool}.staging` and `{tool}.update-backup` folders, so a
/// second install starting while the first had the working copy set aside
/// would see that set-aside copy as "left over from an earlier install",
/// and delete it if the first install's new copy happened to be in place
/// and running at that moment. The first install would then find nothing
/// to put back. Settings > Tools and the Updates page each start installs
/// their own way, so the screens alone cannot rule it out: it is ruled out
/// here, where every install passes (#1225 review).
static TOOLS_BEING_INSTALLED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Proof that this call is the only install of its tool running. Dropping
/// it, however the call ends, lets the next one start.
struct ToolInstallClaim(String);

impl Drop for ToolInstallClaim {
    /// Gives up the claim: removes the tool from the busy list. Runs however the
    /// install ends (success, error or panic), and recovers from a poisoned lock
    /// rather than leave the tool blocked for good.
    ///
    /// See: https://doc.rust-lang.org/std/ops/trait.Drop.html
    fn drop(&mut self) {
        let mut busy = TOOLS_BEING_INSTALLED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        busy.retain(|t| t != &self.0);
    }
}

/// Claims `tool_id` for one install, or `None` if another is running.
/// Never waits: a second install is refused with a message, not queued
/// behind the first, so nobody is left looking at a spinner that is
/// really waiting for something else.
fn claim_tool_install(tool_id: &str) -> Option<ToolInstallClaim> {
    let mut busy = TOOLS_BEING_INSTALLED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if busy.iter().any(|t| t == tool_id) {
        return None;
    }
    busy.push(tool_id.to_string());
    Some(ToolInstallClaim(tool_id.to_string()))
}

/// The message when a working copy could not be moved out of the way.
/// Nothing was changed in that case, and it says so.
fn could_not_set_aside_message(tool_id: &str, e: &std::io::Error) -> String {
    let name = tool_display_name(tool_id);
    format!(
        "{name} was not replaced: MeedyaDL could not move the copy you have now out of the way \
         first ({e}), so the new copy was not put in place and nothing was changed."
    )
}

/// The activity-log line when a package manager did not update a tool: what
/// happened and what MeedyaDL does next, with no step for the person.
fn update_not_made_line(tool_id: &str, manager: &str) -> String {
    format!(
        "MeedyaDL could not update {} with {manager}, so it kept the copy that works. It will \
         offer the update again.",
        tool_display_name(tool_id)
    )
}

/// What a newly installed copy's version reading came to: `Ok` with the
/// version when it ran and reported one, `Err` with a plain-English reason
/// when it did not.
///
/// "Ran" means the same here as everywhere else in this file —
/// [`crate::services::update_checker::is_a_real_version_reading`]. The
/// version reader hands back whatever a programme printed, even an error,
/// as a success, so "it printed something" is not enough.
fn new_copy_reading_verdict(
    tool_name: &str,
    reading: Result<Option<String>, String>,
) -> Result<String, String> {
    match reading {
        Ok(Some(v)) if crate::services::update_checker::is_a_real_version_reading(&v) => Ok(v),
        Ok(Some(printed)) => Err(format!(
            "it printed \"{}\" instead of its version",
            crate::utils::text::truncate_str(printed.trim(), 160)
        )),
        Ok(None) => Err(format!("no {tool_name} programme was left in place")),
        Err(e) => Err(format!("it could not be started: {e}")),
    }
}

/// What to do once an install has finished, one way or the other.
#[derive(Debug, PartialEq, Eq)]
enum AfterInstall {
    /// The new copy runs: keep it, and throw away any set-aside copy.
    KeepNew,
    /// The new copy does not report a version, but there is no working
    /// copy to go back to (a first install, or the old copy did not run
    /// either). Kept anyway — the behaviour before #1225 — and logged.
    KeepNewUnverified,
    /// A working copy was set aside, and the install then failed or gave a
    /// copy that does not run: put the working copy back.
    PutOldBack,
    /// The install failed before anything was replaced. Nothing to undo.
    NothingToUndo,
}

/// The whole keep-or-restore decision, with no files or programmes
/// involved, so every combination can be tested.
///
/// `new_copy_runs` only matters when the install succeeded.
fn after_install(
    old_copy_set_aside: bool,
    install_succeeded: bool,
    new_copy_runs: bool,
) -> AfterInstall {
    match (old_copy_set_aside, install_succeeded, new_copy_runs) {
        (_, true, true) => AfterInstall::KeepNew,
        (true, _, _) => AfterInstall::PutOldBack,
        (false, true, false) => AfterInstall::KeepNewUnverified,
        (false, false, _) => AfterInstall::NothingToUndo,
    }
}

/// How long a copy is given to report its version, in the keep-or-restore
/// steps, before it is treated as not running.
///
/// Asking for a version normally takes a fraction of a second. With no
/// limit, a programme that hangs when asked would hang the whole install
/// for ever, behind a spinner, with no message — and since #1225 the copy
/// in place is asked too, before anything starts. Thirty seconds is far
/// past any real answer, even on a busy computer. (The Tools page's status
/// check allows only two, but it can afford to guess "probably fine" when
/// time runs out; this cannot, because the answer decides which copy to
/// throw away.) The shared version reader itself is left without a limit:
/// the update check and others rely on it as it is.
///
/// Every version reading an install, reinstall or update makes goes
/// through [`get_tool_version_in_time`], not only the keep-or-restore
/// steps. MP4Box's two update routes, and the version reads inside the
/// routes they call, used to ask with no limit at all: a copy that hung
/// when asked then hung the update for ever, and — since only one install
/// of a tool may run at a time (see [`claim_tool_install`]) — also kept
/// every later MP4Box install refused until the app was restarted
/// (independent check of #1225).
const VERSION_PROBE_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// [`get_tool_version`] given at most `limit` to answer. Running out of
/// time comes back as an error — "could not be started" to every caller —
/// never as a version, so a programme that hangs is treated exactly like
/// one that will not start. The programme itself is stopped when time runs
/// out (see `kill_on_drop` in [`get_tool_version`]).
///
/// The limit is a parameter only so the tests can use a short one; the
/// app always passes [`VERSION_PROBE_LIMIT`], through
/// [`get_tool_version_in_time`].
async fn get_tool_version_within(
    binary: &Path,
    tool_id: &str,
    limit: std::time::Duration,
) -> Result<String, String> {
    tokio::time::timeout(limit, get_tool_version(&binary.to_path_buf(), tool_id))
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "it did not answer within {} seconds",
                limit.as_secs_f32()
            ))
        })
}

/// [`get_tool_version`] with [`VERSION_PROBE_LIMIT`].
async fn get_tool_version_in_time(binary: &Path, tool_id: &str) -> Result<String, String> {
    get_tool_version_within(binary, tool_id, VERSION_PROBE_LIMIT).await
}

/// [`read_version_in`] with [`VERSION_PROBE_LIMIT`]: `Ok(None)` when there
/// is no programme there at all.
async fn read_version_in_time(tool_dir: &Path, tool_id: &str) -> Result<Option<String>, String> {
    read_binary_version_in_time(&tool_binary_path_in(tool_dir, tool_id), tool_id).await
}

/// [`read_version_in_time`] for a programme given by its own path — FFmpeg's
/// ffprobe, which is not a tool with a folder of its own.
async fn read_binary_version_in_time(
    binary: &Path,
    tool_id: &str,
) -> Result<Option<String>, String> {
    if !binary.exists() {
        return Ok(None);
    }
    get_tool_version_in_time(binary, tool_id).await.map(Some)
}

/// Does the copy in `tool_dir` run and report a real version?
async fn copy_in_folder_runs(tool_dir: &Path, tool_id: &str) -> bool {
    matches!(
        read_version_in_time(tool_dir, tool_id).await,
        Ok(Some(ref v)) if crate::services::update_checker::is_a_real_version_reading(v)
    )
}

// ------------------------------------------------------------
// FFmpeg's ffprobe
// ------------------------------------------------------------
//
// FFmpeg comes with a second programme, ffprobe, which MeedyaDL uses to
// look inside the files it downloads (to tell which codec a track really
// is, for example). Asking only ffmpeg for its version said nothing about
// ffprobe, and a failure to install ffprobe is only logged
// (install_companion_ffprobe). So a Reinstall or Update could replace a
// folder holding a working ffmpeg AND a working ffprobe with one holding
// ffmpeg alone, report success, and throw the old folder away (independent
// check of #1225).
//
// So when the copy set aside has a working ffprobe, the new copy must have
// one too, or it is not kept. When the set-aside copy has none — or there
// is no set-aside copy, as on a first install — nothing changes: refusing
// then would leave the person with less than the new copy gives them.

/// Where the ffprobe that goes with the copy of FFmpeg in `tool_dir` is:
/// beside wherever that copy's ffmpeg is. That is inside the folder for a
/// copy MeedyaDL downloaded, and beside the system programme for a copy it
/// adopted (for example `/opt/homebrew/bin/ffprobe` for Homebrew's
/// `/opt/homebrew/bin/ffmpeg`, found through the folder's `.external-path`).
///
/// The same rule the rest of the app uses to find ffprobe
/// (`metadata_tag_service::get_ffprobe_path`), so what is checked here is
/// exactly what will be run later. Only that one place counts: an ffprobe
/// deeper inside an unpacked archive is never run, so it does not count.
fn ffprobe_beside_ffmpeg_in(tool_dir: &Path) -> PathBuf {
    let ffprobe_name = if cfg!(target_os = "windows") {
        "ffprobe.exe"
    } else {
        "ffprobe"
    };
    let ffmpeg = tool_binary_path_in(tool_dir, "ffmpeg");
    ffmpeg
        .parent()
        .map_or_else(|| tool_dir.join(ffprobe_name), |dir| dir.join(ffprobe_name))
}

/// Asks the ffprobe that goes with the FFmpeg in `tool_dir` for its
/// version, within [`VERSION_PROBE_LIMIT`]. `Ok(None)` when there is none.
async fn read_ffprobe_version_in_time(tool_dir: &Path) -> Result<Option<String>, String> {
    read_binary_version_in_time(&ffprobe_beside_ffmpeg_in(tool_dir), "ffprobe").await
}

/// Would replacing the copy of FFmpeg set aside at `set_aside` with the one
/// in `tool_dir` lose a working ffprobe? `Some(why)` — why the ffprobe in
/// `tool_dir` does not count as working — when the set-aside copy's
/// ffprobe runs and reports a real version and the one in `tool_dir` does
/// not. `None` otherwise, including when the set-aside copy has no working
/// ffprobe to lose.
///
/// "Runs" means exactly what it means for every tool here: a real version
/// reading within [`VERSION_PROBE_LIMIT`] ([`new_copy_reading_verdict`]).
///
/// # What it cannot tell
///
/// When both copies point at the same system programme (a copy adopted
/// from Homebrew, reinstalled by adopting it again), both ffprobes are the
/// same file, so they always agree and this never objects. If a package
/// manager's update broke that ffprobe, putting MeedyaDL's old pointer back
/// would not mend it either — see "What this cannot do" above
/// [`working_copy_backup_dir`].
async fn ffprobe_lost_by_replacing(set_aside: &Path, tool_dir: &Path) -> Option<String> {
    let set_aside_has_one =
        new_copy_reading_verdict("ffprobe", read_ffprobe_version_in_time(set_aside).await).is_ok();
    if !set_aside_has_one {
        return None;
    }
    new_copy_reading_verdict("ffprobe", read_ffprobe_version_in_time(tool_dir).await).err()
}

/// Before installing over a tool: settles any copy an earlier install left
/// set aside (see [`resolve_leftover_working_copy`]), then says whether the
/// copy in place now runs — only a copy that runs is worth keeping.
///
/// An error here means nothing has been changed and the install must not
/// go ahead, because going ahead could lose the only working copy.
async fn prepare_to_keep_working_copy(tool_dir: &Path, tool_id: &str) -> Result<bool, String> {
    let backup = working_copy_backup_dir(tool_dir);
    let runs = copy_in_folder_runs(tool_dir, tool_id).await;
    if !backup.exists() {
        return Ok(runs);
    }
    // FFmpeg: a copy in place whose ffmpeg runs but whose ffprobe does not
    // does NOT beat a set-aside copy with both working. That is exactly
    // what the app closing part-way through an install leaves behind: the
    // new ffmpeg already swapped in, its ffprobe not yet fetched. Keeping
    // the copy in place there would throw away the only working ffprobe.
    // The set-aside copy's ffmpeg must still run, or putting it back would
    // swap a working ffmpeg for one that is not.
    let copy_in_place_wins = runs
        && !(tool_id == "ffmpeg"
            && ffprobe_lost_by_replacing(&backup, tool_dir).await.is_some()
            && copy_in_folder_runs(&backup, tool_id).await);
    let name = tool_display_name(tool_id);
    resolve_leftover_working_copy(tool_dir, &backup, copy_in_place_wins).map_err(|e| {
        if copy_in_place_wins {
            format!(
                "{name} was not changed: a copy set aside by an earlier install, at {}, could \
                 not be removed ({e}). Your current copy has been left as it was.",
                backup.display()
            )
        } else {
            format!(
                "{name} was not changed: a copy set aside by an earlier install, at {}, could \
                 not be put back ({e}). MeedyaDL stopped here so that copy is not lost.",
                backup.display()
            )
        }
    })?;
    // A set-aside copy that was just put back is now the copy in place, so
    // ask whether IT runs.
    Ok(copy_in_place_wins || copy_in_folder_runs(tool_dir, tool_id).await)
}

/// What stops a finished install's new copy from replacing the copy set
/// aside for it, or `None` when nothing does. Worded as the first part of
/// the message the person sees (the caller adds ", so it has been
/// removed.").
///
/// Two things, in order:
///
/// 1. The tool itself must report a real version within
///    [`VERSION_PROBE_LIMIT`] — true of every tool, on every install.
/// 2. FFmpeg only, and only when a copy was set aside: if that copy's
///    ffprobe works, the new copy's must too ([`ffprobe_lost_by_replacing`]).
///    A first install, or an old copy without a working ffprobe, is judged
///    on step 1 alone, exactly as before.
async fn new_copy_problem(
    tool_dir: &Path,
    set_aside: &Path,
    tool_id: &str,
    old_copy_set_aside: bool,
) -> Option<String> {
    let name = tool_display_name(tool_id);
    if let Err(why) = new_copy_reading_verdict(name, read_version_in_time(tool_dir, tool_id).await)
    {
        return Some(format!(
            "The new copy of {name} would not start on this computer ({why})"
        ));
    }
    if tool_id == "ffmpeg" && old_copy_set_aside {
        if let Some(why) = ffprobe_lost_by_replacing(set_aside, tool_dir).await {
            return Some(format!(
                "The new copy of {name} came without a working ffprobe ({why}), the part of \
                 {name} that MeedyaDL uses to look inside the files it downloads, and the copy \
                 you had before has one"
            ));
        }
    }
    None
}

/// After installing: keeps the new copy, or puts the set-aside working copy
/// back. See the section comment above [`working_copy_backup_dir`].
///
/// "The install succeeded" is not enough to keep the new copy when a
/// working one was set aside: every route reports success even when the
/// new copy cannot start (the version check at the end of each accepts
/// anything, and reports "installed"). Removing the set-aside copy on that
/// alone is exactly how MP4Box's only working copy was once deleted
/// (Codex, review of 57f137ac), and how #1225 happened for every other
/// tool. So the new copy is asked for its version here, once it is fully
/// in place — and, for FFmpeg, its ffprobe too (see [`new_copy_problem`]).
async fn finish_keeping_working_copy(
    tool_dir: &Path,
    tool_id: &str,
    install: Result<String, String>,
) -> Result<String, String> {
    let name = tool_display_name(tool_id);
    let backup = working_copy_backup_dir(tool_dir);
    let old_copy_set_aside = backup.exists();

    // Only a finished install is asked for its version: after a failed
    // one, nothing reliable is in place to ask.
    let new_copy_problem = match &install {
        Ok(_) => new_copy_problem(tool_dir, &backup, tool_id, old_copy_set_aside).await,
        Err(_) => None,
    };

    match after_install(
        old_copy_set_aside,
        install.is_ok(),
        new_copy_problem.is_none(),
    ) {
        AfterInstall::KeepNew => {
            if old_copy_set_aside {
                if let Err(e) = std::fs::remove_dir_all(&backup) {
                    // Harmless: the next install finds it, sees the copy in
                    // place runs, and removes it then.
                    log::warn!(
                        "{name}: the new copy runs, but the old copy set aside at {} could not \
                         be removed ({e})",
                        backup.display()
                    );
                }
            }
            install
        }
        AfterInstall::KeepNewUnverified => {
            log::warn!(
                "{}; kept anyway, because there was no working copy to go back to",
                new_copy_problem.unwrap_or_default()
            );
            install
        }
        AfterInstall::NothingToUndo => install,
        AfterInstall::PutOldBack => {
            let what_happened = match install {
                Err(e) => e,
                Ok(_) => format!(
                    "{}, so it has been removed.",
                    new_copy_problem.unwrap_or_default()
                ),
            };
            Err(match put_working_copy_back(tool_dir, &backup) {
                Err(e) => format!(
                    "{what_happened} MeedyaDL could not put the copy you had before back in \
                     place ({e}). That copy is still on this computer, at {}, and MeedyaDL puts \
                     it back first the next time you install, reinstall or update {name}.",
                    backup.display()
                ),
                // Checked rather than assumed: see "What this cannot do" in
                // the section comment above working_copy_backup_dir.
                Ok(()) if copy_in_folder_runs(tool_dir, tool_id).await => format!(
                    "{what_happened} The copy of {name} you had before has been kept, and works \
                     as it did."
                ),
                Ok(()) => format!(
                    "{what_happened} The copy of {name} you had before has been put back, but \
                     it will not start now either, so something else on this computer has \
                     changed since it last ran (for example a package manager updated it, or \
                     removed something it needs)."
                ),
            })
        }
    }
}

// ============================================================
// Tool metadata: describes each external dependency
// ============================================================

/// Metadata for a downloadable tool dependency.
///
/// This struct describes a tool that GAMDL may need at runtime.
/// The metadata is used by the setup wizard UI to display tool names,
/// descriptions, and required/optional status. The `id` field is used
/// as the tool's directory name and identifier in all API calls.
#[derive(Debug, Clone)]
pub struct ToolInfo {
    /// Human-readable display name shown in the UI (e.g., "`FFmpeg`")
    pub name: &'static str,
    /// Short machine-readable identifier used for directory names and API calls.
    /// Must match the `tool_id` parameter used in `install_tool()`, `get_tool_binary_path()`, etc.
    pub id: &'static str,
    /// Whether this tool is required for basic GAMDL functionality.
    /// The setup wizard highlights required tools and blocks completion until they're installed.
    pub required: bool,
    /// Brief description of what the tool is used for (shown in the setup wizard).
    pub description: &'static str,
}

/// All external tool dependencies and their metadata.
/// The first four tools are required for full functionality: `FFmpeg` for remuxing,
/// mp4decrypt for DRM decryption, N_m3u8DL-RE for HLS/DASH streams, and
/// `MP4Box` for MP4 muxing.
/// The tools offered to people are returned by `get_offered_tools()`.
const TOOLS: &[ToolInfo] = &[
    ToolInfo {
        name: "FFmpeg",
        id: "ffmpeg",
        required: true,
        description: "Audio/video remuxing and conversion",
    },
    ToolInfo {
        name: "mp4decrypt",
        id: "mp4decrypt",
        required: true,
        description: "Decryption of DRM-protected content (Bento4)",
    },
    ToolInfo {
        name: "N_m3u8DL-RE",
        id: "nm3u8dlre",
        required: true,
        description: "HLS/DASH stream downloader",
    },
    ToolInfo {
        name: "MP4Box",
        id: "mp4box",
        required: true,
        description: "MP4 muxing and remuxing tool (GPAC)",
    },
    ToolInfo {
        name: "MediaInfo",
        id: "mediainfo",
        required: true,
        description: "Media file analysis for accurate codec detection",
    },
    // rclone is OPTIONAL: only needed when the user enables direct-to-cloud
    // upload (M11, #859). `required: false` keeps the setup wizard non-blocking
    // when rclone is absent. Cloud Destination settings will trigger
    // `install_tool(app, "rclone")` on-demand when the feature is enabled.
    // That feature does not exist yet, so rclone is NOT offered to anyone
    // until it does -- see `NOT_OFFERED_YET` below.
    ToolInfo {
        name: "rclone",
        id: "rclone",
        required: false,
        description: "Direct-to-cloud upload (optional; needed only for cloud destinations)",
    },
];

/// Returns the download URL and archive format for a tool on the current platform.
///
/// Selects the appropriate pre-built binary archive from the tool's official
/// release source based on the current OS and architecture.
///
/// This function is async because N_m3u8DL-RE requires querying the GitHub
/// Releases API to resolve the correct asset URL (their naming convention
/// includes version and date, which can't be predicted statically).
///
/// # Arguments
/// * `tool_id` - The tool identifier (e.g., "ffmpeg", "mp4decrypt")
///
/// # Returns
/// * `Ok(download)` - The download URL, archive format and SHA-256 fingerprint
/// * `Err(message)` - If no pre-built binary is available for this platform
///   or no published fingerprint could be found for it
async fn get_tool_download_url(tool_id: &str) -> Result<ToolDownload, String> {
    // Detect the current OS and architecture at compile time via std::env::consts.
    // OS values: "macos", "windows", "linux"
    // ARCH values: "x86_64", "aarch64"
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;

    // Dispatch to the tool-specific URL resolver.
    // Each resolver handles platform-specific URL construction and format selection.
    match tool_id {
        "ffmpeg" => get_ffmpeg_url(os, arch).await,
        "mp4decrypt" => get_mp4decrypt_url(os, arch),
        "nm3u8dlre" => get_nm3u8dlre_url(os, arch).await,
        "mp4box" => get_mp4box_url(os, arch),
        "mediainfo" => get_mediainfo_url(os, arch),
        "rclone" => get_rclone_url(os, arch).await,
        _ => Err(format!("Unknown tool: {tool_id}")),
    }
}

/// Returns the `FFmpeg` download for the given platform.
///
/// Sources:
/// - Linux/Windows: BtbN/FFmpeg-Builds GitHub releases (latest master
///   build). The asset is looked up BY EXACT NAME through the GitHub API so
///   the same answer gives its SHA-256 fingerprint.
/// - macOS: the MeedyaSuite mirror only (evermeet.cx stopped serving the
///   old download address and publishes no fingerprint, so it is not used).
async fn get_ffmpeg_url(os: &str, arch: &str) -> Result<ToolDownload, String> {
    // BtbN publishes Linux x86_64 only as `.tar.xz` (#981), Windows as `.zip`.
    // Windows aarch64 uses the x64 build (runs under emulation).
    let (asset_name, format) = match (os, arch) {
        ("linux", "x86_64") => (
            "ffmpeg-master-latest-linux64-gpl.tar.xz",
            archive::ArchiveFormat::TarXz,
        ),
        ("windows", "x86_64" | "aarch64") => (
            "ffmpeg-master-latest-win64-gpl.zip",
            archive::ArchiveFormat::Zip,
        ),
        ("macos", _) => {
            // Falls through to the mirror in download_tool_with_fallback().
            return Err("FFmpeg for macOS is installed from the MeedyaSuite-tools mirror".to_string());
        }
        _ => {
            return Err(format!(
                "No pre-built FFmpeg available for {os}/{arch}. Install FFmpeg manually and set the path in Settings."
            ))
        }
    };
    let asset = resolve_asset_with_checksum_fallback(
        "BtbN/FFmpeg-Builds",
        "latest",
        AssetMatch::Exact(asset_name),
        "checksums.sha256",
    )
    .await?;
    let sha256 = combine_fingerprints(asset.sha256.as_deref(), None, &asset.name)?;
    Ok(ToolDownload {
        url: asset.url,
        format,
        sha256,
    })
}

/// Returns the mp4decrypt (Bento4) download URL for the given platform.
///
/// mp4decrypt is part of the Bento4 SDK, used for decrypting MPEG-CENC
/// encrypted content. GAMDL uses it to decrypt DRM-protected Apple Music tracks.
///
/// Bento4 provides pre-built binaries hosted at bok.net (the Bento4 author's site).
/// The SDK ZIP contains multiple tools; we only need the mp4decrypt binary.
/// Ref: <https://www.bento4.com>/
fn get_mp4decrypt_url(_os: &str, _arch: &str) -> Result<ToolDownload, String> {
    // mp4decrypt (Bento4) is distributed exclusively via the MeedyaSuite-tools mirror.
    // The upstream source (bok.net) uses hardcoded version-specific URLs with no
    // "latest" tag or GitHub Releases API, so the URL would go stale on updates.
    // Returning Err here causes download_tool_with_fallback() to fall through
    // to the mirror, which hosts the extracted mp4decrypt binary directly.
    Err("mp4decrypt is installed from the MeedyaSuite-tools mirror".to_string())
}

/// Returns the N_m3u8DL-RE download URL for the given platform.
///
/// N_m3u8DL-RE is a cross-platform HLS/DASH stream downloader that GAMDL
/// can use as an alternative to its built-in downloader. It's written in C#
/// (.NET) and provides native AOT-compiled binaries for each platform.
///
/// This function queries the GitHub Releases API via `resolve_github_release_asset()`
/// to find the correct asset URL, because N_m3u8DL-RE's release naming
/// convention includes version and date (e.g.,
/// `N_m3u8DL-RE_v0.5.1-beta_osx-arm64_20251029.tar.gz`), which can't be
/// predicted with a static URL pattern.
///
/// Ref: <https://github.com/nilaoda/N_m3u8DL-RE>
async fn get_nm3u8dlre_url(os: &str, arch: &str) -> Result<ToolDownload, String> {
    // N_m3u8DL-RE uses .NET Runtime Identifiers (RIDs) in their release asset names.
    // RID format: {os}-{arch} (e.g., "osx-arm64", "linux-x64", "win-x64").
    // Ref: https://learn.microsoft.com/en-us/dotnet/core/rid-catalog
    let rid = match (os, arch) {
        ("macos", "aarch64") => "osx-arm64",
        ("macos", "x86_64") => "osx-x64",
        ("linux", "x86_64") => "linux-x64",
        ("linux", "aarch64") => "linux-arm64",
        ("windows", "x86_64") => "win-x64",
        ("windows", "aarch64") => "win-arm64",
        _ => {
            return Err(format!(
                "No pre-built N_m3u8DL-RE available for {os}/{arch}"
            ))
        }
    };

    // Query the upstream GitHub Releases API to find the correct platform asset.
    // Example asset name: "N_m3u8DL-RE_v0.5.1-beta_osx-arm64_20251029.tar.gz"
    let asset =
        resolve_github_release_asset("nilaoda/N_m3u8DL-RE", "latest", AssetMatch::Contains(rid))
            .await?;
    let filename = asset.name.as_str();

    // Determine archive format from the matched filename extension.
    // Uses the honest `detect_archive_format_from_url()` (#981) instead of
    // the old "anything non-.zip is .tar.gz" guess, which silently
    // mislabeled `.tar.xz` assets and fed XZ bytes into the gzip decoder.
    let format = archive::detect_archive_format_from_url(filename).unwrap_or_else(|| {
        log::warn!(
            "Unrecognised archive extension on N_m3u8DL-RE asset '{filename}' — assuming tar.gz"
        );
        archive::ArchiveFormat::TarGz
    });

    log::info!("Resolved N_m3u8DL-RE asset: {filename}");
    let sha256 = combine_fingerprints(asset.sha256.as_deref(), None, filename)?;
    Ok(ToolDownload {
        url: asset.url.clone(),
        format,
        sha256,
    })
}

/// Returns the `MP4Box` (GPAC) download URL for the given platform.
///
/// `MP4Box` is the command-line tool from the GPAC multimedia framework.
/// GAMDL can use it as an alternative to `FFmpeg` for MP4 container operations
/// (muxing, demuxing, encryption handling).
///
/// GPAC provides nightly builds from their CI server at Telecom Paris.
/// Ref: <https://gpac.io>/
/// Ref: <https://github.com/gpac/gpac>
fn get_mp4box_url(_os: &str, _arch: &str) -> Result<ToolDownload, String> {
    // MP4Box installation is handled entirely by platform-specific functions
    // (install_mp4box_macos, install_mp4box_windows, install_mp4box_linux)
    // that are intercepted in install_tool() before get_tool_download_url()
    // is called. This function should never be reached for MP4Box.
    Err("MP4Box installation is handled by platform-specific install functions".to_string())
}

/// Returns the MediaInfo CLI download URL for the given platform.
///
/// MediaInfo is available as a self-contained CLI binary:
/// - macOS: Universal binary (extracted from .pkg in DMG) via mirror
/// - Windows: ZIP with MediaInfo.exe + LIBCURL.DLL via mirror
/// - Linux: .deb packages via apt-get or mirror
///
/// All platforms fall through to the mirror fallback in `download_tool_with_fallback()`.
fn get_mediainfo_url(_os: &str, _arch: &str) -> Result<ToolDownload, String> {
    // MediaInfo is distributed exclusively via the MeedyaSuite-tools mirror.
    // The upstream .dmg (macOS) format isn't extractable by our archive module.
    // Returning Err here causes download_tool_with_fallback() to fall through
    // to the mirror, which hosts repackaged CLI binaries as tar.gz/zip.
    Err("MediaInfo is installed from the MeedyaSuite-tools mirror".to_string())
}

/// Returns the rclone download URL for the given platform.
///
/// rclone is the cloud-storage transport layer that powers MeedyaDL's
/// direct-to-cloud upload feature (M11, issue #859). Optional dependency
/// — only installed when the user enables Cloud Destinations. Source:
/// official rclone GitHub releases. Mirror fallback: MeedyaSuite/MeedyaSuite-tools
/// (planned, tracked in MeedyaSuite/MeedyaSuite-tools#17).
///
/// Asset naming convention on upstream:
///   `rclone-vX.YY.Z-osx-arm64.zip`
///   `rclone-vX.YY.Z-osx-amd64.zip`
///   `rclone-vX.YY.Z-linux-amd64.zip`
///   `rclone-vX.YY.Z-linux-arm64.zip`
///   `rclone-vX.YY.Z-linux-arm.zip`      (ARMv7)
///   `rclone-vX.YY.Z-windows-amd64.zip`
///   `rclone-vX.YY.Z-windows-arm64.zip`
///
/// The version (`vX.YY.Z`) changes per release, so we use
/// `resolve_github_release_asset()` to find the platform-matching asset
/// against the `latest` tag dynamically.
async fn get_rclone_url(os: &str, arch: &str) -> Result<ToolDownload, String> {
    // rclone uses its own asset-name suffix scheme distinct from .NET RIDs.
    // Map (os, arch) → rclone's platform-arch suffix.
    let platform_arch = match (os, arch) {
        ("macos", "aarch64") => "osx-arm64",
        ("macos", "x86_64") => "osx-amd64",
        ("linux", "x86_64") => "linux-amd64",
        ("linux", "aarch64") => "linux-arm64",
        ("linux", "arm") => "linux-arm",
        ("windows", "x86_64") => "windows-amd64",
        ("windows", "aarch64") => "windows-arm64",
        _ => {
            return Err(format!(
                "No pre-built rclone binary available for {os}/{arch}"
            ));
        }
    };

    // Query upstream's GitHub Releases API for the matching asset.
    let asset = resolve_github_release_asset(
        "rclone/rclone",
        "latest",
        AssetMatch::Contains(platform_arch),
    )
    .await?;

    log::info!("Resolved rclone asset: {}", asset.name);
    // All rclone releases ship as .zip across every platform.
    let sha256 = combine_fingerprints(asset.sha256.as_deref(), None, &asset.name)?;
    Ok(ToolDownload {
        url: asset.url,
        format: archive::ArchiveFormat::Zip,
        sha256,
    })
}

/// Returns the path to a tool's installation directory.
///
/// Each tool gets its own subdirectory under {`app_data}/tools`/.
/// Example: {`app_data}/tools/ffmpeg`/
///
/// # Arguments
/// * `app` - The Tauri app handle
/// * `tool_id` - The tool identifier (e.g., "ffmpeg")
#[must_use]
pub fn get_tool_dir(app: &AppHandle, tool_id: &str) -> PathBuf {
    platform::get_tools_dir(app).join(tool_id)
}

/// Reads the `.external-path` pointer in a tool folder. That file is written when
/// MeedyaDL reuses a copy already on the computer instead of downloading one.
/// Returns the path only if it is absolute and still exists; otherwise `None`.
fn read_external_tool_path(tool_dir: &Path) -> Option<PathBuf> {
    let path = std::fs::read_to_string(tool_dir.join(".external-path")).ok()?;
    let path = PathBuf::from(path.trim());
    (path.is_absolute() && path.exists()).then_some(path)
}

/// Returns the expected path to a tool's binary executable.
///
/// The binary name varies by tool and platform (Windows adds .exe).
///
/// # Arguments
/// * `app` - The Tauri app handle
/// * `tool_id` - The tool identifier
#[must_use]
pub fn get_tool_binary_path(app: &AppHandle, tool_id: &str) -> PathBuf {
    tool_binary_path_in(&get_tool_dir(app, tool_id), tool_id)
}

/// [`get_tool_binary_path`] for a tool folder given by path. Split out so
/// code that works on a folder (the "keep the working copy" logic, and its
/// tests) finds the binary by exactly the same rule as everything else.
fn tool_binary_path_in(tool_dir: &Path, tool_id: &str) -> PathBuf {
    // System tools are referenced directly rather than copied. This small
    // pointer file keeps the existing managed-tool API intact without creating
    // a duplicate binary or relying on platform-specific link privileges.
    if let Some(path) = read_external_tool_path(tool_dir) {
        return path;
    }
    // On Windows, executables require the .exe extension
    let exe_ext = if cfg!(target_os = "windows") {
        ".exe"
    } else {
        ""
    };

    // Map tool_id to the actual binary filename.
    // Note: some tools have case-sensitive names that differ from the tool_id:
    // - nm3u8dlre -> N_m3u8DL-RE (the binary has uppercase/mixed case)
    // - mp4box -> MP4Box (the binary has uppercase)
    let binary_name = match tool_id {
        "ffmpeg" => format!("ffmpeg{exe_ext}"),
        "mp4decrypt" => format!("mp4decrypt{exe_ext}"),
        "nm3u8dlre" => format!("N_m3u8DL-RE{exe_ext}"),
        "mp4box" => format!("MP4Box{exe_ext}"),
        "mediainfo" => format!("mediainfo{exe_ext}"),
        _ => format!("{tool_id}{exe_ext}"),
    };

    // The binary is expected at {app_data}/tools/{tool_id}/{binary_name}
    // e.g., {app_data}/tools/ffmpeg/ffmpeg
    tool_dir.join(binary_name)
}

/// Resolves a tool display name or ID to the canonical tool ID.
///
/// The frontend sends tool display names (e.g., "`FFmpeg`", "N_m3u8DL-RE")
/// while the backend URL resolver expects tool IDs (e.g., "ffmpeg", "nm3u8dlre").
/// This function accepts either form and returns the canonical ID.
///
/// # Arguments
/// * `name_or_id` - Either a tool display name or internal ID
///
/// # Returns
/// * `Ok(id)` - The canonical tool ID
/// * `Err(message)` - If no tool matches the given name or ID
fn resolve_tool_id(name_or_id: &str) -> Result<&'static str, String> {
    for tool in TOOLS {
        if tool.id == name_or_id || tool.name == name_or_id {
            return Ok(tool.id);
        }
    }
    Err(format!("Unknown tool: {name_or_id}"))
}

/// Downloads and installs a specific tool dependency.
///
/// Performs the complete installation pipeline:
/// 1. Determines the download URL for the current platform
/// 2. Downloads the archive
/// 3. Extracts to the tool's directory
/// 4. Locates the binary within the extracted contents
/// 5. Sets executable permissions (Unix)
/// 6. Verifies the binary works by running --version (if supported)
///
/// # Arguments
/// * `app` - The Tauri app handle
/// * `name_or_id` - The tool display name or identifier (e.g., "`FFmpeg`" or "ffmpeg")
///
/// # Errors
///
/// Returns `Err(String)` if the tool ID is unrecognized, the download fails,
/// archive extraction fails, or the installed binary fails verification.
///
/// # Returns
/// * `Ok(version)` - The installed version string. When there was no
///   working copy before, this can be "installed" or whatever the new copy
///   printed, if it did not report a version (the behaviour before #1225).
/// * `Err(message)` - A descriptive error if installation failed. When a
///   working copy was replaced and the new one did not start, the working
///   copy has been put back and the message says so.
pub async fn install_tool(app: &AppHandle, name_or_id: &str) -> Result<String, String> {
    install_tool_for(app, name_or_id, InstallPurpose::InstallOrRepair).await
}

/// [`install_tool`], told why it is running. Only the Update button passes
/// [`InstallPurpose::Update`]; see [`may_fall_back_to_mirror`].
///
/// # A working copy is never lost (#1225)
///
/// When the copy in place runs, it is kept until the new copy is fully in
/// place and reports a real version, and put back if it does not — for
/// Update, Install and Reinstall alike. The whole of that lives here, in
/// one place: [`prepare_to_keep_working_copy`] before, and
/// [`finish_keeping_working_copy`] after, with every result of
/// [`install_new_copy`] — success or any error — passing through the
/// second. Nothing in between can return early past it, which is what
/// makes "every failure puts the old copy back" hold without each error
/// path having to remember to do it.
pub async fn install_tool_for(
    app: &AppHandle,
    name_or_id: &str,
    purpose: InstallPurpose,
) -> Result<String, String> {
    // Resolve display name to canonical tool ID (e.g., "FFmpeg" -> "ffmpeg")
    let tool_id = resolve_tool_id(name_or_id)?;

    // One install of a tool at a time. Held until this function returns,
    // including on an error or when the call is abandoned part-way.
    let Some(_installing) = claim_tool_install(tool_id) else {
        return Err(format!(
            "{} is already being installed or updated. Wait for that to finish, then try \
             again.",
            tool_display_name(tool_id)
        ));
    };
    log::info!("Starting installation of tool: {tool_id}");

    // An update of an MP4Box whose origin is recorded goes to MP4Box's own
    // update routes, which already keep the working copy until the new one
    // is shown to run (see install_mp4box_with_fallback). They are left
    // alone rather than wrapped again: wrapping would set the same copy
    // aside twice, and a failure to put it back would be reported by the
    // route and then contradicted by the wrapper.
    if tool_id == "mp4box" && purpose == InstallPurpose::Update && read_mp4box_origin(app).is_some()
    {
        return install_mp4box_with_fallback(app, purpose, None).await;
    }

    let tool_dir = get_tool_dir(app, tool_id);
    let old_copy_runs = prepare_to_keep_working_copy(&tool_dir, tool_id).await?;
    let backup = working_copy_backup_dir(&tool_dir);
    let keep_old_at = old_copy_runs.then_some(backup.as_path());
    let install = install_new_copy(app, tool_id, purpose, keep_old_at).await;
    finish_keeping_working_copy(&tool_dir, tool_id, install).await
}

/// The install itself: adopt a system copy, or download a new one and put
/// it in place. Called only through [`install_tool_for`], which deals with
/// keeping the working copy.
///
/// `keep_old_at` is `Some` when the copy in place runs: every point that
/// used to DELETE the old copy moves it there instead, and leaves the
/// decision to keep or restore it to the caller.
async fn install_new_copy(
    app: &AppHandle,
    tool_id: &str,
    purpose: InstallPurpose,
    keep_old_at: Option<&Path>,
) -> Result<String, String> {
    // Step 0: Check if a compatible version already exists on the system. A
    // package manager is never required: when no suitable binary is present we
    // continue into the original managed download/install pipeline below.
    //
    // NOT for an update. An update is only ever offered for a copy MeedyaDL
    // owns, checked against a specific source; this step would instead
    // adopt ANY system copy that merely meets the minimum version — so an
    // update of MeedyaDL's N_m3u8DL-RE 0.5.0, offered 0.5.1, could replace
    // it with an older 0.4.0 found on the system, report success, and from
    // then on be skipped as "someone else's" (Codex, batch-5 round 2,
    // blocking). An update goes to the checked source only; adopting a
    // system copy stays an Install/Reinstall decision.
    let system_candidate = if may_adopt_a_system_copy(purpose) {
        find_system_tool(tool_id).await
    } else {
        None
    };
    if let Some((mut system_path, mut system_version)) = system_candidate {
        let tool_dir = get_tool_dir(app, tool_id);
        let previous_source = std::fs::read_to_string(tool_dir.join(".source")).unwrap_or_default();

        // Attribute the system binary to its owning package manager (Homebrew
        // formula, pipx venv, dpkg/rpm package, snap, …).
        let previous_ref =
            crate::services::package_manager::PackageRef::parse_marker(&previous_source);
        let mut owner = crate::services::package_manager::detect_owner(&system_path).await;

        // Only delegate an update when MeedyaDL was already referencing this
        // exact package via this exact manager. Initial setup adopts the
        // compatible version exactly as found and does not unexpectedly mutate
        // the user's system. No-elevation managers (Homebrew/pipx/Scoop) run
        // directly; root-requiring ones (apt/dnf/snap/MacPorts) run through the
        // #997 non-interactive elevation tiers. A failed or un-elevatable
        // update is non-fatal: we adopt the already-compatible version as-found
        // and surface the actionable command in the Activity Log, rather than
        // blocking the install.
        if let (Some(prev), Some(cur)) = (previous_ref.as_ref(), owner.as_ref()) {
            if prev == cur {
                match cur.pm.upgrade(cur).await {
                    Ok(()) => {
                        if let Some((path, version)) = find_system_tool(tool_id).await {
                            system_path = path;
                            system_version = version;
                            owner =
                                crate::services::package_manager::detect_owner(&system_path).await;
                        }
                    }
                    Err(e) => {
                        log::warn!("Package-manager update of {tool_id} did not run: {e}");
                        // The command to type stays in the verbose log only.
                        crate::utils::activity_log::emit_app_log(
                            app,
                            &update_not_made_line(tool_id, cur.pm.display_label()),
                        );
                        crate::utils::activity_log::emit_verbose_app_log(app, &e);
                    }
                }
            }
        }
        let config = load_tool_version_config(tool_id);
        let is_compatible = config
            .as_ref()
            .is_none_or(|c| meets_minimum_version(&system_version, &c.minimum_version)); // If no config, accept any version

        if is_compatible {
            log::info!(
                "Using system {} (version {}) from {}",
                tool_id,
                system_version,
                system_path.display()
            );

            // Store a reference, not a copy: every runtime call resolves the
            // original system binary through get_tool_binary_path().
            //
            // A working copy is set aside here, not deleted (#1225): the
            // caller keeps it until the adopted copy has been shown to run.
            if tool_dir.exists() {
                match keep_old_at {
                    Some(backup) => set_working_copy_aside(&tool_dir, backup)
                        .map_err(|e| could_not_set_aside_message(tool_id, &e))?,
                    None => {
                        std::fs::remove_dir_all(&tool_dir).ok();
                    }
                }
            }
            std::fs::create_dir_all(&tool_dir)
                .map_err(|e| format!("Failed to create tool directory: {e}"))?;

            std::fs::write(
                tool_dir.join(".external-path"),
                system_path.to_string_lossy().as_bytes(),
            )
            .map_err(|e| format!("Failed to save system tool path: {e}"))?;

            // Write a .source marker file so check_all_dependencies knows this
            // tool came from a package manager / system PATH rather than being
            // downloaded (`<pm>:<pkg>` when attributed, else generic "system").
            let source_marker = tool_dir.join(".source");
            let source = owner
                .as_ref()
                .map(crate::services::package_manager::PackageRef::to_marker)
                .unwrap_or_else(|| "system".to_string());
            std::fs::write(&source_marker, source).ok();

            log::info!(
                "Using system {} directly from {}",
                tool_id,
                system_path.display()
            );
            return Ok(format!("{system_version} (system)"));
        }
        log::info!(
            "System {tool_id} version {system_version} does not meet minimum requirement, downloading fresh copy"
        );
    }

    // Special case: MP4Box requires platform-specific installation on all platforms.
    // GPAC discontinued ZIP/tar.gz downloads — each platform now uses different formats:
    //   macOS:   Homebrew (ARM64 native) with .pkg fallback (x86_64 via Rosetta 2)
    //   Windows: NSIS .exe installer (silent install + binary extraction)
    //   Linux:   .deb package (extracted using ar + tar without installation)
    // If the platform-specific installer fails, falls back to the mirror.
    if tool_id == "mp4box" {
        return install_mp4box_with_fallback(app, purpose, keep_old_at).await;
    }

    // Step 1-3: Download with automatic mirror fallback.
    // Tries the primary upstream source first (hardcoded URL or GitHub API),
    // then falls back to the MeedyaSuite/MeedyaSuite-tools mirror repository.
    // The return value records which of the two actually supplied the
    // binary — only FFmpeg's install (Step 5b below) acts on it.
    let tool_dir = get_tool_dir(app, tool_id);
    // Decided before downloading — see may_fall_back_to_mirror for why an
    // update must not quietly use the mirror.
    let allow_mirror = may_fall_back_to_mirror(purpose, mirror_is_checked_source(app, tool_id));
    let install_source =
        download_tool_with_fallback(tool_id, &tool_dir, allow_mirror, keep_old_at).await?;

    // Step 4: Find the binary in the extracted contents.
    // Archives often contain nested directory structures. For example:
    // - FFmpeg: ffmpeg-master-latest-linux64-gpl/bin/ffmpeg
    // - Bento4: Bento4-SDK-1-6-0-641.macosx/bin/mp4decrypt
    // We first check the expected flat location, then search recursively.
    let expected_binary = get_tool_binary_path(app, tool_id);
    if !expected_binary.exists() {
        // Binary not at the expected top-level location — search recursively
        // through the extracted directory tree to find it.
        if let Some(found) = find_binary_recursive(&tool_dir, tool_id) {
            // Copy the found binary to the expected location for consistent access.
            // We use copy instead of rename to handle cross-filesystem scenarios.
            std::fs::copy(&found, &expected_binary).map_err(|e| {
                format!("Failed to copy {tool_id} binary to expected location: {e}")
            })?;
            log::info!(
                "Found {} binary at {}, copied to {}",
                tool_id,
                found.display(),
                expected_binary.display()
            );
        } else {
            return Err(format!(
                "Installation succeeded but {} binary not found in extracted archive. \
                 Expected at: {}",
                tool_id,
                expected_binary.display()
            ));
        }
    }

    // Step 5: Set executable permissions on Unix
    archive::set_executable(&expected_binary)?;

    // Step 5b: For ffmpeg, also extract/download the companion ffprobe binary.
    // ffprobe is used for codec detection (metadata enrichment) and BPM tag reading.
    if tool_id == "ffmpeg" {
        install_companion_ffprobe(&tool_dir).await;

        // Record which of FFmpeg's three real sources supplied this copy,
        // and how old that build was according to the source itself right
        // now — the update check (issue #273) later asks the SAME source
        // whether it has something newer than this. macOS always uses
        // evermeet.cx as its primary source (see `get_ffmpeg_url()`);
        // Linux/Windows always use BtbN. Best-effort: a failure here never
        // fails the install itself, since FFmpeg is already downloaded and
        // verified by this point — it only means a later update check
        // for this copy can't determine an answer, which
        // `check_ffmpeg_update()` says plainly rather than guessing.
        let ffmpeg_source = match install_source {
            ToolInstallSource::Mirror => "mirror",
            ToolInstallSource::Primary => "btbn",
        };
        // Fresh, never the stored copy: this date becomes the installed
        // copy's identity. See fetch_ffmpeg_source_build_date.
        let build_date = fetch_ffmpeg_source_build_date(ffmpeg_source, true).await;
        // A mirror copy on a Mac getting no date is expected, not a failure:
        // the mirror gives no date for the Mac build, and the update check
        // says so in plain words.
        if ffmpeg_source == "mirror" && !mirror_records_ffmpeg_build_date_for(std::env::consts::OS)
        {
            log::info!("FFmpeg came from the mirror on macOS; it records no build date to compare");
        } else if let Err(ref e) = build_date {
            log::warn!(
                "Could not record FFmpeg's build date at install time (future update checks \
                 for this copy will report 'not checkable' until it's reinstalled): {e}"
            );
        }
        let info = FfmpegBuildInfo {
            source: ffmpeg_source.to_string(),
            build_date: build_date
                .ok()
                .map(crate::utils::time_compat::to_stored_rfc3339),
        };
        if let Err(e) = crate::utils::atomic_write::atomic_write_json(
            &ffmpeg_build_info_path(app),
            &info,
            "FFmpeg build info",
        ) {
            log::warn!("Could not save FFmpeg build info: {e}");
        }
    }

    // Write a .source marker file so check_all_dependencies knows this
    // tool was downloaded and managed by the app.
    let source_marker = tool_dir.join(".source");
    std::fs::write(&source_marker, "managed").ok();

    // Step 6: Try to get the version (best-effort). Accepting anything here
    // is safe only because install_tool_for then checks the reading
    // properly before throwing a working copy away (#1225). Within
    // VERSION_PROBE_LIMIT, like every reading an install makes: with no
    // limit, a new copy that hung when asked hung the install before that
    // check was ever reached.
    let version = get_tool_version_in_time(&expected_binary, tool_id)
        .await
        .unwrap_or_else(|_| "installed".to_string());

    log::info!("{tool_id} {version} installed successfully");
    Ok(version)
}

/// Installs `MP4Box` on macOS using a layered strategy.
///
/// GPAC (the project that provides `MP4Box`) doesn't publish downloadable
/// ZIP/tar.gz archives for macOS. This function tries two approaches:
///
/// 1. **Primary**: Homebrew (`brew install gpac`) — gives a native ARM64
///    build on Apple Silicon, handles all dependencies automatically.
/// 2. **Fallback**: Extract from GPAC's official `.pkg` installer — works
///    for everyone without needing Homebrew. The `.pkg` contains `x86_64`
///    binaries that run on Apple Silicon via Rosetta 2. **Note**: Rosetta 2
///    may be deprecated in a future macOS release, so the Homebrew path
///    should be preferred on Apple Silicon.
///
/// # Arguments
/// * `app` - The Tauri app handle (for resolving the tools directory)
///
/// # Returns
/// * `Ok(version)` - The installed version string
/// * `Err(message)` - If both installation methods fail
async fn install_mp4box_macos(app: &AppHandle) -> Result<String, String> {
    log::info!("Installing MP4Box on macOS");

    // Try Homebrew first — gives native ARM64 build on Apple Silicon
    let brew_path = if std::path::Path::new("/opt/homebrew/bin/brew").exists() {
        Some("/opt/homebrew/bin/brew")
    } else if std::path::Path::new("/usr/local/bin/brew").exists() {
        Some("/usr/local/bin/brew")
    } else {
        None
    };

    if let Some(brew) = brew_path {
        log::info!("Found Homebrew at {brew}, attempting brew install gpac");
        match install_mp4box_via_homebrew(app, brew).await {
            Ok(version) => return Ok(version),
            Err(e) => {
                log::warn!(
                    "Homebrew installation failed: {e}. Falling back to GPAC .pkg extraction."
                );
            }
        }
    } else {
        log::info!("Homebrew not found, using GPAC .pkg extraction");
    }

    // Fallback: download and extract from GPAC's official .pkg installer
    install_mp4box_from_pkg(app).await
}

/// Attempts to install `MP4Box` via Homebrew (`brew install gpac`).
///
/// Runs `brew install gpac`, then locates the installed `MP4Box` binary
/// and copies it to `MeedyaDL`'s tool directory.
///
/// # Arguments
/// * `app` - The Tauri app handle
/// * `brew_path` - Absolute path to the `brew` binary
async fn install_mp4box_via_homebrew(app: &AppHandle, brew_path: &str) -> Result<String, String> {
    // Run `brew install gpac` to install MP4Box.
    // GPAC is the multimedia framework that includes the MP4Box binary.
    let install_output = tokio::process::Command::new(brew_path)
        .args(["install", "gpac"])
        .output()
        .await
        .map_err(|e| format!("Failed to run 'brew install gpac': {e}"))?;

    if !install_output.status.success() {
        let stderr = String::from_utf8_lossy(&install_output.stderr);
        return Err(format!("'brew install gpac' failed: {}", stderr.trim()));
    }

    log::info!("'brew install gpac' completed successfully");

    // Find the installed MP4Box binary using `brew --prefix gpac`.
    // Returns the Homebrew cellar path (e.g., /opt/homebrew/opt/gpac).
    let prefix_output = tokio::process::Command::new(brew_path)
        .args(["--prefix", "gpac"])
        .output()
        .await
        .map_err(|e| format!("Failed to get gpac prefix: {e}"))?;

    let prefix = String::from_utf8_lossy(&prefix_output.stdout)
        .trim()
        .to_string();

    if prefix.is_empty() {
        return Err("Could not determine gpac installation prefix".to_string());
    }

    let brew_binary = std::path::PathBuf::from(&prefix).join("bin/MP4Box");
    if !brew_binary.exists() {
        // Also check lowercase variant (some Homebrew versions use "mp4box")
        let brew_binary_lower = std::path::PathBuf::from(&prefix).join("bin/mp4box");
        if !brew_binary_lower.exists() {
            return Err(format!(
                "MP4Box binary not found at {} or {} after brew install",
                brew_binary.display(),
                brew_binary_lower.display()
            ));
        }
        return copy_and_verify_mp4box(
            app,
            &brew_binary_lower,
            "Homebrew",
            Some(crate::services::package_manager::PackageRef::new(
                crate::services::package_manager::PackageManagerKind::Homebrew,
                "gpac",
            )),
        )
        .await;
    }

    copy_and_verify_mp4box(
        app,
        &brew_binary,
        "Homebrew",
        Some(crate::services::package_manager::PackageRef::new(
            crate::services::package_manager::PackageManagerKind::Homebrew,
            "gpac",
        )),
    )
    .await
}

/// Installs `MP4Box` by downloading and extracting GPAC's official macOS `.pkg`.
///
/// The `.pkg` installer from GPAC's CI server contains a full `GPAC.app`
/// bundle with `MP4Box` and its required dynamic libraries under
/// `Contents/MacOS/lib/`. The binary uses `@executable_path/lib/` references,
/// so it works from any location as long as the `lib/` directory is a sibling.
///
/// Note: The `.pkg` currently provides `x86_64` binaries only. On Apple Silicon,
/// these require Rosetta 2 for translation. If Rosetta 2 is not installed,
/// this function returns an error directing the user to install via Homebrew.
///
/// Source: <https://gpac.io/downloads>/
/// Nightly permalink: <https://download.tsi.telecom-paristech.fr/gpac/new_builds>/
async fn install_mp4box_from_pkg(app: &AppHandle) -> Result<String, String> {
    // On Apple Silicon, the .pkg only contains x86_64 binaries — Rosetta 2 is required
    if std::env::consts::ARCH == "aarch64" && !is_rosetta2_available() {
        return Err(
            "MP4Box .pkg fallback requires Rosetta 2, which is not installed on this Mac. \
             Install GPAC natively via Homebrew: brew install gpac"
                .to_string(),
        );
    }
    log::info!("Installing MP4Box from GPAC official .pkg");

    // Create temp directory for download and extraction
    let temp_dir = std::env::temp_dir().join("meedyadl_gpac_install");
    if temp_dir.exists() {
        std::fs::remove_dir_all(&temp_dir).ok();
    }
    std::fs::create_dir_all(&temp_dir)
        .map_err(|e| format!("Failed to create temp directory: {e}"))?;

    // Run the extraction in an inner function so we can clean up regardless of result
    let result = install_mp4box_from_pkg_inner(app, &temp_dir).await;

    // Always clean up temp files
    if temp_dir.exists() {
        std::fs::remove_dir_all(&temp_dir).ok();
    }

    result
}

/// Inner implementation for .pkg extraction (separated for cleanup handling).
async fn install_mp4box_from_pkg_inner(
    app: &AppHandle,
    temp_dir: &std::path::Path,
) -> Result<String, String> {
    // The upstream build is used ONLY when a specific release has been
    // pinned with its checksum. Absent a pin, it is refused.
    //
    // This used to download `gpac_latest_head_macos.pkg` from GPAC's
    // nightly permalink and install it, unchecked. A nightly has no
    // checksum to publish — the file behind that address changes on
    // every upstream build — so nothing could confirm the bytes were the
    // ones GPAC made, and the program it installs is then run on every
    // download this app performs.
    //
    // That exact danger was written down and fixed for Windows under
    // issue #987, and left here. A full review of the codebase found it.
    // Same shape as three other faults that review turned up: a rule
    // applied to the one door somebody was looking at.
    //
    // Refusing returns an error, and `install_mp4box_with_fallback` then
    // fetches MP4Box from the MeedyaSuite mirror: a fixed copy this
    // project controls, rather than a build that changes under us. Nobody
    // is left without MP4Box.
    //
    // What the mirror route does NOT do today is check its download
    // against a checksum. It would, but only for a file listed in
    // `[mirror.asset_hashes]` in tool-versions.toml, and that section is
    // commented out — so load_mirror_asset_hash finds nothing and the
    // download goes ahead unchecked (#987). This comment, and the message
    // below, used to say the mirror "publishes a checksum and is verified
    // against it". Neither was true (independent check of #1225).
    let Some(pin) = load_gpac_macos_installer_pin() else {
        return Err(
            "MeedyaDL will not install MP4Box from GPAC's nightly build: there is no published \
             checksum for it, so there is no way to confirm that what was downloaded is what \
             GPAC built. Using the MeedyaSuite mirror instead, a fixed copy kept by the MeedyaDL \
             project."
                .to_string(),
        );
    };
    let pkg_url = pin.url.as_str();
    let pkg_path = temp_dir.join("gpac.pkg");

    log::info!("Downloading GPAC .pkg from {pkg_url}");
    // Downloaded AND checked, the same way the Windows path does it.
    // A pin whose bytes do not match is refused, and the caller then
    // uses the mirror.
    let (_bytes, actual_sha256) = archive::download_file(pkg_url, &pkg_path).await?;
    // Case-insensitive, and the same refusal text as every other download.
    archive::check_sha256(&pin.sha256, &actual_sha256, pkg_url)?;

    // Step 1: Expand the .pkg using pkgutil (standard macOS tool).
    // This unpacks the XAR archive into a directory structure containing
    // sub-packages, each with a Payload (gzip-compressed cpio archive).
    let expanded_dir = temp_dir.join("expanded");
    let expand_status = tokio::process::Command::new("pkgutil")
        .args([
            "--expand",
            &pkg_path.to_string_lossy(),
            &expanded_dir.to_string_lossy(),
        ])
        .output()
        .await
        .map_err(|e| format!("Failed to run pkgutil --expand: {e}"))?;

    if !expand_status.status.success() {
        let stderr = String::from_utf8_lossy(&expand_status.stderr);
        return Err(format!("pkgutil --expand failed: {}", stderr.trim()));
    }

    // Step 2: Find the Payload file inside the expanded package.
    // Structure: expanded/{sub-package}/Payload
    let payload_path = find_pkg_payload(&expanded_dir)?;

    // Step 3: Extract the Payload (gzip-compressed cpio archive).
    // Uses macOS system tools: gunzip decompresses, cpio extracts the archive.
    let payload_dir = temp_dir.join("payload");
    std::fs::create_dir_all(&payload_dir)
        .map_err(|e| format!("Failed to create payload directory: {e}"))?;

    // Run two separate programs, never a shell command line, to avoid shell injection.
    // Step 3a: Decompress with gunzip to a temp file.
    // Step 3b: Extract with cpio from the decompressed file.
    // See: https://github.com/MWBMPartners/MeedyaDL/issues/228
    let decompressed = temp_dir.join("Payload.cpio");
    let gunzip_output = tokio::process::Command::new("gunzip")
        .args(["-c"])
        .arg(&payload_path)
        .output()
        .await
        .map_err(|e| format!("Failed to decompress GPAC payload: {e}"))?;

    if !gunzip_output.status.success() {
        return Err("gunzip failed to decompress GPAC payload".to_string());
    }
    tokio::fs::write(&decompressed, &gunzip_output.stdout)
        .await
        .map_err(|e| format!("Failed to write decompressed payload: {e}"))?;

    let extract_status = tokio::process::Command::new("cpio")
        .args(["-id", "--quiet"])
        .arg("-F")
        .arg(&decompressed)
        .current_dir(&payload_dir)
        .output()
        .await
        .map_err(|e| format!("Failed to extract GPAC payload: {e}"))?;

    if !extract_status.status.success() {
        let stderr = String::from_utf8_lossy(&extract_status.stderr);
        return Err(format!(
            "Failed to extract GPAC .pkg payload: {}",
            stderr.trim()
        ));
    }

    // Step 4: Locate MP4Box and its lib/ directory in the extracted GPAC.app bundle.
    // The .pkg installs GPAC.app to /Applications, so the extracted layout is:
    //   payload/GPAC.app/Contents/MacOS/MP4Box
    //   payload/GPAC.app/Contents/MacOS/lib/ (dynamic libraries)
    let macos_dir = payload_dir.join("GPAC.app/Contents/MacOS");
    let mp4box_src = macos_dir.join("MP4Box");
    let lib_src = macos_dir.join("lib");

    if !mp4box_src.exists() {
        return Err(format!(
            "MP4Box binary not found in extracted GPAC package at {}",
            mp4box_src.display()
        ));
    }

    // Step 5: Prepare the tool directory and copy MP4Box + libs.
    // MP4Box links against @executable_path/lib/libgpac.dylib, so the lib/
    // directory must be a sibling of the binary for it to find its dependencies.
    let tool_dir = get_tool_dir(app, "mp4box");
    if tool_dir.exists() {
        std::fs::remove_dir_all(&tool_dir)
            .map_err(|e| format!("Failed to remove existing mp4box directory: {e}"))?;
    }
    std::fs::create_dir_all(&tool_dir)
        .map_err(|e| format!("Failed to create mp4box tool directory: {e}"))?;

    // Copy the MP4Box binary
    let mp4box_dest = get_tool_binary_path(app, "mp4box");
    std::fs::copy(&mp4box_src, &mp4box_dest)
        .map_err(|e| format!("Failed to copy MP4Box binary: {e}"))?;

    // Copy the lib/ directory (contains libgpac.dylib and its transitive deps)
    if lib_src.exists() && lib_src.is_dir() {
        let lib_dest = tool_dir.join("lib");
        copy_dir_all(&lib_src, &lib_dest)
            .map_err(|e| format!("Failed to copy GPAC libraries: {e}"))?;
        log::info!(
            "Copied GPAC lib/ directory ({} entries) to {}",
            std::fs::read_dir(&lib_dest)
                .map(std::iter::Iterator::count)
                .unwrap_or(0),
            lib_dest.display()
        );
    }

    // Step 6: Set executable permissions and verify
    archive::set_executable(&mp4box_dest)?;

    // This route used to write no `.source` marker at all, so a copy it
    // installed read as "not MeedyaDL's" and was never checked for
    // updates — and nothing said why (batch-5 review, finding 5). It is
    // GPAC's own installer, so it gets the same records as the other
    // GPAC routes.
    std::fs::write(tool_dir.join(".source"), "managed").ok();
    write_mp4box_origin(&tool_dir, Mp4boxOrigin::GpacOfficial);

    // Within VERSION_PROBE_LIMIT: this route is also reached by an MP4Box
    // update (update_mp4box_keeping_the_old_copy), outside
    // install_tool_for's own limit. "installed" here is only a placeholder
    // for "no version read"; whichever route called this asks again, with
    // the same limit, before keeping the copy.
    let version = get_tool_version_in_time(&mp4box_dest, "mp4box")
        .await
        .unwrap_or_else(|_| "installed".to_string());

    log::info!("MP4Box {version} installed from GPAC .pkg successfully");
    Ok(version)
}

/// Finds the Payload file inside an expanded .pkg directory.
///
/// macOS .pkg files contain sub-packages, each with a `Payload` file that
/// holds the actual installable content as a gzip-compressed cpio archive.
fn find_pkg_payload(expanded_dir: &std::path::Path) -> Result<PathBuf, String> {
    // Walk one level deep looking for a Payload file inside sub-packages
    if let Ok(entries) = std::fs::read_dir(expanded_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let payload = path.join("Payload");
                if payload.exists() {
                    return Ok(payload);
                }
            }
        }
    }

    // Also check for a Payload directly in the expanded dir (flat pkg format)
    let direct_payload = expanded_dir.join("Payload");
    if direct_payload.exists() {
        return Ok(direct_payload);
    }

    Err(format!(
        "No Payload found in expanded .pkg at {}",
        expanded_dir.display()
    ))
}

/// Recursively copies a directory and all its contents to a new location.
fn copy_dir_all(src: &std::path::Path, dst: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dst)
        .map_err(|e| format!("Failed to create directory {}: {}", dst.display(), e))?;

    let entries = std::fs::read_dir(src)
        .map_err(|e| format!("Failed to read directory {}: {}", src.display(), e))?;

    for entry in entries {
        let entry = entry.map_err(|e| format!("Failed to read directory entry: {e}"))?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());

        if src_path.is_dir() {
            copy_dir_all(&src_path, &dst_path)?;
        } else {
            std::fs::copy(&src_path, &dst_path).map_err(|e| {
                format!(
                    "Failed to copy {} to {}: {}",
                    src_path.display(),
                    dst_path.display(),
                    e
                )
            })?;
        }
    }

    Ok(())
}

/// Computes the `.source` marker value `copy_and_verify_mp4box()` should
/// write for one MP4Box install, given which package manager (if any)
/// actually put the binary there.
///
/// Pulled out as its own small, pure function so this mapping can be
/// checked with a plain unit test instead of only by reading the code —
/// this exact mapping is the fix for a real bug found while adding the
/// MP4Box update check for issue #273. Every one of `copy_and_verify_mp4box`'s
/// five callers used to write the literal string `"managed"` regardless
/// of where the binary actually came from — including the two callers
/// that had just run `brew install gpac` or `apt-get install gpac`
/// themselves. `"managed"` is supposed to mean "MeedyaDL downloaded and
/// owns this copy"; a package manager owning it is the opposite of that.
/// Left uncaught, the MP4Box update check this same issue adds would have
/// compared a Homebrew- or apt-owned MP4Box against GPAC's own GitHub
/// releases and offered to "update" it by overwriting the copy Homebrew
/// or apt is already responsible for keeping current — exactly the
/// "leave the check to that manager" case the maintainer asked this
/// feature to respect.
fn mp4box_source_marker(pm_ref: Option<&crate::services::package_manager::PackageRef>) -> String {
    pm_ref
        .map(crate::services::package_manager::PackageRef::to_marker)
        .unwrap_or_else(|| "managed".to_string())
}

/// Where a copy of MP4Box that MeedyaDL installed itself came from.
///
/// # Why this is recorded separately from the `.source` marker
///
/// MP4Box can reach the tool folder by two routes that are both
/// "MeedyaDL's own download": GPAC's official installer, or the
/// MeedyaSuite mirror when that fails. Both write the same `.source`
/// marker, `"managed"` — and that word has to stay exactly as it is,
/// because [`tool_ownership()`] and the tool-status screen read it to
/// mean "MeedyaDL owns this copy".
///
/// But the two routes need DIFFERENT update checks. A GPAC copy is
/// compared against the version GPAC's PINNED installer provides (the
/// optional `version` of its pin), since re-running that installer can only
/// produce that one version — and is "could not check" when the pin does
/// not say. A mirror copy must be compared
/// against what the mirror holds, because installing an "update" fetches
/// from the mirror again — comparing it against GPAC would offer a newer
/// version the mirror does not have, and "updating" would re-fetch the
/// same bytes. That is the one mistake issue #273 says above all to avoid.
/// Before this record existed, both routes looked the same, and every
/// managed copy was compared against GPAC — even though every pinned GPAC
/// installer is commented out in the shipped configuration, so the mirror
/// is in practice the only managed route on Windows and Linux (batch-5
/// review, finding 4).
///
/// So the origin is written to its own small file, the same approach
/// FFmpeg already takes with `.ffmpeg-build-info.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mp4boxOrigin {
    /// GPAC's own installer: the Windows NSIS `.exe`, the Linux `.deb`, or
    /// the macOS `.pkg`.
    GpacOfficial,
    /// The MeedyaSuite mirror, used when the platform's own route fails.
    Mirror,
}

impl Mp4boxOrigin {
    /// The word written to the file.
    fn as_marker(self) -> &'static str {
        match self {
            Self::GpacOfficial => "gpac",
            Self::Mirror => "mirror",
        }
    }

    /// Reads the word back. Anything unrecognised is `None`, never a guess:
    /// a wrong guess would send the update check to the wrong source.
    fn from_marker(text: &str) -> Option<Self> {
        match text.trim() {
            "gpac" => Some(Self::GpacOfficial),
            "mirror" => Some(Self::Mirror),
            _ => None,
        }
    }
}

/// The file inside the MP4Box tool folder that records [`Mp4boxOrigin`].
const MP4BOX_ORIGIN_FILE: &str = ".mp4box-origin";

/// Records where this copy of MP4Box came from. Best effort: a failure
/// only means a later update check says "could not check", which it
/// says plainly.
fn write_mp4box_origin(tool_dir: &std::path::Path, origin: Mp4boxOrigin) {
    if let Err(e) = std::fs::write(tool_dir.join(MP4BOX_ORIGIN_FILE), origin.as_marker()) {
        log::warn!("Could not record where MP4Box came from: {e}");
    }
}

/// Where the installed MP4Box came from, or `None` when that was never
/// recorded — a copy installed before this record existed, or one a
/// package manager owns.
pub(crate) fn read_mp4box_origin(app: &AppHandle) -> Option<Mp4boxOrigin> {
    std::fs::read_to_string(get_tool_dir(app, "mp4box").join(MP4BOX_ORIGIN_FILE))
        .ok()
        .as_deref()
        .and_then(Mp4boxOrigin::from_marker)
}

/// Copies an `MP4Box` binary to `MeedyaDL`'s tool directory and verifies it works.
///
/// Used by the Homebrew, apt, GPAC-NSIS-installer, and GPAC-.deb-extraction
/// paths to finalize the install.
///
/// # Arguments
/// * `app` - The Tauri app handle
/// * `source_binary` - Path to the `MP4Box` binary to copy
/// * `source_label` - Label for log messages (e.g., "Homebrew", "GPAC .pkg")
/// * `pm_ref` - `Some(reference)` when a package manager just installed
///   this copy (Homebrew's `brew install gpac`, apt's `apt-get install gpac`)
///   — written into the `.source` marker so the update check this app runs
///   (issue #273) recognises the copy as owned by that manager and leaves
///   it alone. `None` when the binary came from GPAC's own official
///   installer (the pinned, checksum-verified NSIS `.exe` or `.deb`) or
///   the MeedyaSuite mirror — both of those are MeedyaDL's own download,
///   so they keep the plain `"managed"` marker and are eligible for the
///   update check (which compares a GPAC copy against its pinned
///   installer's version — see Mp4boxOrigin).
async fn copy_and_verify_mp4box(
    app: &AppHandle,
    source_binary: &std::path::Path,
    source_label: &str,
    pm_ref: Option<crate::services::package_manager::PackageRef>,
) -> Result<String, String> {
    let tool_dir = get_tool_dir(app, "mp4box");

    // Clean up existing installation if present
    if tool_dir.exists() {
        std::fs::remove_dir_all(&tool_dir)
            .map_err(|e| format!("Failed to remove existing mp4box directory: {e}"))?;
    }

    std::fs::create_dir_all(&tool_dir)
        .map_err(|e| format!("Failed to create mp4box tool directory: {e}"))?;

    let expected_binary = get_tool_binary_path(app, "mp4box");
    std::fs::copy(source_binary, &expected_binary).map_err(|e| {
        format!(
            "Failed to copy MP4Box from {} to {}: {}",
            source_binary.display(),
            expected_binary.display(),
            e
        )
    })?;

    log::info!(
        "Copied MP4Box from {} to {}",
        source_binary.display(),
        expected_binary.display()
    );

    // Set executable permissions and verify
    archive::set_executable(&expected_binary)?;

    // Write a .source marker so check_all_dependencies (and the update
    // checker) know the install origin. See mp4box_source_marker()'s doc
    // comment for why this must NOT always be the literal "managed".
    let source_marker = tool_dir.join(".source");
    std::fs::write(&source_marker, mp4box_source_marker(pm_ref.as_ref())).ok();
    // With no package manager involved, the only callers are GPAC's own
    // installers (the NSIS `.exe` and the `.deb`). See Mp4boxOrigin for
    // why this is recorded. A package manager's copy gets no origin
    // record: the update check leaves it to that manager anyway.
    if pm_ref.is_none() {
        write_mp4box_origin(&tool_dir, Mp4boxOrigin::GpacOfficial);
    }

    // Within VERSION_PROBE_LIMIT, for the same reason as the .pkg route:
    // an MP4Box update reaches this too, outside install_tool_for's limit.
    let version = get_tool_version_in_time(&expected_binary, "mp4box")
        .await
        .unwrap_or_else(|_| "installed".to_string());

    log::info!("MP4Box {version} installed via {source_label} successfully");
    Ok(version)
}

/// Installs `MP4Box` on Windows by downloading and silently running a
/// **pinned** GPAC NSIS installer.
///
/// GPAC discontinued ZIP archives for Windows — only NSIS `.exe` installers remain.
/// This function downloads the installer, runs it with `/S` (silent) and `/D=` (custom
/// install directory) to extract files without user interaction, then copies MP4Box.exe
/// to `MeedyaDL`'s tool directory.
///
/// The NSIS `/D=` flag installs to a user-specified directory without requiring admin
/// privileges (as long as the directory is user-writable).
///
/// ## Pinned installer + SHA-256 verification (#987)
///
/// Earlier versions of this function downloaded and executed GPAC's
/// **nightly** Windows build (`gpac_latest_head_win64.exe`) with no
/// checksum check — nightlies have no stable published hash to verify
/// against, since the artifact changes on every upstream CI run, so an
/// executed installer could never actually be confirmed to be the binary
/// GPAC built. The download URL + expected SHA-256 now come from the
/// optional `[gpac.windows_installer]` table in `tool-versions.toml`
/// (see [`load_gpac_windows_installer_pin()`]), which is expected to
/// point at a specific, stable GPAC release rather than the nightly
/// permalink. When that section is absent (the shipped default), this
/// function returns an error immediately and [`install_mp4box_with_fallback`]
/// falls through to the MeedyaSuite/MeedyaSuite-tools mirror instead — the
/// unverifiable nightly is never executed.
///
/// Source: <https://download.tsi.telecom-paristech.fr/gpac/new_builds>/
async fn install_mp4box_windows(app: &AppHandle) -> Result<String, String> {
    log::info!("Installing MP4Box on Windows via GPAC NSIS installer");

    // Create temp directory for the installer
    let temp_dir = std::env::temp_dir().join("meedyadl_gpac_install");
    if temp_dir.exists() {
        std::fs::remove_dir_all(&temp_dir).ok();
    }
    std::fs::create_dir_all(&temp_dir)
        .map_err(|e| format!("Failed to create temp directory: {e}"))?;

    let result = install_mp4box_windows_inner(app, &temp_dir).await;

    // Always clean up temp files
    if temp_dir.exists() {
        std::fs::remove_dir_all(&temp_dir).ok();
    }

    result
}

/// Inner implementation for Windows GPAC NSIS installer extraction.
async fn install_mp4box_windows_inner(
    app: &AppHandle,
    temp_dir: &std::path::Path,
) -> Result<String, String> {
    // Load the pinned, checksum-verifiable installer (#987). This function
    // used to download and SILENTLY EXECUTE GPAC's Windows *nightly* build
    // (`gpac_latest_head_win64.exe`) with no checksum verification at
    // all — nightlies have no published, stable checksum to verify
    // against (the binary changes on every upstream CI run), so there was
    // never a way to confirm the downloaded installer was the one GPAC
    // actually built before running it with elevated file-write access.
    // MeedyaDL no longer executes an unverifiable installer: absent a pin,
    // bail out immediately so the caller (`install_mp4box_with_fallback`)
    // falls through to the MeedyaSuite/MeedyaSuite-tools mirror instead — a
    // fixed copy this project controls. Not a checked one, though: the
    // mirror download is checked against a checksum only for a file listed
    // in `[mirror.asset_hashes]` in tool-versions.toml, that section is
    // commented out, and so today it goes ahead unchecked (#987). This
    // comment used to call it "a vetted, checksummed binary archive",
    // which was not true (independent check of #1225).
    let Some(pin) = load_gpac_windows_installer_pin() else {
        return Err(
            "GPAC NSIS installer skipped: no pinned installer configured \
             ([gpac.windows_installer]) and MeedyaDL no longer executes the \
             unverifiable nightly (#987). Falling back to the mirror."
                .to_string(),
        );
    };

    let installer_path = temp_dir.join("gpac_installer.exe");

    log::info!("Downloading pinned GPAC installer from {}", pin.url);
    let (_bytes, actual_sha256) = archive::download_file(&pin.url, &installer_path).await?;

    if let Err(e) = archive::check_sha256(&pin.sha256, &actual_sha256, &pin.url) {
        let _ = std::fs::remove_file(&installer_path);
        return Err(e);
    }
    log::info!("SHA-256 checksum verified for pinned GPAC installer");

    // Run the NSIS installer silently with /S (silent) and /D= (install directory).
    // NSIS installers support these flags natively. The /D= flag must be the last
    // parameter and must not be quoted.
    let install_dir = temp_dir.join("gpac");
    std::fs::create_dir_all(&install_dir)
        .map_err(|e| format!("Failed to create GPAC install directory: {e}"))?;

    log::info!(
        "Running GPAC installer silently to {}",
        install_dir.display()
    );
    // NSIS requires the `/D=` install-directory flag to be the LAST
    // argument on the command line, and it must be UNQUOTED (NSIS parses
    // it with its own rules, not standard argv quoting). `std::process`
    // (and therefore `tokio::process`) automatically wraps any argument
    // containing whitespace in double quotes, which breaks installs to a
    // path with spaces -- e.g. `C:\Users\John Smith\AppData\...` (#982).
    // `raw_arg()` (Windows-only) appends the text to the command line
    // completely verbatim, bypassing that quoting. On non-Windows targets
    // this function is unreachable at runtime (`install_mp4box_windows`
    // is only called when `std::env::consts::OS == "windows"`), so the
    // `.arg()` fallback below exists purely to keep the file
    // cross-compiling everywhere MeedyaDL builds.
    let mut installer_cmd = tokio::process::Command::new(&installer_path);
    installer_cmd.arg("/S");
    #[cfg(windows)]
    installer_cmd.raw_arg(format!("/D={}", install_dir.display()));
    #[cfg(not(windows))]
    installer_cmd.arg(format!("/D={}", install_dir.display()));
    let install_status = installer_cmd
        .output()
        .await
        .map_err(|e| format!("Failed to run GPAC installer: {e}"))?;

    if !install_status.status.success() {
        let stderr = String::from_utf8_lossy(&install_status.stderr);
        return Err(format!("GPAC silent install failed: {}", stderr.trim()));
    }

    // Find MP4Box.exe in the installed directory tree
    let mp4box_src = find_binary_recursive(&install_dir, "mp4box");
    let mp4box_src = mp4box_src.ok_or_else(|| {
        format!(
            "MP4Box.exe not found in GPAC installation at {}",
            install_dir.display()
        )
    })?;

    log::info!("Found MP4Box at {}", mp4box_src.display());

    // Copy to MeedyaDL's tool directory and verify
    // GPAC's own installer, not a package manager — stays "managed" so
    // the update check compares it against the pinned installer's version.
    copy_and_verify_mp4box(app, &mp4box_src, "GPAC NSIS installer", None).await
}

/// Installs `MP4Box` on Linux by downloading and extracting GPAC's `.deb` package.
///
/// GPAC provides nightly `.deb` packages (not tar.gz archives) for Linux.
/// This function downloads the `.deb` and extracts it without installing it
/// system-wide, using standard tools (`ar` to unpack the deb, `tar` to
/// extract the data payload).
///
/// A `.deb` file is an `ar` archive containing:
///   - `debian-binary` (version string)
///   - `control.tar.*` (package metadata)
///   - `data.tar.*` (actual installed files)
///
/// Source: <https://download.tsi.telecom-paristech.fr/gpac/new_builds>/
async fn install_mp4box_linux(app: &AppHandle) -> Result<String, String> {
    let arch = std::env::consts::ARCH;
    log::info!("Installing MP4Box on Linux ({arch})");

    // GPAC only publishes x86_64 .deb packages. On ARM (aarch64, arm),
    // install via the system package manager instead since GPAC is available
    // in Debian/Raspberry Pi OS/Ubuntu ARM repositories.
    if arch != "x86_64" {
        log::info!("ARM architecture detected ({arch}), trying apt install gpac");
        return install_mp4box_via_apt(app).await;
    }

    // Create temp directory for x86_64 .deb extraction
    let temp_dir = std::env::temp_dir().join("meedyadl_gpac_install");
    if temp_dir.exists() {
        std::fs::remove_dir_all(&temp_dir).ok();
    }
    std::fs::create_dir_all(&temp_dir)
        .map_err(|e| format!("Failed to create temp directory: {e}"))?;

    let result = install_mp4box_linux_inner(app, &temp_dir).await;

    // Always clean up temp files
    if temp_dir.exists() {
        std::fs::remove_dir_all(&temp_dir).ok();
    }

    result
}

/// Probes whether `sudo` can run non-interactively (cached credentials /
/// passwordless NOPASSWD rule) without ever prompting.
///
/// `sudo -n` ("non-interactive") fails immediately instead of blocking on
/// a password prompt if one would be required. This is the load-bearing
/// check for #997: MeedyaDL's dependency installer can run with no
/// controlling TTY (e.g. launched from a desktop icon, or headlessly over
/// SSH without a pty), where a bare `sudo apt-get install` would hang
/// forever (or fail with "a terminal is required to read the password")
/// instead of surfacing an actionable error.
///
/// # Returns
/// `true` if `sudo -n true` exits successfully (no password needed right
/// now); `false` otherwise, including if `sudo` itself is missing.
///
/// `pub(crate)` so `services::package_manager` reuses the same
/// non-interactive elevation probe for its elevated package upgrades.
pub(crate) async fn can_sudo_without_password() -> bool {
    tokio::process::Command::new("sudo")
        .args(["-n", "true"])
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Locates a `pkexec` binary on `PATH`, but only when a graphical session
/// is actually present.
///
/// `pkexec` (PolicyKit) pops a native GUI authentication dialog, which
/// requires a display server to render into. Without `DISPLAY` (X11) or
/// `WAYLAND_DISPLAY` (Wayland) set, invoking `pkexec` would either fail
/// outright or (worse) hang waiting for a dialog nobody can see — the
/// same class of silent-hang failure this whole elevation strategy exists
/// to avoid. Checking for a display server first means we only attempt
/// `pkexec` when it has a real chance of showing its prompt.
///
/// # Returns
/// `Some(path)` if a graphical session is present AND `which pkexec`
/// resolves to a non-empty path; `None` otherwise (headless session, or
/// `pkexec` not installed).
///
/// `pub(crate)` so `services::package_manager` reuses the same graphical
/// elevation tier for its elevated package upgrades.
pub(crate) async fn find_pkexec() -> Option<String> {
    let has_display =
        std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some();
    if !has_display {
        return None;
    }

    let which_pkexec = tokio::process::Command::new("which")
        .arg("pkexec")
        .output()
        .await
        .ok()?;

    if !which_pkexec.status.success() {
        return None;
    }

    let path = String::from_utf8_lossy(&which_pkexec.stdout)
        .trim()
        .to_string();
    if path.is_empty() {
        None
    } else {
        Some(path)
    }
}

/// Installs `MP4Box` on ARM Linux via `apt` (the system package manager).
///
/// GPAC doesn't publish ARM `.deb` packages on their nightly build server,
/// but `gpac` is available in the Debian/Ubuntu/Raspberry Pi OS ARM
/// repositories. This function elevates and runs `apt-get install -y
/// gpac`, then copies the installed `MP4Box` binary to `MeedyaDL`'s
/// managed tool directory.
///
/// ## 3-tier elevation strategy (#997)
///
/// A plain `sudo apt-get install -y gpac` blocks forever — or fails with
/// an unhelpful "a terminal is required to read the password" — when
/// MeedyaDL is launched without a controlling TTY (desktop icon, systemd
/// unit, or headless SSH session without a pty), which is common on
/// Raspberry Pi / ARM Linux setups that this codepath specifically
/// targets. To surface an actionable outcome instead of a silent hang:
///
///   1. **Passwordless `sudo`** — [`can_sudo_without_password()`] probes
///      via `sudo -n true`; if it succeeds (cached credentials, or a
///      NOPASSWD rule), run `sudo -n apt-get install -y gpac`. Still
///      non-interactive, so it can never block on a password prompt.
///   2. **`pkexec` (PolicyKit GUI prompt)** — only attempted when a
///      display server is present ([`find_pkexec()`]); shows a native
///      graphical authentication dialog instead of a terminal prompt,
///      appropriate for a desktop-launched GUI app.
///   3. **Neither available** — returns an actionable error telling the
///      user to run `sudo apt-get install gpac` in a terminal themselves
///      (or use the "Browse" button to point at an existing MP4Box).
///
/// If `apt-get` is not available or the install fails, returns an error
/// so the caller can fall back to the mirror.
async fn install_mp4box_via_apt(app: &AppHandle) -> Result<String, String> {
    // Verify apt-get is available
    let which_apt = tokio::process::Command::new("which")
        .arg("apt-get")
        .output()
        .await
        .map_err(|e| format!("Failed to check for apt-get: {e}"))?;

    if !which_apt.status.success() {
        return Err("apt-get not found. Cannot install GPAC on this system. \
             Install manually: sudo apt install gpac"
            .to_string());
    }

    // Actionable message shared by every elevation failure path below —
    // whether we never had a way to elevate, or an elevation attempt
    // failed because no TTY/password/authorization was available.
    let actionable_elevation_error = || {
        "Could not install GPAC automatically: no non-interactive privilege \
         elevation is available on this system (no cached sudo credentials \
         and no graphical PolicyKit prompt). Please open a terminal and run \
         'sudo apt-get install gpac' manually, or use the \"Browse\" button \
         to point MeedyaDL at an existing MP4Box installation."
            .to_string()
    };

    // Tier 1: passwordless sudo (cached credentials or a NOPASSWD rule).
    // Tier 2: pkexec, only when a graphical session is present.
    // Tier 3: neither — bail out with actionable guidance rather than
    // attempting `sudo apt-get install` and risking an indefinite hang
    // on a password prompt nobody can answer.
    let apt_output = if can_sudo_without_password().await {
        log::info!("Running: sudo -n apt-get install -y gpac");
        tokio::process::Command::new("sudo")
            .args(["-n", "apt-get", "install", "-y", "gpac"])
            .output()
            .await
            .map_err(|e| format!("Failed to run 'sudo -n apt-get install -y gpac': {e}"))?
    } else if let Some(pkexec_path) = find_pkexec().await {
        log::info!("Running: pkexec apt-get install -y gpac (via {pkexec_path})");
        tokio::process::Command::new("pkexec")
            .args(["apt-get", "install", "-y", "gpac"])
            .output()
            .await
            .map_err(|e| format!("Failed to run 'pkexec apt-get install -y gpac': {e}"))?
    } else {
        return Err(actionable_elevation_error());
    };

    if !apt_output.status.success() {
        let stderr = String::from_utf8_lossy(&apt_output.stderr);
        // These substrings indicate the elevation itself was refused
        // (no TTY to prompt in, no cached password, PolicyKit denied the
        // request) rather than a genuine apt/package failure — surface
        // the actionable guidance instead of the raw (often cryptic)
        // sudo/pkexec error text in that case.
        let stderr_lower = stderr.to_lowercase();
        if stderr_lower.contains("a terminal is required")
            || stderr_lower.contains("a password is required")
            || stderr_lower.contains("not authorized")
        {
            return Err(actionable_elevation_error());
        }
        return Err(format!(
            "'apt-get install -y gpac' failed: {}",
            stderr.trim()
        ));
    }

    log::info!("'apt-get install gpac' completed successfully");

    // Find the installed MP4Box binary via `which`
    let which_output = tokio::process::Command::new("which")
        .arg("MP4Box")
        .output()
        .await
        .map_err(|e| format!("Failed to locate MP4Box after apt install: {e}"))?;

    let mp4box_path = if which_output.status.success() {
        String::from_utf8_lossy(&which_output.stdout)
            .trim()
            .to_string()
    } else {
        // Also check lowercase variant
        let which_lower = tokio::process::Command::new("which")
            .arg("mp4box")
            .output()
            .await
            .map_err(|e| format!("Failed to locate mp4box after apt install: {e}"))?;

        if which_lower.status.success() {
            String::from_utf8_lossy(&which_lower.stdout)
                .trim()
                .to_string()
        } else {
            return Err("MP4Box binary not found after apt install. \
                 Try: sudo apt install gpac && which MP4Box"
                .to_string());
        }
    };

    log::info!("Found system MP4Box at {mp4box_path}");

    // apt is a package manager — record that ownership so the update
    // check leaves this copy for apt to keep current, the same as the
    // Homebrew path above.
    copy_and_verify_mp4box(
        app,
        std::path::Path::new(&mp4box_path),
        "apt (system package manager)",
        Some(crate::services::package_manager::PackageRef::new(
            crate::services::package_manager::PackageManagerKind::Apt,
            "gpac",
        )),
    )
    .await
}

/// Inner implementation for Linux GPAC .deb extraction.
async fn install_mp4box_linux_inner(
    app: &AppHandle,
    temp_dir: &std::path::Path,
) -> Result<String, String> {
    // The upstream build is used ONLY when a specific release has been
    // pinned with its checksum. Absent a pin, it is refused.
    //
    // This used to download `gpac_latest_head_linux64.deb` from GPAC's
    // nightly permalink and install it, unchecked. A nightly has no
    // checksum to publish — the file behind that address changes on
    // every upstream build — so nothing could confirm the bytes were the
    // ones GPAC made, and the program it installs is then run on every
    // download this app performs.
    //
    // That exact danger was written down and fixed for Windows under
    // issue #987, and left here. A full review of the codebase found it.
    // Same shape as three other faults that review turned up: a rule
    // applied to the one door somebody was looking at.
    //
    // Refusing returns an error, and `install_mp4box_with_fallback` then
    // fetches MP4Box from the MeedyaSuite mirror: a fixed copy this
    // project controls, rather than a build that changes under us. Nobody
    // is left without MP4Box.
    //
    // What the mirror route does NOT do today is check its download
    // against a checksum. It would, but only for a file listed in
    // `[mirror.asset_hashes]` in tool-versions.toml, and that section is
    // commented out — so load_mirror_asset_hash finds nothing and the
    // download goes ahead unchecked (#987). This comment, and the message
    // below, used to say the mirror "publishes a checksum and is verified
    // against it". Neither was true (independent check of #1225).
    let Some(pin) = load_gpac_linux_installer_pin() else {
        return Err(
            "MeedyaDL will not install MP4Box from GPAC's nightly build: there is no published \
             checksum for it, so there is no way to confirm that what was downloaded is what \
             GPAC built. Using the MeedyaSuite mirror instead, a fixed copy kept by the MeedyaDL \
             project."
                .to_string(),
        );
    };
    let deb_url = pin.url.as_str();
    let deb_path = temp_dir.join("gpac.deb");

    log::info!("Downloading GPAC .deb from {deb_url}");
    // Downloaded AND checked, the same way the Windows path does it.
    // A pin whose bytes do not match is refused, and the caller then
    // uses the mirror.
    let (_bytes, actual_sha256) = archive::download_file(deb_url, &deb_path).await?;
    archive::check_sha256(&pin.sha256, &actual_sha256, deb_url)?;

    // Extract the .deb using `ar` (part of binutils, standard on Linux)
    let ar_status = tokio::process::Command::new("ar")
        .args(["x", &deb_path.to_string_lossy()])
        .current_dir(temp_dir)
        .output()
        .await
        .map_err(|e| format!("Failed to run 'ar x' on .deb: {e}"))?;

    if !ar_status.status.success() {
        let stderr = String::from_utf8_lossy(&ar_status.stderr);
        return Err(format!("Failed to extract .deb archive: {}", stderr.trim()));
    }

    // Find the data archive (could be data.tar.xz, data.tar.gz, or data.tar.zst)
    let data_dir = temp_dir.join("data");
    std::fs::create_dir_all(&data_dir)
        .map_err(|e| format!("Failed to create data directory: {e}"))?;

    // Find the data archive file (data.tar.xz, data.tar.gz, or data.tar.zst)
    // without using shell globbing. See: https://github.com/MWBMPartners/MeedyaDL/issues/228
    let data_archive = std::fs::read_dir(temp_dir)
        .map_err(|e| format!("Failed to read temp directory: {e}"))?
        .filter_map(|entry| entry.ok())
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("data.tar."))
                .unwrap_or(false)
        })
        .ok_or_else(|| "No data.tar.* archive found in .deb package".to_string())?;

    let extract_status = tokio::process::Command::new("tar")
        .arg("xf")
        .arg(&data_archive)
        .arg("-C")
        .arg(&data_dir)
        .output()
        .await
        .map_err(|e| format!("Failed to extract data archive: {e}"))?;

    if !extract_status.status.success() {
        let stderr = String::from_utf8_lossy(&extract_status.stderr);
        return Err(format!(
            "Failed to extract GPAC data archive: {}",
            stderr.trim()
        ));
    }

    // Find MP4Box binary in the extracted directory tree
    // Typical path: usr/bin/MP4Box or usr/local/bin/MP4Box
    let mp4box_src = find_binary_recursive(&data_dir, "mp4box");
    let mp4box_src = mp4box_src.ok_or_else(|| {
        format!(
            "MP4Box binary not found in extracted GPAC .deb at {}",
            data_dir.display()
        )
    })?;

    log::info!("Found MP4Box at {}", mp4box_src.display());

    // Copy to MeedyaDL's tool directory and verify
    // GPAC's own .deb, extracted by hand (not installed via apt) — stays
    // "managed" so the update check compares it against GPAC's GitHub
    // releases, the same as the NSIS installer path.
    copy_and_verify_mp4box(app, &mp4box_src, "GPAC .deb package", None).await
}

/// Installs MP4Box — or, for [`InstallPurpose::Update`], updates it from the
/// source its update check compared against.
///
/// # An update goes to the checked source, and never leaves you worse off
///
/// The normal route tries each platform's own way first — including
/// `brew install gpac` on a Mac and `apt install gpac` on Linux ARM — and
/// then the MeedyaSuite mirror. For an update that was wrong (stand-in
/// review, 24 Sept 2026): a copy checked against the mirror could be
/// replaced by an OLDER Homebrew or apt GPAC, changing the person's system
/// too; and a copy checked against GPAC's pinned installer could quietly
/// come from the mirror. So an update goes:
///
/// * a mirror copy → straight to the mirror;
/// * a GPAC copy → only GPAC's pinned installer, never Homebrew or apt.
///
/// And an update first moves the current copy ASIDE, keeping it until the
/// new one is in place AND reports a real version. On any failure the old
/// copy is put back. An earlier version of this instead turned a GPAC
/// update that failed part-way (after the route had deleted the old copy)
/// into a "repair" from the mirror — which could install an older version,
/// the very thing an update must never do (Codex, batch-5 review round 2).
/// Restoring the old copy makes that unnecessary: a repair from the mirror
/// is an explicit Reinstall.
///
/// Install, Reinstall and repairs keep the full route, as before.
///
/// # Keeping the working copy (#1225)
///
/// The two update routes above keep the working copy their own way, and
/// install_tool_for sends them here directly, unwrapped. Every other route
/// — the full route — is called through install_tool_for's keep-or-restore
/// wrapper, which passes `keep_old_at` when the copy in place runs; see
/// [`install_mp4box_full_route`]. The update routes never receive it.
async fn install_mp4box_with_fallback(
    app: &AppHandle,
    purpose: InstallPurpose,
    keep_old_at: Option<&Path>,
) -> Result<String, String> {
    // Read BEFORE anything runs: the routes below delete the tool folder,
    // and the origin record with it.
    let origin = read_mp4box_origin(app);

    if purpose == InstallPurpose::Update {
        return match origin {
            Some(Mp4boxOrigin::Mirror) => {
                // Already stage-and-swap, and it verifies the new copy runs
                // before swapping — see install_mp4box_from_mirror.
                install_mp4box_from_mirror(app, "this copy came from the mirror").await
            }
            Some(Mp4boxOrigin::GpacOfficial) => update_mp4box_keeping_the_old_copy(app).await,
            // No record of where it came from, so the update check could not
            // have compared it against anything, and no Update is offered.
            // If one arrives anyway, treat it as the ordinary install.
            None => install_mp4box_full_route(app, keep_old_at).await,
        };
    }

    install_mp4box_full_route(app, keep_old_at).await
}

/// The ordinary route for Install, Reinstall and repairs: the platform's
/// own way first, then the MeedyaSuite mirror.
///
/// # Setting the working copy aside first (#1225)
///
/// The platform installers below delete the MP4Box folder themselves,
/// deep inside, before they copy the new binary in. So the working copy
/// cannot be set aside "at the swap" the way the other tools' is; when
/// `keep_old_at` is given (the copy in place runs), the whole folder is
/// moved there before any of them runs. install_tool_for then keeps the
/// new copy only once it reports a real version, and otherwise puts this
/// one back — for a failed install as much as a copy that will not start.
///
/// This replaced a check that only looked after a copy an EARLIER update
/// had left set aside, and only once the install had succeeded: a
/// Reinstall over a working MP4Box still deleted it before the new one had
/// been shown to run, and a failed install left an earlier backup set
/// aside with nothing in its place. A leftover copy is now settled before
/// the install starts instead (prepare_to_keep_working_copy), by the same
/// rule: whichever copy runs wins.
async fn install_mp4box_full_route(
    app: &AppHandle,
    keep_old_at: Option<&Path>,
) -> Result<String, String> {
    if let Some(backup) = keep_old_at {
        set_working_copy_aside(&get_tool_dir(app, "mp4box"), backup)
            .map_err(|e| could_not_set_aside_message("mp4box", &e))?;
    }
    install_mp4box_full_route_inner(app).await
}

/// Runs the MP4Box install for this computer's operating system (macOS, Windows
/// or Linux). If that fails, it falls back to the copy on the MeedyaSuite mirror,
/// passing along the first error so the mirror step can report both. Returns the
/// installed version. The caller has already set any old copy aside.
async fn install_mp4box_full_route_inner(app: &AppHandle) -> Result<String, String> {
    let platform_result = match std::env::consts::OS {
        "macos" => install_mp4box_macos(app).await,
        "windows" => install_mp4box_windows(app).await,
        "linux" => install_mp4box_linux(app).await,
        _ => Err(format!(
            "MP4Box installation not supported on {}",
            std::env::consts::OS
        )),
    };
    match platform_result {
        Ok(version) => Ok(version),
        Err(primary_err) => {
            log::warn!("Platform-specific MP4Box install failed: {primary_err}. Trying mirror...");
            install_mp4box_from_mirror(app, &primary_err).await
        }
    }
}

/// Updates a GPAC-installed MP4Box from GPAC's pinned installer only,
/// moving the current copy aside first and putting it back on any failure.
///
/// GPAC's install routes delete the tool folder before they copy the new
/// binary in, so they cannot be run "in staging" without rewriting each of
/// them. Moving the whole folder aside first gets the same guarantee from
/// outside: the old copy is only thrown away once the new one is in place
/// and reports a real version.
async fn update_mp4box_keeping_the_old_copy(app: &AppHandle) -> Result<String, String> {
    let tool_dir = get_tool_dir(app, "mp4box");
    let backup = tool_dir.with_file_name("mp4box.update-backup");
    // A backup left behind by an earlier update. It used to be deleted here
    // — possibly the only working copy (Codex, follow-up review). Then it
    // was refused outright, with advice ("Reinstall from Settings > Tools")
    // that never removed it, so every later update refused for good; and a
    // successful update whose clean-up merely failed left one behind too
    // (stand-in review). Now it is resolved by looking at which copy works:
    //   * the current copy runs → the backup is stale: remove it;
    //   * the current copy does not run → the backup is the good one: put
    //     it back.
    // Either way the update then carries on from a working copy.
    //
    // Every version reading in this route has VERSION_PROBE_LIMIT to
    // answer, and a copy that does not answer in time counts as not
    // running. install_tool_for sends this route here unwrapped, so its
    // own limit does not cover it, and with none a copy that hung when
    // asked hung the update for ever — holding MP4Box's one-install-at-a-
    // time claim (claim_tool_install) until the app was restarted.
    if backup.exists() {
        let current_runs = copy_in_folder_runs(&tool_dir, "mp4box").await;
        if current_runs {
            std::fs::remove_dir_all(&backup).map_err(|e| {
                format!(
                    "MP4Box was not updated: an old copy set aside by an earlier update, at {}, \
                     could not be removed ({e}). Nothing was changed.",
                    backup.display()
                )
            })?;
        } else {
            std::fs::remove_dir_all(&tool_dir).ok();
            std::fs::rename(&backup, &tool_dir).map_err(|e| {
                format!(
                    "MP4Box was not updated: the working copy set aside by an earlier update is \
                     at {}, and could not be put back ({e}).",
                    backup.display()
                )
            })?;
        }
    }
    std::fs::rename(&tool_dir, &backup).map_err(|e| {
        format!("MP4Box was not updated: could not set the current copy aside first ({e}). Nothing was changed.")
    })?;

    let outcome = match install_mp4box_from_pinned_gpac(app).await {
        // A copy that does not answer in time lands in the `Err` arm:
        // "could not be run", never a version.
        Ok(_) => match read_version_in_time(&tool_dir, "mp4box").await {
            Ok(Some(v)) if crate::services::update_checker::is_a_real_version_reading(&v) => Ok(v),
            Ok(Some(printed)) => Err(format!(
                "the new copy does not run on this computer (it printed: {})",
                crate::utils::text::truncate_str(printed.trim(), 160)
            )),
            Ok(None) => Err("the installer finished but left no MP4Box behind".to_string()),
            Err(e) => Err(format!("the new copy could not be run ({e})")),
        },
        Err(e) => Err(e),
    };

    match outcome {
        Ok(version) => {
            std::fs::remove_dir_all(&backup).ok();
            Ok(version)
        }
        Err(why) => {
            std::fs::remove_dir_all(&tool_dir).ok();
            match std::fs::rename(&backup, &tool_dir) {
                Ok(()) => Err(update_refused_message("mp4box", &why)),
                Err(e) => Err(format!(
                    "MP4Box was not updated ({why}), and MeedyaDL could not put the previous copy \
                     back ({e}). Reinstall MP4Box from Settings > Tools."
                )),
            }
        }
    }
}

/// GPAC's own pinned installer for this platform, and nothing else — no
/// Homebrew, no apt. Used only to update a copy that came from it.
async fn install_mp4box_from_pinned_gpac(app: &AppHandle) -> Result<String, String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", _) => install_mp4box_windows(app).await,
        ("macos", _) => install_mp4box_from_pkg(app).await,
        // Only x86_64 Linux has a GPAC .deb; install_mp4box_linux reaches it
        // there. On ARM it would go to apt, which this must not do.
        ("linux", "x86_64") => install_mp4box_linux(app).await,
        (os, arch) => Err(format!(
            "GPAC publishes no installer for {os} on {arch}, so this copy cannot be updated from it"
        )),
    }
}

/// Installs MP4Box from the MeedyaSuite mirror.
///
/// Downloads into a separate staging folder and only swaps it in once the
/// whole download has worked — the same stage-and-swap the other tools use
/// (see promote_staged_install). This route used to delete the current
/// copy BEFORE downloading, so a failed download left no MP4Box at all;
/// that mattered more once an update of a mirror copy started coming
/// straight here.
///
/// `earlier_error` is why the mirror is being used, for the message if the
/// mirror fails too.
async fn install_mp4box_from_mirror(
    app: &AppHandle,
    earlier_error: &str,
) -> Result<String, String> {
    let tool_dir = get_tool_dir(app, "mp4box");
    let staging = tool_dir.with_file_name("mp4box.staging");
    std::fs::remove_dir_all(&staging).ok();
    std::fs::create_dir_all(&staging)
        .map_err(|e| format!("Failed to create staging directory: {e}"))?;

    let result = async {
        let mirror = get_mirror_download_url("mp4box").await.map_err(|e| {
                format!("All sources failed for MP4Box.\n  Platform: {earlier_error}\n  Mirror: {e}")
            })?;

        log::info!("Downloading MP4Box from mirror: {}", mirror.url);
        archive::download_and_extract_verified(
            &mirror.url,
            &staging,
            mirror.format,
            &mirror.sha256,
        )
        .await
        .map_err(|e| {
            format!(
                "All sources failed for MP4Box.\n  Platform: {earlier_error}\n  Mirror download: {e}"
            )
        })?;

        // Put the binary where the tool folder expects it, INSIDE staging,
        // before anything is swapped.
        let binary_name = get_tool_binary_path(app, "mp4box")
            .file_name()
            .map(std::ffi::OsStr::to_os_string)
            .ok_or("MP4Box's binary path has no file name")?;
        let staged_binary = staging.join(&binary_name);
        if !staged_binary.exists() {
            let found = find_binary_recursive(&staging, "mp4box").ok_or_else(|| {
                format!(
                    "All sources failed for MP4Box.\n  Platform: {earlier_error}\n  Mirror: binary not found in archive"
                )
            })?;
            std::fs::copy(&found, &staged_binary)
                .map_err(|e| format!("Failed to copy MP4Box binary: {e}"))?;
        }
        archive::set_executable(&staged_binary)?;

        // Run it BEFORE swapping it in. Extracting and marking a file as
        // runnable proves nothing: an archive built for the wrong kind of
        // computer passes both, and used to replace a working copy, after
        // which the failed version check was reported as "installed" — a
        // success message for a broken install (Codex, batch-5 review
        // round 2). A staged copy that does not report a real version is
        // refused, and the current copy is left where it is.
        //
        // Within VERSION_PROBE_LIMIT: a copy that does not answer in time
        // is "could not be run", never a version. An update of a mirror
        // copy comes straight here, outside install_tool_for's own limit,
        // and with none a copy that hung when asked hung the update for
        // ever, holding MP4Box's one-install-at-a-time claim until the app
        // was restarted.
        let reading = get_tool_version_in_time(&staged_binary, "mp4box").await;
        let version = match reading {
            Ok(v) if crate::services::update_checker::is_a_real_version_reading(&v) => v,
            Ok(printed) => {
                return Err(format!(
                    "The MP4Box downloaded from the mirror does not run on this computer (it \
                     printed: {}), so it has not been installed.",
                    crate::utils::text::truncate_str(printed.trim(), 160)
                ));
            }
            Err(e) => {
                return Err(format!(
                    "The MP4Box downloaded from the mirror could not be run ({e}), so it has not \
                     been installed."
                ));
            }
        };

        std::fs::write(staging.join(".source"), "managed").ok();
        write_mp4box_origin(&staging, Mp4boxOrigin::Mirror);
        Ok::<String, String>(version)
    }
    .await;

    let version = match result {
        Ok(version) => version,
        Err(e) => {
            std::fs::remove_dir_all(&staging).ok();
            return Err(e);
        }
    };
    // Not kept here: this route has already checked the staged copy runs,
    // above, before swapping it in.
    promote_staged_install(&staging, &tool_dir, None)?;

    // The version the staged copy reported moments ago, above. It used to
    // be asked again here, after the swap, with no time limit — a second
    // chance to hang, for an answer already in hand.
    log::info!("MP4Box {version} installed from mirror");
    Ok(version)
}

/// Searches recursively for a tool's binary within a directory.
///
/// Archives sometimes contain nested directories (e.g., ffmpeg-master-latest-linux64-gpl/bin/ffmpeg).
/// This function walks the directory tree to find the binary regardless of nesting.
///
/// # Arguments
/// * `dir` - The directory to search in
/// * `tool_id` - The tool identifier (used to determine the binary name)
fn find_binary_recursive(dir: &std::path::Path, tool_id: &str) -> Option<PathBuf> {
    let exe_ext = if cfg!(target_os = "windows") {
        ".exe"
    } else {
        ""
    };

    // Build the list of possible binary filenames to search for.
    // Some tools may have different casing in their release archives compared
    // to what we expect, so we check multiple variants.
    let search_names: Vec<String> = match tool_id {
        "ffmpeg" => vec![format!("ffmpeg{}", exe_ext)],
        "mp4decrypt" => vec![format!("mp4decrypt{}", exe_ext)],
        // N_m3u8DL-RE: check both the expected case and lowercase variant
        "nm3u8dlre" => vec![
            format!("N_m3u8DL-RE{}", exe_ext),
            format!("n_m3u8dl-re{}", exe_ext),
        ],
        // MP4Box: check both the expected case and lowercase variant
        "mp4box" => vec![format!("MP4Box{}", exe_ext), format!("mp4box{}", exe_ext)],
        // MediaInfo: check both expected case and uppercase variant
        "mediainfo" => vec![
            format!("mediainfo{}", exe_ext),
            format!("MediaInfo{}", exe_ext),
        ],
        _ => vec![format!("{}{}", tool_id, exe_ext)],
    };

    // Walk the directory tree depth-first looking for any matching binary.
    // This handles archives with arbitrary nesting (e.g., Bento4 SDK has
    // bin/ subdir). Migrated to walk_dir_find_first in v1.0.9 (#716/1)
    // which adds a max_depth bound — previously unbounded. depth=5 covers
    // every archive shape we've encountered (deepest known is BtbN's
    // ffmpeg-master-latest-linux64-gpl/bin/ffmpeg at depth 2) with
    // generous headroom; if a future archive nests deeper, raise this.
    crate::utils::fs_walk::walk_dir_find_first(dir, 5, |path| {
        if !path.is_file() {
            return None;
        }
        let name = path.file_name().and_then(|n| n.to_str())?;
        if search_names.iter().any(|s| s == name) {
            Some(path.to_path_buf())
        } else {
            None
        }
    })
}

/// The staging folder for a companion download: beside the live tool
/// folder, so moving the result in is a rename on the same drive.
fn companion_staging_dir(tool_dir: &std::path::Path, base_name: &str) -> PathBuf {
    let name = tool_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "tool".to_string());
    tool_dir.with_file_name(format!("{name}.companion-{base_name}.staging"))
}

/// Moves a checked companion program out of its staging folder into the live
/// tool folder as `dest`: copied to a temporary name beside `dest` and renamed
/// into place, so `dest` is either absent or complete. An existing `dest` is
/// never replaced (the caller skips that case).
fn move_staged_companion(
    staging: &std::path::Path,
    binary_name: &str,
    dest: &std::path::Path,
) -> Result<(), String> {
    if dest.exists() {
        return Err("a copy is already in place".to_string());
    }
    let found = find_file_recursive(staging, binary_name)
        .ok_or_else(|| "the program was not in the download".to_string())?;
    let tmp = dest.with_extension("moving");
    std::fs::copy(&found, &tmp).map_err(|e| format!("could not copy it in: {e}"))?;
    if let Err(e) = archive::set_executable(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("could not make it runnable: {e}"));
    }
    std::fs::rename(&tmp, dest).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("could not put it in place: {e}")
    })
}

/// Installs all companion FFmpeg binaries (ffprobe, ffplay) alongside ffmpeg.
///
/// The BtbN archives (Linux/Windows) bundle all three tools. On macOS the
/// FFmpeg comes from the MeedyaSuite mirror, which publishes ffprobe and
/// ffplay as separate downloads. This function:
/// 1. Searches the extracted archive for each companion (covers BtbN)
/// 2. If not found on a Mac, downloads it from the mirror, checked against
///    the mirror's published SHA-256 fingerprint
async fn install_companion_ffprobe(tool_dir: &std::path::Path) {
    for base_name in ["ffprobe", "ffplay"] {
        let binary_name = if cfg!(target_os = "windows") {
            format!("{base_name}.exe")
        } else {
            base_name.to_string()
        };
        let dest = tool_dir.join(&binary_name);

        // Already present (e.g., extracted at top level) — skip
        if dest.exists() {
            log::debug!("{base_name} already present at {}", dest.display());
            continue;
        }

        // Search the extracted archive tree (BtbN archives nest in bin/)
        if let Some(found) = find_file_recursive(tool_dir, &binary_name) {
            match std::fs::copy(&found, &dest) {
                Ok(_) => {
                    archive::set_executable(&dest).ok();
                    log::info!(
                        "Copied companion {base_name} from {} to {}",
                        found.display(),
                        dest.display()
                    );
                    continue;
                }
                Err(e) => log::warn!("Failed to copy {base_name} from archive: {e}"),
            }
        }

        // Not in the archive — on a Mac, get it from the mirror.
        //
        // Unpacked into a staging folder BESIDE the live tool folder first
        // and moved in only once it has been checked (its fingerprint, then
        // that it starts), like the main tools (#1547, #1225): a failed
        // download or a bad archive never leaves half a copy in the folder
        // the app runs from.
        if cfg!(target_os = "macos") {
            log::info!(
                "{base_name} not in ffmpeg archive — downloading separately from the mirror"
            );
            let staging = companion_staging_dir(tool_dir, base_name);
            let _ = std::fs::remove_dir_all(&staging);
            let result = match std::fs::create_dir_all(&staging) {
                Err(e) => Err(format!("could not make a staging folder: {e}")),
                Ok(()) => match get_mirror_download_url(base_name).await {
                    Ok(dl) => {
                        archive::download_and_extract_verified(
                            &dl.url, &staging, dl.format, &dl.sha256,
                        )
                        .await
                    }
                    Err(e) => Err(e),
                },
            };
            let result = match result {
                Ok(()) => {
                    // The staged copy must start before it is moved in.
                    match find_file_recursive(&staging, &binary_name) {
                        Some(staged) => {
                            archive::set_executable(&staged).ok();
                            match get_tool_version(&staged, "ffprobe").await {
                                Ok(_) => move_staged_companion(&staging, &binary_name, &dest),
                                Err(e) => Err(format!("the downloaded copy did not start: {e}")),
                            }
                        }
                        None => Err("the download succeeded but the program was not in it".into()),
                    }
                }
                Err(e) => Err(e),
            };
            let _ = std::fs::remove_dir_all(&staging);
            match result {
                Ok(()) => log::info!("Downloaded companion {base_name} to {}", dest.display()),
                Err(e) => log::warn!("Failed to install companion {base_name}: {e}"),
            }
        } else {
            log::warn!("{base_name} not found in ffmpeg archive");
        }
    }
}

// NOTE: the former `copy_companion_ffprobe_from_dir` was removed with #1081's
// switch from copying system ffmpeg to referencing it in place. For an in-place
// system ffmpeg, `metadata_tag_service::get_ffprobe_path` derives the `ffprobe`
// sibling in the same dir (e.g. /opt/homebrew/bin/ffprobe) for free; downloaded
// (managed) ffmpeg still fetches ffprobe via `install_companion_ffprobe`.

/// Searches a directory tree for a file by exact name (case-sensitive).
///
/// Unlike `find_binary_recursive`, this searches for any filename rather than
/// tool-specific names. Used to find companion binaries like ffprobe.
///
/// Migrated to `walk_dir_find_first` in v1.0.9 (#716/1) — previously
/// unbounded recursion. depth=5 matches `find_binary_recursive`; same
/// archive-shape rationale applies.
fn find_file_recursive(dir: &std::path::Path, filename: &str) -> Option<PathBuf> {
    crate::utils::fs_walk::walk_dir_find_first(dir, 5, |path| {
        if !path.is_file() {
            return None;
        }
        if path.file_name().and_then(|n| n.to_str()) == Some(filename) {
            Some(path.to_path_buf())
        } else {
            None
        }
    })
}

/// Attempts to get the version of an installed tool binary.
///
/// Runs the binary with common version flags (--version, -version) and
/// parses the first line of output.
///
/// # Arguments
/// * `binary_path` - Path to the tool binary
/// * `tool_id` - The tool identifier (for tool-specific parsing)
pub async fn get_tool_version(binary_path: &PathBuf, tool_id: &str) -> Result<String, String> {
    // Different tools use different version flags:
    // - FFmpeg and MP4Box use single-dash "-version" (non-standard but that's how they work)
    // - mp4decrypt has no version flag — running it with no args prints usage to stderr
    // - Most other tools use double-dash "--version" (GNU convention)
    let version_flag = match tool_id {
        // ffprobe is FFmpeg's companion (see ffprobe_beside_ffmpeg_in) and
        // takes the same flag.
        "ffmpeg" | "ffprobe" | "mp4box" => "-version",
        "mp4decrypt" => "", // No version flag — run with no args, parse stderr
        _ => "--version",
    };

    // Run the binary with the version flag and capture output.
    //
    // `kill_on_drop`: when a caller stops waiting by giving up on this
    // reading — as the install steps do once VERSION_PROBE_LIMIT has passed
    // (get_tool_version_within) — the programme is stopped too. Without it
    // a programme that hung when asked kept running after everyone had
    // stopped waiting for it, for as long as the app was open; on Windows a
    // running programme cannot be deleted or moved, so putting a working
    // copy back over a new copy that hung would then fail. A caller that
    // waits until the programme finishes sees no difference.
    //
    // What it does not cover: the Tools page's two-second status check
    // (commands/dependencies.rs) runs this reading as a separate task and
    // stops waiting for the TASK, which carries on; a programme that hangs
    // there still runs until it finishes, as before.
    let output = if version_flag.is_empty() {
        // mp4decrypt: run with no arguments, version info is in the error output
        tokio::process::Command::new(binary_path)
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| format!("Failed to run {tool_id}: {e}"))?
    } else {
        tokio::process::Command::new(binary_path)
            .arg(version_flag)
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| format!("Failed to run {tool_id} {version_flag}: {e}"))?
    };

    // Combine stdout and stderr (some tools output to stderr)
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = if stdout.trim().is_empty() {
        stderr.to_string()
    } else {
        format!("{stdout}\n{stderr}")
    };

    // Use the structured version parser which handles each tool's quirks
    // (mp4decrypt error output, MediaInfo multi-line, FFmpeg prefixes, etc.)
    if let Some(version) = extract_version_from_output(&combined, tool_id) {
        return Ok(version);
    }

    // Fallback: return the first non-empty line as-is
    let first_line = combined
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("unknown")
        .trim()
        .to_string();
    Ok(first_line)
}

/// Checks whether a tool is installed and returns its status.
///
/// Verifies that the tool's binary exists at the expected path. Does NOT
/// attempt to run the binary (which would be slow for batch checks).
///
/// # Arguments
/// * `app` - The Tauri app handle
/// * `tool_id` - The tool identifier
///
/// # Returns
/// `true` if the tool binary exists at the expected path
#[must_use]
pub fn is_tool_installed(app: &AppHandle, tool_id: &str) -> bool {
    get_tool_binary_path(app, tool_id).exists()
}

/// Tools registered in [`TOOLS`] whose feature does not exist yet, so they
/// are offered to nobody: not listed in Settings > Tools or the setup
/// wizard, not counted by "Install All", not installed, and not listed in
/// the version list.
///
/// rclone is here until direct-to-cloud upload lands (#859). Until October
/// 2026 it was listed for everyone as "Optional -- Direct-to-cloud upload"
/// with an Install button, and the wizard's "Install All (1 missing)" with
/// every required tool present was counting it -- inviting people to
/// install a tool nothing in the app uses. Remove an id from this list in
/// the same change that ships the feature behind it.
const NOT_OFFERED_YET: &[&str] = &["rclone"];

/// Returns the tools offered to people, with their metadata: every entry in
/// [`TOOLS`] except those in [`NOT_OFFERED_YET`].
///
/// Used by the setup wizard and dependency status UI to display the list of
/// tools with their installation requirements.
#[must_use]
pub fn get_offered_tools() -> Vec<&'static ToolInfo> {
    TOOLS
        .iter()
        .filter(|tool| !NOT_OFFERED_YET.contains(&tool.id))
        .collect()
}

/// Removes a tool's installation directory and all its contents.
///
/// Used when the user wants to reinstall a tool or when the installation
/// is detected as corrupt. Uses async filesystem operations to avoid
/// blocking the Tokio runtime.
/// Ref: <https://docs.rs/tokio/latest/tokio/fs/fn.remove_dir_all.html>
///
/// # Arguments
/// * `app` - The Tauri app handle
/// * `tool_id` - The tool identifier (e.g., "ffmpeg", "mp4decrypt")
///
/// # Errors
///
/// Returns `Err(String)` if the tool directory cannot be removed.
pub async fn uninstall_tool(app: &AppHandle, tool_id: &str) -> Result<(), String> {
    let tool_dir = get_tool_dir(app, tool_id);

    if tool_dir.exists() {
        log::info!(
            "Removing {} installation at {}",
            tool_id,
            tool_dir.display()
        );
        tokio::fs::remove_dir_all(&tool_dir)
            .await
            .map_err(|e| format!("Failed to remove {tool_id} directory: {e}"))?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    fn sample_assets() -> Vec<serde_json::Value> {
        serde_json::from_str(
            r#"[
              {"name":"a-linux64.tar.xz","browser_download_url":"https://x/a","digest":"sha256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},
              {"name":"b-win64.zip","browser_download_url":"https://x/b","digest":null},
              {"name":"c.zip","browser_download_url":"https://x/c"},
              {"name":"d.zip","browser_download_url":"https://x/d","digest":"md5:abc"}
            ]"#,
        )
        .unwrap()
    }

    #[test]
    fn github_digest_is_parsed_lowercase_and_null_is_none() {
        let a = sample_assets();
        assert_eq!(parse_github_digest(&a[0]), Some("a".repeat(64)));
        assert_eq!(parse_github_digest(&a[1]), None);
        assert_eq!(parse_github_digest(&a[2]), None);
        assert_eq!(parse_github_digest(&a[3]), None);
    }

    #[test]
    fn pick_asset_exact_and_contains() {
        let a = sample_assets();
        let hit = pick_asset(&a, AssetMatch::Exact("a-linux64.tar.xz"), "t").unwrap();
        assert_eq!(hit.url, "https://x/a");
        assert!(hit.sha256.is_some());
        assert!(pick_asset(&a, AssetMatch::Exact("linux64"), "t").is_err());
        let hit = pick_asset(&a, AssetMatch::Contains("win64"), "t").unwrap();
        assert_eq!(hit.sha256, None);
    }

    #[test]
    fn missing_fingerprint_is_refused_and_pin_must_agree() {
        assert!(combine_fingerprints(None, None, "x").is_err());
        let h = "a".repeat(64);
        assert_eq!(combine_fingerprints(Some(&h), None, "x").unwrap(), h);
        assert_eq!(
            combine_fingerprints(None, Some(&h.to_uppercase()), "x").unwrap(),
            h
        );
        assert!(combine_fingerprints(Some(&h), Some(&"b".repeat(64)), "x").is_err());
        assert!(combine_fingerprints(Some(&h), Some("zz"), "x").is_err());
    }

    use super::*;

    #[test]
    fn a_package_update_that_did_not_happen_asks_for_nothing() {
        let line = update_not_made_line("ffmpeg", "apt").to_lowercase();
        assert!(!line.contains("run") && !line.contains("sudo"), "{line}");
    }

    /// rclone is not offered to anyone until direct-to-cloud upload exists
    /// (#859), while all five tools a download needs still are.
    #[test]
    fn rclone_is_not_offered_until_cloud_upload_exists() {
        let offered: Vec<&str> = get_offered_tools().iter().map(|t| t.id).collect();
        assert!(!offered.contains(&"rclone"), "rclone offered: {offered:?}");
        for id in ["ffmpeg", "mp4decrypt", "nm3u8dlre", "mp4box", "mediainfo"] {
            assert!(offered.contains(&id), "{id} missing from {offered:?}");
        }
        // Still registered, so cloud upload can offer it the day it lands.
        assert!(TOOLS.iter().any(|t| t.id == "rclone"));
    }
    use tempfile::TempDir;

    /// Every probed system dir must be absolute (a relative CWD can never inject
    /// a candidate), Homebrew's dir present on macOS, and Windows probes nothing
    /// (it relies on PATH shims via `where`).
    #[test]
    fn system_tool_search_dirs_are_absolute_and_platform_correct() {
        let dirs = system_tool_search_dirs();
        assert!(dirs.iter().all(|d| d.is_absolute()));
        #[cfg(target_os = "macos")]
        {
            assert!(dirs.contains(&PathBuf::from("/opt/homebrew/bin")));
            assert!(dirs.contains(&PathBuf::from("/opt/local/bin")));
        }
        #[cfg(target_os = "linux")]
        {
            assert!(dirs.contains(&PathBuf::from("/usr/local/bin")));
            assert!(dirs.contains(&PathBuf::from("/snap/bin")));
            assert!(dirs.contains(&PathBuf::from("/home/linuxbrew/.linuxbrew/bin")));
        }
        #[cfg(target_os = "windows")]
        assert!(dirs.is_empty());
    }

    /// Defence-in-depth: a world-writable candidate (something an unprivileged
    /// process could have planted) is untrusted; a normal 0755 binary is trusted.
    #[cfg(unix)]
    #[test]
    fn world_writable_binary_is_untrusted() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let safe = dir.path().join("safe");
        let evil = dir.path().join("evil");
        std::fs::write(&safe, b"x").unwrap();
        std::fs::write(&evil, b"x").unwrap();
        std::fs::set_permissions(&safe, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&evil, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(is_trusted_binary(&safe));
        assert!(!is_trusted_binary(&evil));
    }

    // NOTE: the Homebrew formula-list parser (`homebrew_formulae`) moved to
    // `services::package_manager` (the Homebrew arm of the package-manager
    // abstraction); its parsing test now lives in `package_manager::tests`.

    #[test]
    fn external_tool_pointer_requires_an_existing_absolute_path() {
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("ffmpeg");
        std::fs::create_dir_all(&tool_dir).unwrap();
        let binary = base.path().join("system-ffmpeg");
        std::fs::write(&binary, b"fixture").unwrap();

        std::fs::write(
            tool_dir.join(".external-path"),
            binary.to_string_lossy().as_bytes(),
        )
        .unwrap();
        assert_eq!(read_external_tool_path(&tool_dir), Some(binary));

        std::fs::write(tool_dir.join(".external-path"), "relative/ffmpeg").unwrap();
        assert_eq!(read_external_tool_path(&tool_dir), None);
    }

    /// Promoting over an EXISTING install replaces its contents entirely —
    /// this is the #996 regression scenario (reinstall must not leave the
    /// old binary lying around next to / mixed with the new one). Also
    /// asserts staging is consumed and no `.old` backup dir is left behind
    /// on the happy path.
    #[test]
    fn promote_staged_install_replaces_existing_tool_dir() {
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("ffmpeg");
        let staging = base.path().join("ffmpeg.staging");

        std::fs::create_dir_all(&tool_dir).unwrap();
        std::fs::write(tool_dir.join("old.txt"), b"old binary").unwrap();

        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("new.txt"), b"new binary").unwrap();

        promote_staged_install(&staging, &tool_dir, None).unwrap();

        // New content is in place, old content is gone.
        assert!(tool_dir.join("new.txt").exists());
        assert!(!tool_dir.join("old.txt").exists());

        // Staging is consumed.
        assert!(!staging.exists());

        // No leftover backup dir.
        let backup = base.path().join("ffmpeg.old");
        assert!(!backup.exists());
    }

    /// Promoting to a FRESH path (tool_dir doesn't exist yet) — the
    /// first-ever install case. Staging contents become tool_dir directly.
    #[test]
    fn promote_staged_install_to_fresh_path() {
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("mp4decrypt");
        let staging = base.path().join("mp4decrypt.staging");

        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("mp4decrypt"), b"binary contents").unwrap();

        assert!(!tool_dir.exists());

        promote_staged_install(&staging, &tool_dir, None).unwrap();

        assert!(tool_dir.join("mp4decrypt").exists());
        assert_eq!(
            std::fs::read(tool_dir.join("mp4decrypt")).unwrap(),
            b"binary contents"
        );
    }

    /// The staging directory is always consumed (renamed away) after a
    /// successful promote, regardless of whether tool_dir pre-existed.
    #[test]
    fn promote_staged_install_consumes_staging_dir() {
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("mp4box");
        let staging = base.path().join("mp4box.staging");

        std::fs::create_dir_all(&tool_dir).unwrap();
        std::fs::write(tool_dir.join("existing.txt"), b"v1").unwrap();
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("existing.txt"), b"v2").unwrap();

        assert!(staging.exists());

        promote_staged_install(&staging, &tool_dir, None).unwrap();

        assert!(!staging.exists());
        assert_eq!(std::fs::read(tool_dir.join("existing.txt")).unwrap(), b"v2");
    }

    // ---- Keeping a working copy while a new one goes in (#1225) ----

    /// Only one install of a tool at a time; a second is refused, not
    /// queued; a different tool is not held up; and the claim is let go
    /// when it is dropped, however the install ended. A made-up tool name
    /// is used so no other test's claim can collide with this one.
    #[test]
    fn only_one_install_of_a_tool_at_a_time() {
        let first = claim_tool_install("test-only-tool-a").expect("first claim");
        assert!(
            claim_tool_install("test-only-tool-a").is_none(),
            "a second install of the same tool must be refused"
        );
        let other = claim_tool_install("test-only-tool-b");
        assert!(other.is_some(), "a different tool must not be held up");
        drop(first);
        assert!(
            claim_tool_install("test-only-tool-a").is_some(),
            "the claim must be let go once the first install ends"
        );
    }

    /// Every combination of the keep-or-restore decision. The row that IS
    /// issue #1225: a working copy was set aside, the install reported
    /// success, and the new copy does not run — that must put the old copy
    /// back, not keep the new one.
    #[test]
    fn after_install_keeps_only_a_new_copy_that_runs() {
        use AfterInstall::{KeepNew, KeepNewUnverified, NothingToUndo, PutOldBack};
        // A working copy was set aside.
        assert_eq!(after_install(true, true, true), KeepNew);
        assert_eq!(after_install(true, true, false), PutOldBack);
        assert_eq!(after_install(true, false, false), PutOldBack);
        assert_eq!(after_install(true, false, true), PutOldBack);
        // Nothing was set aside: a first install, or the old copy did not
        // run either. Behaves as before #1225.
        assert_eq!(after_install(false, true, true), KeepNew);
        assert_eq!(after_install(false, true, false), KeepNewUnverified);
        assert_eq!(after_install(false, false, false), NothingToUndo);
        assert_eq!(after_install(false, false, true), NothingToUndo);
    }

    /// "It printed something" is not "it runs": a loader error comes back
    /// from the version reader as a success, and must not count.
    #[test]
    fn a_new_copy_runs_only_if_it_reports_a_real_version() {
        assert_eq!(
            new_copy_reading_verdict("FFmpeg", Ok(Some("6.1.2".to_string()))),
            Ok("6.1.2".to_string())
        );
        // How the reader reports a BtbN FFmpeg build with no number.
        assert_eq!(
            new_copy_reading_verdict("FFmpeg", Ok(Some("nightly".to_string()))),
            Ok("nightly".to_string())
        );
        let printed = new_copy_reading_verdict(
            "FFmpeg",
            Ok(Some("dyld: Library not loaded: libx264.dylib".to_string())),
        )
        .unwrap_err();
        assert!(printed.contains("dyld: Library not loaded"), "{printed}");
        let missing = new_copy_reading_verdict("FFmpeg", Ok(None)).unwrap_err();
        assert!(missing.contains("FFmpeg"), "{missing}");
        let failed =
            new_copy_reading_verdict("FFmpeg", Err("Bad CPU type in executable".to_string()))
                .unwrap_err();
        assert!(failed.contains("Bad CPU type"), "{failed}");
    }

    fn write_file(path: &Path, contents: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    fn read_file(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn setting_a_working_copy_aside_moves_it_and_never_deletes_it() {
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("ffmpeg");
        let backup = working_copy_backup_dir(&tool_dir);
        assert_eq!(backup, base.path().join("ffmpeg.update-backup"));
        write_file(&tool_dir.join("ffmpeg"), "old binary");
        write_file(&tool_dir.join("bin/ffprobe"), "old ffprobe");

        set_working_copy_aside(&tool_dir, &backup).unwrap();
        assert!(!tool_dir.exists());
        assert_eq!(read_file(&backup.join("ffmpeg")), "old binary");
        assert_eq!(read_file(&backup.join("bin/ffprobe")), "old ffprobe");

        // Nothing left to move is not an error, and touches nothing.
        set_working_copy_aside(&tool_dir, &backup).unwrap();
        assert_eq!(read_file(&backup.join("ffmpeg")), "old binary");
    }

    /// A folder already at the backup place may be the only working copy,
    /// so moving onto it is refused and both are left exactly as they were.
    #[test]
    fn a_working_copy_is_never_moved_onto_an_existing_backup() {
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("mediainfo");
        let backup = working_copy_backup_dir(&tool_dir);
        write_file(&tool_dir.join("mediainfo"), "current");
        write_file(&backup.join("mediainfo"), "earlier");

        assert!(set_working_copy_aside(&tool_dir, &backup).is_err());
        assert_eq!(read_file(&tool_dir.join("mediainfo")), "current");
        assert_eq!(read_file(&backup.join("mediainfo")), "earlier");
    }

    /// Putting the working copy back leaves the folder exactly as it was —
    /// its records too — and none of the new copy behind.
    #[test]
    fn putting_a_working_copy_back_restores_it_exactly() {
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("ffmpeg");
        let backup = working_copy_backup_dir(&tool_dir);
        write_file(&backup.join("ffmpeg"), "old binary");
        write_file(&backup.join(".source"), "managed");
        write_file(
            &backup.join(".ffmpeg-build-info.json"),
            "{\"source\":\"btbn\"}",
        );
        write_file(&tool_dir.join("ffmpeg"), "new binary");
        write_file(&tool_dir.join("new-only.txt"), "new");

        put_working_copy_back(&tool_dir, &backup).unwrap();
        assert!(!backup.exists());
        assert_eq!(read_file(&tool_dir.join("ffmpeg")), "old binary");
        assert_eq!(read_file(&tool_dir.join(".source")), "managed");
        assert_eq!(
            read_file(&tool_dir.join(".ffmpeg-build-info.json")),
            "{\"source\":\"btbn\"}"
        );
        assert!(!tool_dir.join("new-only.txt").exists());
    }

    /// A tool adopted from the system is a folder holding only a pointer to
    /// the real programme. Setting it aside and putting it back must bring
    /// the same pointer back, so the tool resolves to the same programme.
    #[test]
    fn a_system_tool_pointer_survives_being_set_aside_and_put_back() {
        let base = TempDir::new().unwrap();
        let system_binary = base.path().join("system/ffmpeg");
        write_file(&system_binary, "system ffmpeg");
        let other_binary = base.path().join("other/ffmpeg");
        write_file(&other_binary, "another ffmpeg");
        let tool_dir = base.path().join("tools/ffmpeg");
        let backup = working_copy_backup_dir(&tool_dir);
        write_file(
            &tool_dir.join(".external-path"),
            &system_binary.to_string_lossy(),
        );
        write_file(&tool_dir.join(".source"), "homebrew:ffmpeg");

        set_working_copy_aside(&tool_dir, &backup).unwrap();
        // What an adoption of a different copy would leave in place.
        write_file(
            &tool_dir.join(".external-path"),
            &other_binary.to_string_lossy(),
        );
        assert_eq!(tool_binary_path_in(&tool_dir, "ffmpeg"), other_binary);

        put_working_copy_back(&tool_dir, &backup).unwrap();
        assert_eq!(tool_binary_path_in(&tool_dir, "ffmpeg"), system_binary);
        assert_eq!(read_file(&tool_dir.join(".source")), "homebrew:ffmpeg");
    }

    /// A copy an earlier install left set aside: whichever copy runs wins.
    #[test]
    fn a_leftover_backup_is_settled_in_favour_of_the_copy_that_runs() {
        // The copy in place runs: the leftover is stale and is removed.
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("nm3u8dlre");
        let backup = working_copy_backup_dir(&tool_dir);
        write_file(&tool_dir.join("N_m3u8DL-RE"), "current");
        write_file(&backup.join("N_m3u8DL-RE"), "leftover");
        resolve_leftover_working_copy(&tool_dir, &backup, true).unwrap();
        assert!(!backup.exists());
        assert_eq!(read_file(&tool_dir.join("N_m3u8DL-RE")), "current");

        // The copy in place does not run: the leftover goes back.
        write_file(&backup.join("N_m3u8DL-RE"), "leftover");
        resolve_leftover_working_copy(&tool_dir, &backup, false).unwrap();
        assert!(!backup.exists());
        assert_eq!(read_file(&tool_dir.join("N_m3u8DL-RE")), "leftover");

        // No copy in place at all (the app closed mid-swap): it goes back.
        std::fs::remove_dir_all(&tool_dir).unwrap();
        write_file(&backup.join("N_m3u8DL-RE"), "leftover");
        resolve_leftover_working_copy(&tool_dir, &backup, false).unwrap();
        assert_eq!(read_file(&tool_dir.join("N_m3u8DL-RE")), "leftover");
    }

    /// When asked to keep the old copy, the swap sets it aside and leaves
    /// it there for the caller, rather than deleting it as `.old`.
    #[test]
    fn promoting_while_keeping_the_old_copy_leaves_it_set_aside() {
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("ffmpeg");
        let staging = base.path().join("ffmpeg.staging");
        let backup = working_copy_backup_dir(&tool_dir);
        write_file(&tool_dir.join("ffmpeg"), "old binary");
        write_file(&staging.join("ffmpeg"), "new binary");

        promote_staged_install(&staging, &tool_dir, Some(&backup)).unwrap();
        assert_eq!(read_file(&tool_dir.join("ffmpeg")), "new binary");
        assert_eq!(read_file(&backup.join("ffmpeg")), "old binary");
        assert!(!staging.exists());
        assert!(!base.path().join("ffmpeg.old").exists());
    }

    /// If the old copy cannot be set aside, nothing is swapped and nothing
    /// is lost: the copy in place and the folder in the way both stay.
    #[test]
    fn promoting_refuses_rather_than_overwrite_a_backup() {
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("mp4decrypt");
        let staging = base.path().join("mp4decrypt.staging");
        let backup = working_copy_backup_dir(&tool_dir);
        write_file(&tool_dir.join("mp4decrypt"), "current");
        write_file(&backup.join("mp4decrypt"), "earlier");
        write_file(&staging.join("mp4decrypt"), "new");

        let message = promote_staged_install(&staging, &tool_dir, Some(&backup)).unwrap_err();
        assert!(message.contains("nothing was changed"), "{message}");
        assert!(
            message.starts_with("mp4decrypt was not replaced"),
            "{message}"
        );
        assert_eq!(read_file(&tool_dir.join("mp4decrypt")), "current");
        assert_eq!(read_file(&backup.join("mp4decrypt")), "earlier");
        assert!(!staging.exists());
    }

    /// Writes a tiny shell script that prints `output`, standing in for a
    /// tool's programme, so the keep-or-restore steps can be run for real.
    ///
    /// macOS only. On Linux, running a script moments after writing it can
    /// fail with "Text file busy" when another test happens to start a
    /// programme at the same instant (a known Rust test-suite flake), and a
    /// flaky test here would be worse than none. The decisions themselves
    /// are tested on every platform above; these tests add the evidence
    /// that the pieces work together.
    #[cfg(target_os = "macos")]
    fn write_fake_tool(dir: &Path, binary_name: &str, output: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(binary_name);
        write_file(&path, &format!("#!/bin/sh\necho '{output}'\n"));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Issue #1225 end to end: a working FFmpeg, a new copy that unpacks
    /// fine but prints a loader error instead of its version, and an
    /// install that (as every route does) reports success anyway. The new
    /// copy must go, and the working one come back, records and all.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_new_copy_that_will_not_start_is_replaced_by_the_working_one() {
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("ffmpeg");
        let staging = base.path().join("ffmpeg.staging");
        let backup = working_copy_backup_dir(&tool_dir);
        write_fake_tool(&tool_dir, "ffmpeg", "ffmpeg version 6.1.2 Copyright");
        write_file(&tool_dir.join(".source"), "managed");
        write_fake_tool(
            &staging,
            "ffmpeg",
            "dyld: Library not loaded: libx264.dylib",
        );

        assert!(prepare_to_keep_working_copy(&tool_dir, "ffmpeg")
            .await
            .unwrap());
        promote_staged_install(&staging, &tool_dir, Some(&backup)).unwrap();
        let result =
            finish_keeping_working_copy(&tool_dir, "ffmpeg", Ok("installed".to_string())).await;

        let message = result.unwrap_err();
        assert!(
            message.contains("would not start on this computer"),
            "{message}"
        );
        assert!(message.contains("dyld: Library not loaded"), "{message}");
        assert!(message.contains("has been kept"), "{message}");
        assert!(!backup.exists());
        assert_eq!(
            read_version_in(&tool_dir, "ffmpeg").await,
            Ok(Some("6.1.2".to_string()))
        );
        assert_eq!(read_file(&tool_dir.join(".source")), "managed");
    }

    /// The ordinary case: the new copy runs, so it stays and the set-aside
    /// copy is thrown away. The install's own answer is passed through.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_new_copy_that_runs_replaces_the_working_one() {
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("ffmpeg");
        let staging = base.path().join("ffmpeg.staging");
        let backup = working_copy_backup_dir(&tool_dir);
        write_fake_tool(&tool_dir, "ffmpeg", "ffmpeg version 6.1.2 Copyright");
        write_fake_tool(&staging, "ffmpeg", "ffmpeg version 7.1 Copyright");

        assert!(prepare_to_keep_working_copy(&tool_dir, "ffmpeg")
            .await
            .unwrap());
        promote_staged_install(&staging, &tool_dir, Some(&backup)).unwrap();
        let result = finish_keeping_working_copy(&tool_dir, "ffmpeg", Ok("7.1".to_string())).await;

        assert_eq!(result, Ok("7.1".to_string()));
        assert!(!backup.exists());
        assert_eq!(
            read_version_in(&tool_dir, "ffmpeg").await,
            Ok(Some("7.1".to_string()))
        );
    }

    /// An install that fails AFTER the swap (here: no programme found in
    /// the unpacked files) must put the working copy back too, not leave
    /// the half-installed folder in its place.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_failed_install_after_the_swap_puts_the_working_copy_back() {
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("mediainfo");
        let staging = base.path().join("mediainfo.staging");
        let backup = working_copy_backup_dir(&tool_dir);
        write_fake_tool(&tool_dir, "mediainfo", "MediaInfoLib - v26.01");
        write_file(
            &staging.join("readme.txt"),
            "an archive with no programme in it",
        );

        assert!(prepare_to_keep_working_copy(&tool_dir, "mediainfo")
            .await
            .unwrap());
        promote_staged_install(&staging, &tool_dir, Some(&backup)).unwrap();
        let result = finish_keeping_working_copy(
            &tool_dir,
            "mediainfo",
            Err(
                "Installation succeeded but mediainfo binary not found in extracted archive."
                    .to_string(),
            ),
        )
        .await;

        let message = result.unwrap_err();
        assert!(message.contains("binary not found"), "{message}");
        assert!(message.contains("has been kept"), "{message}");
        assert!(!backup.exists());
        assert!(!tool_dir.join("readme.txt").exists());
        assert_eq!(
            read_version_in(&tool_dir, "mediainfo").await,
            Ok(Some("26.01".to_string()))
        );
    }

    /// A first install has no working copy to protect, so it behaves as it
    /// always did: a new copy that does not report a version is kept (and
    /// logged), rather than leaving nothing at all.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_first_install_that_does_not_report_a_version_is_kept_as_before() {
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("ffmpeg");
        let staging = base.path().join("ffmpeg.staging");
        write_fake_tool(&staging, "ffmpeg", "something unexpected");

        assert!(!prepare_to_keep_working_copy(&tool_dir, "ffmpeg")
            .await
            .unwrap());
        promote_staged_install(&staging, &tool_dir, None).unwrap();
        let result = finish_keeping_working_copy(
            &tool_dir,
            "ffmpeg",
            Ok("something unexpected".to_string()),
        )
        .await;

        assert_eq!(result, Ok("something unexpected".to_string()));
        assert!(tool_dir.join("ffmpeg").exists());
    }

    /// A copy left set aside by an install that never finished, with a
    /// broken copy in its place: the next install puts it back first, and
    /// then protects it like any other working copy.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_leftover_working_copy_is_put_back_before_the_next_install() {
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("ffmpeg");
        let backup = working_copy_backup_dir(&tool_dir);
        write_fake_tool(&tool_dir, "ffmpeg", "dyld: Library not loaded");
        write_fake_tool(&backup, "ffmpeg", "ffmpeg version 6.1.2 Copyright");

        assert!(prepare_to_keep_working_copy(&tool_dir, "ffmpeg")
            .await
            .unwrap());
        assert!(!backup.exists());
        assert_eq!(
            read_version_in(&tool_dir, "ffmpeg").await,
            Ok(Some("6.1.2".to_string()))
        );
    }

    /// The name of FFmpeg's companion on this computer.
    fn ffprobe_name() -> &'static str {
        if cfg!(target_os = "windows") {
            "ffprobe.exe"
        } else {
            "ffprobe"
        }
    }

    /// ffprobe is looked for beside whichever ffmpeg the folder uses: in
    /// the folder for a downloaded copy, beside the system programme for an
    /// adopted one — the same rule the rest of the app runs it by.
    #[test]
    fn ffprobe_is_looked_for_beside_the_ffmpeg_the_folder_uses() {
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("tools/ffmpeg");
        std::fs::create_dir_all(&tool_dir).unwrap();
        assert_eq!(
            ffprobe_beside_ffmpeg_in(&tool_dir),
            tool_dir.join(ffprobe_name())
        );

        let system_ffmpeg = base.path().join("system/bin/ffmpeg");
        write_file(&system_ffmpeg, "system ffmpeg");
        write_file(
            &tool_dir.join(".external-path"),
            &system_ffmpeg.to_string_lossy(),
        );
        assert_eq!(
            ffprobe_beside_ffmpeg_in(&tool_dir),
            base.path().join("system/bin").join(ffprobe_name())
        );
    }

    /// ffprobe prints FFmpeg's banner with its own name, and is read by the
    /// same rule — a nightly build included, which the generic rule would
    /// have read as no version at all.
    #[test]
    fn ffprobe_versions_are_read_like_ffmpeg_ones() {
        assert_eq!(
            extract_version_from_output("ffprobe version 6.1.2 Copyright (c) 2007-2024", "ffprobe"),
            Some("6.1.2".to_string())
        );
        assert_eq!(
            extract_version_from_output("ffprobe version N-112479-gdeadbeef Copyright", "ffprobe"),
            Some("nightly".to_string())
        );
        // Unchanged for ffmpeg itself.
        assert_eq!(
            extract_version_from_output("ffmpeg version 7.1 Copyright", "ffmpeg"),
            Some("7.1".to_string())
        );
        // An ffprobe error is not a version.
        assert_eq!(
            extract_version_from_output("dyld: Library not loaded", "ffprobe"),
            None
        );
    }

    /// A new FFmpeg that runs but brings no working ffprobe must not
    /// replace a copy whose ffprobe works — whether the new ffprobe is
    /// missing or will not start. The old folder, ffprobe and all, comes
    /// back (independent check of #1225).
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_new_ffmpeg_without_a_working_ffprobe_does_not_replace_one_with_it() {
        // (what the new copy brings besides ffmpeg, what the message names)
        let cases: [(Option<&str>, &str); 2] = [
            (None, "no ffprobe programme was left in place"),
            (
                Some("dyld: Library not loaded: libavformat.dylib"),
                "dyld: Library not loaded",
            ),
        ];
        for (new_ffprobe, expected_reason) in cases {
            let base = TempDir::new().unwrap();
            let tool_dir = base.path().join("ffmpeg");
            let staging = base.path().join("ffmpeg.staging");
            let backup = working_copy_backup_dir(&tool_dir);
            write_fake_tool(&tool_dir, "ffmpeg", "ffmpeg version 6.1.2 Copyright");
            write_fake_tool(&tool_dir, "ffprobe", "ffprobe version 6.1.2 Copyright");
            write_fake_tool(&staging, "ffmpeg", "ffmpeg version 7.1 Copyright");
            if let Some(output) = new_ffprobe {
                write_fake_tool(&staging, "ffprobe", output);
            }

            assert!(prepare_to_keep_working_copy(&tool_dir, "ffmpeg")
                .await
                .unwrap());
            promote_staged_install(&staging, &tool_dir, Some(&backup)).unwrap();
            let result =
                finish_keeping_working_copy(&tool_dir, "ffmpeg", Ok("7.1".to_string())).await;

            let message = result.unwrap_err();
            assert!(
                message.contains("came without a working ffprobe"),
                "{message}"
            );
            assert!(message.contains(expected_reason), "{message}");
            assert!(message.contains("has been kept"), "{message}");
            assert!(!backup.exists());
            assert_eq!(
                read_version_in(&tool_dir, "ffmpeg").await,
                Ok(Some("6.1.2".to_string()))
            );
            assert_eq!(
                read_ffprobe_version_in_time(&tool_dir).await,
                Ok(Some("6.1.2".to_string()))
            );
        }
    }

    /// The ffprobe rule is no stricter than before when there is no working
    /// ffprobe to lose: an old copy without one, or a first install.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_new_ffmpeg_without_ffprobe_is_kept_when_there_was_none_to_lose() {
        // The old copy has a working ffmpeg but no ffprobe.
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("ffmpeg");
        let staging = base.path().join("ffmpeg.staging");
        let backup = working_copy_backup_dir(&tool_dir);
        write_fake_tool(&tool_dir, "ffmpeg", "ffmpeg version 6.1.2 Copyright");
        write_fake_tool(&staging, "ffmpeg", "ffmpeg version 7.1 Copyright");

        assert!(prepare_to_keep_working_copy(&tool_dir, "ffmpeg")
            .await
            .unwrap());
        promote_staged_install(&staging, &tool_dir, Some(&backup)).unwrap();
        let result = finish_keeping_working_copy(&tool_dir, "ffmpeg", Ok("7.1".to_string())).await;
        assert_eq!(result, Ok("7.1".to_string()));
        assert!(!backup.exists());

        // A first install: nothing set aside at all.
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("ffmpeg");
        let staging = base.path().join("ffmpeg.staging");
        write_fake_tool(&staging, "ffmpeg", "ffmpeg version 7.1 Copyright");

        assert!(!prepare_to_keep_working_copy(&tool_dir, "ffmpeg")
            .await
            .unwrap());
        promote_staged_install(&staging, &tool_dir, None).unwrap();
        let result = finish_keeping_working_copy(&tool_dir, "ffmpeg", Ok("7.1".to_string())).await;
        assert_eq!(result, Ok("7.1".to_string()));
    }

    /// An FFmpeg adopted from the system (Homebrew, say) has its ffprobe
    /// beside the system programme, not in MeedyaDL's folder. That is the
    /// ffprobe checked: a downloaded replacement without one is refused,
    /// and the pointer to the system copy comes back.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn an_adopted_ffmpeg_is_judged_by_the_ffprobe_beside_it() {
        let base = TempDir::new().unwrap();
        let system_bin = base.path().join("homebrew/bin");
        write_fake_tool(&system_bin, "ffmpeg", "ffmpeg version 6.1.2 Copyright");
        write_fake_tool(&system_bin, "ffprobe", "ffprobe version 6.1.2 Copyright");
        let tool_dir = base.path().join("tools/ffmpeg");
        let staging = base.path().join("tools/ffmpeg.staging");
        let backup = working_copy_backup_dir(&tool_dir);
        write_file(
            &tool_dir.join(".external-path"),
            &system_bin.join("ffmpeg").to_string_lossy(),
        );
        write_file(&tool_dir.join(".source"), "homebrew:ffmpeg");
        write_fake_tool(&staging, "ffmpeg", "ffmpeg version 7.1 Copyright");

        assert!(prepare_to_keep_working_copy(&tool_dir, "ffmpeg")
            .await
            .unwrap());
        promote_staged_install(&staging, &tool_dir, Some(&backup)).unwrap();
        let message = finish_keeping_working_copy(&tool_dir, "ffmpeg", Ok("7.1".to_string()))
            .await
            .unwrap_err();

        assert!(
            message.contains("came without a working ffprobe"),
            "{message}"
        );
        assert_eq!(
            tool_binary_path_in(&tool_dir, "ffmpeg"),
            system_bin.join("ffmpeg")
        );
        assert_eq!(read_file(&tool_dir.join(".source")), "homebrew:ffmpeg");
    }

    /// The app closing part-way through an install can leave a new ffmpeg
    /// in place before its ffprobe arrived, with the old folder still set
    /// aside. The next install must put the old folder back — it has the
    /// only working ffprobe — rather than delete it because ffmpeg runs.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_leftover_copy_with_a_working_ffprobe_beats_one_without() {
        let base = TempDir::new().unwrap();
        let tool_dir = base.path().join("ffmpeg");
        let backup = working_copy_backup_dir(&tool_dir);
        write_fake_tool(&tool_dir, "ffmpeg", "ffmpeg version 7.1 Copyright");
        write_fake_tool(&backup, "ffmpeg", "ffmpeg version 6.1.2 Copyright");
        write_fake_tool(&backup, "ffprobe", "ffprobe version 6.1.2 Copyright");

        assert!(prepare_to_keep_working_copy(&tool_dir, "ffmpeg")
            .await
            .unwrap());
        assert!(!backup.exists());
        assert_eq!(
            read_ffprobe_version_in_time(&tool_dir).await,
            Ok(Some("6.1.2".to_string()))
        );

        // But not when the set-aside ffmpeg itself no longer runs: then the
        // copy in place, whose ffmpeg does, is kept and the leftover goes.
        write_fake_tool(&tool_dir, "ffmpeg", "ffmpeg version 7.1 Copyright");
        std::fs::remove_file(tool_dir.join("ffprobe")).unwrap();
        write_fake_tool(&backup, "ffmpeg", "dyld: Library not loaded");
        write_fake_tool(&backup, "ffprobe", "ffprobe version 6.1.2 Copyright");

        assert!(prepare_to_keep_working_copy(&tool_dir, "ffmpeg")
            .await
            .unwrap());
        assert!(!backup.exists());
        assert_eq!(
            read_version_in(&tool_dir, "ffmpeg").await,
            Ok(Some("7.1".to_string()))
        );
    }

    /// A programme that does not answer in time counts as not running —
    /// never as a version — and is stopped rather than left running. This
    /// is the reading every install route now makes, MP4Box's two update
    /// routes included (they are only testable here through the reading
    /// itself: they need a running app to find the tool's folder).
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_programme_that_does_not_answer_in_time_counts_as_not_running() {
        use std::os::unix::fs::PermissionsExt;
        let base = TempDir::new().unwrap();
        let binary = base.path().join("mp4box/MP4Box");
        let finished = base.path().join("finished");
        // Answers after one second — far past the limit given below — and
        // leaves a mark if it is allowed to get that far.
        write_file(
            &binary,
            &format!(
                "#!/bin/sh\nsleep 1\ntouch '{}'\necho 'MP4Box - GPAC version 2.4'\n",
                finished.display()
            ),
        );
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();

        let reading =
            get_tool_version_within(&binary, "mp4box", std::time::Duration::from_millis(300)).await;
        let why = reading.unwrap_err();
        assert!(why.contains("did not answer within 0.3 seconds"), "{why}");
        // The keep-or-restore steps read that as "could not be started".
        let verdict = new_copy_reading_verdict("MP4Box", Err(why)).unwrap_err();
        assert!(verdict.starts_with("it could not be started"), "{verdict}");

        // Stopped, not left to finish in the background.
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        assert!(
            !finished.exists(),
            "the programme kept running after the time limit"
        );
    }

    /// The compiled `tool-versions.toml` (the exact bytes shipped in the
    /// binary via `include_str!`) must always parse as valid TOML — a
    /// regression here would mean every downstream `load_*` helper that
    /// reads `TOOL_VERSIONS_TOML` silently degrades to `None` at runtime.
    /// This guards the file itself, independent of any specific table.
    #[test]
    fn shipped_tool_versions_toml_parses() {
        let parsed: Result<toml::Value, _> = toml::from_str(TOOL_VERSIONS_TOML);
        assert!(
            parsed.is_ok(),
            "tool-versions.toml failed to parse: {:?}",
            parsed.err()
        );
    }

    /// `parse_mirror_asset_hash()` finds a pinned hash by exact (and
    /// case-insensitive) filename match, and returns `None` for any
    /// asset not listed in the table — the "unverified by default" #987
    /// contract.
    #[test]
    fn parse_mirror_asset_hash_reads_pinned_entry() {
        let toml_src = r#"
[mirror]
github_repo = "MeedyaSuite/MeedyaSuite-tools"
release_tag = "latest"

[mirror.asset_hashes]
"ffmpeg-linux-x86_64.tar.gz" = "abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234"
"#;
        // Exact match.
        assert_eq!(
            parse_mirror_asset_hash(toml_src, "ffmpeg-linux-x86_64.tar.gz"),
            Some("abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234".to_string())
        );
        // Case-insensitive match.
        assert_eq!(
            parse_mirror_asset_hash(toml_src, "FFMPEG-LINUX-X86_64.TAR.GZ"),
            Some("abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234".to_string())
        );
        // Unlisted asset -> None (unverified, not an error).
        assert_eq!(
            parse_mirror_asset_hash(toml_src, "mp4box-windows-x86_64.zip"),
            None
        );
    }

    /// When `[mirror.asset_hashes]` is entirely absent — the shipped
    /// default — every lookup must return `None` rather than erroring,
    /// both for an inline fixture and for the real compiled TOML.
    #[test]
    fn parse_mirror_asset_hash_absent_table_returns_none() {
        let toml_src = r#"
[mirror]
github_repo = "MeedyaSuite/MeedyaSuite-tools"
release_tag = "latest"
"#;
        assert_eq!(
            parse_mirror_asset_hash(toml_src, "ffmpeg-linux-x86_64.tar.gz"),
            None
        );

        // The shipped tool-versions.toml has no [mirror.asset_hashes]
        // table populated (only the commented-out documentation block),
        // so every real asset lookup against it must also be None.
        assert_eq!(
            parse_mirror_asset_hash(TOOL_VERSIONS_TOML, "ffmpeg-linux-x86_64.tar.gz"),
            None
        );
    }

    /// `parse_gpac_installer_pin()` only returns `Some` for a
    /// well-formed pin (non-empty URL + exactly-64-hex-char SHA-256);
    /// a missing section, a missing/short/non-hex hash all degrade to
    /// `None` rather than passing a broken pin through to the downloader.
    /// The pin's optional `version` is what a GPAC-installed MP4Box is
    /// compared against (Codex, batch-5 review, finding 2). Absent or
    /// blank must read as "not recorded", never as some other value.
    #[test]
    fn parse_gpac_pin_reads_its_optional_version() {
        let with = |version_line: &str| {
            format!(
                "[gpac.windows_installer]\nurl = \"https://example.invalid/gpac.exe\"\n\
                 sha256 = \"{}\"\n{version_line}\n",
                "a".repeat(64)
            )
        };
        let pin = parse_gpac_installer_pin(&with("version = \"2.6.0\""), "windows_installer")
            .expect("a valid pin");
        assert_eq!(pin.version.as_deref(), Some("2.6.0"));

        for blank in ["", "version = \"\"", "version = \"   \""] {
            let pin = parse_gpac_installer_pin(&with(blank), "windows_installer")
                .expect("a pin without a version is still a valid pin");
            assert_eq!(pin.version, None, "{blank:?} records no version");
        }
    }

    #[test]
    fn parse_gpac_pin_requires_wellformed_url_and_hash() {
        let good = r#"
[gpac.windows_installer]
url = "https://download.tsi.telecom-paristech.fr/gpac/release/2.6/gpac-2.6.0-rev0-g.exe"
sha256 = "abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234"
"#;
        let pin = parse_gpac_installer_pin(good, "windows_installer");
        assert!(pin.is_some());
        let pin = pin.unwrap();
        assert_eq!(
            pin.url,
            "https://download.tsi.telecom-paristech.fr/gpac/release/2.6/gpac-2.6.0-rev0-g.exe"
        );
        assert_eq!(
            pin.sha256,
            "abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234"
        );

        // Missing section entirely (the shipped default) -> None.
        let missing = r#"
[ffmpeg]
minimum_version = "5.0"
binary_name = "ffmpeg"
version_flag = "-version"
"#;
        assert!(parse_gpac_installer_pin(missing, "windows_installer").is_none());

        // Hash too short -> None.
        let short_hash = r#"
[gpac.windows_installer]
url = "https://example.com/gpac.exe"
sha256 = "abcd1234"
"#;
        assert!(parse_gpac_installer_pin(short_hash, "windows_installer").is_none());

        // Hash contains non-hex characters -> None.
        let non_hex = r#"
[gpac.windows_installer]
url = "https://example.com/gpac.exe"
sha256 = "zzzz1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234"
"#;
        assert!(parse_gpac_installer_pin(non_hex, "windows_installer").is_none());
    }

    #[test]
    fn no_platform_installs_the_nightly_gpac_build_unchecked() {
        // The fault a full review of the codebase found: the danger was
        // written down and fixed for Windows under issue #987, and left
        // in place on macOS and Linux — where an unpinned nightly was
        // downloaded with no checksum and installed as a program this
        // app then runs on every download.
        //
        // The shipped configuration deliberately pins none of the three.
        // Absent a pin, each platform must refuse and let the caller use
        // the MeedyaSuite mirror — a fixed copy this project controls,
        // rather than a nightly build that changes under us. Note what the
        // mirror route does NOT do today: it checks a download against a
        // checksum only when `[mirror.asset_hashes]` in tool-versions.toml
        // lists one, and that section is commented out, so in the app a
        // mirror download is not checked (#987). This asserts the shipped
        // state really is "no pin" for all three — if somebody adds one,
        // they must also supply a checksum, which the parser already
        // enforces.
        for section in ["windows_installer", "macos_installer", "linux_installer"] {
            assert!(
                parse_gpac_installer_pin(TOOL_VERSIONS_TOML, section).is_none(),
                "[gpac.{section}] must not be pinned in the shipped configuration — \
                 if it is, the upstream installer is used instead of the mirror"
            );
        }
    }

    #[test]
    fn a_pin_without_a_good_checksum_is_ignored_on_every_platform() {
        // Whatever platform it is written for, a pin that cannot be
        // verified must read as "not configured" rather than being used.
        for section in ["windows_installer", "macos_installer", "linux_installer"] {
            let no_hash = format!(
                "[gpac.{section}]\nurl = \"https://example.test/gpac.pkg\"\nsha256 = \"\"\n"
            );
            assert!(parse_gpac_installer_pin(&no_hash, section).is_none());

            let short = format!(
                "[gpac.{section}]\nurl = \"https://example.test/gpac.pkg\"\nsha256 = \"abc123\"\n"
            );
            assert!(parse_gpac_installer_pin(&short, section).is_none());
        }
    }

    // ============================================================
    // Update-check support tests (issue #273)
    // ============================================================

    /// The whole fix for the MP4Box `.source`-marker bug, in one assertion
    /// each: a package-manager install writes that manager's own marker
    /// (so the update check leaves it alone), while GPAC's own installer
    /// or the mirror — neither of which is a package manager — keeps the
    /// plain "managed" marker MeedyaDL has always used for its own
    /// downloads. Before this fix all three cases wrote "managed".
    /// The origin record must read back exactly what was written, and
    /// anything else must read as "unknown" rather than a guess — a wrong
    /// guess would send MP4Box's update check to the wrong source, which
    /// is the fault this record exists to fix (batch-5 review, finding 4).
    #[test]
    fn mp4box_origin_reads_back_what_was_written_and_nothing_else() {
        for origin in [Mp4boxOrigin::GpacOfficial, Mp4boxOrigin::Mirror] {
            assert_eq!(Mp4boxOrigin::from_marker(origin.as_marker()), Some(origin));
            // Written by hand or by another tool with a trailing newline.
            assert_eq!(
                Mp4boxOrigin::from_marker(&format!("{}\n", origin.as_marker())),
                Some(origin)
            );
        }
        for unknown in [
            "",
            "managed",
            "GPAC",
            "Mirror",
            "homebrew:gpac",
            "gpac-official",
        ] {
            assert_eq!(
                Mp4boxOrigin::from_marker(unknown),
                None,
                "{unknown:?} must read as unknown, not be guessed at"
            );
        }
    }

    /// Writing and reading through a real folder, so the file name the
    /// writer uses and the one the reader looks for cannot drift apart.
    #[test]
    fn mp4box_origin_survives_a_round_trip_through_a_folder() {
        let dir = tempfile::tempdir().expect("temp dir");
        write_mp4box_origin(dir.path(), Mp4boxOrigin::Mirror);
        let text = std::fs::read_to_string(dir.path().join(MP4BOX_ORIGIN_FILE)).expect("written");
        assert_eq!(Mp4boxOrigin::from_marker(&text), Some(Mp4boxOrigin::Mirror));
    }

    /// The mirror dates the Linux/Windows FFmpeg but gives the Mac build a
    /// version number, so only a Mac is refused (batch-5 review, finding
    /// 3). Both the install and the update check ask this one function.
    #[test]
    fn only_a_mac_gets_no_mirror_ffmpeg_build_date() {
        assert!(!mirror_records_ffmpeg_build_date_for("macos"));
        assert!(mirror_records_ffmpeg_build_date_for("linux"));
        assert!(mirror_records_ffmpeg_build_date_for("windows"));
    }

    #[test]
    fn mp4box_source_marker_distinguishes_package_manager_from_own_install() {
        use crate::services::package_manager::{PackageManagerKind, PackageRef};

        assert_eq!(
            mp4box_source_marker(Some(&PackageRef::new(PackageManagerKind::Homebrew, "gpac"))),
            "homebrew:gpac"
        );
        assert_eq!(
            mp4box_source_marker(Some(&PackageRef::new(PackageManagerKind::Apt, "gpac"))),
            "apt:gpac"
        );
        // GPAC's own installer / the mirror: no package manager involved.
        assert_eq!(mp4box_source_marker(None), "managed");
    }

    /// An update must not quietly come from the mirror unless the mirror
    /// is what the update check compared against (Codex, batch-5 review,
    /// finding 1). Install, Reinstall and repairs always may — the
    /// stand-in review showed a Reinstall being refused for good when the
    /// rule was guessed from the copy on disk instead of being told.
    #[test]
    fn only_an_update_is_kept_off_the_mirror() {
        assert!(!may_fall_back_to_mirror(InstallPurpose::Update, false));
        assert!(may_fall_back_to_mirror(InstallPurpose::Update, true));
        assert!(may_fall_back_to_mirror(
            InstallPurpose::InstallOrRepair,
            false
        ));
        assert!(may_fall_back_to_mirror(
            InstallPurpose::InstallOrRepair,
            true
        ));
    }

    /// An update must never adopt a system copy — it could be older than
    /// the copy being updated (Codex, batch-5 review round 2, blocking).
    #[test]
    fn an_update_never_adopts_a_system_copy() {
        assert!(!may_adopt_a_system_copy(InstallPurpose::Update));
        assert!(may_adopt_a_system_copy(InstallPurpose::InstallOrRepair));
    }

    /// The refusal message must say nothing was changed, and name the
    /// reason from the main source so the person can tell a blip from a
    /// lasting problem.
    #[test]
    fn a_refused_update_says_nothing_was_changed() {
        let message = update_refused_message("nm3u8dlre", "HTTP 503");
        assert!(
            message.starts_with("N_m3u8DL-RE was not updated"),
            "{message}"
        );
        assert!(message.contains("left as it was"));
        // "did not answer" was wrong when the cause was a missing pin.
        assert!(!message.contains("did not answer"));
        assert!(message.contains("HTTP 503"));
    }

    /// Only the exact marker "managed" counts as "MeedyaDL owns this copy".
    /// A package-manager reference or "system" is known to belong to
    /// something else; a missing or empty marker is UNKNOWN — a separate
    /// answer, because the update check must say it could not check such a
    /// copy rather than skip it in silence (Codex, batch-5 review, finding 5).
    #[test]
    fn ownership_marker_has_three_answers() {
        // Exactly "managed" — ours. Whitespace an editor might add is fine.
        for ours in ["managed", "managed\n", "  managed  "] {
            assert_eq!(ownership_from_marker(Some(ours)), ToolOwnership::MeedyaDl);
        }
        // Known to belong to something else.
        for theirs in ["system", "homebrew:ffmpeg", "apt:gpac"] {
            assert_eq!(
                ownership_from_marker(Some(theirs)),
                ToolOwnership::SomethingElse,
                "{theirs:?} is known to belong to something else"
            );
        }
        // Nobody recorded it, or what is recorded names no known owner.
        // These used to be folded into "something else" and skipped with
        // nothing on screen.
        for unknown in [
            None,
            Some(""),
            Some("   \n"),
            Some("manag"),
            Some("managed-somehow"),
            Some("nosuchmanager:gpac"),
        ] {
            assert_eq!(ownership_from_marker(unknown), ToolOwnership::Unknown);
        }
    }

    /// The FFmpeg build-date check depends on three different remote
    /// services each publishing a date in a different shape, and all
    /// three have to parse. Rather than trust that by assumption, this
    /// pins the exact strings each one returned when checked live on
    /// 2026-09-23 (see `fetch_btbn_ffmpeg_build_date()`,
    /// `fetch_evermeet_ffmpeg_build_date()`, and
    /// `fetch_mirror_ffmpeg_build_date()`'s doc comments) and proves
    /// the date reader actually parses each one — most notably evermeet.cx's
    /// `Last-Modified` header, which uses the obsolete "GMT" zone name
    /// (RFC 7231 IMF-fixdate) rather than a numeric offset, which is
    /// the one case that could plausibly fail to parse.
    #[test]
    fn ffmpeg_source_date_formats_all_parse() {
        // BtbN's GitHub release `published_at` — plain RFC 3339.
        assert!(crate::utils::time_compat::parse_rfc3339("2026-09-23T15:14:33Z").is_some());

        // evermeet.cx's `Last-Modified` HTTP header — RFC 2822 with the
        // "GMT" zone name instead of a numeric offset.
        assert!(
            crate::utils::time_compat::parse_rfc2822("Fri, 18 Sep 2026 19:34:47 GMT").is_some()
        );

        // The mirror's own versions.json "ffmpeg" entry — also RFC 3339.
        assert!(crate::utils::time_compat::parse_rfc3339("2026-09-22T13:38:08Z").is_some());
    }

    /// The exact real-world case named in issue #273: the mirror's
    /// `versions.json` records mp4decrypt as `"1-6-0-641"`; MeedyaDL's own
    /// installed-version reader only ever produces a plain dotted triple
    /// like `"1.6.0"`. Normalising the mirror's string must produce the
    /// dotted form with the build number preserved as a suffix, so the
    /// two can be compared meaningfully by `is_newer()` (a build-number-
    /// only difference correctly reads as "no update", since MeedyaDL's
    /// own reader can't see build numbers at all — only a genuine
    /// major/minor/patch bump should ever show as available).
    #[test]
    fn normalize_bento4_version_converts_mirrors_hyphenated_form() {
        assert_eq!(normalize_bento4_version("1-6-0-641"), "1.6.0-641");
        // Exactly three segments, no build number.
        assert_eq!(normalize_bento4_version("1-6-0"), "1.6.0");
        // Two build-number-ish trailing segments both get kept, hyphenated.
        assert_eq!(normalize_bento4_version("2-1-0-100-rc1"), "2.1.0-100-rc1");
    }

    /// Anything that doesn't look like Bento4's hyphenated shape must pass
    /// through completely unchanged — the safe default when a future
    /// mirror format doesn't match what this function expects.
    #[test]
    fn normalize_bento4_version_leaves_unrecognised_input_alone() {
        assert_eq!(normalize_bento4_version("1.6.0"), "1.6.0");
        assert_eq!(normalize_bento4_version("1.6.0-641"), "1.6.0-641");
        assert_eq!(normalize_bento4_version(""), "");
        assert_eq!(normalize_bento4_version("v1"), "v1");
        assert_eq!(normalize_bento4_version("abc-def-ghi"), "abc-def-ghi");
        // Fewer than three hyphen segments — not Bento4's shape.
        assert_eq!(normalize_bento4_version("1-6"), "1-6");
    }

    /// `normalize_bento4_version()` must be a no-op on its own output —
    /// re-normalising an already-dotted string can never change it, which
    /// matters because both a freshly-fetched mirror string and a value
    /// read back from some future cache should compare identically either
    /// way.
    #[test]
    fn normalize_bento4_version_is_idempotent() {
        let once = normalize_bento4_version("1-6-0-641");
        let twice = normalize_bento4_version(&once);
        assert_eq!(once, twice);
    }

    /// The mirror's MediaInfo entry (`"v26.05"`) needs only its leading
    /// `v` stripped to match MeedyaDL's own reader's bare `"26.01"` shape.
    #[test]
    fn normalize_mediainfo_version_strips_leading_v() {
        assert_eq!(normalize_mediainfo_version("v26.05"), "26.05");
        // Already bare — unchanged.
        assert_eq!(normalize_mediainfo_version("26.05"), "26.05");
    }

    // The real "2.4 -> 26.07.0" GPAC jump, and the mp4decrypt
    // "1-6-0-641 vs 1.6.0-641" normalization-plus-comparison case, are
    // tested against the real, shared `is_newer()` function in
    // `update_checker.rs`'s own test module — `is_newer()` is private to
    // that file, so a comparison test using it has to live there. See
    // `mirror_mp4decrypt_version_compares_correctly_once_normalized()`
    // and `is_newer_handles_mp4boxs_real_major_version_jump()` there.

    // ---- #1547: checksum-list fallback, GPAC pin case, companion staging ----

    const GOOD_SUMS: &str = "\
477af0b52b8bf2cef3ecdb35fa8d1850255bd531caae84c058fbd633ec92019d  ffmpeg-master-latest-win64-gpl.zip\n\
2666877aad24b9524b688ca990bbf9c9cb1d7cda1cbadc3344e6f3c4a6d90667  ffmpeg-master-latest-win64-gpl-shared.zip\n\
\n\
0bf84ad9c0be95c4a3c9110d141ad516d9551014c070980df7c8fbee7ca2f352 *ffmpeg-master-latest-linux64-gpl.tar.xz\r\n";

    #[test]
    fn checksum_file_exact_name_is_found() {
        let e = pick_checksum_entry(
            GOOD_SUMS,
            AssetMatch::Exact("ffmpeg-master-latest-win64-gpl.zip"),
        )
        .unwrap();
        assert_eq!(e.name, "ffmpeg-master-latest-win64-gpl.zip");
        assert_eq!(
            e.sha256,
            "477af0b52b8bf2cef3ecdb35fa8d1850255bd531caae84c058fbd633ec92019d"
        );
        // Binary-mode marker and CRLF line ends are read.
        let e = pick_checksum_entry(
            GOOD_SUMS,
            AssetMatch::Exact("ffmpeg-master-latest-linux64-gpl.tar.xz"),
        )
        .unwrap();
        assert_eq!(e.sha256.len(), 64);
    }

    #[test]
    fn checksum_file_exact_does_not_match_a_longer_name() {
        // "...win64-gpl.zip" must never pick "...win64-gpl-shared.zip".
        let e = pick_checksum_entry(
            GOOD_SUMS,
            AssetMatch::Exact("ffmpeg-master-latest-win64-gpl-shared.zip"),
        )
        .unwrap();
        assert!(e.sha256.starts_with("2666877"));
    }

    #[test]
    fn checksum_file_uppercase_hex_is_accepted_and_lowercased() {
        let text = format!("{}  a.zip\n", "AB".repeat(32));
        let e = pick_checksum_entry(&text, AssetMatch::Exact("a.zip")).unwrap();
        assert_eq!(e.sha256, "ab".repeat(32));
    }

    #[test]
    fn checksum_file_missing_name_is_refused() {
        assert!(pick_checksum_entry(GOOD_SUMS, AssetMatch::Exact("nope.zip")).is_err());
        assert!(pick_checksum_entry("", AssetMatch::Exact("a.zip")).is_err());
    }

    #[test]
    fn checksum_file_duplicate_name_is_refused() {
        let h = "ab".repeat(32);
        let text = format!("{h}  a.zip\n{h}  a.zip\n");
        assert!(pick_checksum_entry(&text, AssetMatch::Exact("a.zip")).is_err());
        let other = "cd".repeat(32);
        let text = format!("{h}  a.zip\n{other}  a.zip\n");
        assert!(pick_checksum_entry(&text, AssetMatch::Exact("a.zip")).is_err());
    }

    #[test]
    fn checksum_file_malformed_lines_refuse_the_whole_file() {
        let h = "ab".repeat(32);
        for bad in [
            format!("{} a.zip\n", "ab".repeat(31)), // hex too short
            format!("{}g  a.zip\n", "ab".repeat(31) + "a"), // not hex
            format!("{h}a.zip\n"),                  // no gap
            format!("{h}  \n"),                     // no name
            format!("{h}  dir/a.zip\n"),            // path in the name
            format!("{h}  a.zip?x=1\n"),            // address characters
            "just some words\n".to_string(),
        ] {
            assert!(parse_checksum_file(&bad).is_err(), "accepted: {bad:?}");
        }
        // One bad line spoils a file whose other lines are fine.
        let mixed = format!("{h}  a.zip\nnot a checksum line\n");
        assert!(pick_checksum_entry(&mixed, AssetMatch::Exact("a.zip")).is_err());
    }

    #[test]
    fn checksum_file_contains_needs_exactly_one_match() {
        let h = "ab".repeat(32);
        let c = "cd".repeat(32);
        let text = format!("{h}  ffmpeg-macos-aarch64.tar.gz\n{c}  ffprobe-macos-aarch64.tar.gz\n");
        let e = pick_checksum_entry(&text, AssetMatch::Contains("ffprobe-macos-aarch64")).unwrap();
        assert_eq!(e.sha256, c);
        let twice = format!("{h}  x-linux.tar.gz\n{c}  x-linux.zip\n");
        assert!(pick_checksum_entry(&twice, AssetMatch::Contains("x-linux")).is_err());
    }

    #[test]
    fn rate_limit_is_recognised() {
        assert!(is_rate_limited(429, None));
        assert!(is_rate_limited(403, None));
        assert!(is_rate_limited(500, Some("0")));
        assert!(is_rate_limited(502, Some(" 0 ")));
        assert!(!is_rate_limited(500, None));
        assert!(!is_rate_limited(502, Some("12")));
        assert!(!is_rate_limited(404, Some("59")));
    }

    #[test]
    fn gpac_pins_are_compared_through_the_shared_check() {
        // Written in pieces so this test does not match itself.
        let old = ["!= ", "pin.sha256"].concat();
        let src = include_str!("dependency_manager.rs");
        let in_code = src.split("#[cfg(test)]").next().unwrap();
        assert!(
            !in_code.contains(&old),
            "a GPAC pin is compared with `!=`; use archive::check_sha256"
        );
        // Upper- and lowercase compare equal; a different value is refused.
        let h = "ab".repeat(32);
        assert!(archive::check_sha256(&h.to_uppercase(), &h, "u").is_ok());
        assert!(archive::check_sha256(&h, &"cd".repeat(32), "u").is_err());
    }

    #[test]
    fn staged_companion_moves_in_only_when_present() {
        let root = tempfile::tempdir().unwrap();
        let live = root.path().join("ffmpeg");
        let staging = root.path().join("ffmpeg.companion-ffprobe.staging");
        std::fs::create_dir_all(live.join("")).unwrap();
        std::fs::create_dir_all(staging.join("nested")).unwrap();
        let dest = live.join("ffprobe");

        // Nothing staged: the live folder is untouched.
        assert!(move_staged_companion(&staging, "ffprobe", &dest).is_err());
        assert!(std::fs::read_dir(&live).unwrap().next().is_none());

        // Staged (nested, as archives often are): moved in whole.
        std::fs::write(staging.join("nested").join("ffprobe"), b"program").unwrap();
        move_staged_companion(&staging, "ffprobe", &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"program");
        assert!(!dest.with_extension("moving").exists());

        // A copy already in place is never replaced.
        std::fs::write(staging.join("nested").join("ffprobe"), b"other").unwrap();
        assert!(move_staged_companion(&staging, "ffprobe", &dest).is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), b"program");
    }

    #[test]
    fn companion_staging_is_beside_the_tool_folder() {
        let d = companion_staging_dir(std::path::Path::new("/a/tools/ffmpeg"), "ffplay");
        assert_eq!(d.parent().unwrap(), std::path::Path::new("/a/tools"));
        assert!(d
            .to_string_lossy()
            .ends_with("ffmpeg.companion-ffplay.staging"));
    }
}
