// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Update checker service.
// Checks for new versions of all application components: GAMDL (via PyPI),
// the app itself (via GitHub Releases), Python runtime, and external tools.
// Includes a compatibility gate so only known-compatible GAMDL versions
// are offered for upgrade.
//
// ## Architecture Overview
//
// This service is invoked periodically (on app launch or user request) to
// check whether any component has a newer version available. `check_all_updates`
// runs every check ONE AFTER ANOTHER, not at the same time — it awaits GAMDL,
// then the app itself, then Python, then votify, then every other enabled pip
// engine, then each external tool with a known GitHub repo — and aggregates
// the results into an UpdateCheckResult. That order matters because a slow
// component (a flaky network path to one API) delays every check queued
// behind it before the user sees a result. Each individual HTTP call carries
// its own short timeout (10-15s, see the `Timeout safety` note in the
// project's CLAUDE.md) so a broken endpoint can't hang forever — but with
// nothing running the checks in parallel, several slow-but-not-broken checks
// in a row can still add their timeouts together.
//
// ```
// check_all_updates()
//     |
//     +-- check_gamdl_update()   --> PyPI JSON API (https://pypi.org/pypi/gamdl/json)
//     |                               Compares installed version (pip show) with PyPI latest
//     |
//     +-- check_app_update()     --> GitHub Releases API (repos/{MeedyaSuite,MWBMPartners}/MeedyaDL/releases)
//     |                               Compares running version with latest release tag
//     |                               Supports pre-release channel (releases?per_page=5)
//     |
//     +-- check_python_update()  --> Local comparison against python_manager::PYTHON_VERSION
//                                     Compares installed binary version with configured target
// ```
//
// ## Version Comparison
//
// Versions are compared via `is_newer()`, which is pre-release aware. The
// base "X.Y.Z" component is parsed into a (u32, u32, u32) tuple and compared
// first; when two versions share the same base (e.g. two alpha builds of the
// same upcoming release), the comparison falls through to the pre-release
// channel (Alpha < Beta < Rc < Stable, via the existing `UpdateChannel`
// ordering) and finally to the numeric pre-release counter (e.g. `alpha.37`
// vs `alpha.38`). This lets in-app updates work correctly between
// consecutive pre-releases, not just up to the next stable release.
//
// ## Compatibility Gating
//
// GAMDL updates are subject to a compatibility check (`is_gamdl_compatible()`).
// This prevents the user from upgrading to a GAMDL version that may have
// changed its CLI interface in incompatible ways. The compatible range is
// declared in `tool-versions.toml` → `[gamdl]` (`minimum_version` …
// `maximum_tested_version`) and queried via
// `services::gamdl_capabilities::should_offer_upgrade`. Bumping the ceiling
// is a one-file change; see `services/gamdl_capabilities.rs` for the
// surrounding design.
//
// ## References
//
// - PyPI JSON API: https://pypi.org/pypi/{package}/json
//   Response format: { "info": { "version": "X.Y.Z", ... }, "releases": { ... } }
// - GitHub Releases API: https://docs.github.com/en/rest/releases/releases#get-the-latest-release
// - Reqwest HTTP client: https://docs.rs/reqwest/latest/reqwest/
// - `time` for timestamps (through utils/time_compat.rs): https://docs.rs/time/latest/time/

use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use tauri::AppHandle;

// Cached semver-extraction regex.
//
// `check_component_update` runs on every app startup, every periodic update
// poll, and every manual "Check for updates" click. Compiling this trivial
// pattern per call wastes microseconds on a hot path; caching once via
// `LazyLock` matches the pattern used in `apple_music_api.rs` and
// `process.rs`. Pattern is a static literal so `.expect()` only fires on
// developer typos at boot — never at runtime.
/// Finds the first `major.minor` or `major.minor.patch` number in a piece of text.
static SEMVER_EXTRACT_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(\d+\.\d+(?:\.\d+)?)").expect("static regex"));

// gamdl_service: provides get_gamdl_version() and check_latest_gamdl_version() for GAMDL update checks.
// python_manager: provides get_installed_python_version() and get_target_python_version() for Python update checks.
use crate::models::settings::UpdateChannel;
use crate::services::app_install_kind::{self, InstallKind};
use crate::services::{gamdl_capabilities, gamdl_service, python_manager, votify_capabilities};
// platform: provides get_python_dir() for resolving the Python installation directory.
use crate::utils::platform;

// ============================================================
// Repository location (org-transfer resilience)
// ============================================================

/// GitHub `owner/repo` slugs the app queries for its own releases, in order.
///
/// MeedyaDL is planned to move from the `MWBMPartners` org to `MeedyaSuite`.
/// Builds shipped before the transfer must keep working afterwards, and builds
/// shipped before it must also work once it happens, so every GitHub request
/// for our own releases has a second address to fall back to.
///
/// **The CURRENT home is asked first** (`MWBMPartners/MeedyaDL`), the new one
/// second. The new address does not exist yet, so asking it first made every
/// update check send up to four requests that could only fail (release list,
/// newest stable, release notes, `latest.json`) before the real one. GitHub
/// only allows 60 unsigned requests an hour per internet connection, so that
/// halved the headroom for nothing. After a move GitHub keeps the old address
/// working through a redirect (already seen with the tools mirror), so the
/// second entry is only a safety net if that redirect ever breaks. Once the
/// transfer is done and a few releases have shipped, reverse or trim this list
/// (tracked in a follow-up issue).
pub const APP_REPO_SLUGS: [&str; 2] = ["MWBMPartners/MeedyaDL", "MeedyaSuite/MeedyaDL"];

/// Ask each of `slugs` in order and return the first answer whose status is a
/// success (200 to 299).
///
/// `build_url` turns a slug into the address to ask, `fetch` makes one request
/// (so tests can supply their own answers and count the requests), and
/// `status_of` reads the status number out of an answer. A success stops the
/// loop at once: no further request is made.
///
/// If no address succeeds: when EVERY address answered 404 the (last) 404 comes
/// back as `Ok`, because callers read that as "no releases yet". Otherwise the
/// FIRST real failure (a 5xx or other non-404 answer, or a request that could
/// not be made) comes back. A 404 from the second, not-yet-existing address
/// must never hide that the first one could not be checked, or the app would
/// say "up to date" when it simply could not look.
async fn first_ok_answer<R, Fut>(
    slugs: &[&str],
    build_url: impl Fn(&str) -> String,
    fetch: impl Fn(String) -> Fut,
    status_of: impl Fn(&R) -> u16,
) -> Result<R, String>
where
    Fut: std::future::Future<Output = Result<R, String>>,
{
    let mut last: Option<Result<R, String>> = None;
    let mut first_real_failure: Option<Result<R, String>> = None;
    for slug in slugs {
        let url = build_url(slug);
        match fetch(url.clone()).await {
            Ok(r) if (200..300).contains(&status_of(&r)) => return Ok(r),
            Ok(r) => {
                log::debug!(
                    "{url} returned HTTP {}; trying next repo location",
                    status_of(&r)
                );
                if status_of(&r) != 404 && first_real_failure.is_none() {
                    first_real_failure = Some(Ok(r));
                } else {
                    last = Some(Ok(r));
                }
            }
            Err(e) => {
                log::debug!("{url} request failed: {e}; trying next repo location");
                if first_real_failure.is_none() {
                    first_real_failure = Some(Err(e));
                } else {
                    last = Some(Err(e));
                }
            }
        }
    }
    first_real_failure
        .or(last)
        .unwrap_or_else(|| Err("no repository locations configured".to_string()))
}

/// GET the first of [`APP_REPO_SLUGS`] that answers with a success status.
///
/// `build_url` receives each slug and returns the full URL to request. See
/// [`first_ok_answer`] for what is returned when no address succeeds.
async fn get_first_ok_for_app_repo(
    client: &reqwest::Client,
    build_url: impl Fn(&str) -> String,
) -> Result<reqwest::Response, String> {
    first_ok_answer(
        &APP_REPO_SLUGS,
        build_url,
        |url| async move {
            client
                .get(&url)
                .header("User-Agent", crate::utils::http_client::APP_USER_AGENT)
                .header("Accept", "application/vnd.github.v3+json")
                .send()
                .await
                .map_err(|e| e.to_string())
        },
        |r| r.status().as_u16(),
    )
    .await
}

// ============================================================
// Update status model
// ============================================================

/// Represents the update status of a single component.
///
/// This struct is serialized to JSON and sent to the frontend via a Tauri command.
/// The frontend renders an update card for each `ComponentUpdate` with the
/// current version, latest version, and an "Update" button if applicable.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentUpdate {
    /// Human-readable component name (e.g., "GAMDL", "Python Runtime", "`MeedyaDL`")
    pub name: String,
    /// Currently installed version (None if not installed).
    /// For GAMDL: from `pip show gamdl`. For Python: from `python --version`.
    /// For the app: from tauri.conf.json package version.
    pub current_version: Option<String>,
    /// Latest available version (None if the check failed or no releases exist).
    /// For GAMDL: from `PyPI` JSON API. For the app: from GitHub Releases.
    /// For Python: from `python_manager::PYTHON_VERSION` constant.
    pub latest_version: Option<String>,
    /// Whether an update is available (latest > current via semver comparison).
    /// True if not installed and a version is available on the remote source.
    pub update_available: bool,
    /// Set when MeedyaDL could NOT work out whether there is an update,
    /// carrying the reason in plain English.
    ///
    /// # Why this is a field and not just wording in `description`
    ///
    /// "We could not check" and "we checked and there is nothing new"
    /// both arrive as `update_available: false`, and they are not the
    /// same thing at all — one means you are up to date, the other means
    /// nobody knows. Telling them apart by reading the English of a
    /// message would work until somebody reworded it.
    ///
    /// This matters here because the Updates page keeps only entries
    /// where an update IS available, so without a field of its own a
    /// component nobody could check simply vanished from the screen —
    /// looking exactly like one that had been checked and found current.
    /// That is the failure this project has a standing rule about: a
    /// check that could not run must never be read as a check that found
    /// nothing.
    ///
    /// Today this is set for the helper programmes whose version cannot
    /// be established — an FFmpeg installed before MeedyaDL started
    /// recording where its build came from, or a mirror that does not
    /// publish a version for a tool.
    #[serde(default)]
    pub not_checkable_reason: Option<String>,
    /// Whether this update is compatible with the current app version.
    /// For GAMDL: any parseable semver passes (we only reject obviously
    /// malformed strings like `v3-rc`). The "untested vs tested" status
    /// is communicated separately via [`Self::is_untested`] so users see
    /// the new release as soon as upstream ships it. For app and Python:
    /// always true (updates are self-compatible).
    pub is_compatible: bool,
    /// Whether the latest available version is **above** the
    /// `maximum_tested_version` declared in this MeedyaDL build's
    /// `tool-versions.toml`.
    ///
    /// `true` here flags an upgrade we have not validated against the
    /// MeedyaDL CLI / INI surface — installation works (the user opts in
    /// via an explicit-version pin in `pip_target_spec`), but the
    /// frontend should render an amber "Untested" badge and a short
    /// disclaimer. Currently only set for the GAMDL component;
    /// always `false` for the app, Python, pip engines, and binary tools.
    #[serde(default)]
    pub is_untested: bool,
    /// Whether the latest available version has **no installable wheel**
    /// for the Python interpreter bundled with this MeedyaDL build.
    ///
    /// `true` means `pip install` for this release would fall through to
    /// a source (sdist) build — which the bundled
    /// python-build-standalone runtime has no compiler toolchain for —
    /// and is guaranteed to fail. Computed by checking whether the
    /// release's PyPI file list contains a wheel tagged `py3-none-any`,
    /// the bundled interpreter's `cpXY` tag, or `abi3`; if none match,
    /// this is `true`. Mirrors [`Self::is_untested`]'s "amber badge"
    /// pattern but is a harder blocker: the frontend disables the
    /// Upgrade button entirely rather than just warning. Currently only
    /// set for the GAMDL component; always `false` for the app, Python,
    /// pip engines, and binary tools, and defaults to `false` on any
    /// network/parse error so a transient PyPI hiccup never produces a
    /// false alarm.
    #[serde(default)]
    pub no_compatible_wheel: bool,
    /// Human-readable description of the update (e.g., release notes excerpt).
    /// For app updates: truncated first 200 chars of the GitHub release body.
    pub description: Option<String>,
    /// URL to the release page for the user to review before updating.
    /// For GAMDL: `PyPI` project page. For app: GitHub release page.
    pub release_url: Option<String>,
    /// Full release notes body from GitHub Releases (untruncated).
    /// Only populated for app updates. Used by the Updates page to display
    /// the complete changelog. `description` is the truncated 200-char excerpt.
    pub release_body: Option<String>,
    /// Whether this release is a pre-release (beta/RC).
    /// Only relevant for app updates (GitHub Releases `prerelease` field).
    pub is_prerelease: bool,
    /// Git tag name for this release (e.g., "v0.3.7").
    /// Used by the frontend to construct the download URL for the Tauri updater.
    pub tag_name: Option<String>,
    /// PyPI package name for pip-based engines (e.g., "ofscraper", "votify").
    /// Used by the frontend to call `upgrade_pip_engine` with the correct identifier
    /// (display names like "OF-Scraper" don't match PyPI package names).
    pub pip_package: Option<String>,
    /// Canonical tool ID for binary tools (e.g., "ffmpeg", "nm3u8dlre").
    /// Used by the frontend to call `install_dependency` to re-download and
    /// upgrade the tool. Only set for external binary tools, not pip engines.
    pub tool_id: Option<String>,
    /// When the component is owned by a system package manager (Homebrew,
    /// apt, pipx, …), the human label of that manager (e.g. "Homebrew",
    /// "APT", "pipx"). The Updates page relabels the Upgrade button to
    /// "Update via `<label>`"; the existing Upgrade routing then delegates
    /// to the package manager automatically (`install_tool` Step 0). `None`
    /// for MeedyaDL-managed/downloaded tools and non-tool components.
    #[serde(default)]
    pub managed_by: Option<String>,
    /// The exact command a user could run themselves to update a
    /// package-manager-owned component (e.g. `brew upgrade ffmpeg`,
    /// `sudo apt install --only-upgrade ffmpeg`). Shown as transparency and
    /// used as the fallback when an elevated update cannot obtain privileges.
    /// `None` when the component is not package-manager-owned.
    #[serde(default)]
    pub manual_update_command: Option<String>,
    /// Plain-English warning shown on a GAMDL row when the person uses
    /// the wrapper and this update would move them to a GAMDL that needs
    /// a different wrapper version (for example 4.0.2 to 4.1.1). `None`
    /// for everyone else, including everyone who does not use the wrapper.
    /// Only a warning: the update is never blocked (`docs/decisions/D-004`).
    #[serde(default)]
    pub wrapper_note: Option<String>,
    /// True when `wrapper_note` is set but the wrapper's own version could
    /// not be read, so MeedyaDL does not know whether a change is needed.
    /// The confirm box then says "may need" instead of "needs".
    #[serde(default)]
    pub wrapper_note_uncertain: bool,
}

/// Combined update status for all components.
///
/// Returned by `check_all_updates()` and sent to the frontend as a single response.
/// The frontend uses `has_updates` to show/hide an update badge in the toolbar.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    /// Timestamp of the check in ISO 8601 format (e.g., "2026-02-10T12:00:00Z").
    /// Used by the frontend to display "Last checked: X minutes ago".
    pub checked_at: String,
    /// Whether any compatible updates are available (quick check for badge display).
    /// True if any component has `update_available` && `is_compatible`.
    pub has_updates: bool,
    /// Per-component update status (one entry per checked component).
    pub components: Vec<ComponentUpdate>,
    /// Non-fatal errors that occurred during individual checks.
    /// For example, a network timeout on `PyPI` doesn't prevent checking GitHub.
    pub errors: Vec<String>,
    /// When running a pre-release, the latest stable version available for
    /// rollback (#267). `None` when running a stable version or if no stable
    /// release exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rollback_version: Option<String>,
    /// Tag name for the rollback release (e.g., "v0.32.1").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rollback_tag: Option<String>,
}

// ============================================================
// GAMDL version compatibility
// ============================================================
//
// The compatibility range was previously declared via two `const`
// version strings pinned inside this file. That was brittle because:
//
//   * bumping the range required a code change rather than a
//     tool-versions.toml bump, and
//   * the frontend had no way to surface the range to users, so
//     "why is this update hidden?" needed engineering support to
//     explain.
//
// Today both are fixed by delegating to `gamdl_capabilities`, which
// owns the single source of truth (`tool-versions.toml` → `[gamdl]`)
// and exposes typed classification helpers.

/// Checks whether a GAMDL version is safe to surface as an update.
///
/// Thin wrapper over [`gamdl_capabilities::should_offer_upgrade`] kept
/// so the surrounding `check_gamdl_update` call site stays readable.
/// Returns `false` only for unparseable version strings. Above-ceiling
/// versions DO pass — the "untested" state is communicated via the
/// separate [`ComponentUpdate::is_untested`] field rather than by
/// hiding the update entirely. See `gamdl_capabilities.rs` for the
/// rationale.
fn is_gamdl_compatible(version: &str) -> bool {
    gamdl_capabilities::should_offer_upgrade(version)
}

// ============================================================
// GAMDL wheel-compatibility check (no_compatible_wheel)
// ============================================================
//
// GAMDL 3.8.2 (2026-07-09) shipped a compiled Rust extension and
// published only a single platform wheel
// (`cp310-cp310-manylinux_2_34_x86_64`) plus an sdist. MeedyaDL's
// bundled python-build-standalone runtime is CPython 3.12
// (`python_manager::PYTHON_VERSION`), which doesn't match that wheel's
// ABI tag and has no compiler toolchain to build the sdist — so
// `pip install gamdl==3.8.2` on a MeedyaDL install is guaranteed to
// fail, slowly and confusingly. This section detects that situation
// ahead of time so the Updates page can disable the doomed upgrade
// button instead of letting the user click it.

/// Derives a CPython wheel-tag prefix (e.g. `cp312`) from a
/// dotted version string (e.g. `3.12.8`).
///
/// Pure/no I/O so the bundled-interpreter → wheel-tag mapping stays
/// correct automatically if `python_manager::PYTHON_VERSION` is ever
/// bumped, without needing a second hardcoded constant here. Only the
/// major and minor components are used — wheel ABI tags never encode
/// the patch version (`cp312`, not `cp3128`).
fn derive_cpython_tag(python_version: &str) -> String {
    let mut parts = python_version.split('.');
    let major = parts.next().unwrap_or("3");
    let minor = parts.next().unwrap_or("0");
    format!("cp{major}{minor}")
}

/// Returns `true` if at least one of the given wheel filenames is
/// installable on an interpreter tagged `cpython_tag`, running on a
/// platform whose wheel filename must contain every substring in
/// `platform_tags`.
///
/// A `.whl` filename is considered installable if either:
/// - it contains `py3-none-any` — a universal wheel, platform- and
///   ABI-independent, so it's always compatible (short-circuits the
///   platform check entirely), OR
/// - it contains `cpython_tag` (e.g. `cp312`) OR `abi3` (the stable ABI,
///   forward-compatible across CPython minors) **AND** it contains every
///   substring in `platform_tags`.
///
/// The platform check matters because a compiled-extension release (like
/// GAMDL 3.8.2, which ships a Rust extension) can publish an `abi3` wheel
/// for most platforms while omitting one entirely (Linux ARMv7) — without
/// the platform gate, the presence of an `abi3` wheel for *any* other
/// platform would wrongly mark the release as installable everywhere.
///
/// An empty `platform_tags` slice means "platform unknown" (see
/// [`wheel_platform_tags()`]) — the `.all()` over an empty slice is
/// vacuously `true`, so the platform gate degrades to a no-op and this
/// falls back to the pre-platform-aware ABI/py3 check. This is the safe
/// default: an unrecognised compile target should never falsely flag a
/// release as incompatible.
///
/// Non-wheel distributions (sdists, `.tar.gz`) are ignored — only a
/// `.whl` file skips the "build from source" path pip would otherwise
/// fall back to.
///
/// Pure function (no I/O) so it's independently unit-testable; the
/// caller fetches `filenames` from PyPI and is responsible for
/// defaulting to "compatible" (`false` for `no_compatible_wheel`) on
/// any network/parse error, so a transient PyPI hiccup never produces
/// a false alarm.
fn has_compatible_wheel<S: AsRef<str>>(
    filenames: &[S],
    cpython_tag: &str,
    platform_tags: &[&str],
) -> bool {
    filenames.iter().any(|f| {
        let f = f.as_ref();
        f.ends_with(".whl")
            && (f.contains("py3-none-any")
                || ((f.contains(cpython_tag) || f.contains("abi3"))
                    && platform_tags.iter().all(|tag| f.contains(tag))))
    })
}

/// Returns the filename substrings a `.whl` file must contain to be
/// considered installable on the current compile target's OS/architecture.
///
/// Mirrors the `cfg!()` dispatch pattern used by
/// [`get_platform_asset_patterns()`] below, but targets PyPI wheel
/// filename conventions
/// (`{name}-{version}-{python_tag}-{abi_tag}-{platform_tag}.whl`) instead
/// of GitHub release asset names. Every substring in the returned slice
/// must be present in a wheel filename (`has_compatible_wheel` ANDs
/// them) — e.g. Linux x86_64 needs both `linux` and `x86_64` to
/// distinguish `manylinux_2_34_x86_64` from `manylinux_2_34_aarch64`.
///
/// The Linux ARMv7 case is the reason this function exists: GAMDL 3.8.2
/// publishes `abi3` wheels for macOS, both Windows arches, and both
/// 64-bit Linux arches, but ships **no** wheel at all for Linux ARMv7 —
/// so `linux_armv7l` never appears in the release's filename list and
/// this platform is correctly left unmatched.
///
/// Returns an empty slice for an unrecognised target; callers should
/// treat that as "platform unknown, don't gate on it" rather than
/// "no platform matches" — see the empty-slice handling in
/// [`has_compatible_wheel`].
fn wheel_platform_tags() -> &'static [&'static str] {
    if cfg!(target_os = "macos") {
        // Universal2/fat wheels use a single `macosx` prefix regardless
        // of arch (e.g. `macosx_11_0_arm64.macosx_10_12_universal2`).
        &["macosx"]
    } else if cfg!(target_os = "windows") {
        if cfg!(target_arch = "aarch64") {
            &["win_arm64"]
        } else {
            // x86_64 (also works on ARM64 via Windows emulation)
            &["win_amd64"]
        }
    } else if cfg!(target_os = "linux") {
        if cfg!(target_arch = "aarch64") {
            &["linux", "aarch64"]
        } else if cfg!(target_arch = "arm") {
            // 32-bit ARM (Raspberry Pi 32-bit etc.) — manylinux wheel
            // tags spell this `linux_armv7l`.
            &["linux", "armv7"]
        } else {
            // x86_64
            &["linux", "x86_64"]
        }
    } else {
        // Unknown platform — don't gate on it (see doc comment above).
        &[]
    }
}

/// Fetches the list of distribution filenames PyPI has published for a
/// specific GAMDL release (wheels and sdists alike).
///
/// Queries `https://pypi.org/pypi/gamdl/{version}/json` (the
/// version-scoped PyPI JSON API — distinct from the package-level
/// endpoint `check_latest_gamdl_version` uses, which only returns the
/// latest version string, not per-release file lists) and extracts the
/// `filename` field of every entry in the `urls` array.
///
/// # Errors
/// Returns `Err` on network failure, a non-2xx HTTP response, or a
/// response body that doesn't parse as the expected JSON shape. Callers
/// treat this as "unknown compatibility" and default to not flagging
/// the release, per the "never false-alarm on a transient failure"
/// policy documented on [`ComponentUpdate::no_compatible_wheel`].
async fn fetch_gamdl_release_wheel_filenames(version: &str) -> Result<Vec<String>, String> {
    let url = format!("https://pypi.org/pypi/gamdl/{version}/json");

    // Matches the timeout/User-Agent convention used by the sibling
    // per-package PyPI lookup in `pip_engine_service::check_latest_pypi_version`.
    let client = crate::utils::http_client::build_simple(10)?;

    let response = client
        .get(&url)
        .header("User-Agent", crate::utils::http_client::APP_USER_AGENT)
        .send()
        .await
        .map_err(|e| format!("PyPI request failed for gamdl {version}: {e}"))?;

    if !response.status().is_success() {
        return Err(format!(
            "PyPI returned HTTP {} for gamdl {version}",
            response.status()
        ));
    }

    let json: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse PyPI response for gamdl {version}: {e}"))?;

    let filenames = json["urls"]
        .as_array()
        .ok_or_else(|| format!("PyPI response for gamdl {version} has no 'urls' array"))?
        .iter()
        .filter_map(|entry| {
            entry["filename"]
                .as_str()
                .map(std::string::ToString::to_string)
        })
        .collect();

    Ok(filenames)
}

/// Does this string actually look like a version number?
///
/// # Why this has to be asked before comparing anything
///
/// Reading a helper programme's version is not allowed to fail. If the
/// programme runs but prints something unexpected, the reader hands back
/// the first line it printed, whatever that line says. And
/// [`parse_base_semver`] below turns anything it cannot read into
/// **0.0.0** — which is older than every real version. So an error
/// message compares as "very old indeed", and the app confidently
/// reports that an update is available, for ever.
///
/// That is not a thought experiment. An independent reviewer downloaded
/// what this app actually installs for MP4Box on Linux and found the
/// archive needs a shared library it does not contain and that almost no
/// system has yet. On such a machine the programme exits with a loader
/// error, that error text becomes the "version", and the Updates page
/// shows "Newer version available" with the loader error printed where
/// the version number belongs. Pressing Update re-fetches the identical
/// broken archive and the row comes straight back. It never resolves and
/// it never goes quiet.
///
/// So: anything that is not a version is treated as "could not check"
/// rather than "out of date" — the honest answer, and one this app
/// already has a way to say. What counts as a version is decided by
/// [`normalised_version`]: numbers separated by dots, then any suffix.
/// Real tools print `1.6.0`, `26.07.0`, `v26.05`, `2.4` and `1.6.0-641`,
/// and all of those pass.
///
/// (This used to check only the FIRST number and be "deliberately lenient
/// about everything after it", which let `2.unknown` through to be
/// compared as 2.0.0. The comparison now uses the same reading as this
/// check.)
pub(crate) fn looks_like_a_version(v: &str) -> bool {
    normalised_version(v).is_some()
}

/// The ONE reading of a version string used both to decide whether it is
/// a version and to compare it. `None` when it is not a version.
///
/// Trims spaces and a leading "v", then requires the part before any
/// suffix (`-`, `+`, a space, `_`, `(`) to be numbers separated by dots:
/// "2.6.1", "1.6.0-641", "v0.3.0", "24.12", "0.5.1-beta".
///
/// # Why one function, and why every part
///
/// The readability check used to look only at the FIRST part and to strip
/// the "v" for itself, while the comparison was then handed the ORIGINAL
/// string. So "v2.6.0" passed the check and was then compared as 0.0.0,
/// and "2.unknown" passed and was compared as 2.0.0 — each a confident
/// wrong answer (Codex, batch-5 review round 2). Now the string that is
/// checked is exactly the string that is compared.
pub(crate) fn normalised_version(v: &str) -> Option<String> {
    let trimmed = v.trim().trim_start_matches(['v', 'V']);
    // Drop build labels and trailing notes ("+build", " (…)", "_x"): they
    // never make one version newer than another, and the comparison below
    // would misread them — "2.6.1+build" was compared as 2.6.0 and so
    // offered an "update" to 2.6.1 (Codex, follow-up review of 360ea73e).
    // A "-" suffix is KEPT: it marks a pre-release, which the comparison
    // does understand.
    let kept = trimmed
        .split(['+', ' ', '_', '('])
        .next()
        .unwrap_or_default();
    let base = kept.split('-').next().unwrap_or_default();
    let every_part_is_a_number = !base.is_empty()
        && base
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()));
    every_part_is_a_number.then(|| kept.to_string())
}

/// Is this what a helper programme prints when it RAN and reported
/// itself? A version number — or FFmpeg's "nightly", which is how the
/// version reader reports a BtbN build whose banner has no number.
///
/// The version reader returns whatever a programme printed, even an
/// error, as a "success". So a programme that cannot start still hands
/// back text. This is the test for whether that text is a real reading.
pub(crate) fn is_a_real_version_reading(v: &str) -> bool {
    v == "nightly" || looks_like_a_version(v)
}

/// What comparing an installed version against the latest one came to.
///
/// There are three answers, not two, and the third is the one this app
/// kept getting wrong: **nobody could tell**. Before this existed the
/// code asked a yes/no question, so "could not tell" had to come back
/// as one of the other two — and it came back as "yes, out of date",
/// because an unreadable version reads as 0.0.0.
#[derive(Debug, PartialEq, Eq)]
enum VersionVerdict {
    /// The installed string is not a version at all, so no comparison
    /// is possible.
    Unreadable,
    /// The installed version is fine, but the LATEST one — a release tag
    /// or the mirror's entry — is missing or not a version. Nothing can be
    /// compared, so "nothing newer" would be a guess (Codex, batch-5
    /// review, finding 4: only the installed side used to be checked).
    LatestUnreadable,
    /// Compared properly: there is something newer.
    UpdateAvailable,
    /// Compared properly and nothing is newer — or nothing is installed
    /// at all (the Tools page handles that case). An unreadable latest
    /// version is NOT this: it has its own answer, `LatestUnreadable`.
    NothingNewer,
}

/// The one place this app decides whether a helper programme is out of
/// date.
///
/// # Why it is a function rather than two comparisons
///
/// There are two routes to this decision — a tool tracked through its
/// own GitHub releases, and a tool tracked only through the MeedyaSuite
/// mirror — and they used to make the comparison separately. Adding the
/// unreadable-version check to one and not the other would have been
/// exactly the fault this project keeps finding: a rule that guards one
/// door and not the one beside it. Both routes now call this, so the
/// check cannot be present in one and missing from the other.
///
/// It also means the decision can be tested without a network call,
/// which the two original comparison sites could not be.
fn compare_installed_against_latest(
    installed: Option<&str>,
    latest: Option<&str>,
) -> VersionVerdict {
    let Some(installed) = installed else {
        // Nothing installed. Not an error, and not an update either —
        // the Tools page handles "not installed" separately.
        return VersionVerdict::NothingNewer;
    };

    // Compare exactly what was checked — see normalised_version.
    let Some(installed) = normalised_version(installed) else {
        return VersionVerdict::Unreadable;
    };

    match latest.and_then(normalised_version) {
        Some(latest) => {
            if is_newer(&installed, &latest) {
                VersionVerdict::UpdateAvailable
            } else {
                VersionVerdict::NothingNewer
            }
        }
        None => VersionVerdict::LatestUnreadable,
    }
}

/// Parses the `(major, minor, patch)` base version out of a version string,
/// ignoring any pre-release suffix (everything from the first `-` onward).
///
/// Missing or unparseable parts default to 0, making this forgiving of
/// version strings like "2.0" (treated as 2.0.0) or "v2.1" (0.0.0 — the
/// leading "v" makes the major segment unparseable, matching the pre-#C-fix
/// behaviour so plain-semver callers see no change).
///
/// Splitting off the suffix BEFORE splitting on `.` is the fix for the core
/// bug this module shipped with: `"1.12.0-alpha.38".split('.')` yields
/// `["1", "12", "0-alpha", "38"]`, and `"0-alpha".parse::<u32>()` fails —
/// silently coercing the patch component to 0 and making every pre-release
/// of a given base version compare equal to every other. Stripping the
/// suffix first means the base-tuple comparison is unaffected by whatever
/// pre-release label follows it.
fn parse_base_semver(v: &str) -> (u32, u32, u32) {
    let base = v.split('-').next().unwrap_or(v);
    let parts: Vec<&str> = base.split('.').collect();
    let major = parts.first().and_then(|p| p.parse().ok()).unwrap_or(0);
    let minor = parts.get(1).and_then(|p| p.parse().ok()).unwrap_or(0);
    let patch = parts.get(2).and_then(|p| p.parse().ok()).unwrap_or(0);
    (major, minor, patch)
}

/// Extracts the numeric counter from a pre-release suffix (e.g. the `38` in
/// `"1.12.0-alpha.38"`). Returns 0 for a stable version (no `-` present) or
/// a suffix with no parseable second segment (e.g. a bare `"-rc"`).
fn extract_prerelease_counter(v: &str) -> u32 {
    match v.split_once('-') {
        Some((_, suffix)) => suffix
            .split('.')
            .nth(1)
            .and_then(|p| p.parse().ok())
            .unwrap_or(0),
        None => 0,
    }
}

/// Compares two semver-ish version strings and returns true if `latest` is
/// strictly newer than `current`.
///
/// Pre-release aware (fixes the bug where consecutive prereleases sharing a
/// base version — e.g. `"1.12.0-alpha.37"` -> `"1.12.0-alpha.38"` — always
/// compared equal, since the naive `.split('.')` parse coerced the "0-alpha"
/// patch segment to 0 for both sides). Comparison proceeds in three tiers,
/// each only consulted when the previous tier is equal:
///
/// 1. **Base version** `(major, minor, patch)`, via [`parse_base_semver`].
///    A stable release always outranks any pre-release of an *older* base
///    (e.g. `"1.13.0-alpha.1"` beats `"1.12.0"`).
/// 2. **Channel rank**, via the existing [`UpdateChannel::from_tag`]
///    ordering (`Alpha < Beta < Rc < Stable`) — reused rather than
///    reimplemented so the two "which pre-release is more stable" notions
///    in this codebase can never drift apart. A stable release of the same
///    base outranks any pre-release of that base (e.g. `"1.12.0"` beats
///    `"1.12.0-alpha.38"`).
/// 3. **Pre-release counter**, via [`extract_prerelease_counter`] — the
///    trailing `.N` on same-channel pre-releases of the same base (e.g.
///    `alpha.38` beats `alpha.37`).
///
/// This function is shared by every version-comparison call site in this
/// module (GAMDL, the app itself, Python, pip engines, and binary tools) —
/// changing its behaviour affects all of them. Plain semver strings with no
/// pre-release suffix behave exactly as before this fix (tier 1 alone
/// decides, since tiers 2/3 both evaluate to "equal" for two stable
/// strings).
///
/// Examples:
/// - `is_newer("1.0.0", "1.0.1")` => true (patch bump)
/// - `is_newer("1.0.0", "1.0.0")` => false (same version)
/// - `is_newer("2.0.0", "1.9.9")` => false (downgrade)
/// - `is_newer("1.12.0-alpha.37", "1.12.0-alpha.38")` => true (counter bump)
/// - `is_newer("1.12.0-alpha.38", "1.12.0")` => true (stable outranks prerelease of same base)
/// - `is_newer("1.12.0", "1.13.0-alpha.1")` => true (newer base outranks channel/counter)
fn is_newer(current: &str, latest: &str) -> bool {
    let c_base = parse_base_semver(current);
    let l_base = parse_base_semver(latest);
    if l_base != c_base {
        // Rust's tuple comparison is lexicographic: major, then minor, then patch.
        return l_base > c_base;
    }

    // Same base version — the more stable channel wins (Stable > Rc > Beta > Alpha).
    let c_channel = UpdateChannel::from_tag(current);
    let l_channel = UpdateChannel::from_tag(latest);
    if l_channel != c_channel {
        return l_channel > c_channel;
    }

    // Same base version AND same channel — compare the trailing counter
    // (e.g. alpha.37 vs alpha.38).
    extract_prerelease_counter(latest) > extract_prerelease_counter(current)
}

// ============================================================
// Platform asset validation
// ============================================================

/// Returns the expected asset name substrings for the current platform.
///
/// These patterns are matched against GitHub release asset names to verify
/// that a downloadable binary exists for the user's OS and architecture.
/// Uses compile-time `cfg!()` macros, so only the current platform's
/// patterns are included in the binary.
///
/// ## Asset Naming Convention (from release.yml)
///
/// | Platform          | Pattern(s)                                    |
/// |-------------------|-----------------------------------------------|
/// | macOS ARM64       | `_aarch64.dmg`, `_aarch64.app.tar.gz`         |
/// | Windows x64       | `_x64-setup.exe`                              |
/// | Windows ARM64     | `_arm64-setup.exe`                             |
/// | Linux x64         | `_amd64.deb`, `_amd64.AppImage`               |
/// | Linux ARM64       | `_arm64.deb`                                  |
/// | Linux `ARMv7`       | `_armv7.deb`                                  |
///
/// # Returns
/// A list of substrings that should appear in at least one asset name.
/// Any single match is sufficient (the patterns are OR'd, not AND'd).
fn get_platform_asset_patterns() -> Vec<&'static str> {
    let (os, arch) = get_updater_os_arch();
    if let Some(only) = pacman_asset_patterns(os, arch, InstallKind::current()) {
        return only;
    }
    if cfg!(target_os = "macos") {
        // macOS currently only ships ARM64 (Apple Silicon).
        // The .dmg is the user-facing installer; the .app.tar.gz is the
        // Tauri updater artifact (used by in-app updates).
        vec!["_aarch64.dmg", "_aarch64.app.tar.gz"]
    } else if cfg!(target_os = "windows") {
        if cfg!(target_arch = "aarch64") {
            vec!["_arm64-setup.exe"]
        } else {
            // x86_64 (also works on ARM64 via Windows emulation)
            vec!["_x64-setup.exe"]
        }
    } else if cfg!(target_os = "linux") {
        if cfg!(target_arch = "aarch64") {
            vec!["_arm64.deb"]
        } else if cfg!(target_arch = "arm") {
            vec!["_armv7.deb", "_armhf.deb"]
        } else {
            // x86_64
            vec!["_amd64.deb", "_amd64.AppImage"]
        }
    } else {
        // Unknown platform — no expected assets, so the check will fail
        // gracefully (update won't be shown).
        vec![]
    }
}

/// The file-name patterns for a copy installed from the Arch Linux package:
/// ONLY the package itself, or `None` for every other kind of install.
///
/// The patterns are OR'd, so adding the package to the Intel/AMD Linux list
/// would be no use: the `.deb` would satisfy it and the banner would show with
/// no package to install (#1504).
fn pacman_asset_patterns(os: &str, arch: &str, kind: InstallKind) -> Option<Vec<&'static str>> {
    app_install_kind::updater_key(os, arch, kind).map(|_| vec!["_x86_64.pkg.tar.zst"])
}

/// What the Updates page says about the app when this is an Arch-package copy
/// and the release has no package for it; `None` for every other install.
fn no_package_reason(kind: InstallKind) -> Option<String> {
    let (os, arch) = get_updater_os_arch();
    app_install_kind::updater_key(os, arch, kind)
        .map(|_| app_install_kind::NO_PACKAGE_REASON.to_string())
}

/// Checks whether a GitHub release has downloadable assets for the current platform.
///
/// Performs two checks:
/// 1. **Updater manifest**: The `latest.json` file must exist. This is the
///    Tauri updater manifest that contains platform-specific download URLs
///    and signature hashes. Without it, the in-app updater cannot function.
/// 2. **Platform binary**: At least one asset must match the current OS/arch
///    patterns from [`get_platform_asset_patterns()`]. This ensures the user's
///    platform build actually succeeded.
///
/// ## Why Both Checks?
///
/// - `latest.json` missing → release was just created, no builds completed yet
/// - `latest.json` exists but no platform asset → other platforms built, but
///   this platform's build failed (e.g., macOS DMG bundling error)
///
/// # Arguments
/// * `assets` - The `assets` array from the GitHub Releases API response.
///   Each element is a JSON object with at least a `name` field.
///
/// # Returns
/// `true` if both the updater manifest and a platform-specific asset exist.
fn has_platform_assets(assets: Option<&Vec<serde_json::Value>>) -> bool {
    let Some(assets) = assets else {
        log::debug!("Release has no assets array");
        return false;
    };

    if assets.is_empty() {
        log::debug!("Release has an empty assets array");
        return false;
    }

    // Collect asset names for matching.
    let asset_names: Vec<&str> = assets.iter().filter_map(|a| a["name"].as_str()).collect();

    // Check 1: The Tauri updater manifest must exist.
    let has_manifest = asset_names.contains(&"latest.json");
    if !has_manifest {
        log::info!(
            "Release has {} assets but no latest.json manifest — builds may still be in progress",
            asset_names.len()
        );
        return false;
    }

    // Check 2: At least one asset must match the current platform.
    let patterns = get_platform_asset_patterns();
    if patterns.is_empty() {
        // Unknown platform — can't verify, assume unavailable.
        log::debug!("No platform asset patterns defined for this target");
        return false;
    }

    let has_platform = asset_names
        .iter()
        .any(|name| patterns.iter().any(|pattern| name.contains(pattern)));

    if !has_platform {
        log::info!(
            "Release has latest.json but no assets matching platform patterns {patterns:?} — \
             this platform's build may have failed"
        );
    }

    has_platform
}

/// Returns the operating system and processor names, in the spelling the
/// updater manifest uses, for the machine this build runs on.
///
/// The manifest names its entries `{os}-{arch}` (a bare entry) or
/// `{os}-{arch}-{installer}` (for example `linux-aarch64-deb`). The 32-bit ARM
/// Linux build is named `armv7`.
pub(crate) fn updater_os_arch() -> (&'static str, &'static str) {
    get_updater_os_arch()
}

fn get_updater_os_arch() -> (&'static str, &'static str) {
    let os = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "unknown"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else if cfg!(target_arch = "arm") {
        "armv7"
    } else if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else {
        "unknown"
    };
    (os, arch)
}

/// Says whether the update manifest offers anything for this operating system
/// and processor: the bare `{os}-{arch}` entry, or any installer-specific
/// entry such as `linux-aarch64-deb` or `windows-x86_64-nsis`.
///
/// The manifest does not write a bare entry for every platform (the Linux ARM
/// builds only have `-deb` and `-rpm` entries), so asking for the bare name
/// alone wrongly hid updates from those users (#1576). This only decides
/// whether to show the banner; which file the updater downloads is unchanged.
#[cfg(test)]
fn manifest_has_update_for<'a>(
    keys: impl IntoIterator<Item = &'a str>,
    os: &str,
    arch: &str,
) -> bool {
    manifest_has_update_for_kind(keys, os, arch, InstallKind::Other)
}

/// Like [`manifest_has_update_for`], but aware of how this copy was installed.
///
/// A copy installed from the Arch package asks the add-on for exactly one
/// entry, so the banner needs exactly that entry: any other Linux entry would
/// show an update the app then could not take (#1504). Every other kind of
/// install keeps the rule above.
fn manifest_has_update_for_kind<'a>(
    keys: impl IntoIterator<Item = &'a str>,
    os: &str,
    arch: &str,
    kind: InstallKind,
) -> bool {
    if let Some(exact) = app_install_kind::updater_key(os, arch, kind) {
        return keys.into_iter().any(|k| k == exact);
    }
    let bare = format!("{os}-{arch}");
    let with_installer = format!("{bare}-");
    keys.into_iter()
        .any(|k| k == bare || k.starts_with(&with_installer))
}

/// Downloads and parses `latest.json` from a release to verify it contains
/// a download entry for the current platform.
///
/// This catches the race condition where parallel CI builds each overwrite
/// `latest.json` — the last build to finish wins, and its manifest may only
/// contain that platform's entry. Without this check, the update banner would
/// appear even though the Tauri updater would fail with "no update found".
///
/// # Arguments
/// * `client` - Pre-configured HTTP client (reused from the update check call)
/// * `tag` - Release tag (e.g., "v0.29.0")
///
/// # Returns
/// `true` if `latest.json` contains a `platforms.{key}` entry for this platform,
/// `false` if the manifest is missing the entry, unparseable, or unreachable.
async fn verify_manifest_has_platform(client: &reqwest::Client, tag: &str) -> bool {
    let (os, arch) = get_updater_os_arch();
    let platform_key = format!("{os}-{arch}");

    let response = match get_first_ok_for_app_repo(client, |slug| {
        format!("https://github.com/{slug}/releases/download/{tag}/latest.json")
    })
    .await
    {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            log::warn!(
                "Failed to download latest.json for {tag}: HTTP {}",
                r.status()
            );
            // If we can't download it, don't suppress the update — let the
            // user try and get a proper error from the Tauri updater.
            return true;
        }
        Err(e) => {
            log::warn!("Failed to download latest.json for {tag}: {e}");
            return true;
        }
    };

    let json: serde_json::Value = match response.json().await {
        Ok(j) => j,
        Err(e) => {
            log::warn!("Failed to parse latest.json for {tag}: {e}");
            return true;
        }
    };

    // Check if the platforms object contains the current platform key
    let has_platform = manifest_has_update_for_kind(
        json.get("platforms")
            .and_then(|p| p.as_object())
            .into_iter()
            .flat_map(|obj| obj.keys().map(|k| k.as_str())),
        os,
        arch,
        InstallKind::current(),
    );

    if has_platform {
        log::debug!("latest.json for {tag} contains platform entry for {platform_key}");
    } else {
        let available: Vec<&str> = json
            .get("platforms")
            .and_then(|p| p.as_object())
            .map(|obj| obj.keys().map(|k| k.as_str()).collect())
            .unwrap_or_default();
        log::warn!(
            "latest.json for {tag} is missing platform {platform_key} \
             (available: {available:?})"
        );
    }

    has_platform
}

// ============================================================
// Update check functions
// ============================================================

/// Checks for updates to all application components.
///
/// Runs every check one after another — GAMDL, then the app, then
/// Python, then votify and each other enabled pip engine, then the
/// external tools with a known GitHub repo — and returns a combined
/// result. Non-fatal errors are collected rather than causing the
/// entire check to fail, so one component's failure never hides the
/// others' results.
///
/// # Arguments
/// * `app` - Tauri app handle for version info and path resolution
/// * `check_pre_releases` - Whether to include pre-release versions when
///   checking for app updates. When true, queries all recent GitHub releases
///   (including betas/RCs); when false, only checks the latest stable release.
/// * `developer_previews` - Whether developer access is on. Without it, the
///   engines of developer-only preview services (votify, for Spotify) are
///   not checked -- see [`pip_engines_offered`].
pub async fn check_all_updates(
    app: &AppHandle,
    check_pre_releases: bool,
    user_channel: UpdateChannel,
    developer_previews: bool,
) -> UpdateCheckResult {
    let mut components = Vec::new();
    let mut errors = Vec::new();

    // Check GAMDL updates via PyPI JSON API.
    // This is the most important check since GAMDL receives frequent updates.
    match check_gamdl_update(app).await {
        Ok(update) => components.push(update),
        Err(e) => {
            errors.push(format!("GAMDL check failed: {e}"));
            components.push(check_did_not_complete("GAMDL", None));
        }
    }

    // Check for app self-updates via GitHub Releases API.
    // Compares the running app version against the latest GitHub release tag.
    // When check_pre_releases is true, includes beta/RC releases in the check.
    // `user_channel` is used to filter out releases that don't match the user's
    // subscribed stability tier (e.g., a beta user won't see nightly builds).
    match check_app_update(app, check_pre_releases, user_channel).await {
        Ok(update) => components.push(update),
        Err(e) => {
            errors.push(format!("App update check failed: {e}"));
            components.push(check_did_not_complete("MeedyaDL", None));
        }
    }

    // Check Python runtime update by comparing the installed version
    // against the target version defined in python_manager.rs constants.
    match check_python_update(app).await {
        Ok(update) => components.push(update),
        Err(e) => {
            errors.push(format!("Python check failed: {e}"));
            components.push(check_did_not_complete("Python Runtime", None));
        }
    }

    // Check all enabled pip-based engines from engines.toml for updates.
    // Skips GAMDL (already checked above), disabled engines, and -- without
    // developer access -- the engines of developer-only previews.
    for (name, package) in pip_engines_offered(get_enabled_pip_engines(), developer_previews) {
        // Skip GAMDL — already checked with its own compatibility gate
        if package == "gamdl" {
            continue;
        }

        // votify (A4) also gets its own dedicated check — it has a real
        // `tool-versions.toml` support window (like GAMDL), unlike the
        // other pip engines this loop still routes through the generic
        // `check_pip_engine_update` (yt-dlp, ofscraper, …).
        let result = if package == "votify" {
            check_votify_update(app).await
        } else {
            check_pip_engine_update(app, &name, &package).await
        };

        match result {
            Ok(update) => components.push(update),
            Err(e) => {
                errors.push(format!("{name} check failed: {e}"));
                // votify's own check names itself "votify"; the rest use
                // the engine's display name. Match whichever the normal
                // entry would have used, so a dismissal carries over.
                let shown_as = if package == "votify" {
                    "votify"
                } else {
                    name.as_str()
                };
                components.push(check_did_not_complete(shown_as, None));
            }
        }
    }

    // Check external tools for updates (#273).
    //
    // Originally only FFmpeg and N_m3u8DL-RE were checked here — and
    // FFmpeg's check could never actually find an update, because it
    // compared against BtbN's release tag, which is permanently the
    // literal word "latest" with no version number in it at all. That
    // left exactly one of the five required tools genuinely checked.
    // Below: N_m3u8DL-RE keeps its existing GitHub-release comparison;
    // FFmpeg gets a dedicated build-date comparison (see
    // `check_ffmpeg_update()`); MP4Box, mp4decrypt, and MediaInfo — the
    // three that had no check at all — get one each, each compared
    // against whichever source actually means something for that tool
    // (see `check_mp4box_update()` and `check_mirror_only_tool_update()`).
    if crate::services::dependency_manager::get_tool_binary_path(app, "ffmpeg").exists() {
        match check_ffmpeg_update(app).await {
            Ok(update) => components.push(update),
            Err(e) => {
                log::debug!("FFmpeg update check failed: {e}");
                components.push(check_did_not_complete("FFmpeg", Some("ffmpeg")));
            }
        }
    }

    let github_tool_checks = [("nm3u8dlre", "nilaoda/N_m3u8DL-RE", "N_m3u8DL-RE")];
    for (tool_id, repo, display_name) in &github_tool_checks {
        let binary = crate::services::dependency_manager::get_tool_binary_path(app, tool_id);
        if binary.exists() {
            match check_github_tool_update(app, tool_id, repo, display_name).await {
                Ok(update) => components.push(update),
                Err(e) => {
                    log::debug!("Tool update check failed for {tool_id}: {e}");
                    components.push(check_did_not_complete(display_name, Some(tool_id)));
                }
            }
        }
    }

    if crate::services::dependency_manager::get_tool_binary_path(app, "mp4box").exists() {
        match check_mp4box_update(app).await {
            Ok(update) => components.push(update),
            Err(e) => {
                log::debug!("MP4Box update check failed: {e}");
                components.push(check_did_not_complete("MP4Box", Some("mp4box")));
            }
        }
    }

    if crate::services::dependency_manager::get_tool_binary_path(app, "mp4decrypt").exists() {
        match check_mirror_only_tool_update(
            app,
            "mp4decrypt",
            "mp4decrypt",
            "mp4decrypt",
            crate::services::dependency_manager::normalize_bento4_version,
        )
        .await
        {
            Ok(update) => components.push(update),
            Err(e) => {
                log::debug!("mp4decrypt update check failed: {e}");
                components.push(check_did_not_complete("mp4decrypt", Some("mp4decrypt")));
            }
        }
    }

    if crate::services::dependency_manager::get_tool_binary_path(app, "mediainfo").exists() {
        match check_mirror_only_tool_update(
            app,
            "mediainfo",
            "mediainfo",
            "MediaInfo",
            crate::services::dependency_manager::normalize_mediainfo_version,
        )
        .await
        {
            Ok(update) => components.push(update),
            Err(e) => {
                log::debug!("MediaInfo update check failed: {e}");
                components.push(check_did_not_complete("MediaInfo", Some("mediainfo")));
            }
        }
    }

    // Aggregate: an update is "available" only if it's both newer AND compatible.
    // This prevents the UI from showing incompatible GAMDL versions as available.
    let has_updates = components
        .iter()
        .any(|c| c.update_available && c.is_compatible);

    // Check for rollback opportunity (#267): when the current version is a
    // pre-release, fetch the latest stable release for rollback.
    let current_version = app.package_info().version.to_string();
    // One shared rule — see `utils::version`. This site once asked only
    // half of it, so somebody on an unsuffixed pre-1.0 build was never
    // offered the way back to a finished release, which is the whole
    // point of this check. Each place used to write the rule out for
    // itself, which is exactly how the halves drifted apart.
    let is_pre = crate::utils::version::is_unfinished_build(&current_version);
    let (rollback_version, rollback_tag) = if is_pre {
        match fetch_latest_stable_release().await {
            Ok(Some((ver, tag))) => (Some(ver), Some(tag)),
            _ => (None, None),
        }
    } else {
        (None, None)
    };

    UpdateCheckResult {
        checked_at: crate::utils::time_compat::now_rfc3339(),
        has_updates,
        components,
        errors,
        rollback_version,
        rollback_tag,
    }
}

/// Fetch the latest stable (non-pre-release) GitHub release (#267).
async fn fetch_latest_stable_release() -> Result<Option<(String, String)>, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let response = get_first_ok_for_app_repo(&client, |slug| {
        format!("https://api.github.com/repos/{slug}/releases/latest")
    })
    .await
    .map_err(|e| format!("GitHub API request failed: {e}"))?;

    if !response.status().is_success() {
        return Ok(None);
    }

    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse response: {e}"))?;

    let tag = body
        .get("tag_name")
        .and_then(|v| v.as_str())
        .map(String::from);
    let version = tag.as_ref().map(|t| t.trim_start_matches('v').to_string());

    match (version, tag) {
        (Some(v), Some(t)) => Ok(Some((v, t))),
        _ => Ok(None),
    }
}

// ============================================================
// Known-bad-aware classification of the latest GAMDL release
// ============================================================
//
// Split into pure, synchronous helpers (independent-review fix) so the
// "is the newest release on PyPI something we have specifically found
// broken?" logic is unit-testable without a live PyPI/pip round trip —
// `check_gamdl_update` itself can't be unit tested directly, since it
// does real network + subprocess I/O.

/// Classifies `latest` (the newest GAMDL version PyPI reports, if any)
/// against `platform_id`'s effective tested ceiling AND the known-bad
/// list, returning `(is_untested, known_bad)`.
///
/// **Why a known-bad release is folded into `is_untested`** rather than
/// carried as its own separate boolean on `ComponentUpdate`: `is_untested`
/// already has a real behavioural consequence here, not just a badge.
/// The frontend's Upgrade button reads `update.is_untested ?
/// update.latest_version : null` (`UpdatesPage.tsx` / `UpdateBanner.tsx`)
/// — `true` makes it pass the explicit target, which routes through
/// `gamdl_service::install_gamdl(app, Some(target))` →
/// `gamdl_service::refuse_unsupported_target`, the one place that
/// actually refuses a known-bad install with a reason the user can act
/// on. Leaving `is_untested` false for a known-bad release would send
/// an ordinary Upgrade click down the bounded `pip_version_spec()` path
/// instead, which has no known-bad awareness of its own.
///
/// Before this existed, nothing in the update-check path ever consulted
/// `gamdl_capabilities::KNOWN_BAD_VERSIONS` at all: if PyPI's reported
/// "latest" version happened to BE a known-bad release (e.g. GAMDL 3.9,
/// broken for Apple's web AAC formats), it was offered exactly like any
/// ordinary, fully-tested upgrade — no warning, no badge, and an
/// ordinary Upgrade click would not have been refused either.
///
/// `platform_id` is threaded through explicitly (rather than reading
/// [`gamdl_capabilities::current_platform_id`] internally) so a test
/// can exercise a platform other than whichever one happens to run the
/// test suite.
fn classify_gamdl_latest(
    latest: Option<&str>,
    platform_id: &str,
) -> (bool, Option<&'static gamdl_capabilities::KnownBadVersion>) {
    let known_bad = latest.and_then(gamdl_capabilities::known_bad_version);
    let is_untested = known_bad.is_some()
        || latest
            .is_some_and(|v| gamdl_capabilities::is_above_ceiling_for_platform(v, platform_id));
    (is_untested, known_bad)
}

/// Is this release shut out by a limit belonging to THIS platform,
/// rather than merely above the general tested ceiling?
///
/// Returns the platform's own limit when it is, so the message can name
/// it. `None` covers both "fine here" and "above the general ceiling",
/// which is a different situation entirely: that one is installable on
/// request and is what the untested badge is for.
fn platform_specific_cap_blocks(latest: Option<&str>, platform_id: &str) -> Option<String> {
    let latest = latest?;
    // Held back, and by what — the same question the install path asks,
    // through the same function, so the two can never give a person
    // different answers.
    let cap = gamdl_capabilities::platform_held_back_at(platform_id)?;
    if crate::services::gamdl_service::is_version_at_least(cap, latest) {
        return None;
    }
    Some(cap.to_string())
}

/// Builds the `ComponentUpdate.description` sentence for a GAMDL
/// update, given the already-computed flags.
///
/// Returns `None` when no update is available. Otherwise the first
/// match wins, in this order: **no compatible wheel** (a guaranteed pip
/// failure, the hardest blocker) > **known-bad** (we know exactly what
/// is wrong and what to install instead, so say that) > **held back by
/// this platform's own ceiling** (it cannot be installed here at all) >
/// **untested** (generic "not validated yet" warning) > plain "update
/// available". A known-bad release that also has no wheel is unlikely
/// but possible; the order still makes sense, since "not installable at
/// all" is the more urgent fact.
fn gamdl_update_description(
    update_available: bool,
    no_compatible_wheel: bool,
    known_bad: Option<&gamdl_capabilities::KnownBadVersion>,
    is_untested: bool,
    platform_id: &str,
    installed: Option<&str>,
    latest: Option<&str>,
) -> Option<String> {
    if !update_available {
        return None;
    }
    Some(if no_compatible_wheel {
        "New GAMDL version available on PyPI (no compatible wheel published for this platform yet — not installable)"
            .to_string()
    } else if let Some(bad) = known_bad {
        // `known_bad_advice` is what stops this sentence naming a fix a
        // held-back platform's own install path would then refuse — see
        // its doc comment in `gamdl_capabilities`.
        //
        // The version passed as "installed" must be what the person
        // ACTUALLY HAS. An earlier version passed the broken release
        // being offered instead, reasoning that it is the one the table
        // describes — which is true and beside the point. That function
        // decides between "move back to" and "install" by comparing
        // against what is installed, so feeding it the offered version
        // made it describe a move relative to a release the person may
        // never have had: somebody on 3.8.4 was told to "move back" to
        // 3.8.5, which is forward, and somebody already on 3.8.5 was
        // told to move back to the version they were running. An
        // independent review caught it. When nothing is installed, the
        // offered release is the only version there is to talk about,
        // and the advice then reads as a plain "do not install this".
        // With nothing installed there is no "back" to move to, so the
        // lowest supported release stands in for "what you have". That
        // sends the helper down its "install this version" path instead
        // of its "move back to" one. An independent review found the
        // earlier fallback — the offered release — telling somebody with
        // no GAMDL at all to move back to a version they had never had.
        let window = gamdl_capabilities::support_window();
        let advice = gamdl_capabilities::known_bad_advice(
            bad.reason,
            bad.fixed_in,
            installed.unwrap_or(&window.minimum),
            platform_id,
        );
        format!(
            "New GAMDL version available on PyPI, but this release is known to be broken: {advice}"
        )
    } else if platform_specific_cap_blocks(latest, platform_id).is_some() {
        // Above what THIS platform can install is a different thing from
        // untested, and an independent review caught the two being told
        // apart nowhere. "Untested" invites a decision — you may install
        // it and accept the risk. This one cannot be installed here at
        // all: the install path refuses it. Saying "untested" would
        // offer a choice that does not exist.
        //
        // The test is deliberately NOT "above this platform's ceiling",
        // which was the first attempt and was wrong. On a platform with
        // no cap of its own, that ceiling IS the general one, so every
        // ordinary untested release — the whole point of the amber badge
        // — would have been declared impossible to install. The same
        // review caught that too. What makes a release genuinely
        // unreachable is a cap belonging to THIS platform, below the
        // general ceiling, that the release sits above.
        let cap = platform_specific_cap_blocks(latest, platform_id)
            .unwrap_or_else(|| gamdl_capabilities::effective_maximum_tested(platform_id));
        format!(
            "New GAMDL version available on PyPI, but it cannot be installed on {} — this \
             platform is held at {cap}. Nothing needs doing; the app stays on the version \
             that works here.",
            gamdl_capabilities::platform_display_name(platform_id),
        )
    } else if is_untested {
        // Surface the warning in the description text so it shows up
        // even in places that don't render the dedicated badge.
        "New GAMDL version available on PyPI (untested with this MeedyaDL build)".to_string()
    } else {
        "New GAMDL version available on PyPI".to_string()
    })
}

/// Checks for GAMDL updates by comparing the installed version with `PyPI`.
///
/// # Returns
/// A `ComponentUpdate` with the current and latest GAMDL versions.
async fn check_gamdl_update(app: &AppHandle) -> Result<ComponentUpdate, String> {
    // Get the currently installed GAMDL version via `pip show gamdl`.
    // Returns None if GAMDL is not installed (Python not found, or package not installed).
    // If asking fails (rather than finding nothing installed), fall back to
    // the version remembered from the last check: treating a GAMDL 4 user
    // as having nothing installed would offer them the tested 3.x release.
    let current = match gamdl_service::get_gamdl_version(app).await {
        Ok(v) => v,
        Err(_) => crate::services::gamdl_capabilities::detected_version(),
    };

    // Get the latest version from PyPI JSON API.
    // Queries https://pypi.org/pypi/gamdl/json and extracts info.version.
    // Returns None if the request failed (network error, PyPI down, etc.).
    let latest = gamdl_service::check_latest_gamdl_version(current.as_deref())
        .await
        .ok();

    // Determine if an update is available:
    // - If both current and latest are known: compare versions (latest > current)
    // - If only latest is known (not installed): treat as "update available"
    // - Otherwise: no update available
    let update_available = match (&current, &latest) {
        (Some(c), Some(l)) => is_newer(c, l),
        (None, Some(_)) => true, // Not installed = "update" available (install prompted)
        _ => false,
    };

    // Compatibility now permits any parseable semver — the strict "is
    // it inside the validated window?" check moved to `is_untested`.
    // Hiding above-ceiling versions silently meant users couldn't see
    // newly released GAMDL versions until we'd audited them; surfacing
    // them with a warning badge is the better default.
    //
    // `latest` stays within the major version the person should be
    // offered (`gamdl_service::update_major_ceiling`): 3.x for someone on
    // 3.x, 4.x only for someone who already chose GAMDL 4, never a major
    // version this build cannot start. The check below is a second line
    // for the last of those, in case that ever changes.
    let is_compatible = latest.as_ref().is_some_and(|v| {
        is_gamdl_compatible(v) && !gamdl_capabilities::is_beyond_drivable_major(v)
    });
    // See `classify_gamdl_latest`'s doc comment for the known-bad /
    // untested rationale (independent review fix — the update offer
    // used to never consult the known-bad list at all).
    let platform_id = gamdl_capabilities::current_platform_id();
    let (is_untested, known_bad) = classify_gamdl_latest(latest.as_deref(), platform_id);

    // Wheel-compatibility check (#gamdl-3.8.2-hardening): flags a
    // release that has no installable wheel for the bundled CPython
    // interpreter, which would otherwise send `pip install` down a
    // guaranteed-to-fail source build. Only attempted when there's a
    // latest version to check; any network/parse failure is logged at
    // debug and defaults to "not flagged" so a transient PyPI hiccup
    // never blocks or false-alarms the user.
    //
    // Deliberately left checking GAMDL's OWN published files only, and
    // not walking down into what GAMDL depends on. That means it does
    // NOT catch the Windows-on-ARM case that holds that platform at
    // 3.8.5 — GAMDL's own Windows ARM64 package for 3.9.1 exists and
    // is perfectly fine; the one that is missing belongs to something
    // GAMDL depends on, two levels down. Following a whole dependency
    // tree across PyPI would be a large, network-heavy change for a
    // problem the per-platform ceiling already handles properly and
    // without a single request. If this ever reports "no compatible
    // wheel" for a platform whose real problem is a dependency, the
    // fix is an entry in `[gamdl.platform_ceilings]`, not more
    // crawling here.
    let no_compatible_wheel = match &latest {
        Some(v) => match fetch_gamdl_release_wheel_filenames(v).await {
            Ok(filenames) => {
                let cpython_tag = derive_cpython_tag(python_manager::get_target_python_version());
                !has_compatible_wheel(&filenames, &cpython_tag, wheel_platform_tags())
            }
            Err(e) => {
                log::debug!("Could not determine wheel compatibility for GAMDL {v}: {e}");
                false
            }
        },
        None => false,
    };

    let description = gamdl_update_description(
        update_available,
        no_compatible_wheel,
        known_bad,
        is_untested,
        platform_id,
        current.as_deref(),
        latest.as_deref(),
    );

    // Wrapper warning (`docs/decisions/D-004`), only when there is an update.
    let (wrapper_note, wrapper_note_uncertain) = match (&current, &latest) {
        (Some(c), Some(l)) if update_available => {
            match crate::services::config_service::load_settings(app) {
                Ok(settings) => match wrapper_note_with_certainty(&settings, c, l).await {
                    Some((note, uncertain)) => (Some(note), uncertain),
                    None => (None, false),
                },
                Err(_) => (None, false),
            }
        }
        _ => (None, false),
    };

    Ok(ComponentUpdate {
        name: "GAMDL".to_string(),
        current_version: current,
        latest_version: latest.clone(),
        update_available,
        // Both of these are checked against what the package index
        // publishes, so there is no "could not tell" case here.
        not_checkable_reason: None,
        is_compatible,
        is_untested,
        no_compatible_wheel,
        description,
        release_url: latest.map(|v| format!("https://pypi.org/project/gamdl/{v}/")),
        release_body: None,
        // GAMDL updates are from PyPI, not GitHub Releases — no pre-release concept
        is_prerelease: false,
        tag_name: None,
        pip_package: Some("gamdl".to_string()),
        tool_id: None,
        // GAMDL is a managed-venv pip package, never system-PM-owned.
        managed_by: None,
        manual_update_command: None,
        wrapper_note,
        wrapper_note_uncertain,
    })
}

/// The wrapper warning (`docs/decisions/D-004`) for moving from GAMDL
/// `current` to GAMDL `target`, for the update check and for an install
/// chosen in Settings > Tools. `None` when there is nothing to warn about.
///
/// Only people who use the wrapper are warned. The wrapper's own version is
/// read only when the two GAMDL releases take different versions and it can
/// be done quickly on this computer; it never holds the caller up for long.
pub async fn wrapper_note_for_change(
    settings: &crate::models::settings::AppSettings,
    current: &str,
    target: &str,
) -> Option<String> {
    wrapper_note_with_certainty(settings, current, target)
        .await
        .map(|(note, _)| note)
}

/// Same as [`wrapper_note_for_change`], and also says whether the warning is
/// uncertain: `true` when the wrapper's version could not be read, so a
/// change is only possible, not known.
pub async fn wrapper_note_with_certainty(
    settings: &crate::models::settings::AppSettings,
    current: &str,
    target: &str,
) -> Option<(String, bool)> {
    // GAMDL 5 drops the wrapper and cookies alike, so people who use either
    // are told. There is no wrapper version to read, and nothing uncertain.
    if !gamdl_capabilities::gamdl_uses_wrapper(target) {
        let uses_cookies = settings
            .cookies_path
            .as_deref()
            .is_some_and(|path| !path.trim().is_empty());
        return wrapper_note_for(
            Some(current),
            target,
            settings.use_wrapper || uses_cookies,
            None,
        )
        .map(|note| (note, false));
    }
    if !settings.use_wrapper {
        return None;
    }
    let requirements_differ = gamdl_capabilities::wrapper_requirement_of(current)
        != gamdl_capabilities::wrapper_requirement_of(target);
    let mut reported = None;
    if requirements_differ {
        let addresses = wrapper_addresses_to_try(
            &settings.wrapper_url,
            &settings.wrapper_account_url,
            gamdl_capabilities::wrapper_era_of(current),
            gamdl_capabilities::wrapper_era_of(target),
        );
        for address in addresses {
            reported = read_local_wrapper_version(&address).await;
            if reported.is_some() {
                break;
            }
        }
    }
    wrapper_note_for(Some(current), target, true, reported.as_deref())
        .map(|note| (note, reported.is_none()))
}

/// The addresses to ask for the wrapper's version, in order (finding 1 of
/// the whole-branch review). Pure.
///
/// GAMDL 3.6 and newer use the "Wrapper URL" setting; only the original
/// wrapper (GAMDL before 3.6) uses the older account address. When the
/// Wrapper URL box is empty ("automatic"), the standard address for the
/// installed GAMDL's era is tried first, then the standard address for the
/// era the update would move to (the person may already have moved the
/// wrapper), without repeating one.
fn wrapper_addresses_to_try(
    wrapper_url: &str,
    wrapper_account_url: &str,
    installed: Option<gamdl_capabilities::WrapperEra>,
    target: Option<gamdl_capabilities::WrapperEra>,
) -> Vec<String> {
    use crate::utils::wrapper_address::effective_wrapper_url;
    if installed == Some(gamdl_capabilities::WrapperEra::V1) {
        return vec![wrapper_account_url.to_string()];
    }
    let mut out = vec![effective_wrapper_url(wrapper_url, installed)];
    if wrapper_url.trim().is_empty() {
        let other = effective_wrapper_url(wrapper_url, target);
        if !out.contains(&other) {
            out.push(other);
        }
    }
    out
}

/// How the wrapper a GAMDL release takes is named in a sentence a person
/// reads. Only meant for a version whose wrapper era is known.
fn wrapper_name_for_target(gamdl_version: &str) -> String {
    match gamdl_capabilities::wrapper_requirement_of(gamdl_version) {
        Some(r) => format!("Wrapper v2 {}", r.label()),
        None => "the original Wrapper (the older kind)".to_string(),
    }
}

/// What a person who uses the wrapper or cookies is told before moving to
/// GAMDL 5.
const GAMDL_5_SIGN_IN_NOTE: &str = "GAMDL 5 does not use the wrapper or cookies; you will sign \
                                    in with your Apple Account instead.";

/// The warning for a GAMDL update that may not take the wrapper the person
/// has (`docs/decisions/D-004`). Pure.
///
/// - `installed`: the GAMDL version in use now (`None` = not installed).
/// - `target`: the GAMDL version the update or install would give.
/// - `use_wrapper`: whether the person has the wrapper switched on (for a
///   GAMDL 5 target: the wrapper or cookies).
/// - `reported`: the version the person's wrapper reports, if it could be
///   read; `None` is said honestly as "could not read".
///
/// Returns `None` (no warning) when the wrapper is off or either GAMDL
/// version is unreadable or missing. Between two releases that use Wrapper
/// v2: with the wrapper's version read, there is a warning only when the
/// target refuses it; without it, only when the target does not take every
/// version the installed GAMDL takes. A move to or from the original
/// wrapper is a change of wrapper kind, so it warns unless the wrapper
/// already reports a version the target takes.
#[must_use]
pub fn wrapper_note_for(
    installed: Option<&str>,
    target: &str,
    use_wrapper: bool,
    reported: Option<&str>,
) -> Option<String> {
    if !use_wrapper {
        return None;
    }
    let installed = installed?;
    let from = gamdl_capabilities::wrapper_era_of(installed)?;
    if !gamdl_capabilities::gamdl_uses_wrapper(target) {
        return Some(GAMDL_5_SIGN_IN_NOTE.to_string());
    }
    let to = gamdl_capabilities::wrapper_era_of(target)?;
    let from_requirement = gamdl_capabilities::wrapper_requirement_of(installed);
    let to_requirement = gamdl_capabilities::wrapper_requirement_of(target);
    // Both on the original wrapper: it reports no version and nothing moves.
    if from == gamdl_capabilities::WrapperEra::V1 && to == from {
        return None;
    }
    match (reported, &to_requirement) {
        (Some(r), Some(takes)) if takes.accepts(r) => return None,
        (Some(_), _) => {}
        (None, Some(takes)) => {
            if from_requirement
                .as_ref()
                .is_some_and(|had| takes.includes(had))
            {
                return None;
            }
        }
        (None, None) => {}
    }
    let needs = wrapper_name_for_target(target);
    let consequence = match reported {
        Some(r) => format!(
            "Your wrapper reports version {r}. Downloads that use the wrapper will stop until \
             the wrapper is changed to match, so change both at the same time."
        ),
        None => "MeedyaDL could not read your wrapper's version just now, so it cannot tell \
                 whether it matches. If it does not, downloads that use the wrapper will stop \
                 until the wrapper is changed to match."
            .to_string(),
    };
    Some(format!(
        "GAMDL {target} needs {needs}. {consequence} Downloads that do not use the wrapper \
         are not affected."
    ))
}

/// Reads the version a wrapper reports, but only when it is on this
/// computer and answers within two seconds, so it can never slow the
/// update check. `None` when it cannot be read quickly.
async fn read_local_wrapper_version(wrapper_url: &str) -> Option<String> {
    let host = reqwest::Url::parse(wrapper_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))?;
    if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]" | "::1") {
        return None;
    }
    let read = async {
        use crate::services::health_check_service as hc;
        if let hc::WrapperInfoFetch::Answer(v) = hc::fetch_wrapper_info(wrapper_url).await {
            if let Some(ver) = v.get("version").and_then(|x| x.as_str()) {
                return Some(ver.to_string());
            }
        }
        hc::fetch_wrapper_v2_me(wrapper_url)
            .await
            .ok()
            .and_then(|m| m.version)
    };
    tokio::time::timeout(std::time::Duration::from_secs(2), read)
        .await
        .ok()
        .flatten()
}

/// Checks for app self-updates by querying GitHub Releases.
///
/// Compares the running app version (from tauri.conf.json) with the
/// latest GitHub release tag. When `check_pre_releases` is true, queries
/// all recent releases (including betas/RCs); otherwise only checks the
/// latest stable release.
///
/// # Arguments
/// * `app` - Tauri app handle for reading the current app version
/// * `check_pre_releases` - Whether unfinished builds are in scope.
///   When true: asks for the list of releases and takes the newest one at
///   least as finished as the person's chosen channel. When false: asks
///   for `releases/latest`, which GitHub already excludes unfinished
///   builds from.
///
///   **This is worked out from the chosen channel, not from a setting of
///   its own.** There used to be a switch in Settings called "Include
///   Pre-Release Versions". It could not change the answer in any
///   configuration: on the finished-releases channel the filter below
///   admits only finished releases whichever way it was set, and on every
///   other channel this was already true because of the channel itself.
///   It could only ever make things worse — switched on, it narrowed the
///   search to a fixed number of recent releases, so a finished release
///   sitting below that many unfinished ones would have been missed.
///
///   (The old text here said this asks for five releases. It asks for
///   rather more than that, and has for a long time.)
async fn check_app_update(
    app: &AppHandle,
    check_pre_releases: bool,
    user_channel: UpdateChannel,
) -> Result<ComponentUpdate, String> {
    // Get the current app version from Tauri's package info.
    // This reads the version from tauri.conf.json, set at build time.
    let current_version = app.package_info().version.to_string();

    // Choose the GitHub API endpoint based on pre-release preference.
    // - Stable only: `releases/latest` returns a single release object (excludes pre-releases)
    // - Include pre-releases: `releases?per_page=20` returns an array sorted newest-first.
    //   We fetch up to 20 so that, after channel filtering, we still find the most
    //   recent release on the person's own channel.
    //
    //   A hundred, not twenty, and the reason is worth writing down
    //   because it is NOT a bug being fixed. A review worried that this
    //   project cuts an alpha build on every push, so the newest twenty
    //   releases could all be alphas — and somebody on the beta channel
    //   would match none of them and be told they were up to date while
    //   sitting behind a beta nobody offered them.
    //
    //   That was checked against the live list on 23 September 2026
    //   rather than assumed, and it is NOT happening: the newest release
    //   candidate, the newest finished release and the newest beta sat at
    //   positions 1, 3 and 6. Twenty was comfortably enough.
    //
    //   It is a hundred anyway because the worry is sound even though the
    //   instance was not: it costs exactly the same single request (a
    //   hundred is the most GitHub will return at once), and it widens
    //   the margin from fourteen spare places to ninety-four. If this is
    //   ever not enough, the symptom is somebody being told they are up
    //   to date when they are not — so it is worth being generous.
    let (path, is_list) = if check_pre_releases {
        ("releases?per_page=100", true)
    } else {
        ("releases/latest", false)
    };

    // Query the GitHub Releases API.
    // Ref: https://docs.github.com/en/rest/releases/releases
    // Required headers:
    // - User-Agent: GitHub API requires a UA string (can be anything)
    // - Accept: Request v3 JSON format
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {e}"))?;
    let response = get_first_ok_for_app_repo(&client, |slug| {
        format!("https://api.github.com/repos/{slug}/{path}")
    })
    .await
    .map_err(|e| format!("GitHub API request failed: {e}"))?;

    if !response.status().is_success() {
        // 404 means no releases have been published yet — not an error condition.
        // This is expected for new repositories that haven't made their first release.
        if response.status().as_u16() == 404 {
            return Ok(ComponentUpdate {
                name: "MeedyaDL".to_string(),
                current_version: Some(current_version),
                latest_version: None,
                update_available: false,
                not_checkable_reason: None,
                is_compatible: true,
                is_untested: false,
                no_compatible_wheel: false, // Only computed for GAMDL
                description: None,
                release_url: None,
                release_body: None,
                is_prerelease: false,
                tag_name: None,
                pip_package: None,
                tool_id: None,
                managed_by: None,
                manual_update_command: None,
                wrapper_note: None,
                wrapper_note_uncertain: false,
            });
        }
        return Err(format!("GitHub API returned HTTP {}", response.status()));
    }

    // Parse the JSON response.
    let json: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse GitHub response: {e}"))?;

    // Extract the release object: either the single response (stable mode)
    // or the newest channel-matching entry from the array (pre-release mode).
    let release = if is_list {
        let releases = json
            .as_array()
            .ok_or("GitHub API returned unexpected format (expected array)")?;
        // Pick the newest release whose channel is at least as stable as
        // the user's subscribed channel. A Beta user sees Beta, Rc, and
        // Stable; a Stable user sees only Stable. Releases from a less-stable
        // channel (e.g. a fresh nightly when the user is on Beta) are skipped
        // so the UI never surfaces an update that crosses down the stability
        // ladder. The release list is newest-first by GitHub's API contract,
        // so `find` returns the newest qualifying entry.
        let matched = releases.iter().find(|r| {
            let tag = r["tag_name"].as_str().unwrap_or("");
            UpdateChannel::from_tag(tag) >= user_channel
        });
        let Some(release) = matched else {
            return Ok(ComponentUpdate {
                name: "MeedyaDL".to_string(),
                current_version: Some(current_version),
                latest_version: None,
                update_available: false,
                not_checkable_reason: None,
                is_compatible: true,
                is_untested: false,
                no_compatible_wheel: false, // Only computed for GAMDL
                description: None,
                release_url: None,
                release_body: None,
                is_prerelease: false,
                tag_name: None,
                pip_package: None,
                tool_id: None,
                managed_by: None,
                manual_update_command: None,
                wrapper_note: None,
                wrapper_note_uncertain: false,
            });
        };
        release
    } else {
        // Stable mode: response is a single release object.
        &json
    };

    // Delegate to the response parser to extract fields and build the ComponentUpdate.
    let mut update = parse_release_from_response(release, &current_version);

    // Verify that `latest.json` actually contains an entry for this platform.
    // The `has_platform_assets()` check above only verifies that the `latest.json`
    // *file* exists in the release, not that it contains a download entry for the
    // current OS/arch. This can happen due to the tauri-action race condition where
    // parallel platform builds each overwrite `latest.json` — the last build to
    // finish wins, and its manifest only contains that platform's entry.
    if update.update_available {
        if let Some(tag) = &update.tag_name {
            if !verify_manifest_has_platform(&client, tag).await {
                log::info!(
                    "Version {} is newer but latest.json has no entry for this platform — \
                     suppressing update notification",
                    update.latest_version.as_deref().unwrap_or("unknown")
                );
                update.update_available = false;
            }
        }
    }

    // For multi-version jumps (e.g., v0.13.0 → v0.15.0), aggregate release notes
    // from all intermediate versions so the user sees a complete changelog.
    if update.update_available {
        let combined_body =
            aggregate_intermediate_release_notes(&client, &current_version, check_pre_releases)
                .await;
        if let Some(body) = combined_body {
            update.release_body = Some(body);
        }
    }

    Ok(update)
}

/// Parses a single GitHub release JSON object into a `ComponentUpdate`.
///
/// Extracts the tag name, release URL, release body, pre-release flag, and
/// asset list from the release object. Compares the tag version against the
/// current app version and verifies platform asset availability.
///
/// # Arguments
/// * `release` - A single GitHub release JSON object (from `releases/latest`
///   or `releases[0]` in the array endpoint).
/// * `current_version` - The running app version string (e.g., "0.3.7").
///
/// # Returns
/// A fully populated `ComponentUpdate` for the app.
fn parse_release_from_response(
    release: &serde_json::Value,
    current_version: &str,
) -> ComponentUpdate {
    // Extract the tag name (e.g., "v0.3.7") and strip the "v" prefix
    // to get a bare semver string for comparison with the current version.
    let raw_tag = release["tag_name"].as_str().unwrap_or("");
    let tag = raw_tag.trim_start_matches('v').to_string();

    // Extract the release page URL for the "View Release" button in the UI
    let html_url = release["html_url"]
        .as_str()
        .map(std::string::ToString::to_string);
    // Extract the full release notes body for the Updates page (untruncated).
    let full_body = release["body"]
        .as_str()
        .map(std::string::ToString::to_string);
    // Extract and truncate the release notes for display in the update card.
    // Long release notes are cut to 200 characters to keep the UI compact.
    // The cut has to land on a whole character: this project's own release
    // notes use long dashes heavily, and a fixed `&s[..200]` cut can land
    // mid-character and crash the program — which, run at startup and on
    // every periodic check, would break update checking until the next
    // release fixed the wording.
    let body = release["body"].as_str().map(|s| {
        if s.len() > 200 {
            format!("{}...", crate::utils::text::truncate_str(s, 200))
        } else {
            s.to_string()
        }
    });
    // Extract the pre-release flag from the GitHub release metadata.
    // This is `true` for releases marked as pre-release on GitHub.
    let is_prerelease = release["prerelease"].as_bool().unwrap_or(false);

    let mut update_available = if tag.is_empty() {
        false
    } else {
        is_newer(current_version, &tag)
    };

    // If a newer version exists, verify that the release actually has
    // downloadable assets for this platform. This prevents showing an
    // update prompt when:
    //   - The release was just created and builds haven't completed yet
    //   - This platform's build failed (e.g., macOS DMG bundling error)
    //   - The release is an empty tag with no binaries attached
    let mut reason = None;
    if update_available {
        let assets = release["assets"].as_array();
        if !has_platform_assets(assets) {
            log::info!(
                "Version {tag} is newer than {current_version} but has no assets for this platform — \
                 suppressing update notification"
            );
            update_available = false;
            // An Arch-package copy is told why, instead of silently seeing nothing.
            reason = no_package_reason(InstallKind::current());
        }
    }

    ComponentUpdate {
        name: "MeedyaDL".to_string(),
        current_version: Some(current_version.to_string()),
        latest_version: if tag.is_empty() { None } else { Some(tag) },
        update_available,
        // App updates are always "compatible" — the new version replaces the old one entirely.
        // Unlike GAMDL (which has a CLI interface contract), the app is self-contained.
        not_checkable_reason: reason,
        is_compatible: true,
        // Untested-vs-tested only applies to GAMDL (whose CLI surface
        // we audit per-version). MeedyaDL releases are self-contained.
        is_untested: false,
        no_compatible_wheel: false, // Only computed for GAMDL
        description: body,
        release_url: html_url,
        release_body: full_body,
        is_prerelease,
        // Store the raw tag (e.g., "v0.3.7") for use by the Tauri updater
        // when constructing the download URL for a specific release.
        tag_name: if raw_tag.is_empty() {
            None
        } else {
            Some(raw_tag.to_string())
        },
        pip_package: None,
        tool_id: None,
        // The MeedyaDL app itself is never system-package-manager-owned.
        managed_by: None,
        manual_update_command: None,
        wrapper_note: None,
        wrapper_note_uncertain: false,
    }
}

/// Aggregates release notes from all versions between the user's current version
/// and the latest available version.
///
/// When a user jumps multiple versions (e.g., v0.13.0 → v0.15.0), simply showing
/// the latest release's notes omits everything that changed in intermediate versions.
/// This function collects release bodies for all versions newer than `current_version`,
/// ordered newest-first with markdown headers for each version.
///
/// # Arguments
/// * `client` - Pre-configured HTTP client (reused from the initial API call)
/// * `current_version` - The running app version (bare semver, e.g., "0.13.0")
/// * `check_pre_releases` - Whether pre-releases should be included
///
/// # Returns
/// `Some(combined_body)` if multiple intermediate releases were found, `None` if only
/// one release is newer (no aggregation needed) or on any API error (graceful fallback).
async fn aggregate_intermediate_release_notes(
    client: &reqwest::Client,
    current_version: &str,
    check_pre_releases: bool,
) -> Option<String> {
    // Always fetch the full release list (up to 20) for aggregation.
    // The initial update check may only fetch 5 releases (per_page=5 in pre-release mode),
    // which is insufficient when the user is many versions behind.
    let response = get_first_ok_for_app_repo(client, |slug| {
        format!("https://api.github.com/repos/{slug}/releases?per_page=20")
    })
    .await
    .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let releases: Vec<serde_json::Value> = response.json().await.ok()?;

    // Filter to releases that are newer than current_version, ordered newest-first
    // (GitHub API returns them in reverse chronological order).
    let intermediate: Vec<&serde_json::Value> = releases
        .iter()
        .filter(|r| {
            let tag = r["tag_name"].as_str().unwrap_or("").trim_start_matches('v');
            if tag.is_empty() {
                return false;
            }
            // Skip pre-releases if user only wants stable
            if !check_pre_releases && r["prerelease"].as_bool().unwrap_or(false) {
                return false;
            }
            is_newer(current_version, tag)
        })
        .collect();

    // If only one release is newer, no aggregation needed — the caller already has its body.
    if intermediate.len() <= 1 {
        return None;
    }

    // Combine release bodies newest-first, each with a version header.
    let mut combined = String::new();
    for release in &intermediate {
        let tag = release["tag_name"].as_str().unwrap_or("unknown");
        let body = release["body"].as_str().unwrap_or("").trim();
        if body.is_empty() {
            continue;
        }
        if !combined.is_empty() {
            combined.push_str("\n\n---\n\n");
        }
        // Check if the body already starts with a version heading (e.g., "## [0.15.0]")
        // to avoid duplicating it. Release-please bodies typically start with the version.
        let body_starts_with_version = body.starts_with('#');
        if !body_starts_with_version {
            combined.push_str(&format!("## {tag}\n\n"));
        }
        combined.push_str(body);
    }

    if combined.is_empty() {
        return None;
    }

    log::info!(
        "Aggregated release notes from {} intermediate versions (current: v{current_version})",
        intermediate.len()
    );

    Some(combined)
}

/// Checks a helper programme for an update against its own project's
/// latest GitHub release (#273). Used for N_m3u8DL-RE. (It was also used
/// for a GPAC-installed MP4Box until that copy began to be compared against
/// its pinned installer's version instead — see check_mp4box_update.)
///
/// Reads the INSTALLED version by running the programme, and compares that
/// against the release tag. (This comment used to say it compared against
/// the minimum version in `tool-versions.toml` because the installed
/// version was not tracked, and it opened with four lines describing the
/// Python check — a fragment left behind by an earlier edit. Neither was
/// true of this function.)
///
/// A copy MeedyaDL does not own — one a package manager installed, or one
/// found already on the system — is left alone, and nothing is compared.
/// That check is made HERE rather than by each caller, so any tool routed
/// through this function gets it. N_m3u8DL-RE used to reach this function
/// with no such check, although a pushed commit message (80bb65ee) said
/// all five helper programmes had one (batch-5 review).
async fn check_github_tool_update(
    app: &AppHandle,
    tool_id: &str,
    github_repo: &str,
    display_name: &str,
) -> Result<ComponentUpdate, String> {
    // Ownership and the installed version first — see gate_before_comparing.
    let current_version = match gate_before_comparing(app, tool_id, display_name).await {
        Ok(version) => version,
        Err(settled) => return Ok(*settled),
    };

    let url = format!("https://api.github.com/repos/{github_repo}/releases/latest");

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let response = client
        .get(&url)
        .header("User-Agent", crate::utils::http_client::APP_USER_AGENT)
        .send()
        .await
        .map_err(|e| format!("GitHub API request failed for {tool_id}: {e}"))?;

    if !response.status().is_success() {
        return Err(format!(
            "GitHub API returned {} for {tool_id}",
            response.status()
        ));
    }

    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse GitHub response for {tool_id}: {e}"))?;

    let latest_tag = body
        .get("tag_name")
        .and_then(|v| v.as_str())
        .map(|s| s.trim_start_matches('v').to_string())
        .unwrap_or_default();

    // Extract a normalized semver from the GitHub tag for comparison.
    // Some repos (e.g., BtbN/FFmpeg-Builds) use non-semver tags like "latest"
    // or "autobuild-2024-12-19", which can't be compared numerically.
    // Others (e.g., nilaoda/N_m3u8DL-RE) use "v0.5.1-beta" — we strip
    // the pre-release suffix to match how extract_version_from_output() works.
    let latest_semver = SEMVER_EXTRACT_RE
        .find(&latest_tag)
        .map(|m| m.as_str().to_string());

    let latest_version = if latest_tag.is_empty() {
        None
    } else {
        Some(latest_tag.clone())
    };

    // Compare using proper semver comparison via is_newer().
    // Only report an update if:
    // 1. Both versions are known
    // 2. The GitHub tag contains a parseable semver (skip non-version tags like "latest")
    // 3. The latest semver is genuinely newer than the installed version
    // If this tool was adopted from a system package manager (Homebrew, apt,
    // pipx, …), surface how to update it through that manager: the frontend
    // relabels the Upgrade button "Update via <label>" (routing unchanged —
    // `install_tool` Step 0 delegates to the manager), and shows the manual
    // command as transparency / elevation fallback.
    let (managed_by, manual_update_command) = tool_pm_attribution(app, tool_id);

    // Before comparing anything, check the installed string really IS a
    // version — see `looks_like_a_version`. Without this, a programme
    // that prints an error instead of a version reads as 0.0.0, which is
    // older than everything, so the app reports an update for ever and
    // the error text appears where the version number belongs.
    let verdict =
        compare_installed_against_latest(current_version.as_deref(), latest_semver.as_deref());

    if verdict == VersionVerdict::Unreadable {
        let reason =
            unreadable_version_reason(display_name, current_version.as_deref().unwrap_or_default());
        return Ok(not_checkable_update(
            display_name,
            tool_id,
            current_version,
            managed_by,
            manual_update_command,
            reason,
        ));
    }

    if verdict == VersionVerdict::LatestUnreadable {
        return Ok(not_checkable_update(
            display_name,
            tool_id,
            current_version,
            managed_by,
            manual_update_command,
            format!(
                "Cannot check for a {display_name} update — the latest release does not carry a \
                 version number MeedyaDL can read, so it cannot tell whether it is newer."
            ),
        ));
    }

    let update_available = verdict == VersionVerdict::UpdateAvailable;

    Ok(ComponentUpdate {
        name: display_name.to_string(),
        current_version,
        latest_version: latest_semver.or(latest_version),
        update_available,
        not_checkable_reason: None,
        description: if update_available {
            Some(format!("Newer version of {display_name} available"))
        } else {
            None
        },
        is_compatible: true,
        is_untested: false,
        no_compatible_wheel: false, // Only computed for GAMDL
        release_url: Some(format!("https://github.com/{github_repo}/releases/latest")),
        release_body: None,
        is_prerelease: false,
        tag_name: None,
        pip_package: None,
        tool_id: Some(tool_id.to_string()),
        managed_by,
        manual_update_command,
        wrapper_note: None,
        wrapper_note_uncertain: false,
    })
}

/// Reads a tool's `.source` marker and, if it names a package manager,
/// returns that manager's display label plus the exact command a user
/// could run to update it themselves.
///
/// `None` for a MeedyaDL-managed download or an unattributed system
/// find — both have no separate manager to route an update through.
/// Shared by every binary-tool check in this file so the "which manager
/// owns this, if any" question is answered the same way everywhere.
fn tool_pm_attribution(app: &AppHandle, tool_id: &str) -> (Option<String>, Option<String>) {
    let tool_dir = crate::services::dependency_manager::get_tool_dir(app, tool_id);
    let marker = std::fs::read_to_string(tool_dir.join(".source")).unwrap_or_default();
    match crate::services::package_manager::PackageRef::parse_marker(&marker) {
        Some(r) => (
            Some(r.pm.display_label().to_string()),
            Some(r.manual_update_command()),
        ),
        None => (None, None),
    }
}

/// The checks every helper programme passes before anything is compared.
/// Returns `Ok(installed_version)` to go on and compare, or `Err(row)` when
/// the answer is already settled without asking any server.
///
/// # Why this is one function
///
/// Each of the four helper-programme checks used to do this itself, and
/// each did it the same slightly-wrong way: an unknown owner was treated as
/// "someone else's" and a copy that could not be run was treated as "not
/// installed" — both skipped with nothing on screen (Codex, batch-5 review,
/// findings 3 and 5). Four copies of one rule is how a fix reaches three of
/// them. Now there is one.
///
/// The answers, in order:
/// * owned by something else (a package manager, or found on the system):
///   left to it — no comparison, no Update button;
/// * owner never recorded: left alone too, but reported as "could not
///   check", so it is not mistaken for "up to date";
/// * ours, but running it to ask its version failed: "could not check",
///   with the reason;
/// * ours, and its version read: go on and compare.
async fn gate_before_comparing(
    app: &AppHandle,
    tool_id: &str,
    display_name: &str,
) -> Result<Option<String>, Box<ComponentUpdate>> {
    use crate::services::dependency_manager::{
        read_installed_version, tool_ownership, ToolOwnership,
    };

    let read = read_installed_version(app, tool_id).await;
    let (managed_by, manual_update_command) = tool_pm_attribution(app, tool_id);

    match tool_ownership(app, tool_id) {
        ToolOwnership::SomethingElse => Err(Box::new(pm_owned_update_skip(
            display_name,
            tool_id,
            read.ok().flatten(),
            managed_by,
            manual_update_command,
        ))),
        // Nobody recorded who installed this copy. What to tell the person
        // depends on whether it works, because the Tools page treats the
        // three cases differently: a copy that cannot be run at all shows
        // as missing (with an Install button), while one that runs — even
        // one that only prints an error — shows as installed, with no
        // reinstall button. One message for all three was false for two of
        // them (stand-in review, 25 Sept 2026).
        ToolOwnership::Unknown => {
            let reason = match &read {
                Ok(Some(printed)) if !is_a_real_version_reading(printed) => {
                    unreadable_version_reason(display_name, printed)
                }
                Err(err) => could_not_run_reason(display_name, err),
                Ok(_) => format!(
                    "MeedyaDL cannot tell who installed this copy of {display_name}, so it has \
                     left it alone and not checked it for updates. It works as it is. (There is \
                     no button yet to reinstall a tool that is already installed, which would \
                     let MeedyaDL look after it; that is being added.)"
                ),
            };
            let shown_version = match read {
                Ok(Some(v)) if is_a_real_version_reading(&v) => Some(v),
                _ => None,
            };
            Err(Box::new(not_checkable_update(
                display_name,
                tool_id,
                shown_version,
                managed_by,
                manual_update_command,
                reason,
            )))
        }
        ToolOwnership::MeedyaDl => match read {
            // The programme "ran", but what it printed is not a version —
            // typically a loader error from a programme that cannot start.
            // The version reader passes such text back as a success, so it
            // is caught here. Otherwise FFmpeg's date-based check, which
            // never compares version numbers, carried on and reported
            // "nothing newer" for a copy that cannot even start (Codex,
            // batch-5 review round 2).
            Ok(Some(printed)) if !is_a_real_version_reading(&printed) => {
                Err(Box::new(not_checkable_update(
                    display_name,
                    tool_id,
                    None,
                    managed_by,
                    manual_update_command,
                    unreadable_version_reason(display_name, &printed),
                )))
            }
            Ok(version) => Ok(version),
            Err(reason) => Err(Box::new(not_checkable_update(
                display_name,
                tool_id,
                None,
                managed_by,
                manual_update_command,
                could_not_run_reason(display_name, &reason),
            ))),
        },
    }
}

/// Builds the "nothing to check" `ComponentUpdate` used whenever a
/// binary tool's `.source` marker shows a package manager owns this
/// copy (or MeedyaDL merely found it on the system with no known owner)
/// — see `dependency_manager::tool_ownership()`. Shared by every
/// binary-tool check added for issue #273 so all of them treat this
/// case identically rather than four near-identical inline structs
/// quietly drifting apart later.
fn pm_owned_update_skip(
    display_name: &str,
    tool_id: &str,
    current_version: Option<String>,
    managed_by: Option<String>,
    manual_update_command: Option<String>,
) -> ComponentUpdate {
    ComponentUpdate {
        name: display_name.to_string(),
        current_version,
        latest_version: None,
        update_available: false,
        not_checkable_reason: None,
        is_compatible: true,
        is_untested: false,
        no_compatible_wheel: false,
        description: None,
        release_url: None,
        release_body: None,
        is_prerelease: false,
        tag_name: None,
        pip_package: None,
        tool_id: Some(tool_id.to_string()),
        managed_by,
        manual_update_command,
        wrapper_note: None,
        wrapper_note_uncertain: false,
    }
}

/// The message for a tool MeedyaDL could not run at all. Such a tool shows
/// as missing on the Tools page, so its Install button really is there —
/// which is why this one, unlike `unreadable_version_reason`, can point to
/// it. Shared by the owned and the unknown-owner paths.
fn could_not_run_reason(display_name: &str, reason: &str) -> String {
    format!(
        "MeedyaDL could not run {display_name} to ask which version it is ({}). \
         That usually means it is damaged or is the wrong kind of file for this \
         computer. Reinstalling it from Settings > Tools is the usual fix.",
        crate::utils::text::truncate_str(reason.trim(), 160)
    )
}

/// Builds the "could not read a version" sentence, ready to hand to
/// [`not_checkable_update`].
///
/// One function so both comparison sites say the same thing. They used
/// to have no wording at all, because neither of them asked the
/// question.
fn unreadable_version_reason(display_name: &str, raw: &str) -> String {
    format!(
        "MeedyaDL could not read a version number from {display_name}. The programme is \
         there, but instead of a version it reported: \"{}\". That usually means it is \
         installed but cannot start — often a missing supporting file. There is no button yet \
         to reinstall a tool in this state; that is being added.",
        crate::utils::text::truncate_str(raw.trim(), 160)
    )
}

/// Builds a `ComponentUpdate` that honestly says "this could not be
/// checked" instead of quietly reading as "checked, nothing found".
///
/// Used whenever a check has a real reason it cannot determine an
/// answer — the remote source didn't publish what was needed, or a
/// value recorded at install time is missing or unreadable — as
/// opposed to "checked, and there is no update". `update_available` is
/// always `false` here, but `description` carries the actual reason
/// rather than leaving it blank, which is what would make the two
/// cases indistinguishable to whoever reads this later.
fn not_checkable_update(
    display_name: &str,
    tool_id: &str,
    current_version: Option<String>,
    managed_by: Option<String>,
    manual_update_command: Option<String>,
    reason: String,
) -> ComponentUpdate {
    ComponentUpdate {
        name: display_name.to_string(),
        current_version,
        latest_version: None,
        update_available: false,
        // The whole point of this helper: say WHY nobody could tell,
        // in a field of its own rather than only in the wording of the
        // message below. Without it the Updates page — which keeps only
        // entries where an update IS available — drops this one on the
        // floor, and a programme nobody could check looks exactly like
        // one that was checked and found current.
        not_checkable_reason: Some(reason.clone()),
        is_compatible: true,
        is_untested: false,
        no_compatible_wheel: false,
        description: Some(reason),
        release_url: None,
        release_body: None,
        is_prerelease: false,
        tag_name: None,
        pip_package: None,
        tool_id: Some(tool_id.to_string()),
        managed_by,
        manual_update_command,
        wrapper_note: None,
        wrapper_note_uncertain: false,
    }
}

/// What the person reads when a check did not finish at all.
///
/// Deliberately does not guess the cause from the error. The usual one is
/// no internet connection, but a site that did not answer, or answered
/// with something unreadable, looks the same from here, and a confident
/// wrong guess is worse than an honest general one. The real error still
/// goes to the log for anyone diagnosing it.
const CHECK_DID_NOT_COMPLETE: &str = "The check for a newer version did not finish — usually \
    because there is no internet connection right now, or the site MeedyaDL asks was not \
    answering. It will be tried again at the next check.";

/// A component whose update check failed outright.
///
/// # Why this exists
///
/// A failed check used to make the component vanish. For the five helper
/// programmes the failure went only to the debug log; for GAMDL, the app
/// itself and Python it went into an `errors` list that nothing on screen
/// ever shows. So with no internet every check failed, nothing was
/// listed, and the Updates page said "You're up to date!" having checked
/// nothing at all. An independent review (batch 5, finding 2) found it.
///
/// Now a failed check stays on the list, marked as "could not check",
/// which is the one honest answer.
///
/// `tool_id` is `None` for GAMDL, the app and Python: their normal
/// entries carry no tool id either, and a made-up one could send an
/// Update button somewhere it should not go.
fn check_did_not_complete(name: &str, tool_id: Option<&str>) -> ComponentUpdate {
    let mut update = not_checkable_update(
        name,
        tool_id.unwrap_or_default(),
        None,
        None,
        None,
        CHECK_DID_NOT_COMPLETE.to_string(),
    );
    update.tool_id = tool_id.map(str::to_string);
    update
}

/// Checks a tool that is distributed EXCLUSIVELY through the
/// MeedyaSuite/MeedyaSuite-tools mirror (mp4decrypt, MediaInfo) for an
/// update, by comparing the installed version against what the
/// mirror's own `versions.json` currently records — never against the
/// upstream project's own releases (Bento4's site has no versioned
/// releases to check at all; MediaArea's GitHub releases exist but the
/// mirror is frequently a release or two behind them, so comparing
/// against upstream would routinely say "update available" when
/// installing it would fetch the exact bytes already on disk — the
/// "one thing to avoid above all" from issue #273).
///
/// `normalize` reshapes the mirror's raw version string into the same
/// form MeedyaDL's own installed-version reader produces, so the two
/// sides of the comparison mean the same thing — see
/// `dependency_manager::normalize_bento4_version()` and
/// `normalize_mediainfo_version()`.
///
/// Only runs the comparison at all when MeedyaDL manages this copy
/// itself (see `dependency_manager::tool_ownership()`) — a copy a
/// package manager installed is left for that manager to keep current.
async fn check_mirror_only_tool_update(
    app: &AppHandle,
    tool_id: &str,
    mirror_key: &str,
    display_name: &str,
    normalize: impl Fn(&str) -> String,
) -> Result<ComponentUpdate, String> {
    // Ownership and the installed version first — see gate_before_comparing.
    let current_version = match gate_before_comparing(app, tool_id, display_name).await {
        Ok(version) => version,
        Err(settled) => return Ok(*settled),
    };
    let (managed_by, manual_update_command) = tool_pm_attribution(app, tool_id);

    let versions = crate::services::dependency_manager::fetch_mirror_versions().await?;
    let raw_latest = versions
        .get(mirror_key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());

    let Some(raw_latest) = raw_latest else {
        // The mirror doesn't currently record a version for this key —
        // say so rather than silently reading as "up to date".
        return Ok(not_checkable_update(
            display_name,
            tool_id,
            current_version,
            managed_by,
            manual_update_command,
            "The mirror does not currently record a version for this tool — cannot check for an update.".to_string(),
        ));
    };

    // Same guard as the GitHub-release check above, for the same reason:
    // an installed string that is not a version reads as 0.0.0 and would
    // show a permanent false "update available". This check has to exist
    // at BOTH comparison sites — guarding one door and not the one beside
    // it is the exact shape of fault this project keeps finding.
    let latest_normalized = normalize(raw_latest);
    let verdict = compare_installed_against_latest(
        current_version.as_deref(),
        Some(latest_normalized.as_str()),
    );

    if verdict == VersionVerdict::Unreadable {
        let reason =
            unreadable_version_reason(display_name, current_version.as_deref().unwrap_or_default());
        return Ok(not_checkable_update(
            display_name,
            tool_id,
            current_version,
            managed_by,
            manual_update_command,
            reason,
        ));
    }

    if verdict == VersionVerdict::LatestUnreadable {
        return Ok(not_checkable_update(
            display_name,
            tool_id,
            current_version,
            managed_by,
            manual_update_command,
            format!(
                "Cannot check for a {display_name} update — the latest release does not carry a \
                 version number MeedyaDL can read, so it cannot tell whether it is newer."
            ),
        ));
    }

    let update_available = verdict == VersionVerdict::UpdateAvailable;

    Ok(ComponentUpdate {
        name: display_name.to_string(),
        current_version,
        latest_version: Some(latest_normalized),
        update_available,
        not_checkable_reason: None,
        is_compatible: true,
        is_untested: false,
        no_compatible_wheel: false,
        description: if update_available {
            Some(format!(
                "Newer version of {display_name} available from the mirror"
            ))
        } else {
            None
        },
        release_url: Some("https://github.com/MeedyaSuite/MeedyaSuite-tools".to_string()),
        release_body: None,
        is_prerelease: false,
        tag_name: None,
        pip_package: None,
        tool_id: Some(tool_id.to_string()),
        managed_by,
        manual_update_command,
        wrapper_note: None,
        wrapper_note_uncertain: false,
    })
}

/// Checks MP4Box for an update.
///
/// MP4Box has three real origins, and each needs a different answer:
///
/// * **A package manager** (Homebrew, apt) — whether MeedyaDL asked it to
///   install MP4Box or the user already had it. Left entirely to that
///   manager (the `#273` note: "this task is only for programmes MeedyaDL
///   installed itself").
/// * **GPAC's own installer** (the Windows `.exe`, the Linux `.deb`, the
///   macOS `.pkg`) — compared against the version the PINNED installer
///   provides, or "could not check" when the pin does not record one.
///   (Not GPAC's latest release: the installer never downloads that.)
/// * **The MeedyaSuite mirror**, used when GPAC's installer route fails —
///   compared against what the MIRROR holds, never GPAC. Installing an
///   "update" fetches from the mirror again, so offering GPAC's newer
///   release would re-fetch the same bytes: the one mistake #273 says to
///   avoid above all.
///
/// The last two both write the `.source` marker "managed", so they are
/// told apart by the separate origin record
/// (`dependency_manager::Mp4boxOrigin`). Before that record existed, every
/// managed copy was compared against GPAC — and since every pinned GPAC
/// installer is commented out in the shipped configuration, that was
/// wrong for nearly every managed copy on Windows and Linux (batch-5
/// review, finding 4).
///
/// A managed copy with no origin record was installed before the record
/// existed. It is reported as "could not check", with the fix, rather than
/// guessed at — the same approach FFmpeg takes.
async fn check_mp4box_update(app: &AppHandle) -> Result<ComponentUpdate, String> {
    // Ownership and the installed version first — see gate_before_comparing.
    // The two checks routed to below run the same gate again, which costs
    // one extra `MP4Box -version`; that is cheaper than a second copy of
    // the rule.
    let current_version = match gate_before_comparing(app, "mp4box", "MP4Box").await {
        Ok(version) => version,
        Err(settled) => return Ok(*settled),
    };

    use crate::services::dependency_manager::{read_mp4box_origin, Mp4boxOrigin};
    match read_mp4box_origin(app) {
        Some(Mp4boxOrigin::GpacOfficial) => {
            // Compared against the version the PINNED installer contains,
            // never GPAC's latest release: re-running the installer can
            // only produce the pinned version, so "latest" would be offered
            // for ever and never arrive (Codex, batch-5 review, finding 2).
            let (managed_by, manual_update_command) = tool_pm_attribution(app, "mp4box");
            let Some(pinned) =
                crate::services::dependency_manager::gpac_pinned_version_for_this_platform()
            else {
                return Ok(not_checkable_update(
                    "MP4Box",
                    "mp4box",
                    current_version,
                    managed_by,
                    manual_update_command,
                    "Cannot check for an MP4Box update — this copy came from GPAC's own \
                     installer, and this build of MeedyaDL does not record which version that \
                     installer provides."
                        .to_string(),
                ));
            };
            let verdict =
                compare_installed_against_latest(current_version.as_deref(), Some(&pinned));
            let update_available = verdict == VersionVerdict::UpdateAvailable;
            if matches!(
                verdict,
                VersionVerdict::Unreadable | VersionVerdict::LatestUnreadable
            ) {
                return Ok(not_checkable_update(
                    "MP4Box",
                    "mp4box",
                    current_version,
                    managed_by,
                    manual_update_command,
                    "Cannot check for an MP4Box update — either the installed version or the \
                     version the installer provides could not be read."
                        .to_string(),
                ));
            }
            Ok(ComponentUpdate {
                name: "MP4Box".to_string(),
                current_version,
                latest_version: Some(pinned),
                update_available,
                not_checkable_reason: None,
                is_compatible: true,
                is_untested: false,
                no_compatible_wheel: false,
                description: update_available
                    .then(|| "A newer MP4Box is available from GPAC's installer".to_string()),
                release_url: Some("https://github.com/gpac/gpac/releases".to_string()),
                release_body: None,
                is_prerelease: false,
                tag_name: None,
                pip_package: None,
                tool_id: Some("mp4box".to_string()),
                managed_by,
                manual_update_command,
                wrapper_note: None,
                wrapper_note_uncertain: false,
            })
        }
        Some(Mp4boxOrigin::Mirror) => {
            // The mirror records MP4Box's version as it comes; drop a
            // leading "v" so it compares like the installed copy's
            // reading. (As of 24 Sept 2026 the mirror records NO version
            // for MP4Box — an empty entry — which that check already
            // reports as "could not check".)
            check_mirror_only_tool_update(app, "mp4box", "mp4box", "MP4Box", |v| {
                v.trim().trim_start_matches(['v', 'V']).to_string()
            })
            .await
        }
        None => {
            let (managed_by, manual_update_command) = tool_pm_attribution(app, "mp4box");
            Ok(not_checkable_update(
                "MP4Box",
                "mp4box",
                current_version,
                managed_by,
                manual_update_command,
                "Cannot check for an MP4Box update — this copy was installed before MeedyaDL \
                 began recording where it came from. Reinstalling MP4Box (Settings > Tools) lets \
                 future checks work."
                    .to_string(),
            ))
        }
    }
}

/// Checks FFmpeg for an update.
///
/// FFmpeg has no ordinary version number MeedyaDL can compare — see
/// `dependency_manager::fetch_ffmpeg_source_build_date()`'s doc comment
/// for why (BtbN's release tag is permanently the literal word
/// "latest"; evermeet.cx's own version number tracks which upstream
/// FFmpeg *release* is packaged, not when MeedyaDL's specific copy was
/// built). So this compares the date the currently-installed copy's
/// source reported at install time (recorded in
/// `.ffmpeg-build-info.json` by `dependency_manager::install_tool()`)
/// against that SAME source's date right now, and offers an update
/// only once the gap passes roughly a month. Comparing across sources
/// would be meaningless — BtbN and evermeet.cx build FFmpeg completely
/// independently of each other, on their own schedules.
///
/// Every case where the age genuinely cannot be determined — no record
/// was ever written (an install from before this feature existed), the
/// build date couldn't be read at install time, or the record is
/// unreadable — returns an honest "not checkable" `ComponentUpdate`
/// (see `not_checkable_update()`) rather than silently reading as "no
/// update found". Only a live network failure while asking the source
/// for its CURRENT date bubbles up as `Err`, the same non-fatal shape
/// every other check in this file uses.
async fn check_ffmpeg_update(app: &AppHandle) -> Result<ComponentUpdate, String> {
    // Chosen by the maintainer rather than derived — see issue #273:
    // "offer an update only when the SAME source has a build more than
    // about 30 days newer."
    /// How many days newer the source's build must be before an update is offered.
    const STALE_AFTER_DAYS: i64 = 30;

    // Ownership and the installed version first — see gate_before_comparing.
    let current_version = match gate_before_comparing(app, "ffmpeg", "FFmpeg").await {
        Ok(version) => version,
        Err(settled) => return Ok(*settled),
    };
    let (managed_by, manual_update_command) = tool_pm_attribution(app, "ffmpeg");

    let info_path = crate::services::dependency_manager::ffmpeg_build_info_path(app);
    let Some(info) = std::fs::read_to_string(&info_path).ok().and_then(|s| {
        serde_json::from_str::<crate::services::dependency_manager::FfmpegBuildInfo>(&s).ok()
    }) else {
        return Ok(not_checkable_update(
            "FFmpeg",
            "ffmpeg",
            current_version,
            managed_by,
            manual_update_command,
            "Cannot check for an FFmpeg update — this copy was installed before MeedyaDL began \
             recording where it came from. Reinstalling FFmpeg (Settings > Tools) lets future \
             checks work."
                .to_string(),
        ));
    };

    // Asked BEFORE looking at the recorded date. A Mac copy installed
    // before this rule existed does have a date recorded — but it is the
    // Linux/Windows build's date, so comparing it would still be wrong.
    // See `mirror_records_ffmpeg_build_date_for` (batch-5 review, finding 3).
    if info.source == "mirror"
        && !crate::services::dependency_manager::mirror_records_ffmpeg_build_date_for(
            std::env::consts::OS,
        )
    {
        return Ok(not_checkable_update(
            "FFmpeg",
            "ffmpeg",
            current_version,
            managed_by,
            manual_update_command,
            "Cannot check for an FFmpeg update — this copy came from MeedyaDL's backup download \
             source, which records a version number for the Mac build rather than a build date, \
             so its age cannot be compared. Reinstalling FFmpeg (Settings > Tools) normally \
             fetches it from its main source instead, which can be checked."
                .to_string(),
        ));
    }

    let Some(recorded_date) = info.build_date.as_deref() else {
        return Ok(not_checkable_update(
            "FFmpeg",
            "ffmpeg",
            current_version,
            managed_by,
            manual_update_command,
            "Cannot check for an FFmpeg update — the build date could not be read when this \
             copy was installed."
                .to_string(),
        ));
    };

    let Some(recorded_date) = crate::utils::time_compat::parse_rfc3339(recorded_date) else {
        return Ok(not_checkable_update(
            "FFmpeg",
            "ffmpeg",
            current_version,
            managed_by,
            manual_update_command,
            "Cannot check for an FFmpeg update — the recorded install date is unreadable."
                .to_string(),
        ));
    };
    // A date past the year 9999 in UTC has no UTC form; treat it as unreadable.
    let Some(recorded_date) = crate::utils::time_compat::to_utc(recorded_date) else {
        return Ok(not_checkable_update(
            "FFmpeg",
            "ffmpeg",
            current_version,
            managed_by,
            manual_update_command,
            "Cannot check for an FFmpeg update — the build date could not be read when this \
             copy was installed."
                .to_string(),
        ));
    };

    // The only network call in this function — a real failure here (and
    // only here) is allowed to bubble up as Err, same as every other
    // check in this file: it means "couldn't reach the source right
    // now", not "this copy can never be checked".
    let current_build_date =
        crate::services::dependency_manager::fetch_ffmpeg_source_build_date(&info.source, false)
            .await?;

    let age_days = (current_build_date - recorded_date).whole_days();
    let update_available = age_days > STALE_AFTER_DAYS;

    Ok(ComponentUpdate {
        name: "FFmpeg".to_string(),
        current_version,
        // FFmpeg has no meaningful version number to show as "latest" for
        // two of its three sources — the build date is the only thing
        // that means the same thing every time, so it's shown instead.
        latest_version: Some(crate::utils::time_compat::ymd(current_build_date)),
        update_available,
        not_checkable_reason: None,
        is_compatible: true,
        is_untested: false,
        no_compatible_wheel: false,
        description: if update_available {
            Some(format!(
                "A newer FFmpeg build is available from the same source (about {age_days} days newer)"
            ))
        } else {
            None
        },
        release_url: Some(ffmpeg_source_release_url(&info.source)),
        release_body: None,
        is_prerelease: false,
        tag_name: None,
        pip_package: None,
        tool_id: Some("ffmpeg".to_string()),
        managed_by,
        manual_update_command,
        wrapper_note: None,
        wrapper_note_uncertain: false,
    })
}

/// Where a user can go look at FFmpeg's current build for `source`
/// themselves, for the release-URL link shown alongside the update
/// status.
fn ffmpeg_source_release_url(source: &str) -> String {
    match source {
        "btbn" => "https://github.com/BtbN/FFmpeg-Builds/releases/latest".to_string(),
        "evermeet" => "https://evermeet.cx/ffmpeg/".to_string(),
        "mirror" => "https://github.com/MeedyaSuite/MeedyaSuite-tools".to_string(),
        _ => "https://ffmpeg.org/".to_string(),
    }
}

/// Whether to offer a newer portable Python. Only a new major or minor version
/// counts: nothing in the app can replace an installed Python in place, so
/// offering a patch release would show an update that cannot be applied
/// (replacing it also removes the GAMDL installed inside it). A new install
/// gets the current patch release.
fn portable_python_needs_update(current: &str, target: &str) -> bool {
    let series = |v: &str| {
        let mut parts = v.split('.').map(str::to_string);
        (parts.next(), parts.next())
    };
    is_newer(current, target) && series(current) != series(target)
}

/// Checks whether the app's own Python runtime should be reinstalled at
/// a newer version.
///
/// Unlike the other checks in this file, this one never touches the
/// network — there's no PyPI-style "latest Python" endpoint to ask.
/// Instead it compares the installed Python's version against
/// `python_manager::PYTHON_VERSION`, the version this build of MeedyaDL
/// carries. That number only changes when a developer bumps it in
/// source, so a user only sees "Python update available" after
/// upgrading to a newer MeedyaDL release that bundles a newer Python —
/// there's no separate "check for Python updates" step happening in
/// the background.
///
/// Reports no update at all when the installed Python is a venv built
/// on top of a system Python the user chose to reuse (see #1017) —
/// offering an "update" there would mean silently replacing the
/// interpreter the user deliberately picked, which could even be a
/// downgrade if their system Python is newer than the one this build
/// carries.
async fn check_python_update(app: &AppHandle) -> Result<ComponentUpdate, String> {
    // Get the installed Python version by running the binary with --version.
    // Returns None if Python is not installed.
    let python_dir = platform::get_python_dir(app);
    let current = python_manager::get_installed_python_version(&python_dir).await;

    // The "target" version is the one defined in python_manager::PYTHON_VERSION.
    // This is a local comparison — we don't query any remote API for Python.
    // When we update PYTHON_VERSION in the code, users will see an update available
    // next time they check. The actual update requires reinstalling Python.
    let target = python_manager::get_target_python_version();

    // A venv built from a user's system Python (#1017) must NOT be "updated" to
    // the portable PYTHON_VERSION — that would silently replace the interpreter
    // the user deliberately chose (and would be a downgrade for e.g. a 3.14
    // system Python). Suppress the prompt entirely for that provenance.
    let is_system_venv = python_manager::get_python_source(app).is_some_and(|s| s.is_system_venv());

    // Only show an update if Python is installed AND the installed version is
    // older than the target. If Python is not installed, the setup wizard
    // handles installation — we don't show it as an "update".
    let update_available = !is_system_venv
        && current
            .as_ref()
            .is_some_and(|c| portable_python_needs_update(c, target));

    // For a reused system Python, report its own version as the "latest" so the
    // Updates page reads "up to date" rather than dangling the portable version.
    let latest_version = if is_system_venv {
        current.clone().or_else(|| Some(target.to_string()))
    } else {
        Some(target.to_string())
    };

    Ok(ComponentUpdate {
        name: "Python Runtime".to_string(),
        current_version: current,
        latest_version,
        update_available,
        // Python updates are always compatible since we control the version
        // and test it with GAMDL before shipping.
        not_checkable_reason: None,
        is_compatible: true,
        is_untested: false,
        no_compatible_wheel: false, // Only computed for GAMDL
        description: if update_available {
            Some(format!("Python {target} available (portable runtime)"))
        } else {
            None
        },
        // Link to the python-build-standalone releases page for user reference
        release_url: Some(
            "https://github.com/astral-sh/python-build-standalone/releases".to_string(),
        ),
        release_body: None,
        // Python updates are local version comparisons, not GitHub Releases
        is_prerelease: false,
        tag_name: None,
        pip_package: None,
        tool_id: None,
        // The Python runtime is managed by MeedyaDL (or reused via venv from a
        // system interpreter #1017); its update path is not a PM upgrade.
        managed_by: None,
        manual_update_command: None,
        wrapper_note: None,
        wrapper_note_uncertain: false,
    })
}

// ============================================================
// Pip engine update checking (engines.toml-driven)
// ============================================================

/// Parses `engines.toml` and returns (display_name, pip_package) pairs for
/// all engines that are `enabled = true` AND `install_method = "pip"`.
fn get_enabled_pip_engines() -> Vec<(String, String)> {
    let toml_str = include_str!("../../engines.toml");
    let parsed: toml::Value = match toml::from_str(toml_str) {
        Ok(v) => v,
        Err(e) => {
            log::warn!("Failed to parse engines.toml: {e}");
            return vec![];
        }
    };

    let Some(engines) = parsed.get("engines").and_then(|e| e.as_table()) else {
        return vec![];
    };

    engines
        .iter()
        .filter_map(|(_id, def)| {
            let enabled = def.get("enabled")?.as_bool().unwrap_or(false);
            let method = def.get("install_method")?.as_str().unwrap_or("");
            if !enabled || method != "pip" {
                return None;
            }
            let name = def.get("name")?.as_str()?.to_string();
            let package = def.get("pip_package")?.as_str()?.to_string();
            Some((name, package))
        })
        .collect()
}

/// The pip engines to check for updates, given whether developer access is on.
///
/// Without developer access, engines that belong only to a developer-only
/// preview service are left out (today: votify, for Spotify). Until October
/// 2026 votify was checked for everyone, so once the setup wizard stopped
/// installing it for people without developer access, the Updates page would
/// have shown them an "update" offering to install the engine of a service
/// they cannot use.
fn pip_engines_offered(
    engines: Vec<(String, String)>,
    developer_previews: bool,
) -> Vec<(String, String)> {
    engines
        .into_iter()
        .filter(|(_, package)| {
            developer_previews || !super::spotify_anti_ban::is_developer_preview_package(package)
        })
        .collect()
}

/// Checks for votify (Spotify engine) updates by comparing the installed
/// version against the latest version on PyPI, gated by the validated
/// support window in `votify_capabilities` (A4).
///
/// Mirrors `check_gamdl_update()`'s shape: unlike the generic
/// `check_pip_engine_update()` (which hardcodes `is_compatible: true` /
/// `is_untested: false` because most pip engines have no version window),
/// votify has a real `tool-versions.toml` → `[votify]` window, so this
/// dedicated check surfaces the same "Untested" signal GAMDL gets for
/// above-ceiling releases instead of silently treating every PyPI release
/// as equally safe to install.
async fn check_votify_update(app: &AppHandle) -> Result<ComponentUpdate, String> {
    // Installed version via `pip show votify` (also refreshes the shared
    // `votify_capabilities` detected-version cache as a side effect).
    let current = super::spotify_service::get_votify_version(app)
        .await
        .unwrap_or(None);

    // Latest version from PyPI.
    let latest = super::pip_engine_service::check_latest_pypi_version("votify")
        .await
        .ok()
        .flatten();

    let update_available = match (&current, &latest) {
        (Some(c), Some(l)) => is_newer(c, l),
        (None, Some(_)) => true, // Not installed = "update" available (install prompted)
        _ => false,
    };

    // Compatibility permits any parseable semver (same posture as GAMDL) —
    // the strict "is it inside the validated window?" check lives in
    // `is_untested` so above-ceiling releases are still visible to users
    // rather than silently hidden.
    let is_compatible = latest
        .as_ref()
        .is_some_and(|v| votify_capabilities::should_offer_upgrade(v));
    let is_untested = latest
        .as_ref()
        .is_some_and(|v| votify_capabilities::is_above_tested_ceiling(v));

    let description = if update_available {
        Some(if is_untested {
            "New votify version available on PyPI (untested with this MeedyaDL build)".to_string()
        } else {
            "New votify version available on PyPI".to_string()
        })
    } else {
        None
    };

    Ok(ComponentUpdate {
        name: "votify".to_string(),
        current_version: current,
        latest_version: latest.clone(),
        update_available,
        // Both of these are checked against what the package index
        // publishes, so there is no "could not tell" case here.
        not_checkable_reason: None,
        is_compatible,
        is_untested,
        no_compatible_wheel: false, // Wheel-availability gating is GAMDL-specific (#gamdl-3.8.2-hardening)
        description,
        release_url: latest.map(|v| format!("https://pypi.org/project/votify/{v}/")),
        release_body: None,
        // votify updates are from PyPI, not GitHub Releases — no pre-release concept
        is_prerelease: false,
        tag_name: None,
        pip_package: Some("votify".to_string()),
        tool_id: None,
        // votify is a managed-venv pip engine, never system-PM-owned.
        managed_by: None,
        manual_update_command: None,
        wrapper_note: None,
        wrapper_note_uncertain: false,
    })
}

/// Checks for updates to a pip-based engine by comparing the installed
/// version against the latest version on PyPI.
///
/// Follows the same pattern as `check_gamdl_update()` but works for any
/// pip package. The `required` flag from engines.toml determines whether
/// a missing engine counts as "update available" (required=true) or is
/// simply reported as "not installed" (required=false).
///
/// **Not used for votify** (A4) — votify has its own `check_votify_update()`
/// which applies the `votify_capabilities` support window instead of the
/// unconditional `is_compatible: true` / `is_untested: false` this generic
/// path uses for engines without a version window (yt-dlp, ofscraper, …).
async fn check_pip_engine_update(
    app: &AppHandle,
    display_name: &str,
    pip_package: &str,
) -> Result<ComponentUpdate, String> {
    // Get installed version via pip show
    let installed = super::pip_engine_service::get_pip_engine_version(app, pip_package).await?;

    // Get latest version from PyPI
    let latest = super::pip_engine_service::check_latest_pypi_version(pip_package).await?;

    let update_available = match (&installed, &latest) {
        (Some(current), Some(newest)) => is_newer(current, newest),
        (None, Some(_)) => true, // Not installed but available
        _ => false,
    };

    let description = match (&installed, &latest) {
        (Some(_), Some(newest)) if update_available => {
            Some(format!("Version {newest} available on PyPI"))
        }
        (None, Some(newest)) => Some(format!("Not installed (latest: {newest})")),
        _ => None,
    };

    let release_url = Some(format!("https://pypi.org/project/{pip_package}/"));

    Ok(ComponentUpdate {
        name: display_name.to_string(),
        current_version: installed,
        latest_version: latest,
        update_available,
        not_checkable_reason: None,
        is_compatible: true, // Pip engines don't have compatibility gates (unlike GAMDL)
        is_untested: false,  // Untested-vs-tested only applies to GAMDL
        no_compatible_wheel: false, // Only computed for GAMDL
        description,
        release_url,
        release_body: None,
        is_prerelease: false,
        tag_name: None,
        pip_package: Some(pip_package.to_string()),
        tool_id: None,
        // pip engines live in the managed venv, never system-PM-owned.
        managed_by: None,
        manual_update_command: None,
        wrapper_note: None,
        wrapper_note_uncertain: false,
    })
}

// ============================================================
// Unit tests for version comparison and compatibility checking
// ============================================================

#[cfg(test)]
mod tests {

    /// The CURRENT home is asked first and the planned one second, so an update
    /// check costs one request today (the planned address does not exist yet).
    #[test]
    fn app_repo_slugs_ask_the_current_home_first() {
        assert_eq!(super::APP_REPO_SLUGS[0], "MWBMPartners/MeedyaDL");
        assert_eq!(super::APP_REPO_SLUGS[1], "MeedyaSuite/MeedyaDL");
    }

    /// Every address the fake `fetch` below was asked, in order.
    type AskedLog = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

    /// Builds a fake `fetch` that answers from a script and records every
    /// address asked. No network is used.
    fn scripted(
        answers: Vec<Result<u16, String>>,
    ) -> (
        AskedLog,
        impl Fn(String) -> std::future::Ready<Result<u16, String>>,
    ) {
        let asked = AskedLog::default();
        let log = asked.clone();
        let answers = std::sync::Mutex::new(answers.into_iter());
        let fetch = move |url: String| {
            log.lock().unwrap().push(url);
            std::future::ready(
                answers
                    .lock()
                    .unwrap()
                    .next()
                    .expect("more requests than scripted answers"),
            )
        };
        (asked, fetch)
    }

    fn url_for(slug: &str) -> String {
        format!("https://example.test/{slug}/x")
    }

    /// First address answers: the second is never asked.
    #[tokio::test]
    async fn first_address_answering_means_no_second_request() {
        let (asked, fetch) = scripted(vec![Ok(200)]);
        let got = super::first_ok_answer(&super::APP_REPO_SLUGS, url_for, fetch, |s| *s).await;
        assert_eq!(got, Ok(200));
        assert_eq!(
            *asked.lock().unwrap(),
            vec!["https://example.test/MWBMPartners/MeedyaDL/x".to_string()]
        );
    }

    /// First address says 404: the second is used and its answer returned.
    #[tokio::test]
    async fn a_404_from_the_first_address_uses_the_second() {
        let (asked, fetch) = scripted(vec![Ok(404), Ok(200)]);
        let got = super::first_ok_answer(&super::APP_REPO_SLUGS, url_for, fetch, |s| *s).await;
        assert_eq!(got, Ok(200));
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 2);
        assert!(asked[1].contains("MeedyaSuite/MeedyaDL"));
    }

    /// A request that fails outright (no answer) also moves on to the second.
    #[tokio::test]
    async fn a_failed_request_on_the_first_address_uses_the_second() {
        let (asked, fetch) = scripted(vec![Err("offline".to_string()), Ok(200)]);
        let got = super::first_ok_answer(&super::APP_REPO_SLUGS, url_for, fetch, |s| *s).await;
        assert_eq!(got, Ok(200));
        assert_eq!(asked.lock().unwrap().len(), 2);
    }

    /// Both say 404: it still means "no releases yet".
    #[tokio::test]
    async fn two_404s_stay_a_404() {
        let (asked, fetch) = scripted(vec![Ok(404), Ok(404)]);
        let got = super::first_ok_answer(&super::APP_REPO_SLUGS, url_for, fetch, |s| *s).await;
        assert_eq!(got, Ok(404));
        assert_eq!(asked.lock().unwrap().len(), 2);
    }

    /// A real failure from the first address is not hidden by a 404 from the
    /// second (the app would wrongly say "up to date").
    #[tokio::test]
    async fn a_502_then_a_404_stays_the_502() {
        let (_asked, fetch) = scripted(vec![Ok(502), Ok(404)]);
        let got = super::first_ok_answer(&super::APP_REPO_SLUGS, url_for, fetch, |s| *s).await;
        assert_eq!(got, Ok(502));
    }

    /// Same for a request that could not be made at all.
    #[tokio::test]
    async fn an_error_then_a_404_stays_the_error() {
        let (_asked, fetch) = scripted(vec![Err("offline".to_string()), Ok(404)]);
        let got = super::first_ok_answer(&super::APP_REPO_SLUGS, url_for, fetch, |s| *s).await;
        assert_eq!(got, Err("offline".to_string()));
    }

    /// Two different real failures: the first one is the one reported.
    #[tokio::test]
    async fn the_first_real_failure_is_reported() {
        let (_asked, fetch) = scripted(vec![Ok(500), Ok(503)]);
        let got = super::first_ok_answer(&super::APP_REPO_SLUGS, url_for, fetch, |s| *s).await;
        assert_eq!(got, Ok(500));
    }

    /// Both fail with no answer at all: the first error comes back.
    #[tokio::test]
    async fn both_addresses_erroring_returns_the_first_error() {
        let (_asked, fetch) = scripted(vec![Err("one".to_string()), Err("two".to_string())]);
        let got = super::first_ok_answer(&super::APP_REPO_SLUGS, url_for, fetch, |s| *s).await;
        assert_eq!(got, Err("one".to_string()));
    }

    #[test]
    fn a_patch_release_of_python_is_not_offered_as_an_update() {
        assert!(!super::portable_python_needs_update("3.12.8", "3.12.16"));
        assert!(super::portable_python_needs_update("3.11.9", "3.12.16"));
        assert!(!super::portable_python_needs_update("3.12.16", "3.12.16"));
        assert!(!super::portable_python_needs_update("3.13.0", "3.12.16"));
    }

    use super::*;

    /// Finding 1: the wrapper's version is read from the address the
    /// installed GAMDL's era really uses, and an empty box also tries the
    /// target era's standard address.
    #[test]
    fn wrapper_version_is_read_from_the_address_the_era_uses() {
        use gamdl_capabilities::WrapperEra::*;
        // Original wrapper: the account address.
        assert_eq!(
            wrapper_addresses_to_try("", "http://127.0.0.1:30020", Some(V1), Some(V2Socket)),
            vec!["http://127.0.0.1:30020".to_string()]
        );
        // Newer eras use the Wrapper URL, never the account address.
        assert_eq!(
            wrapper_addresses_to_try(
                "http://10.0.0.5:9",
                "http://127.0.0.1:30020",
                Some(V2Socket),
                Some(V2Session)
            ),
            vec!["http://10.0.0.5:9".to_string()]
        );
        // Empty box: installed era's standard first, then the target's.
        assert_eq!(
            wrapper_addresses_to_try(
                "",
                "http://127.0.0.1:30020",
                Some(V2Socket),
                Some(V2Session)
            ),
            vec![
                "http://127.0.0.1".to_string(),
                "http://127.0.0.1:8080".to_string()
            ]
        );
        // Same standard address: not repeated.
        assert_eq!(
            wrapper_addresses_to_try("", "x", Some(V2Socket), Some(V2Http)),
            vec!["http://127.0.0.1".to_string()]
        );
    }

    /// One test per era pair that matters (`docs/decisions/D-004`): the warning names
    /// the wrapper the new GAMDL needs, says wrapper downloads stop, and
    /// is honest when the wrapper's own version could not be read.
    #[test]
    fn wrapper_note_covers_every_era_change() {
        // 4.0.2 (Wrapper v2 0.0.2) -> 4.1.1 (Wrapper v2 1.0.0).
        let n = wrapper_note_for(Some("4.0.2"), "4.1.1", true, Some("0.0.2")).unwrap();
        assert!(n.contains("GAMDL 4.1.1 needs Wrapper v2 1.0.0"), "{n}");
        assert!(n.contains("Your wrapper reports version 0.0.2."), "{n}");
        assert!(n.contains("stop"), "{n}");
        // 3.9.1 -> 4.1.1 (a different era too).
        assert!(wrapper_note_for(Some("3.9.1"), "4.1.1", true, None).is_some());
        // Going back down: 4.1.1 -> 4.0.2 needs Wrapper v2 0.0.2.
        let down = wrapper_note_for(Some("4.1.1"), "4.0.2", true, Some("1.0.0")).unwrap();
        assert!(down.contains("needs Wrapper v2 0.0.2"), "{down}");
        // Older wrapper eras.
        let old = wrapper_note_for(Some("3.5.2"), "3.6", true, None).unwrap();
        assert!(old.contains("Wrapper v2 0.0.1"), "{old}");
        let v1 = wrapper_note_for(Some("3.9.1"), "3.5.2", true, None).unwrap();
        assert!(v1.contains("original Wrapper"), "{v1}");
    }

    /// Same era, wrapper off, unreadable or missing versions: no warning.
    #[test]
    fn wrapper_note_is_absent_when_nothing_changes_or_is_unknown() {
        assert_eq!(wrapper_note_for(Some("4.0.1"), "4.0.2", true, None), None);
        assert_eq!(wrapper_note_for(Some("4.1.0"), "4.1.1", true, None), None);
        assert_eq!(wrapper_note_for(Some("4.0.2"), "4.1.1", false, None), None);
        assert_eq!(wrapper_note_for(None, "4.1.1", true, None), None);
        assert_eq!(wrapper_note_for(Some("garbage"), "4.1.1", true, None), None);
        assert_eq!(
            wrapper_note_for(Some("4.0.2"), "4.1.1rc1", true, None),
            None
        );
        // Wrapper already at the version the target needs: nothing to warn about.
        assert_eq!(
            wrapper_note_for(Some("4.0.2"), "4.1.1", true, Some("1.0.0")),
            None
        );
    }

    /// The warning for an install chosen by hand reads the real wrapper, and
    /// covers going back to an older GAMDL as well as forward (#1465, #1467).
    #[tokio::test]
    async fn wrapper_note_for_change_reads_the_wrapper_and_covers_a_downgrade() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let body = r#"{"version":"1.0.0"}"#;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        let mut settings = crate::models::settings::AppSettings {
            use_wrapper: true,
            wrapper_url: format!("http://127.0.0.1:{port}"),
            ..Default::default()
        };
        // Install recommended while on GAMDL 4.1.1: wrapper 1.0.0 stops working.
        let note = wrapper_note_for_change(&settings, "4.1.1", "3.9.1")
            .await
            .expect("going back to 3.9.1 must warn");
        assert!(note.contains("1.0.0"), "{note}");
        // The wrapper already suits the target: nothing to ask.
        assert_eq!(
            wrapper_note_for_change(&settings, "4.0.2", "4.1.1").await,
            None
        );
        settings.use_wrapper = false;
        assert_eq!(
            wrapper_note_for_change(&settings, "4.1.1", "3.9.1").await,
            None
        );
    }

    /// The confirm box says "may need" only when the wrapper's version could
    /// not be read (#1484).
    #[tokio::test]
    async fn wrapper_note_is_uncertain_only_when_the_version_was_not_read() {
        // Bind then drop, so nothing is listening at this port.
        let port = {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap().port()
        };
        let settings = crate::models::settings::AppSettings {
            use_wrapper: true,
            wrapper_url: format!("http://127.0.0.1:{port}"),
            ..Default::default()
        };
        let (_, uncertain) = wrapper_note_with_certainty(&settings, "4.0.2", "4.1.1")
            .await
            .expect("an unreadable wrapper must still warn");
        assert!(uncertain);
        assert!(wrapper_note_with_certainty(&settings, "4.1.1", "4.1.1")
            .await
            .is_none());
    }

    /// GAMDL 4.1.2 takes any stable 1.x wrapper: moving to it from 4.1.1
    /// can never break a working wrapper, and moving back can.
    #[test]
    fn wrapper_note_follows_what_each_release_takes() {
        for reported in [None, Some("1.0.0")] {
            assert_eq!(
                wrapper_note_for(Some("4.1.1"), "4.1.2", true, reported),
                None,
                "{reported:?}"
            );
        }
        for reported in [None, Some("1.0.1")] {
            let n = wrapper_note_for(Some("4.1.2"), "4.1.1", true, reported)
                .expect("4.1.1 may refuse the wrapper");
            assert!(n.contains("GAMDL 4.1.1 needs Wrapper v2 1.0.0."), "{n}");
        }
        // The first 1.x release suits both.
        assert_eq!(
            wrapper_note_for(Some("4.1.2"), "4.1.1", true, Some("1.0.0")),
            None
        );
        // From the 0.0.2 line: no note when the wrapper already suits the target.
        assert_eq!(
            wrapper_note_for(Some("4.0.2"), "4.1.2", true, Some("1.0.1")),
            None
        );
        let n = wrapper_note_for(Some("4.0.2"), "4.1.2", true, None).unwrap();
        assert!(
            n.contains("needs Wrapper v2 1.0.0 or a newer 1.x release"),
            "{n}"
        );
        let n = wrapper_note_for(Some("4.1.1"), "4.1.2", true, Some("2.0.0")).unwrap();
        assert!(n.contains("Your wrapper reports version 2.0.0."), "{n}");
        // Between two releases of the newest rule.
        assert_eq!(wrapper_note_for(Some("4.1.2"), "4.2.0", true, None), None);
        // To and from the original wrapper.
        assert!(wrapper_note_for(Some("3.5.2"), "4.1.2", true, None).is_some());
        assert_eq!(
            wrapper_note_for(Some("3.5.2"), "4.1.2", true, Some("1.0.1")),
            None
        );
        assert!(wrapper_note_for(Some("4.1.2"), "3.5.2", true, Some("1.0.1")).is_some());
        assert_eq!(wrapper_note_for(Some("3.4"), "3.5.2", true, None), None);
    }

    /// An unread wrapper version is said plainly, never guessed.
    #[test]
    fn wrapper_note_admits_an_unread_wrapper_version() {
        let n = wrapper_note_for(Some("4.0.2"), "4.1.1", true, None).unwrap();
        assert!(n.contains("could not read your wrapper's version"), "{n}");
        assert!(!n.contains("reports version"), "{n}");
    }

    /// The old JSON without the new field still loads.
    #[test]
    fn component_update_loads_without_wrapper_note() {
        let json = r#"{"name":"GAMDL","current_version":null,"latest_version":null,
            "update_available":false,"is_compatible":true,"description":null,
            "release_url":null,"release_body":null,"is_prerelease":false,
            "tag_name":null,"pip_package":null,"tool_id":null}"#;
        let c: ComponentUpdate = serde_json::from_str(json).unwrap();
        assert_eq!(c.wrapper_note, None);
    }

    /// Without developer access, the Spotify engine (votify) is never
    /// checked for updates -- otherwise, once the setup wizard stopped
    /// installing it for everyone, the Updates page would offer people an
    /// "update" that installs the engine of a service they cannot use.
    /// Uses the real engines.toml list, so it also notices if votify stops
    /// being an enabled pip engine there (the `with` half would fail).
    #[test]
    fn votify_is_checked_for_updates_only_with_developer_access() {
        let without = pip_engines_offered(get_enabled_pip_engines(), false);
        assert!(
            !without.iter().any(|(_, package)| package == "votify"),
            "votify offered without developer access: {without:?}"
        );
        let with = pip_engines_offered(get_enabled_pip_engines(), true);
        assert!(
            with.iter().any(|(_, package)| package == "votify"),
            "votify missing with developer access: {with:?}"
        );
    }

    /// Tests that UpdateChannel::from_tag correctly maps release tag suffixes
    /// to their channel. Stable is the fallback for anything unrecognised so
    /// an unexpected tag never downgrades a user's stability selection.
    #[test]
    fn test_update_channel_from_tag() {
        assert_eq!(UpdateChannel::from_tag("v1.0.0"), UpdateChannel::Stable);
        assert_eq!(UpdateChannel::from_tag("1.0.0"), UpdateChannel::Stable);
        // Legacy cron-channel tags (Nightly/Weekly/Monthly removed in v1.11.0)
        // classify as Alpha so installs running an old nightly build still see
        // updates from the alpha channel after the cron channels were removed.
        assert_eq!(
            UpdateChannel::from_tag("v1.0.0-nightly.20260420"),
            UpdateChannel::Alpha
        );
        assert_eq!(
            UpdateChannel::from_tag("v1.0.0-weekly.202616"),
            UpdateChannel::Alpha
        );
        assert_eq!(
            UpdateChannel::from_tag("v1.0.0-monthly.202604"),
            UpdateChannel::Alpha
        );
        assert_eq!(
            UpdateChannel::from_tag("v1.0.0-alpha.1"),
            UpdateChannel::Alpha
        );
        assert_eq!(
            UpdateChannel::from_tag("v1.0.0-beta.1"),
            UpdateChannel::Beta
        );
        assert_eq!(UpdateChannel::from_tag("v1.0.0-rc.1"), UpdateChannel::Rc);
        // Unknown suffix: fall back to Stable (safe default)
        assert_eq!(
            UpdateChannel::from_tag("v1.0.0-unreleased.x"),
            UpdateChannel::Stable
        );
    }

    /// Verifies the channel ordering: Alpha < Beta < Rc < Stable. This
    /// ordering is what allows the discovery filter (`tag_channel >=
    /// user_channel`) to surface Stable releases to a Beta-subscribed
    /// user without surfacing Beta releases to a Stable-subscribed user.
    ///
    /// Nightly/Weekly/Monthly were removed in v1.11.0; their tags now
    /// classify as Alpha.
    #[test]
    fn test_update_channel_ordering() {
        assert!(UpdateChannel::Alpha < UpdateChannel::Beta);
        assert!(UpdateChannel::Beta < UpdateChannel::Rc);
        assert!(UpdateChannel::Rc < UpdateChannel::Stable);
    }

    /// A user subscribed to Beta should receive Beta, Rc, and Stable
    /// releases via the discovery filter (`tag_channel >= user_channel`)
    /// but NOT Alpha or below. A user subscribed to Stable receives
    /// only Stable.
    #[test]
    fn test_channel_filter_promotion() {
        let user = UpdateChannel::Beta;
        assert!(UpdateChannel::from_tag("v1.0.0") >= user);
        assert!(UpdateChannel::from_tag("v1.0.0-rc.1") >= user);
        assert!(UpdateChannel::from_tag("v1.0.0-beta.1") >= user);
        assert!(UpdateChannel::from_tag("v1.0.0-alpha.1") < user);
        // Legacy nightly tag → Alpha → still < Beta. Filter works correctly.
        assert!(UpdateChannel::from_tag("v1.0.0-nightly.20260101") < user);

        let user = UpdateChannel::Stable;
        assert!(UpdateChannel::from_tag("v1.0.0") >= user);
        assert!(UpdateChannel::from_tag("v1.0.0-rc.1") < user);
        assert!(UpdateChannel::from_tag("v1.0.0-beta.1") < user);
    }

    /// requires_dev_access() should return true only for Alpha (the
    /// remaining pre-release channel hidden behind the Konami-code Dev
    /// Access gate after Nightly/Weekly/Monthly were removed in v1.11.0).
    #[test]
    fn test_requires_dev_access() {
        assert!(UpdateChannel::Alpha.requires_dev_access());
        assert!(!UpdateChannel::Beta.requires_dev_access());
        assert!(!UpdateChannel::Rc.requires_dev_access());
        assert!(!UpdateChannel::Stable.requires_dev_access());
    }

    /// Tests that is_newer() correctly handles all plain-semver comparison
    /// cases: patch bumps, minor bumps, major bumps, equal versions, and
    /// downgrades. These are the pre-existing cases from before the
    /// pre-release-aware rework — they MUST behave identically afterward,
    /// since this comparator is shared with GAMDL, Python, pip engines, and
    /// binary tool version checks, none of which use pre-release suffixes.
    #[test]
    fn test_is_newer() {
        // Patch bump: 1.0.1 is newer than 1.0.0
        assert!(is_newer("1.0.0", "1.0.1"));
        // Minor bump: 1.1.0 is newer than 1.0.0
        assert!(is_newer("1.0.0", "1.1.0"));
        // Major bump: 2.0.0 is newer than 1.0.0
        assert!(is_newer("1.0.0", "2.0.0"));
        // Same version: not newer
        assert!(!is_newer("1.0.0", "1.0.0"));
        // Downgrade: 1.0.0 is not newer than 2.0.0
        assert!(!is_newer("2.0.0", "1.0.0"));
    }

    /// Regression coverage for the core bug this rework fixes: consecutive
    /// pre-releases of the SAME base version must compare correctly.
    ///
    /// Before the fix, `is_newer()` split naively on '.', so
    /// "1.12.0-alpha.38".split('.') -> ["1", "12", "0-alpha", "38"] and the
    /// patch segment ("0-alpha") failed to parse and silently defaulted to
    /// 0. Every alpha/beta/rc build of a given base version therefore
    /// compared as exactly equal to every other — in-app updates between
    /// pre-releases were completely broken for every user on a pre-release
    /// channel, not just on first run.
    #[test]
    fn test_is_newer_prerelease_counter_bump() {
        // alpha.37 -> alpha.38 (same base, same channel, higher counter)
        assert!(is_newer("1.12.0-alpha.37", "1.12.0-alpha.38"));
        // The reverse must NOT be newer.
        assert!(!is_newer("1.12.0-alpha.38", "1.12.0-alpha.37"));
        // Equal pre-releases are not newer than themselves.
        assert!(!is_newer("1.12.0-alpha.38", "1.12.0-alpha.38"));
        // Same shape, beta channel — not just an alpha-specific fix.
        assert!(is_newer("1.12.0-beta.1", "1.12.0-beta.2"));
    }

    /// A stable release of the same base version IS newer than any of its
    /// own pre-releases — the channel tier (Alpha < Beta < Rc < Stable)
    /// outranks the pre-release counter once the base versions match.
    #[test]
    fn test_is_newer_stable_outranks_own_prereleases() {
        assert!(is_newer("1.12.0-alpha.38", "1.12.0"));
        // A higher-ranked channel of the same base is also newer, even with
        // a "lower" counter than a lesser channel would have.
        assert!(is_newer("1.12.0-alpha.99", "1.12.0-beta.1"));
        assert!(is_newer("1.12.0-beta.5", "1.12.0-rc.1"));
        assert!(is_newer("1.12.0-rc.3", "1.12.0"));
        // And the reverse (stable is never "older" than its own prereleases).
        assert!(!is_newer("1.12.0", "1.12.0-alpha.38"));
    }

    /// A stable (or pre-release) build of a strictly NEWER base version
    /// outranks pre-releases of an OLDER base, regardless of channel or
    /// counter — the base-version tuple is always compared first.
    #[test]
    fn test_is_newer_base_version_takes_priority_over_channel() {
        assert!(is_newer("1.12.0", "1.13.0-alpha.1"));
        // Even a "lowly" alpha.1 of a newer base beats a "highly" rc.9 of
        // an older base — base version is tier 1, channel is only tier 2.
        assert!(is_newer("1.12.0-rc.9", "1.13.0-alpha.1"));
    }

    /// `derive_cpython_tag` splits a dotted Python version string into
    /// the `cpXY` wheel-tag prefix pip/PyPI use, taking only the major
    /// and minor components (wheel ABI tags never encode patch version).
    #[test]
    fn test_derive_cpython_tag() {
        assert_eq!(derive_cpython_tag("3.12.8"), "cp312");
        assert_eq!(derive_cpython_tag("3.10.0"), "cp310");
        assert_eq!(derive_cpython_tag("3.9.18"), "cp39");
        // Two-part version (no patch): still derives correctly.
        assert_eq!(derive_cpython_tag("3.12"), "cp312");
    }

    /// The real GAMDL 3.8.2 PyPI release file list — `abi3` wheels for
    /// macOS (universal2), both Windows arches, and both 64-bit Linux
    /// arches, a legacy `cp310`-exact Linux x86_64 wheel, and an sdist.
    /// Notably: **no Linux ARMv7 wheel at all**, which is exactly the gap
    /// [`has_compatible_wheel`]'s platform gate exists to catch.
    const GAMDL_382: [&str; 7] = [
        "gamdl-3.8.2-cp310-abi3-macosx_10_12_x86_64.macosx_11_0_arm64.macosx_10_12_universal2.whl",
        "gamdl-3.8.2-cp310-abi3-manylinux_2_34_aarch64.whl",
        "gamdl-3.8.2-cp310-abi3-manylinux_2_34_x86_64.whl",
        "gamdl-3.8.2-cp310-abi3-win_amd64.whl",
        "gamdl-3.8.2-cp310-abi3-win_arm64.whl",
        "gamdl-3.8.2-cp310-cp310-manylinux_2_34_x86_64.whl",
        "gamdl-3.8.2.tar.gz",
    ];

    /// `has_compatible_wheel` is the pure predicate behind
    /// `ComponentUpdate::no_compatible_wheel`. Covers the three
    /// "installable" tag shapes (`py3-none-any`, exact `cpXY` match,
    /// `abi3`) combined with the platform gate: the GAMDL 3.8.2
    /// real-world release (`abi3` wheels for every platform except Linux
    /// ARMv7), a pure-sdist release, an empty file list, and the
    /// empty-`platform_tags` "platform unknown" degrade path.
    #[test]
    fn test_has_compatible_wheel() {
        // Universal wheel: installable on any interpreter AND any
        // platform — short-circuits the platform gate entirely, so even
        // an unrelated platform_tags value (e.g. Linux ARMv7, which this
        // wheel obviously isn't built for) must still match.
        assert!(has_compatible_wheel(
            &["gamdl-3.8.1-py3-none-any.whl"],
            "cp312",
            &["linux", "armv7"]
        ));

        // Exact CPython ABI match, platform tags satisfied.
        assert!(has_compatible_wheel(
            &["gamdl-3.9.0-cp312-cp312-manylinux_2_34_x86_64.whl"],
            "cp312",
            &["linux", "x86_64"]
        ));

        // Stable ABI wheel (abi3) — forward-compatible across minors —
        // with matching platform tags.
        assert!(has_compatible_wheel(
            &["somepkg-1.0.0-cp39-abi3-manylinux_2_34_x86_64.whl"],
            "cp312",
            &["linux", "x86_64"]
        ));

        // GAMDL 3.8.2's real-world shape: only a cp310-exact wheel + an
        // sdist for this filename, checked against our cp312 runtime —
        // no ABI match regardless of platform, so this MUST be flagged
        // as having no compatible wheel.
        assert!(!has_compatible_wheel(
            &[
                "gamdl-3.8.2-cp310-cp310-manylinux_2_34_x86_64.whl",
                "gamdl-3.8.2.tar.gz",
            ],
            "cp312",
            &["linux", "x86_64"]
        ));

        // Same release, but checked against a cp310 runtime — matches.
        assert!(has_compatible_wheel(
            &[
                "gamdl-3.8.2-cp310-cp310-manylinux_2_34_x86_64.whl",
                "gamdl-3.8.2.tar.gz",
            ],
            "cp310",
            &["linux", "x86_64"]
        ));

        // Pure sdist release: no `.whl` file at all — never installable
        // without a source build, regardless of platform_tags.
        assert!(!has_compatible_wheel(&["gamdl-1.0.0.tar.gz"], "cp312", &[]));

        // Empty file list (e.g. yanked release): no wheel.
        let empty: [&str; 0] = [];
        assert!(!has_compatible_wheel(&empty, "cp312", &[]));

        // Hypothetical future release that adds a cp312 wheel alongside
        // the cp310 one — should NOT be flagged.
        assert!(has_compatible_wheel(
            &[
                "gamdl-3.9.0-cp310-cp310-manylinux_2_34_x86_64.whl",
                "gamdl-3.9.0-cp312-cp312-manylinux_2_34_x86_64.whl",
                "gamdl-3.9.0.tar.gz",
            ],
            "cp312",
            &["linux", "x86_64"]
        ));

        // --- GAMDL 3.8.2 fixture: platform-aware coverage ---
        //
        // Every 64-bit platform (macOS universal2, both Windows arches,
        // both 64-bit Linux arches) has a compatible `abi3` wheel...
        assert!(has_compatible_wheel(&GAMDL_382, "cp312", &["macosx"]));
        assert!(has_compatible_wheel(&GAMDL_382, "cp312", &["win_amd64"]));
        assert!(has_compatible_wheel(&GAMDL_382, "cp312", &["win_arm64"]));
        assert!(has_compatible_wheel(
            &GAMDL_382,
            "cp312",
            &["linux", "x86_64"]
        ));
        assert!(has_compatible_wheel(
            &GAMDL_382,
            "cp312",
            &["linux", "aarch64"]
        ));

        // ...except Linux ARMv7, which GAMDL 3.8.2 does not publish a
        // wheel for at all. This is the key case this platform-aware
        // rework exists to fix: the old platform-blind check would have
        // wrongly reported this as compatible (it saw `abi3` in the
        // *other* platforms' wheel filenames) and let an ARMv7 user
        // click into a doomed sdist build.
        assert!(!has_compatible_wheel(
            &GAMDL_382,
            "cp312",
            &["linux", "armv7"]
        ));

        // An empty platform_tags slice ("platform unknown") degrades to
        // the pre-platform-aware ABI/py3 check — still true here because
        // the fixture has abi3 wheels present.
        assert!(has_compatible_wheel(&GAMDL_382, "cp312", &[]));
    }

    /// `is_gamdl_compatible` is a thin alias over
    /// `gamdl_capabilities::should_offer_upgrade`, which now permits any
    /// parseable semver. The "untested vs tested" gate moved to
    /// `is_above_tested_ceiling` and the `ComponentUpdate.is_untested`
    /// field — that way users see new GAMDL releases as soon as upstream
    /// ships them instead of having to wait for a MeedyaDL audit + ceiling
    /// bump before the Updates page admits the upgrade.
    #[test]
    fn test_is_gamdl_compatible() {
        // Inside the validated window: surface as a normal upgrade.
        assert!(is_gamdl_compatible("2.9.1"));
        assert!(is_gamdl_compatible("2.9.2"));
        assert!(is_gamdl_compatible("3.0"));
        assert!(is_gamdl_compatible("3.0.0"));

        // Above the validated ceiling: STILL surfaced (the
        // `is_untested` flag carries the warning context to the UI).
        assert!(is_gamdl_compatible("99.0.0"));

        // Unparseable string: refuse to offer (we can't reason about it,
        // and downstream version comparisons would coerce it to 0.0.0).
        assert!(!is_gamdl_compatible("invalid"));
        assert!(!is_gamdl_compatible(""));
    }

    /// Tests that get_platform_asset_patterns() returns a non-empty list
    /// of expected asset name substrings for the current compile target.
    #[test]
    fn test_get_platform_asset_patterns_returns_patterns() {
        let patterns = get_platform_asset_patterns();
        // Every supported platform should have at least one pattern.
        // This would only be empty for an unsupported/exotic target.
        assert!(
            !patterns.is_empty(),
            "Expected at least one asset pattern for the current platform"
        );
        // Every pattern should be a non-empty substring that appears in release asset names.
        for pattern in &patterns {
            assert!(!pattern.is_empty(), "Asset pattern must not be empty");
        }
    }

    /// Helper to build a mock GitHub release `assets` JSON array from a list
    /// of asset filenames.
    fn mock_assets(names: &[&str]) -> Vec<serde_json::Value> {
        names
            .iter()
            .map(|name| serde_json::json!({ "name": name }))
            .collect()
    }

    /// Tests has_platform_assets() with a complete set of assets (latest.json
    /// + platform binary). Should return true.
    #[test]
    fn test_has_platform_assets_with_full_release() {
        // Simulate a complete v0.3.23-style release with all platform assets.
        let assets = mock_assets(&[
            "latest.json",
            "MeedyaDL_0.3.23_aarch64.dmg",
            "MeedyaDL_0.3.23_aarch64.app.tar.gz",
            "MeedyaDL_0.3.23_aarch64.app.tar.gz.sig",
            "MeedyaDL_0.3.23_x64-setup.exe",
            "MeedyaDL_0.3.23_arm64-setup.exe",
            "MeedyaDL_0.3.23_amd64.deb",
            "MeedyaDL_0.3.23_amd64.AppImage",
            "MeedyaDL_0.3.23_arm64.deb",
            "MeedyaDL_0.3.23_armv7.deb",
        ]);
        assert!(
            has_platform_assets(Some(&assets)),
            "Should detect platform assets in a fully-populated release"
        );
    }

    /// Tests has_platform_assets() when the assets array is completely empty
    /// (release just created, no builds have completed yet).
    #[test]
    fn test_has_platform_assets_empty_assets() {
        let assets: Vec<serde_json::Value> = vec![];
        assert!(
            !has_platform_assets(Some(&assets)),
            "Empty assets array should return false"
        );
    }

    /// Tests has_platform_assets() when the assets array is None
    /// (unexpected API response format).
    #[test]
    fn test_has_platform_assets_none() {
        assert!(
            !has_platform_assets(None),
            "None assets should return false"
        );
    }

    /// Tests has_platform_assets() when latest.json is missing but platform
    /// binaries exist. This happens if the updater manifest upload failed.
    #[test]
    fn test_has_platform_assets_missing_manifest() {
        let assets = mock_assets(&[
            "MeedyaDL_0.3.23_aarch64.dmg",
            "MeedyaDL_0.3.23_x64-setup.exe",
            "MeedyaDL_0.3.23_amd64.deb",
        ]);
        assert!(
            !has_platform_assets(Some(&assets)),
            "Should return false when latest.json is missing"
        );
    }

    /// Tests has_platform_assets() when latest.json exists but no platform
    /// binaries match. This can happen if only some platform builds succeeded
    /// and this platform's build failed.
    #[test]
    fn test_has_platform_assets_manifest_only() {
        let assets = mock_assets(&["latest.json"]);
        assert!(
            !has_platform_assets(Some(&assets)),
            "Should return false when only latest.json exists (no platform binaries)"
        );
    }

    /// The machine this test runs on must map to names the manifest uses.
    #[test]
    fn test_get_updater_os_arch_returns_known_names() {
        let (os, arch) = get_updater_os_arch();
        assert!(["darwin", "windows", "linux"].contains(&os), "os {os}");
        assert!(
            ["aarch64", "x86_64", "armv7"].contains(&arch),
            "arch {arch}"
        );
    }

    /// The twelve entries `manifest_rows()` in updater-manifest.sh writes.
    const MANIFEST_KEYS: [&str; 12] = [
        "darwin-aarch64",
        "windows-x86_64",
        "windows-x86_64-nsis",
        "windows-aarch64",
        "windows-aarch64-nsis",
        "linux-x86_64",
        "linux-x86_64-deb",
        "linux-x86_64-rpm",
        "linux-aarch64-deb",
        "linux-aarch64-rpm",
        "linux-armv7-deb",
        "linux-armv7-rpm",
    ];

    #[test]
    fn manifest_check_accepts_every_platform_the_manifest_writes() {
        for (os, arch) in [
            ("darwin", "aarch64"),
            ("windows", "x86_64"),
            ("windows", "aarch64"),
            ("linux", "x86_64"),
            ("linux", "aarch64"),
            ("linux", "armv7"),
        ] {
            assert!(
                manifest_has_update_for(MANIFEST_KEYS, os, arch),
                "{os}-{arch} should be found"
            );
        }
    }

    #[test]
    fn manifest_check_does_not_mix_up_platforms() {
        // Intel Mac is not offered; ARM Linux entries do not satisfy x86.
        assert!(!manifest_has_update_for(MANIFEST_KEYS, "darwin", "x86_64"));
        assert!(!manifest_has_update_for(
            ["linux-aarch64-deb"],
            "linux",
            "x86_64"
        ));
        assert!(!manifest_has_update_for(
            ["linux-armv7-deb"],
            "linux",
            "aarch64"
        ));
        assert!(!manifest_has_update_for(["linux-x86_64"], "linux", "armv7"));
        // A longer processor name must not match a shorter one by prefix.
        assert!(!manifest_has_update_for(
            ["linux-x86_64v3"],
            "linux",
            "x86_64"
        ));
        assert!(!manifest_has_update_for([], "linux", "x86_64"));
    }

    // ----------------------------------------------------------------
    // Arch Linux package copies (#1504)
    // ----------------------------------------------------------------

    /// Every key the manifest can carry, plus the Arch package's.
    const MANIFEST_KEYS_WITH_PACMAN: [&str; 13] = [
        "darwin-aarch64",
        "windows-x86_64",
        "windows-x86_64-nsis",
        "windows-aarch64",
        "windows-aarch64-nsis",
        "linux-x86_64",
        "linux-x86_64-deb",
        "linux-x86_64-rpm",
        "linux-aarch64-deb",
        "linux-aarch64-rpm",
        "linux-armv7-deb",
        "linux-armv7-rpm",
        "linux-x86_64-pacman",
    ];

    #[test]
    fn a_pacman_copy_needs_exactly_the_pacman_entry() {
        // Without the package entry, the other Linux entries must not count.
        assert!(!manifest_has_update_for_kind(
            MANIFEST_KEYS,
            "linux",
            "x86_64",
            InstallKind::Pacman
        ));
        assert!(manifest_has_update_for_kind(
            MANIFEST_KEYS_WITH_PACMAN,
            "linux",
            "x86_64",
            InstallKind::Pacman
        ));
        assert!(!manifest_has_update_for_kind(
            ["linux-x86_64-pacmanx"],
            "linux",
            "x86_64",
            InstallKind::Pacman
        ));
    }

    #[test]
    fn other_installs_keep_the_rule_they_had() {
        for (os, arch) in [
            ("darwin", "aarch64"),
            ("windows", "x86_64"),
            ("linux", "x86_64"),
            ("linux", "aarch64"),
            ("linux", "armv7"),
        ] {
            assert!(
                manifest_has_update_for_kind(MANIFEST_KEYS, os, arch, InstallKind::Other),
                "{os}-{arch}"
            );
        }
        // Their rule is unchanged: any entry for the machine counts, the new
        // one included (a release always carries the others beside it).
        assert!(manifest_has_update_for_kind(
            MANIFEST_KEYS_WITH_PACMAN,
            "linux",
            "x86_64",
            InstallKind::Other
        ));
    }

    #[test]
    fn a_pacman_copy_looks_only_for_the_package_file() {
        assert_eq!(
            pacman_asset_patterns("linux", "x86_64", InstallKind::Pacman),
            Some(vec!["_x86_64.pkg.tar.zst"])
        );
        // Not for any other install, nor for another machine type.
        assert_eq!(
            pacman_asset_patterns("linux", "x86_64", InstallKind::Other),
            None
        );
        assert_eq!(
            pacman_asset_patterns("linux", "aarch64", InstallKind::Pacman),
            None
        );
        // A release with only a .deb has no package for an Arch copy.
        let names = ["latest.json", "MeedyaDL_1.0.0_amd64.deb"];
        let patterns = pacman_asset_patterns("linux", "x86_64", InstallKind::Pacman).unwrap();
        assert!(!names.iter().any(|n| patterns.iter().any(|p| n.contains(p))));
        let with_package = ["MeedyaDL_1.0.0_x86_64.pkg.tar.zst"];
        assert!(with_package
            .iter()
            .any(|n| patterns.iter().any(|p| n.contains(p))));
    }

    #[test]
    fn this_test_machine_is_not_a_pacman_copy() {
        // Tests are never run from the Arch package, so the usual rules apply.
        assert_eq!(InstallKind::current(), InstallKind::Other);
        assert_eq!(no_package_reason(InstallKind::Other), None);
    }

    // ----------------------------------------------------------------
    // Known-bad-aware GAMDL update classification (independent review
    // fix — the update offer used to never consult the known-bad list)
    // ----------------------------------------------------------------

    #[test]
    fn classify_gamdl_latest_flags_a_known_bad_release_as_untested() {
        // The whole point of the fix: PyPI reporting a known-bad
        // version as "latest" must not sail through as an ordinary,
        // ungated update.
        let (is_untested, known_bad) = classify_gamdl_latest(Some("3.9"), "macos");
        assert!(is_untested, "a known-bad release must be flagged untested");
        assert!(
            known_bad.is_some(),
            "must report which known-bad entry matched"
        );
        assert_eq!(known_bad.unwrap().fixed_in, "3.9.1");

        // Written the other way, it is the same release.
        let (is_untested_alt, known_bad_alt) = classify_gamdl_latest(Some("3.9.0"), "macos");
        assert!(is_untested_alt);
        assert!(known_bad_alt.is_some());
    }

    #[test]
    fn classify_gamdl_latest_does_not_flag_the_fix_itself() {
        // The release that FIXES the known-bad entry must not itself be
        // reported as known-bad or untested (assuming it's within this
        // platform's ceiling).
        let (is_untested, known_bad) = classify_gamdl_latest(Some("3.9.1"), "macos");
        assert!(known_bad.is_none());
        assert!(
            !is_untested,
            "the fix release itself must not read as untested"
        );
    }

    #[test]
    fn classify_gamdl_latest_still_flags_ordinary_above_ceiling_releases() {
        // A release that is simply newer than anything validated (and
        // NOT on the known-bad list) must still be caught by the
        // pre-existing ceiling check — the known-bad addition must not
        // have replaced that logic, only extended it.
        let (is_untested, known_bad) = classify_gamdl_latest(Some("99.0.0"), "macos");
        assert!(is_untested);
        assert!(known_bad.is_none());
    }

    #[test]
    fn classify_gamdl_latest_handles_no_latest_version() {
        let (is_untested, known_bad) = classify_gamdl_latest(None, "macos");
        assert!(!is_untested);
        assert!(known_bad.is_none());
    }

    #[test]
    fn advice_about_a_broken_release_is_measured_against_what_is_installed() {
        // An independent review found this being measured against the
        // release being OFFERED instead. The helper decides between
        // "move back to" and "install" by comparing with what is
        // installed, so feeding it the wrong version made it describe a
        // move relative to a release the person may never have had —
        // somebody on 3.8.4 was told to "move back" to 3.8.5, which is
        // forward.
        let bad = crate::services::gamdl_capabilities::known_bad_version("3.9")
            .expect("3.9 must be on the known-bad list");

        // Held-back platform, and the person is BELOW its ceiling: going
        // to the ceiling is a step forward, so it must not read as going
        // back.
        let desc = gamdl_update_description(
            true,
            false,
            Some(bad),
            true,
            "windows-aarch64",
            Some("3.8.4"),
            Some("3.9"),
        )
        .expect("an update is available");
        assert!(
            !desc.contains("move back"),
            "3.8.4 is below the ceiling, so this is not a downgrade: {desc}"
        );

        // Same platform, but the person is ABOVE its ceiling: now it
        // really is going back, and must say so.
        let desc = gamdl_update_description(
            true,
            false,
            Some(bad),
            true,
            "windows-aarch64",
            Some("3.9"),
            Some("3.9"),
        )
        .expect("an update is available");
        assert!(
            desc.contains("move back"),
            "3.9 is above the ceiling, so this IS a downgrade and must say so: {desc}"
        );
    }

    #[test]
    fn an_ordinary_untested_release_is_still_offered_as_a_choice() {
        // The first attempt at the "cannot be installed" message got
        // this wrong, and a second review round caught it. On a platform
        // with no limit of its own, "above this platform's ceiling" and
        // "above the general ceiling" are the same sentence — so every
        // ordinary untested release, which the amber badge exists to
        // offer, would have been declared impossible to install.
        //
        // A newer release on macOS must still read as a choice.
        let window = crate::services::gamdl_capabilities::support_window();
        let newer = format!(
            "{}.99",
            window.maximum_tested.split('.').next().unwrap_or("3")
        );

        let desc = gamdl_update_description(
            true,
            false,
            None,
            true,
            "macos",
            Some(&window.maximum_tested),
            Some(&newer),
        )
        .expect("an update is available");
        assert!(
            !desc.contains("cannot be installed"),
            "macOS has no limit of its own, so this is installable on request: {desc}"
        );
        assert!(
            desc.contains("untested"),
            "it should read as untested, which is a choice: {desc}"
        );
    }

    #[test]
    fn with_nothing_installed_there_is_no_going_back() {
        // A second review round found the fallback telling somebody with
        // no GAMDL at all to "move back" to a version they had never
        // had. With nothing installed the advice has to read as what to
        // install, not as a retreat.
        let bad = crate::services::gamdl_capabilities::known_bad_version("3.9")
            .expect("3.9 must be on the known-bad list");

        for platform_id in ["macos", "windows-aarch64"] {
            let desc = gamdl_update_description(
                true,
                false,
                Some(bad),
                true,
                platform_id,
                None,
                Some("3.9"),
            )
            .expect("an update is available");
            assert!(
                !desc.contains("move back"),
                "{platform_id}: nothing is installed, so there is nowhere to move back to: {desc}"
            );
        }
    }

    #[test]
    fn a_release_this_platform_cannot_install_is_not_called_merely_untested() {
        // "Untested" invites a decision — you may install it and accept
        // the risk. A release above this platform's own limit cannot be
        // installed at all; the install path refuses it. An independent
        // review found the two being told apart nowhere, so the screen
        // offered a choice that did not exist.
        let window = crate::services::gamdl_capabilities::support_window();
        let Some(ceiling) = window.platform_ceilings.get("windows-aarch64") else {
            return; // No longer held back — nothing to prove.
        };
        let above = window.maximum_tested.clone();
        if !crate::services::gamdl_capabilities::is_above_ceiling_for_platform(
            &above,
            "windows-aarch64",
        ) {
            return; // The general ceiling has come down to meet it.
        }

        let desc = gamdl_update_description(
            true,
            false,
            None,
            true,
            "windows-aarch64",
            Some(ceiling),
            Some(&above),
        )
        .expect("an update is available");
        assert!(
            desc.contains("cannot be installed"),
            "a refused release must say so plainly, got: {desc}"
        );
        assert!(
            !desc.contains("(untested with this MeedyaDL build)"),
            "it must not read as an optional untested upgrade, got: {desc}"
        );
    }

    #[test]
    fn gamdl_update_description_prioritises_no_wheel_over_known_bad() {
        let bad = crate::services::gamdl_capabilities::known_bad_version("3.9")
            .expect("3.9 must be on the known-bad list");
        let desc = gamdl_update_description(
            true,
            true,
            Some(bad),
            true,
            "macos",
            Some("3.8.5"),
            Some("3.9"),
        )
        .expect("update_available=true must produce Some description");
        assert!(
            desc.contains("no compatible wheel"),
            "the harder blocker must win, got: {desc}"
        );
    }

    #[test]
    fn gamdl_update_description_names_the_fault_and_the_fix_for_a_known_bad_release() {
        // macOS tracks the global ceiling, which is itself the fix for
        // the 3.9 entry — so naming it plainly, with "or newer", is
        // correct here.
        let bad = crate::services::gamdl_capabilities::known_bad_version("3.9")
            .expect("3.9 must be on the known-bad list");
        let desc = gamdl_update_description(
            true,
            false,
            Some(bad),
            true,
            "macos",
            Some("3.8.5"),
            Some("3.9"),
        )
        .expect("update_available=true must produce Some description");
        assert!(
            desc.contains(bad.reason),
            "must include the actual reason, got: {desc}"
        );
        assert!(
            desc.contains(bad.fixed_in),
            "must name the fixed-in release, got: {desc}"
        );
        assert!(
            desc.contains("or newer"),
            "a platform that can install the fix may say 'or newer', got: {desc}"
        );
    }

    #[test]
    fn gamdl_update_description_never_offers_an_uninstallable_fix_as_an_update() {
        // Windows on ARM is held below the 3.9 entry's own `fixed_in`
        // (3.9.1) — the PyPI "latest" release IS the known-bad one, and
        // the description must not dress up a downgrade as an update,
        // must not say "or newer" (which would re-permit the broken
        // release), and must not name the un-installable 3.9.1 as
        // something to move TO — but it MUST still say why 3.9.1 isn't
        // reachable here, which means naming it as part of that
        // explanation.
        let window = crate::services::gamdl_capabilities::support_window();
        if !window.platform_ceilings.contains_key("windows-aarch64") {
            return; // Entry removed — nothing left to prove.
        }
        let bad = crate::services::gamdl_capabilities::known_bad_version("3.9")
            .expect("3.9 must be on the known-bad list");
        let desc = gamdl_update_description(
            true,
            false,
            Some(bad),
            true,
            "windows-aarch64",
            Some("3.9"),
            Some("3.9"),
        )
        .expect("update_available=true must produce Some description");
        assert!(
            !desc.contains("or newer"),
            "windows-aarch64 cannot install past its own ceiling, got: {desc}"
        );
        assert!(
            !desc.contains("Update to GAMDL 3.9.1") && !desc.contains("Install GAMDL 3.9.1"),
            "3.9.1 must never be framed as something to install here, got: {desc}"
        );
        assert!(
            desc.contains("3.9.1"),
            "must still name 3.9.1 to explain why it's unavailable, got: {desc}"
        );
        assert!(
            desc.contains("move back"),
            "the advised version is a downgrade from what's installed and must say so, got: {desc}"
        );
    }

    #[test]
    fn gamdl_update_description_uses_the_same_sentence_as_known_bad_advice() {
        // The point of the shared helper: this description and the
        // Settings badge (`dependencies::gamdl_classification_fields`)
        // and the explicit-install refusal
        // (`gamdl_service::refuse_unsupported_target`) must all embed
        // the exact same words for the same platform, not three
        // independently-worded approximations of the same fact.
        let bad = crate::services::gamdl_capabilities::known_bad_version("3.9")
            .expect("3.9 must be on the known-bad list");

        for platform_id in ["macos", "windows-aarch64"] {
            let desc = gamdl_update_description(
                true,
                false,
                Some(bad),
                true,
                platform_id,
                Some("3.9"),
                Some("3.9"),
            )
            .expect("update_available=true must produce Some description");
            let expected = gamdl_capabilities::known_bad_advice(
                bad.reason,
                bad.fixed_in,
                bad.version,
                platform_id,
            );
            assert!(
                desc.contains(&expected),
                "{platform_id}: description must embed known_bad_advice's exact sentence.\n\
                 expected to find: {expected}\n\
                 got: {desc}"
            );
        }
    }

    #[test]
    fn gamdl_update_description_falls_back_through_the_ordinary_states() {
        // Untested (no known-bad match) — generic warning.
        let desc = gamdl_update_description(
            true,
            false,
            None,
            true,
            "macos",
            Some("3.9.1"),
            Some("3.9.1"),
        )
        .unwrap();
        assert!(desc.contains("untested"));

        // Fully ordinary update.
        let desc = gamdl_update_description(
            true,
            false,
            None,
            false,
            "macos",
            Some("3.9.1"),
            Some("3.9.1"),
        )
        .unwrap();
        assert_eq!(desc, "New GAMDL version available on PyPI");

        // No update available at all — no description regardless of
        // the other flags.
        assert_eq!(
            gamdl_update_description(
                false,
                false,
                None,
                false,
                "macos",
                Some("3.9.1"),
                Some("3.9.1")
            ),
            None
        );
    }

    // ============================================================
    // Tool update-check tests (issue #273)
    // ============================================================

    /// The real example named in issue #273: GPAC jumped from a
    /// locally-detected `"2.4"` (MeedyaDL's own `MP4BOX_RE` parse of
    /// `"MP4Box - GPAC version 2.4-DEV..."`) to a GitHub release tagged
    /// `"26.07.0"` — more than a factor of ten in the major number.
    /// Exercises the real, shared `is_newer()` this module uses for
    /// every version comparison (not a re-implementation of it), so a
    /// naive-string-comparison regression (`"2.4" > "26.07.0"` reads
    /// true lexicographically, which would be the wrong answer) can't
    /// creep back in unnoticed.
    #[test]
    fn is_newer_handles_mp4boxs_real_major_version_jump() {
        assert!(is_newer("2.4", "26.07.0"));
        // And the reverse must not also read as newer — the shape a
        // broken comparator that always returns true would take.
        assert!(!is_newer("26.07.0", "2.4"));
    }

    /// `dependency_manager::normalize_bento4_version()` feeding straight
    /// into this module's real `is_newer()`, for the two cases that
    /// actually matter to a user: a genuine version bump reads as an
    /// update, and a difference that's ONLY in the build number — which
    /// MeedyaDL's own installed-version reader can never see, since it
    /// only ever extracts three dotted numbers — correctly reads as
    /// "nothing to offer" rather than proposing to reinstall what's
    /// already there.
    #[test]
    fn mirror_mp4decrypt_version_compares_correctly_once_normalized() {
        let installed = "1.6.0";

        // Mirror's raw "1-6-0-641" differs from "1.6.0" only in a build
        // number the local reader can't see at all — must not claim an
        // update is available.
        let mirror_same_release =
            crate::services::dependency_manager::normalize_bento4_version("1-6-0-641");
        assert!(!is_newer(installed, &mirror_same_release));

        // A genuine bump: mirror's patch number increased.
        let mirror_newer =
            crate::services::dependency_manager::normalize_bento4_version("1-6-1-650");
        assert!(is_newer(installed, &mirror_newer));
    }

    /// The exact fault this guard exists to stop.
    ///
    /// This test does NOT call the guard. It shows what the comparison
    /// does on its own, so the reason for the guard stays written down
    /// even if somebody later decides the guard looks unnecessary.
    #[test]
    fn an_error_message_compares_as_older_than_every_real_version() {
        // What a helper programme actually prints when it is installed
        // but cannot start. An independent reviewer found the archive
        // this app downloads for MP4Box on Linux needs a shared library
        // it does not contain.
        let what_it_printed = "MP4Box: error while loading shared libraries: \
                               libgpac.so.16: cannot open shared object file";

        // Left to itself, the comparison says this is out of date —
        // because anything unreadable is read as 0.0.0.
        assert!(
            is_newer(what_it_printed, "2.6.1"),
            "this is the fault: an error message reads as version 0.0.0, \
             so every real version looks newer than it"
        );
    }

    #[test]
    fn an_error_message_is_not_a_version() {
        for not_a_version in [
            // The real one, from the MP4Box report.
            "MP4Box: error while loading shared libraries: libgpac.so.16: \
             cannot open shared object file: No such file or directory",
            // The other shapes a programme that will not start produces.
            "dyld: Library not loaded: /opt/homebrew/lib/libgpac.12.dylib",
            "command not found",
            "Permission denied",
            "Usage: mp4decrypt [options] <input> <output>",
            "error: unrecognised option '--version'",
            "",
            "   ",
            // A version number is not a version if nothing precedes it.
            "unknown",
        ] {
            assert!(
                !looks_like_a_version(not_a_version),
                "{not_a_version:?} is not a version number"
            );
        }
    }

    #[test]
    fn the_real_shapes_tools_print_are_all_accepted() {
        // Taken from what the five helper programmes this app installs
        // actually print, not invented. Refusing any of these would
        // trade a confident wrong answer for a confident "cannot tell",
        // which is no improvement.
        for a_version in [
            "2.6.1",      // MP4Box
            "1.6.0-641",  // mp4decrypt, as the mirror records it
            "26.07.0",    // FFmpeg, zero-padded month
            "v0.3.0",     // N_m3u8DL-RE, tag form
            "24.12",      // MediaInfo, two components only
            "7.1.1",      // FFmpeg, ordinary
            "0.5.1-beta", // a pre-release suffix
            "  3.8.5  ",  // whitespace either side
        ] {
            assert!(
                looks_like_a_version(a_version),
                "{a_version:?} is a version this app has to be able to read"
            );
        }
    }

    #[test]
    fn the_reason_quotes_what_the_programme_actually_said() {
        // The person reading this needs the programme's own words: that
        // is what they will search for, and what tells them whether it
        // is a missing library, a permission problem or something else.
        let reason = unreadable_version_reason(
            "MP4Box",
            "MP4Box: error while loading shared libraries: libgpac.so.16",
        );
        assert!(reason.contains("MP4Box"), "names the programme");
        assert!(
            reason.contains("libgpac.so.16"),
            "quotes what it actually said, so the person can act on it"
        );
        assert!(
            !reason.contains("0.0.0"),
            "never shows the made-up version the comparison would have used"
        );
    }

    #[test]
    fn a_very_long_error_is_cut_at_a_whole_character() {
        // Some programmes print a whole paragraph. Cutting by bytes
        // through the middle of an accented character stops the
        // program — that is issue #229, and this wording is built from
        // text MeedyaDL did not write, so it has to use the safe cut.
        let long_and_accented = "é".repeat(500);
        let reason = unreadable_version_reason("MediaInfo", &long_and_accented);
        assert!(reason.len() < 500, "the quoted part is shortened");
        // Reaching here at all is most of the test: a cut mid-character
        // would have stopped the program before this line.
        assert!(reason.contains("MediaInfo"));
    }

    /// Proves the guard is actually WIRED IN, not merely present.
    ///
    /// The earlier tests in this file check `looks_like_a_version` on
    /// its own — they would pass just as happily if nothing ever called
    /// it. This one goes through the function both comparison sites
    /// use, so deleting the guard from that function fails this test.
    /// (Checked by deleting it: this test and
    /// `an_unreadable_version_is_caught_even_when_there_is_nothing_to_compare_against`
    /// then fail — two in all — while the predicate tests above carry on
    /// passing, which is exactly why this test had to exist.)
    #[test]
    fn a_programme_that_cannot_report_its_version_is_not_called_out_of_date() {
        let verdict = compare_installed_against_latest(
            Some("MP4Box: error while loading shared libraries: libgpac.so.16"),
            Some("2.6.1"),
        );
        assert_eq!(
            verdict,
            VersionVerdict::Unreadable,
            "an error message must never be compared as if it were a version"
        );
        assert_ne!(
            verdict,
            VersionVerdict::UpdateAvailable,
            "this is the false 'update available' that never went away, \
             however many times the person pressed Update"
        );
    }

    #[test]
    fn an_ordinary_out_of_date_tool_is_still_reported() {
        // The guard must not have made the check useless.
        assert_eq!(
            compare_installed_against_latest(Some("2.4.0"), Some("2.6.1")),
            VersionVerdict::UpdateAvailable
        );
    }

    #[test]
    fn a_current_tool_stays_quiet() {
        assert_eq!(
            compare_installed_against_latest(Some("2.6.1"), Some("2.6.1")),
            VersionVerdict::NothingNewer
        );
        // Newer than the latest published — someone building from
        // source. Not an update, and not an error either.
        assert_eq!(
            compare_installed_against_latest(Some("2.7.0"), Some("2.6.1")),
            VersionVerdict::NothingNewer
        );
    }

    #[test]
    fn nothing_installed_is_not_the_same_as_unreadable() {
        // "Not installed" is handled elsewhere, by the Tools page. It
        // must not come back here as a thing that could not be checked,
        // or every missing optional tool would raise a notice.
        assert_eq!(
            compare_installed_against_latest(None, Some("2.6.1")),
            VersionVerdict::NothingNewer
        );
    }

    #[test]
    fn an_unreadable_version_is_caught_even_when_there_is_nothing_to_compare_against() {
        // The order matters. If the "is there a latest version?" check
        // came first, a tool whose upstream tag is unparseable (FFmpeg's
        // builds use tags like "latest") would quietly skip the
        // readability check — and the next time that tag did parse, the
        // false update would reappear. Ask about the installed string
        // first, always.
        assert_eq!(
            compare_installed_against_latest(Some("command not found"), None),
            VersionVerdict::Unreadable
        );
    }

    #[test]
    fn a_check_that_did_not_finish_is_listed_not_dropped() {
        // The fault: a failed check made the component vanish, so with no
        // internet the page said "You're up to date!" having checked
        // nothing. The entry must carry a reason, so the page lists it
        // under "could not check", and must never claim an update.
        let entry = check_did_not_complete("MP4Box", Some("mp4box"));
        assert_eq!(entry.name, "MP4Box");
        assert!(!entry.update_available, "a failed check is never an update");
        assert_eq!(
            entry.not_checkable_reason.as_deref(),
            Some(CHECK_DID_NOT_COMPLETE),
            "the reason is what puts it on the 'could not check' list"
        );
        assert_eq!(entry.tool_id.as_deref(), Some("mp4box"));
    }

    #[test]
    fn gamdl_the_app_and_python_get_no_made_up_tool_id() {
        // Their normal entries have no tool id. Inventing one could route
        // an Update button to the tool installer for something that is
        // not a tool.
        for name in ["GAMDL", "MeedyaDL", "Python Runtime"] {
            let entry = check_did_not_complete(name, None);
            assert_eq!(entry.tool_id, None, "{name} must not get a tool id");
            assert!(entry.not_checkable_reason.is_some());
        }
    }

    #[test]
    fn an_unreadable_latest_version_is_not_called_nothing_newer() {
        // Only the installed side used to be checked. A release tag with
        // no number, or a mirror entry like "unknown", read as 0.0.0 and so
        // as "nothing newer" -- a guess dressed up as an answer (Codex,
        // batch-5 review, finding 4).
        for latest in [None, Some("unknown"), Some("latest"), Some("")] {
            assert_eq!(
                compare_installed_against_latest(Some("2.4.0"), latest),
                VersionVerdict::LatestUnreadable,
                "latest = {latest:?} cannot be compared against"
            );
        }
    }

    #[test]
    fn a_broken_installed_version_is_still_reported_first() {
        // When BOTH sides are unreadable, the installed side is the one
        // the person can act on (reinstall), so it is the one reported.
        assert_eq!(
            compare_installed_against_latest(Some("command not found"), Some("unknown")),
            VersionVerdict::Unreadable
        );
    }

    #[test]
    fn the_version_that_is_checked_is_the_version_that_is_compared() {
        // A leading "v" used to pass the check and then be compared as
        // 0.0.0; a word after the first number used to pass and be
        // compared as zero (Codex, batch-5 review round 2).
        assert_eq!(
            compare_installed_against_latest(Some("2.4.0"), Some("v2.6.0")),
            VersionVerdict::UpdateAvailable,
            "a pinned `v2.6.0` is newer than 2.4.0"
        );
        assert_eq!(
            compare_installed_against_latest(Some("v2.6.0"), Some("2.6.0")),
            VersionVerdict::NothingNewer
        );
        assert_eq!(
            compare_installed_against_latest(Some("2.4.0"), Some("2.unknown")),
            VersionVerdict::LatestUnreadable,
            "`2.unknown` is not a version and must not be read as 2.0.0"
        );
        assert_eq!(
            compare_installed_against_latest(Some("2.unknown"), Some("2.6.0")),
            VersionVerdict::Unreadable
        );
    }

    #[test]
    fn a_real_version_reading_includes_nightly_but_not_an_error() {
        // FFmpeg's BtbN builds read as "nightly"; that means it ran.
        assert!(is_a_real_version_reading("nightly"));
        assert!(is_a_real_version_reading("7.1.1"));
        // What a programme that cannot start prints is not a reading.
        assert!(!is_a_real_version_reading(
            "ffmpeg: error while loading shared libraries: libavdevice.so.61"
        ));
        assert!(!is_a_real_version_reading(""));
    }

    #[test]
    fn a_build_label_does_not_make_a_version_look_older() {
        // "2.6.1+build" used to be compared as 2.6.0 (Codex, follow-up
        // review of 360ea73e).
        assert_eq!(
            compare_installed_against_latest(Some("2.6.1+build.7"), Some("2.6.1")),
            VersionVerdict::NothingNewer
        );
        assert_eq!(
            compare_installed_against_latest(Some("2.6.1 (release)"), Some("2.6.2")),
            VersionVerdict::UpdateAvailable
        );
    }
}

/// Step 1.1 of the GAMDL 5 preparation plan: every wrapper warning between
/// 3.x and 4.x releases, pinned before anything else changes.
#[cfg(test)]
mod golden_tests {
    use super::{wrapper_note_for, wrapper_note_with_certainty, GAMDL_5_SIGN_IN_NOTE};
    use crate::utils::golden::assert_golden;

    #[tokio::test]
    async fn a_move_to_gamdl_5_tells_wrapper_and_cookie_users() {
        let mut settings = crate::models::settings::AppSettings {
            use_wrapper: false,
            cookies_path: None,
            ..Default::default()
        };
        assert_eq!(
            wrapper_note_with_certainty(&settings, "4.1.3", "5.0").await,
            None
        );
        let told = Some((GAMDL_5_SIGN_IN_NOTE.to_string(), false));
        settings.cookies_path = Some("/music/cookies.txt".to_string());
        for from in ["3.5.2", "3.9.1", "4.1.3"] {
            for target in ["5.0", "5.0.0.dev0"] {
                assert_eq!(
                    wrapper_note_with_certainty(&settings, from, target).await,
                    told
                );
            }
        }
        // Cookie users are still not warned about a 3.x or 4.x move.
        assert_eq!(
            wrapper_note_with_certainty(&settings, "3.9.1", "4.1.3").await,
            None
        );
        settings.cookies_path = None;
        settings.use_wrapper = true;
        assert_eq!(
            wrapper_note_with_certainty(&settings, "4.1.3", "5.0").await,
            told
        );
        assert_eq!(wrapper_note_for(Some("5.0"), "5.1", true, None), None);
    }

    #[test]
    fn golden_wrapper_notes() {
        const VERSIONS: [&str; 7] = [
            "3.5.2", "3.8.1", "3.9.1", "4.0.2", "4.1.1", "4.1.2", "4.1.3",
        ];
        let mut notes: Vec<String> = Vec::new();
        let mut rows = String::new();
        for installed in std::iter::once(None).chain(VERSIONS.map(Some)) {
            for target in VERSIONS {
                for reported in [None, Some("0.0.2"), Some("1.0.0"), Some("1.0.1")] {
                    assert_eq!(
                        wrapper_note_for(installed, target, false, reported),
                        None,
                        "nobody without the wrapper is warned"
                    );
                    let cell = match wrapper_note_for(installed, target, true, reported) {
                        None => "none".to_string(),
                        Some(note) => {
                            let i = notes.iter().position(|n| *n == note).unwrap_or_else(|| {
                                notes.push(note);
                                notes.len() - 1
                            });
                            format!("note {}", i + 1)
                        }
                    };
                    rows.push_str(&format!(
                        "{} -> {target}, wrapper reports {}: {cell}\n",
                        installed.unwrap_or("nothing"),
                        reported.unwrap_or("nothing")
                    ));
                }
            }
        }
        for (i, note) in notes.iter().enumerate() {
            rows.push_str(&format!("note {}: {note}\n", i + 1));
        }
        assert_golden("services/golden/wrapper_notes.txt", &rows);
    }
}
