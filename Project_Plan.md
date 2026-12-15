<!-- Copyright (c) 2024-2026 MeedyaSuite -->
<!-- Licensed under the MIT License. See LICENSE file in the project root. -->

# 📋 MeedyaDL - Project Plan & Status

> A multiplatform media downloader built with Tauri 2.0 + React + TypeScript

---

## 📌 Current Version

**v1.13.0-alpha.101** (Alpha channel, read from `alpha`'s published releases on 2 Dec 2026) — all 6 phases complete, plus the post-release work listed below <!-- x-release-please-version -->

| Channel | Branch | Latest version |
|---------|--------|----------------|
| Stable | `main` | 1.10.15 |
| Release candidate | `release-candidate` | 1.0.0-rc.54 |
| Beta | `beta` | 1.9.4-beta.27 |
| Alpha | `alpha` | 1.13.0-alpha.101 |

The big combined pull request (#1420) was merged into `alpha` on 17 Nov and shipped as v1.13.0-alpha.91. On 23 Nov the dependency updates for `beta`, `release-candidate` and `main` were each combined into one pull request (#1478, #1479, #1480) and merged; beta.24 and rc.51 came from those. Current work happens on the `work-in-progress` branch (see the handoff). Version numbers go stale quickly, because every push to a channel branch cuts the next one. Re-read them from each branch's `package.json`.

---

## 🎯 Project Overview

**MeedyaDL** is a multiplatform media downloader providing a user-friendly graphical interface. Currently supports Apple Music via GAMDL, with planned support for additional media services. Runs on macOS, Windows, Linux, and Raspberry Pi.

### Architecture

| Layer | Technology | Purpose |
|-------|-----------|---------|
| **Frontend** | React + TypeScript | User interface components |
| **Build Tool** | Vite | Fast frontend bundling |
| **Styling** | Tailwind CSS v4 | Platform-adaptive themes |
| **Desktop Framework** | Tauri 2.0 | Native window, IPC, plugins |
| **Backend** | Rust | Services, process management |
| **State** | Zustand | Frontend state management |
| **CI/CD** | GitHub Actions | Automated builds & releases |

### Platform Support

| Platform | Architecture | Status | Format |
|----------|-------------|--------|--------|
| macOS | Apple Silicon (ARM64) | ✅ Complete | `.dmg` |
| Windows | x64 (64-bit) | ✅ Complete | `.exe` (NSIS) |
| Windows | ARM64 | ✅ Complete | `.exe` (NSIS) |
| Linux | x64 | ✅ Complete | `.deb`, `.AppImage`, `.rpm` |
| Linux | ARM64 | ✅ Complete | `.deb`, `.rpm` |
| Linux | ARMv7 | ✅ Complete | `.deb`, `.rpm` |

---

## 📦 Phase 1: Project Foundation

**Status:** ✅ Complete

Replaced the old PyQt5 prototype with a modern Tauri 2.0 + React + TypeScript scaffold.

### Deliverables
- ✅ Project directory structure (src-tauri, src, help, assets, scripts)
- ✅ Tauri configuration (tauri.conf.json, capabilities, plugins)
- ✅ React + TypeScript + Vite frontend scaffold
- ✅ Tailwind CSS v4 with platform-adaptive themes (macOS, Windows, Linux)
- ✅ Rust backend with command/service/model/util module structure
- ✅ All GAMDL CLI options modeled as typed Rust enums/structs
- ✅ GitHub Actions: CI (lint+test+build), Release (multi-platform), Changelog (auto-generate)
- ✅ Documentation framework (README, Project_Plan, CHANGELOG, help/)
- ✅ Code tooling (ESLint, Prettier, commitlint, git-cliff)
- ✅ Copyright automation script

---

## 🔧 Phase 2: Core Backend (Rust/Tauri)

**Status:** ✅ Complete

Build the Rust services that power the application: Python management, GAMDL installation, dependency downloads, CLI command construction, settings, and credential storage.

### Key Deliverables

#### 2.1 Python Runtime Manager

- ✅ Download portable Python from [python-build-standalone](https://github.com/astral-sh/python-build-standalone)
- ✅ Platform-specific builds (macOS ARM, Windows x64, Linux x64, etc.)
- ✅ Install to self-contained app data directory
- ✅ Version tracking and upgrade support

#### 2.2 GAMDL Installation

- ✅ Install GAMDL via `pip install gamdl` into portable Python
- ✅ Version checking via PyPI API
- ✅ Upgrade support with compatibility verification

#### 2.3 Dependency Manager

- ✅ Download and manage: FFmpeg, mp4decrypt, N_m3u8DL-RE, MP4Box, MediaInfo (all required). rclone is registered as an optional tool for future cloud uploads but is not offered to anyone yet (it is hidden from Settings > Tools and the setup wizard until upload ships)
- ✅ Platform-specific download URLs and extraction
- ✅ Version tracking and binary verification
- ✅ Display name → tool ID resolution (`resolve_tool_id()`)
- ✅ System PATH detection — check for existing tool installs before downloading
- ✅ Minimum version requirements via `tool-versions.toml` config file

#### 2.4 GAMDL CLI Wrapper

- ✅ Construct CLI commands from typed `GamdlOptions` struct
- ✅ Spawn subprocess with stdout/stderr capture
- ✅ Parse output for progress tracking
- ✅ Process lifecycle management (start, monitor, cancel)

#### 2.5 Settings Service

- ✅ App settings persisted as JSON
- ✅ GAMDL config.ini sync
- ✅ Default fallback quality chains
- ✅ Path resolution and validation

#### 2.6 Credential Store

- ✅ OS keychain integration via `keyring` crate
- ✅ Secure storage in the keychain for the MusicKit private key, an Apple Music web player key and a developer-tools marker (the Apple Music sign-in itself is in the cookies file; wrapper addresses and other API keys are in the settings file)
- ✅ Platform: macOS Keychain, Windows Credential Manager, Linux Secret Service
- ✅ Linux without a keyring: an opt-in key file readable only by the user's account, moved into a keyring when one appears (#1506)

---

## 🎨 Phase 3: Core UI

**Status:** ✅ Complete

Build the React frontend with platform-adaptive styling, navigation, download form, settings, and first-run setup wizard.

### Key Deliverables

#### 3.1 Main Layout

- ✅ Sidebar navigation (Download, Queue, Library, History, Activity, Updates, Settings, Help)
- ✅ The operating system's own title bar on every platform
- ✅ Status bar showing queue counts, the after-queue action and the app version

#### 3.2 Download Form

- ✅ URL input with Apple Music content type auto-detection
- ✅ Quality selector with per-download override capability
- ✅ Support for multiple URLs (batch downloads)

#### 3.3 Settings Pages (11 tabs)

There is no "Paths" tab — the output folder lives on the General tab, and tool binary paths plus the temp directory live on the Tools tab. The 11 tabs actually registered in `src/components/settings/SettingsPage.tsx`, in on-screen order, are:

1. ✅ **General** - Output path, language, overwrite, auto-start queue, updates
2. ✅ **Codec & Resolution** - Default audio codec, video resolution, format
3. ✅ **Codec Fallback Order** - Drag-to-reorder fallback chains for music and video
4. ✅ **Tools** - Tool status/install, custom tool binary paths, temp directory
5. ✅ **Cookies** - Cookie file import, validation, expiry warnings
6. ✅ **Lyrics** - Synced lyrics format (LRC/SRT/TTML)
7. ✅ **Cover Art** - Format (JPG/PNG/Raw), size, animated artwork, cross-service cover art upgrade
8. ✅ **Metadata** - AcoustID fingerprinting, ReplayGain analysis, song.link links
9. ✅ **Templates** - Folder and file naming templates
10. ✅ **Spotify** - Session/sign-in and the M9 anti-ban safeguards (hidden behind the developer-only preview switch for regular users)
11. ✅ **Advanced** - Wrapper, download/remux modes, API credentials, crash reporting, diagnostics

The BBC iPlayer and YouTube placeholder tabs (`BBCiPlayerTab.tsx`, `YouTubeTab.tsx`) were deleted in October 2026: they were never in the tab list and only said "Coming Soon". Each service gets a real tab when it ships (M8/M10).

#### 3.4 First-Run Setup Wizard

- ✅ 6-step wizard: Welcome → Python Install → GAMDL Install → Dependencies → Cookie Import → Complete

---

## ⬇️ Phase 4: Download System

**Status:** ✅ Complete

Implement the download queue, fallback quality architecture, progress tracking, and error handling.

### Key Deliverables

#### 4.1 Download Queue

- ✅ Queue-based execution, one item at a time
- ✅ Auto-process next item on completion
- ✅ Cancel, retry, remove actions per item

#### 4.2 Fallback Quality Architecture

✅ Default music fallback chain:

1. 🎵 Lossless (ALAC) - 24-bit/192kHz
2. 🎵 Dolby Atmos - Spatial audio
3. 🎵 Dolby Digital (AC3)
4. 🎵 AAC (256kbps) Binaural
5. 🎵 AAC (256kbps at up to 48kHz)
6. 🎵 AAC Legacy (256kbps at up to 44.1kHz)

✅ Default video codec fallback chain:

1. 🎬 H.265
2. 🎬 H.264

Picture size is a separate setting and is not part of any chain. It sets a ceiling (2160p by default), and the app fetches the best quality at or below that ceiling in a single attempt — so there is never a "size unavailable" case to step down from.

#### 4.3 Progress Tracking

- ✅ Real-time GAMDL output parsing
- ✅ Per-track progress for albums/playlists
- ✅ Speed and ETA display

#### 4.4 Error Handling

- ✅ Authentication errors → Cookie Settings redirect
- ✅ Codec errors → Automatic fallback
- ✅ Network errors → Auto-retry (3 retries, 4 attempts in all; the item goes straight back into the queue, with no waiting period between tries)
- ✅ Clear error messages with actionable guidance

---

## 🚀 Phase 5: Advanced Features

**Status:** ✅ Complete

### Key Deliverables

- ✅ **Cookie Import UI** - Step-by-step instructions, validation, expiry warnings
- ✅ **Auto-Update Checker** - GAMDL (PyPI), Python, tools, app self-update. (Correction, September 2026: of the five helper tools, only N_m3u8DL-RE was actually being checked until #273 — see Post-Release Features.)
- ✅ **In-App Help System** - Markdown renderer, search, help topics (21 files in `help/*.md`, rewritten in November 2026 as an end-user guide; the in-app viewer reads and shows 20 of them — every one except `index.md`, the GitHub-only table of contents — with no separate hand-typed copy)
- ✅ **System Tray** - Minimize to tray, download count badge
- ✅ **Service Architecture** - Extensible pattern for future YouTube Music / Spotify support

---

## ✨ Phase 6: Polish & Release

**Status:** ✅ Complete

### Key Deliverables

- ✅ SVG icon set (app icon + UI icons)
- ✅ Platform testing (macOS, Windows, Linux)
- ✅ Complete help documentation (21 files in `help/*.md`)
- ✅ Release workflow verification (release-please v4)
- ✅ README with badges and project structure

---

## 🆕 Post-Release Features (v0.1.1 — v0.3.11+)

**Status:** ✅ Complete

### Deliverables

- ✅ **Browser cookie auto-import** - Detect installed browsers, extract Apple Music cookies automatically
- ✅ **Embedded Apple Music login window** - Sign in directly within the app to extract cookies (no browser extension needed)
- ✅ **Enhanced error handling** - Improved cookie import feedback and error messages
- ✅ **Animated cover art download** - MusicKit API integration for downloading animated (motion) cover art (FrontCover.mp4, FrontCoverPortrait.mp4) via FFmpeg HLS conversion
- ✅ **MusicKit credential management** - Team ID and Key ID in settings, private key in OS keychain, ES256 JWT generation
- ✅ **Animated artwork documentation** - Setup guide, troubleshooting, privacy info
- ✅ **Hidden animated artwork files** - OS-level hidden attribute on downloaded FrontCover.mp4/FrontCoverPortrait.mp4 (macOS: `chflags hidden`, Windows: `attrib +H`, Linux: `.` prefix rename). Configurable toggle in Settings > Cover Art (off by default since #449).
- ✅ **Configurable companion downloads** - 5 preset modes (Disabled, Atmos→Lossless, Atmos→Lossless+Lossy, Specialist→Lossy, Atmos→All Formats) plus Custom mode with multi-select codec checkboxes, with [Lossless]/[Dolby Atmos] file suffixes
- ✅ **Multi-select artist auto-select** - Checkbox group for selecting multiple artist content types (Main Albums, Singles & EPs, Music Videos, etc.) simultaneously. MeedyaDL creates N separate queue items for artist URLs (one per selected mode) since GAMDL only accepts a single `--artist-auto-select` value per invocation.
- ✅ **Lyrics embed + sidecar** - Both embedded in file metadata AND saved as separate sidecar files (LRC/SRT/TTML)
- ✅ **Metadata enrichment** - Comprehensive post-download enrichment: codec tags, source/channel tags, Apple Music API metadata (ISRC, UPC, genre, advisory, artist IDs, artwork URLs), song.link cross-platform links. Shared `apple_music_api.rs` module for MusicKit JWT, URL parsing, and catalog API.
- ✅ **AcoustID fingerprinting** (opt-in) - Chromaprint audio fingerprints via embedded rusty-chromaprint library + acoustid.org API lookup. Writes `Acoustid Id` and `Acoustid Fingerprint` tags. No external binary required. API key embedded at compile time via `ACOUSTID_API_KEY` env var; users can override with custom key in Settings > Metadata.
- ✅ **Music video companion downloads** (opt-in) - Automatically find and download music videos for audio tracks via Apple Music API `relate=music-videos`. Requires MusicKit credentials. Videos use video quality settings (resolution, codec priority, remux format). Toggle in Settings > Codec & Resolution > Video Quality, disabled when MusicKit credentials not configured. Enrichment pipeline Step 6.
- ✅ **Visual template builder** - Interactive chip/pill-based UI (`TemplateBuilder` component) for building GAMDL file/folder naming templates. Replaces plain text inputs with visual segment composition. Template variables and common literals available in dropdown menu; raw-edit toggle for power users. Real-time preview rendering with sample metadata.
- ✅ **ReplayGain loudness analysis** (opt-in) - FFmpeg EBU R128 filter for non-destructive volume normalisation tags (`replaygain_track_gain`, `replaygain_track_peak`)
- ✅ **Enhanced LRC with word-by-word sync** - Automatically converts Apple Music TTML lyrics to Enhanced LRC with word-level synchronized timestamps (`<mm:ss.xx>` inline word timing). Parses TTML XML via `roxmltree`, extracts `<span>` word timing from `itunes:timing="Word"` documents, generates backward-compatible Enhanced LRC. Saves `.lrc` sidecar and embeds in M4A/M4V metadata via `©lyr` atom. Falls back to standard line-level LRC for songs without word-level data. New `enhanced_lyrics_service.rs` module.
- ✅ **Queue persistence and crash recovery** - Auto-save to `queue.json` after every mutation; auto-resume on startup. Failed downloads persist across restarts with error messages for manual retry
- ✅ **Queue export/import** - `.meedyadl` file format with native save/open dialogs for cross-device transfer
- ✅ **Manual workflow dispatch** - `workflow_dispatch` on CI, Changelog, Release Please, Release for conserving Actions minutes
- ✅ **Release-please branch fix** - Corrected branch naming to `release-please--branches--main--components--meedyadl`
- ✅ **Release-please state fix** - Retroactive v0.1.4 tag/release, label update, v0.3.1 tag alignment
- ✅ **Fix Linux ARM cross-compilation** - Restrict default apt sources to amd64, add `ports.ubuntu.com` for ARM packages
- ✅ **Fix release workflow manual dispatch** - Tag input parameter, `shell: bash` for Windows compatibility, checkout by tag ref
- ✅ **Fix tool installation failures on macOS** - Frontend sent display names, backend expected IDs; added `resolve_tool_id()`
- ✅ **Fix mp4decrypt (Bento4) download 404 on macOS** - URL suffix changed to `universal-apple-macosx`
- ✅ **Fix Linux ARM builds** - Skip AppImage (exec format error on x86_64 runners), only produce .deb and .rpm
- ✅ **Mark all four external tools as required** - FFmpeg, mp4decrypt, N_m3u8DL-RE, MP4Box
- ✅ **Fix setup re-check on reopen** - Wizard now re-appears if any required tool is missing (not just Python + GAMDL)
- ✅ **Disclaimer** - Added to both the first-run setup welcome screen and Help documentation section
- ✅ **Fix help documentation formatting** - Installed `@tailwindcss/typography` plugin; added platform-adaptive prose color overrides so headings, paragraphs, and links render correctly across all themes
- ✅ **macOS code signing entitlements** - Added `Entitlements.plist` with hardened runtime permissions for subprocess execution and network access
- ✅ **Fix N_m3u8DL-RE download 404** - Use GitHub API for dynamic asset URL resolution (naming conventions change between releases)
- ✅ **Fix MP4Box macOS auto-install** - Try Homebrew first (`brew install gpac`), fall back to GPAC `.pkg` extraction
- ✅ **Fix mp4decrypt (Bento4) download 404 on Windows/Linux** - Naming changed at build 633: `win32` → `x86_64-microsoft-win32`, `linux-x86_64` → `x86_64-unknown-linux`
- ✅ **Fix MP4Box on Windows** - GPAC discontinued ZIP archives; now downloads NSIS `.exe` installer and runs silently
- ✅ **Fix MP4Box on Linux** - GPAC discontinued tarballs; now downloads `.deb` and extracts via `ar` + `tar`
- ✅ **System PATH detection for external tools** - Checks system PATH for FFmpeg, mp4decrypt, N_m3u8DL-RE, MP4Box before downloading; copies compatible system binaries to managed directory (later changed: a compatible system copy is now used where it is, with only a pointer to it stored, rather than copied)
- ✅ **Tool version requirements config** - New `tool-versions.toml` with minimum versions per tool, compiled into binary via `include_str!()`
- ✅ **Dependency source tracking** - `DependencyStatus.source` field ("system" or "managed") with "System" badge in setup wizard
- ✅ **Fix ARMv7 artifact naming** - Split build/upload for ARMv7; rename `armhf`/`armhfp` → `armv7` before uploading to release
- ✅ **Improved release page download guidance** - User-friendly download table with plain-language platform descriptions
- ✅ **UI stall prevention on FUSE mounts** (v0.6.2) - Wrapped blocking mp4ameta Tag I/O in `spawn_blocking()` across 4 enrichment services. Added yield points between enrichment steps. Prevents tokio runtime starvation on slow CloudMounter/NFS mounts.
- ✅ **Codec suffix fix for native priority** (v0.6.2) - Primary download uses clean filenames when native `--song-codec-priority` is active (actual codec unknown until GAMDL finishes). All companion tiers get forced suffixes via `force_all_suffixes` parameter.
- ✅ **Lyrics format fallback chain** (v0.6.3) - When primary lyrics format (TTML) fails, automatically retries with LRC (audio) or SRT (video). Content-type-aware ordering. New `lyrics_fallback_enabled` setting (default: true).
- ✅ **Per-endpoint pre-flight logging** (v0.6.3) - Internet connectivity check now logs each endpoint's result (name, URL, HTTP status, response time) for diagnostics.
- ✅ **Fix --song-codec flag removal** (v0.6.3) - GAMDL 2.9.1 removed `--song-codec`; companion downloads and fallback retries now use `--song-codec-priority` with single codec values.
- ✅ **Fix Enhanced LRC blocking companion lyrics** (v0.6.3) - When Enhanced LRC was enabled, lyrics format checkboxes were disabled. Now TTML stays locked as primary but LRC/SRT can be selected as companions.
- ✅ **Fix file picker Browse defaultPath** (v0.6.3) - Browse buttons now open at the currently configured path instead of the OS-remembered last-used directory.
- ✅ **Internal codec and format registry** (v0.6.3) - TOML-based codec registry (`codecs.toml`) with 16 audio codecs, 3 meta codecs, 4 video codecs, 5 lyrics formats. Per-service CLI flag mappings, MIME types, and bridge functions to existing SongCodec enum. Background preparation for future planned features.
- ✅ **JS obfuscation for release builds** (v0.6.3) - Terser-based minification with aggressive name mangling, console stripping, and dead code elimination. Zero runtime performance impact (build-time only). Debug builds unaffected.
- ✅ **WebVTT subtitle generation** (v0.6.4) - Enrichment Step 2c generates WebVTT (`.vtt`) subtitle files from existing lyrics sidecars. Source priority: TTML (richest timing data with word-level `<span>` support), SRT (has start+end times), LRC (start times only, 3s estimated duration). New `generate_webvtt` setting (default: false). Toggle in Settings > Lyrics.
- ✅ **MusicBrainz recording lookup** (v0.6.4; module split + guarded search fallback added for 2026-11-30 search-upgrade readiness) - Enrichment Step 6b discovers music videos and cross-platform URLs via the MusicBrainz database, now split into `services/musicbrainz_service/` (`mod.rs` + `relations.rs` + `search.rs`). Identifier chain, always tried first: (T1) Apple Music URL lookup via MB's URL browse endpoint (latent), (T2) ISRC lookup via the dedicated `/isrc` endpoint (the live path), (T3) MusicBrainz recording ID direct lookup from AcoustID (latent). When all three miss, a guarded search fallback (S1 recording search + S2 once-per-album wildcard URL search, both identifier-discovery only — every relationship is still read back out of lookup/browse, never out of a search response) resolves further tracks, gated by the new `musicbrainz_search_fallback` setting (default: true) and an advisory-only Solr-version probe that only affects request economy, never parsing. No credentials required (free public API). Rate-limited to 1 req/sec via a single process-global limiter. Returns all discovered platform URLs (Apple Music, YouTube, Spotify, Deezer, Tidal, SoundCloud, Bandcamp) for future cross-platform song discovery — logged for diagnostics today, persisting them is still planned. Storefront-aware URL rewriting (implemented, not yet wired). `musicbrainz_lookup` setting (default: false) gates the whole feature; `musicbrainz_search_fallback` (default: true) gates just the search tier. Toggle in Settings > Codec & Resolution > Video Quality.
- ✅ **Pre-release flag for all releases** (v0.6.4) - All GitHub Releases marked as pre-release until v1.0. Release download table includes direct download links, platform emojis, and Raspberry Pi GDebi installation note.
- ✅ **Release title format** (v0.6.4) - GitHub Release titles use just the version tag (e.g., `v0.6.4`) without app name prefix for cleaner release listing
- ✅ **Rosetta 2 detection on Apple Silicon** - Checks if Rosetta 2 is installed before downloading x86_64 binaries (FFmpeg, MP4Box .pkg); refuses with Homebrew guidance if unavailable
- ✅ **Fallback mirror for tool downloads** - When primary upstream sources fail, falls back to `MeedyaSuite/MeedyaSuite-Tools` GitHub Releases with standardized asset naming (`{tool_id}-{os}-{arch}.{ext}`)
- ✅ **Generic GitHub API resolver** - Reusable `resolve_github_release_asset()` for upstream release queries and mirror fallback (refactored from N_m3u8DL-RE inline code)
- ✅ **Three-tier download fallback** - System PATH → Primary upstream → Mirror repository → Error with guidance
- ✅ **Auto-start queue setting** - `auto_start_queue` toggle in Settings > General (default: on). When disabled, items queue up and the user clicks "Start Queue" in the Queue page to begin processing. New `process_queue_manual` Tauri command for manual triggering.
- ✅ **Temp directory setting** - `temp_path` in Settings > Tools (default: `{OS temp}/MeedyaDL`). Resolves GAMDL's default `--temp-path` of `.` which is unwritable on macOS from `/Applications`.
- ✅ **Fix --cover-size parameter** - Was passing `"10000x10000"` (WxH) instead of `"10000"` (single integer) to GAMDL in both CLI args and config.ini
- ✅ **Expanded MusicKit documentation** - 6-step setup guide with detailed Apple Developer portal navigation, platform-specific instructions for extracting the `.p8` private key
- ✅ **Updates page** - Dedicated sidebar page (`Updates`) showing full release notes rendered as markdown via `react-markdown`. Strips "Choose your download" section from release bodies (irrelevant for in-app auto-update). Connected to update banner "View Details" link and sidebar footer update button. Shows "You're up to date" state with current version when no updates are available. External links in release notes and "View on GitHub" buttons open in the system default browser via `@tauri-apps/plugin-shell`.
- ✅ **i18n groundwork** - Translation infrastructure using `i18next` + `react-i18next` + `i18next-browser-languagedetector`. Translation files in `public/locales/{lang}/translation.json` (en, de, fr). `ui_language` setting in AppSettings (empty = auto-detect from OS). Language dropdown in Settings > General. Dynamic locale loading at startup. Provides migration path for translating remaining components. **Later update:** German and French are partial, machine-made translations. They are not offered until they cover every screen (someone who had already chosen one keeps it, marked incomplete). Help pages can also be translated (one file per page under `help/<language>/`, one page done so far), falling back to the English original with a note when a translation is missing.
- ✅ **Crash reporting system** - Three-layer diagnostics: local file logging (`tracing` ecosystem with daily-rotating log files), local JSON crash reports (`{app_data_dir}/crashes/`), and opt-in cloud reporting that users must switch on themselves. The cloud reports go to GlitchTip. The code still uses Sentry's client library and the setting is still named `sentry_enabled`, because GlitchTip accepts Sentry's libraries unchanged — where reports land is set by an address supplied at build time, not by the library. Custom panic handler captures Rust panics; frontend errors (ErrorBoundary, window.onerror, unhandledrejection) persisted via `log_frontend_error` IPC command.
- ✅ **GitHub Issues crash reporting** - One-click crash reporting to GitHub Issues from Settings > Advanced > Error Reporting. Pre-filled GitHub Issue URL opened in the user's browser (no tokens, no server needed). Privacy-first: user reviews all data in a `CrashReportDialog` consent modal before submitting. Backtrace truncated if body exceeds 3500 chars for URL length safety. New `crash-report` label and `.github/ISSUE_TEMPLATE/crash-report.yml` issue template. `build_github_issue_url()` in `crash_report_service.rs`, `get_github_issue_url` IPC command, `CrashReportSection` and `CrashReportDialog` frontend components.
- ✅ **GitHub branch protection** - Repository Ruleset on `main` preventing force pushes and branch deletion, requiring CI status checks for PRs
- ✅ **Pre-download internet connectivity check** - Non-blocking internet check before every download (`check_internet_before_download` Tauri command). When offline, the download is still queued but auto-start is skipped (`skip_auto_start` parameter on `start_download`); a warning toast is shown. Downloads wait in Queued state until the next online download triggers `process_queue()`. Cookie validation (`check_cookies_before_download`) runs only when online and is skipped for wrapper users.
- ✅ **Toast notification deduplication and auto-dismissal** - Prevents identical toast messages from stacking on screen (message-level dedup). Keyed toasts support category-based replacement and programmatic dismissal via `removeToastsByKey()`. Preflight warnings use keyed toasts with `preflight-cleared` events for auto-dismissal when checks pass (e.g., wrapper becomes reachable).
- ✅ **Auto-retry without wrapper** - `auto_retry_without_wrapper` setting (default: false). When enabled and a wrapper download fails terminally, the queue automatically re-queues the item with wrapper disabled (falls back to cookie-based auth). Toggle in Settings > Advanced > Wrapper section (only visible when Use Wrapper is enabled). Activity Log entry: "Wrapper failed — auto-retrying without wrapper".
- ✅ **Network error report suppression** - Terminal download failures with `error_category == "network"` no longer generate error reports, since network errors indicate connectivity issues rather than application bugs
- ✅ **GitHub Actions SHA pinning** - All release-critical GitHub Actions across 5 workflow files (CI, Release, Release Please, Changelog, Version Bump) pinned to immutable commit SHAs instead of mutable version tags, preventing supply chain attacks
- ✅ **SHA-256 checksum verification infrastructure** - `download_file()` in `archive.rs` computes SHA-256 hash during streaming download (zero extra I/O pass) using the `sha2` crate. New `download_and_extract_verified()` accepts an optional expected hash; mismatch deletes the temp file and returns an error
- ✅ **Graceful shutdown for background tasks** - `ShutdownSignal` (`Arc<AtomicBool>`) registered as Tauri managed state. Triggered on window close (`WindowEvent::Destroyed`) and tray quit. Checked at iteration boundaries in enrichment pipeline (9 stages), companion download loops (tiers), and lyrics companion loops (formats). Fire-and-forget tasks exit early instead of starting new work
- ✅ **Non-geographic Apple Music URL support** (v0.6.4) - URLs without a storefront code (e.g., `music.apple.com/album/...`) are automatically normalized by injecting a storefront based on OS locale (or "us" fallback). Enrichment API calls (`fetch_album_metadata`) retry with alternative storefronts when the primary returns 404 (handles cross-region shared links). Applied at enqueue time and queue import time.
- ✅ **Rich SRT subtitle generation** (v0.6.4) - Enrichment Step 2d converts TTML/WebVTT to format-rich SRT with HTML-like styling tags (`<b>`, `<i>`, `<u>`, `<font color>`). New `generate_rich_srt` setting (default: true). 51 unit tests.
- ✅ **ASS subtitle generation** (v0.6.4) - Enrichment Step 2f converts TTML/WebVTT to Advanced SubStation Alpha with BGR colours, override tags, positioning, and dedicated background vocals style. New `generate_ass` setting (default: false). 37 unit tests.
- ✅ **Subtitle embedding in MP4 containers** (v0.6.4) - Enrichment Step 2e embeds SRT and WebVTT sidecar content as freeform atoms (`subtitles-srt`, `subtitles-vtt`) in M4A/MP4/M4V files. New `embed_subtitles` setting (default: false).
- ✅ **Verbose activity log toggle** (v0.6.4) - New `verbose_activity_log` setting for detailed diagnostic output. Verbose messages prefixed with `[VERBOSE]`. Toggle in Settings > Advanced.
- ✅ **Comprehensive Apple Music API metadata** (v0.6.4) - Track and album details from the Apple Music catalog API are embedded (ISRC, barcode, genres, content rating, record label, copyright, release dates, composer, editorial notes and more). The names written are listed in `help/metadata-mapping.md` (#1444).
- ✅ **Dual-namespace metadata tagging** (v0.6.4) - API-sourced tags are written under `com.apple.iTunes`, `MeedyaMeta` or both, depending on the tag (#1444 corrected an earlier claim that every tag went to both, with extra industry-standard names).
- ✅ **Config-driven tag system** (v0.6.4) - Tag definitions in declarative TOML with a JSON path walker (dotted paths, `[N]` array indexing, nested objects). The list used today is the one in the shared `meedya-metadata` crate; the local `tags.toml` has been removed (#1444).
- ✅ **API field audit tool** (v0.6.4) - Developer diagnostic in Settings > Advanced > API Credentials. Fetches album from Apple Music API, diffs JSON against the tag registry. Reports known/unknown/missing fields. 10 unit tests.
- ✅ **Dependabot automated dependency checks** (v0.6.4) - Weekly semver-compatible npm + Cargo dependency checks. Minor/patch grouped into single PRs per ecosystem.
- ✅ **Security fixes** (v0.6.4) - Cookie domain substring sanitization (Code Scanning #11), Secure attribute on cookies (#4-10), CI permissions block (#1-2).
- ✅ **Tailwind CSS v4 migration** - Tailwind CSS 3.4.17 → 4.2.2; `@tailwindcss/postcss` replaces `tailwindcss` as PostCSS plugin; `autoprefixer` removed (built into v4); `@tailwindcss/typography` via `@plugin` in CSS; `globals.css` migrated to `@import "tailwindcss"` + `@config` + `@plugin`; macOS minimum raised to 13.3 (Safari 16.4+ required); Vite targets updated to safari16.4/chrome111
- ✅ **Security hardening** - TAR extraction path traversal fix, HTTP client timeouts added to 4 previously-unbounded instances, wrapper URL redacted from GAMDL CLI args log, lz4_flex 0.11.5 → 0.11.6 (memory leak fix)
- ✅ **Crash report improvements** - `delete_all_crash_reports` command and "Clear All" UI button in Settings > Advanced > Error Reporting
- ✅ **Monthly Dependency Report CI workflow** - Automated monthly dependency audit reporting
- ✅ **Frontend stability fixes** - Tooltip and CookiesTab setTimeout cleanup on unmount, flaky Windows test fix, npm audit vulnerability fixes (flatted, undici)
- ✅ **Comprehensive progress tracking** (#294) - Companion downloads stream stdout/stderr line-by-line with real-time speed/ETA/percentage in the global progress bar. Queue items stay in Processing state until all companion AND enrichment JoinHandles resolve. Processing labels display current activity ("Enriching metadata tags...", "Converting lyrics..."). Queue-level bar counts Processing items as done (partial credit). Desktop notifications deferred until all background work completes. ReplayGain/AcoustID emit per-file progress.
- ✅ **Engine registry** - `engines.toml` declarative engine registry compiled into binary. Defines platforms, engines, URL patterns, install methods, icons. Platform icons rendered inline (SVG with `currentColor`) for theme adaptability.
- ✅ **CodeQL CI fix** - Added `actions: read` permission to CodeQL workflow to resolve "Resource not accessible by integration" errors on release-please PR branches.
- ✅ **README corrections** - Fixed org URLs (`MeedyaDL/MeedyaDL` → `MWBMPartners/MeedyaDL`), removed screenshots placeholder, PNG logo with dark/light mode support.
- ✅ **Activity log memory optimization** (#370) - Capped at 10,000 entries with amortised trimming. Virtualized rendering via `@tanstack/react-virtual` (~150 DOM nodes vs 37,500). RAF-batched event ingestion collapses 200+/s Zustand updates to ~60/s. Backend `\r` segment coalescing reduces event volume 5-10x. Download store uses `map()` pattern. Stable `_id` on entries for efficient React reconciliation. Fixes 14+ GB WebView RAM bloat during long download sessions.
- ✅ **macOS in-app updater fix** (#368) - Corrected filename mismatch in `release.yml` upload step and `latest.json` rebuild: Tauri 2.x generates `MeedyaDL.app.tar.gz` (no arch suffix), not `MeedyaDL_aarch64.app.tar.gz`. Also fixed in standalone `fix-updater-manifest.yml`. `darwin-aarch64` platform now included in updater manifest.
- ✅ **cargo-deny org-level source allowlist** (#365) - `deny.toml` uses `[sources.allow-org] github = ["MWBMPartners", "MeedyaSuite"]` to allow git dependencies from both GitHub orgs without per-repo URL entries.
- ✅ **Activity log formatting fix** (#374) - Restored `font-mono text-xs leading-relaxed` on virtualized rows after absolute positioning broke CSS inheritance.
- ✅ **Clipboard direct queue** (#376) - Clicking "Download" on the clipboard toast adds directly to queue via `startDownload()` instead of navigating to Download page.
- ✅ **Native OS notifications for clipboard** (#377) - `@tauri-apps/plugin-notification` sends native notifications when the window is not focused. Gated by `desktop_notifications` setting.
- ✅ **Activity Log auto-scroll checkbox** (#378) - Replaced Pause/Resume button with visible Auto-scroll checkbox. Automatically unchecks on scroll-up, re-checking jumps to bottom.
- ✅ **Animated cover art fallback verified** (#379) - Confirmed `resolve_premium_feature_token()` 3-tier fallback works for animated artwork (user creds → embedded → web player token).
- ✅ **Album context in progress bar and activity log** (v0.32.0) - Progress bar caption now shows "DOWNLOADING... Artist — Album — Track" with early Apple Music API metadata fetch. Activity log track separators include artist/album context. `album_name` and `artist_name` fields added to `QueueItemStatus`.
- ✅ **Notification style setting** (v0.32.0) - `notification_style` enum (`in_app_only` / `native_and_in_app` / `native_only`) controls notification delivery method. Configurable in Settings > General > Notifications. Replaces the binary `desktop_notifications` toggle with a 3-way choice.
- ✅ **Service icon in progress bar** (v0.32.0) - Platform icon (Apple Music) loaded async via IPC from `engines.toml` config with subscriber pattern for React re-renders.
- ✅ **Right-click context menu on inputs** (v0.32.0) - Native paste context menu restored on all input fields.
- ✅ **Responsive content width** (v0.32.0) - Removed `max-w-*` constraints from Download, Help, and Updates pages so they fill available width.
- ✅ **Verbose mode bypasses \r coalescing** (v0.32.0) - When `verbose_activity_log` is enabled, all progress lines are emitted to the activity log without `\r` segment coalescing.
- ✅ **Companion lyrics recursive directory discovery** (v0.32.0) - `run_companion_lyrics_conversion()` now uses `find_dirs_with_ttml()` to recursively find album directories containing `.ttml` files, fixing missing LRC/SRT/VTT/ASS for companion tiers (#439).
- ✅ **Persistent on-disk activity log** (#541) - Every `ActivityLogEvent` is mirrored to a daily-rotating `activity-YYYY-MM-DD.log` file via a buffered Tokio background task (unbounded channel + `BufWriter` + 500 ms flush tick + UTC date rollover + graceful shutdown drain). All four `emit_*` helpers in `utils::activity_log` and the four direct-emit sites in `services::download_queue` fan out to the writer after emitting the Tauri event, so every event reaches disk regardless of the 10K in-memory cap or the Verbose UI filter. New `export_disk_activity_log` and `get_logs_folder_path` IPC commands back the "Export Disk" and "Reveal" buttons in the Activity Log toolbar. User-configurable storage location via `activity_log_path_override` setting in Settings > Advanced > Diagnostics (Browse + Reset buttons; empty = default). Pruned alongside tracing logs in `clear_old_logs()` at startup (7-day retention). Zero hot-path disk I/O, no change to WebView memory footprint — complete forensic record for bug hunting without reintroducing the 14 GB WebView RAM leak.
- ✅ **Release channel ladder** — seven-tier channel hierarchy `feat/* → nightly → weekly → monthly → alpha → beta → release-candidate → main (stable)` with protected long-lived branches. Three cron-driven channels: `nightly-release.yml` (daily 00:00 UTC), `weekly-release.yml` (Sundays 00:00 UTC, #628 / PR #652), `monthly-release.yml` (1st of month 00:00 UTC, #628 / PR #652) — each merges `feat/*` into its branch, bumps version to `-{channel}.YYYYMMDD`, and pushes a tag to trigger `release.yml`. Three push-driven channels: `alpha-release.yml`, `beta-release.yml`, `release-candidate-release.yml` (#631) — each fires on push to its branch, computes a monotonic `-{channel}.N` counter that never resets across base-version bumps, and pushes the tag. `UpdateChannel` enum (`Nightly < Weekly < Monthly < Alpha < Beta < Rc < Stable`) plus `update_channel` AppSetting with channel-aware update checker (uses `>=` for promotion, so a Beta user also sees RC + Stable) and install guard (`download_and_install_app_update` refuses tags from a less-stable channel — #630). Channel selector in Settings > General > Updates with `ChannelSwitchWarning.tsx` modal on switch to a pre-release channel; the four most-experimental tiers (Nightly / Weekly / Monthly / Alpha) are gated behind `dev_access_enabled` so they only appear after the Konami unlock (#632). Branch protection split into `.github/rulesets/protected-stable-branches.json` (main / release-candidate / beta / alpha — no bypass actor, fast-forward only) and `protected-cron-channels.json` (nightly / weekly / monthly with admin-bypass for cron force-pushes — #629). `auto-delete-merged-branches.yml` exempts the channel branches from PR-merge cleanup. `release.yml` derives the `prerelease` flag dynamically from the tag suffix, auto-publishes prerelease drafts at the end of `finalize-release` (#646), and is fed by `version-bump.yml`'s pre-created GitHub Release object on the manual stable path (#645) so platform jobs can't race to fragment installers across multiple drafts. `update-security-policy.yml` rewrites SECURITY.md's "Supported Versions" table on every main push and tag push (#633). One-shot `realign-alpha.yml` helper for fast-forwarding `alpha` after a stable cut (#634). **Later update:** the three cron-driven channels (Nightly, Weekly, Monthly) described above were removed in the v1.11.0 cleanup (#879) — `nightly-release.yml`, `weekly-release.yml`, `monthly-release.yml`, and the `protected-cron-channels.json` ruleset no longer exist. Alpha now covers the "latest work-in-progress" need on its own. The channel ladder today is four tiers: Alpha → Beta → RC → Stable, with only Alpha gated behind `dev_access_enabled`. See the "Release Channels (current state)" note in `.claude/CLAUDE.md` for the up-to-date picture.
- ✅ **Library folder scan for re-download** (#380, shipped as the Library Scan page, #717) - Scan existing music folder to find quality upgrade and re-download opportunities. Point MeedyaDL at an existing library, and it finds every album it has previously downloaded (via `manifest.meedyadl` files), showing artist/album/track-count/codec in a sortable table with a smart-retry diff, Apple Music freshness check, and a Re-download action.
- ✅ **Multi-service groundwork** (#430, #431, #432, #433, #424, #425, #426, #288) - All service modules registered and compiling, frontend types/IPC ready, Settings Services group, DownloadForm service detection, shared deps, enrichment routing, per-service auth.
- ✅ **Shared `meedya-fingerprint` crate adoption** (#353) - AcoustID HTTP lookup (Phase 1), ReplayGain EBU R128 analyser (Phase 2), and Chromaprint fingerprint generation (Phase 3) all routed through `meedya_fingerprint::*` from `MWBMPartners/MeedyaSuite-core`. Phase 3 is gated behind an opt-in `chromaprint` cargo feature flag (`MeedyaSuite-core#10`, [PR #35](https://github.com/MWBMPartners/MeedyaSuite-core/pull/35)) so future consumer crates that only want the HTTP client or the loudness analyser don't pay the compile-time cost of `rusty-chromaprint` + `symphonia`. Three pure adapter functions (`map_shared_acoustid_result` / `map_shared_replaygain_result` / `map_shared_chromaprint_result`) project the shared `FingerprintError` variants back to MeedyaDL's historical `String` error surface so log scrapers and `classify_error()` stay aligned. ARM Linux property preserved (pure Rust, no fpcalc binary). Net win: ~200 LOC removed from MeedyaDL.
- ✅ **Lyricsfile (.lyrics) YAML sidecars** (#596) - New enrichment Step 2g converts the TTML sidecar emitted by GAMDL into a Lyricsfile YAML sidecar via the new `meedya-lyrics::Lyricsfile` upstream module (`MeedyaSuite-core#34`, [PR #36](https://github.com/MWBMPartners/MeedyaSuite-core/pull/36)). Lyricsfile is the open, extensible format endorsed by LRCGET v2.0 and LRCLIB — preserves word-level timing in a plain-text-editable YAML document. New `generate_lyricsfile` setting (default off, experimental per upstream's own release notes). Service in `lyricsfile_service.rs`. Idempotent (won't overwrite existing `.lyrics` files — preserves user edits made in LRCGET). New `ManifestTrack.has_lyricsfile: bool` field at album-level granularity. Help doc section added to `help/lyrics-and-metadata.md`.
- ✅ **i18n locale parity tests** (#111 partial) - Synced `de` and `fr` translation files to match `en` (49 missing keys added each — `download.*`, `queue.*`, `activity.*`, `history.*` sections were entirely absent in both non-English locales). New `src/lib/i18n.test.ts` with 6 parity tests (missing-key detection in both directions, sanity floor, `AVAILABLE_LOCALES` enumeration). Per-component `t()` migration remains a follow-up (only 1 of 64 non-test components currently uses `useTranslation`).
- ✅ **Toggle ARIA refinement** (#125 partial) - Explicit `aria-labelledby` + `aria-describedby` (via React `useId()`) on the `Toggle` component's `role="switch"` button. The implicit `<label>` wrapper relationship was unreliable across Orca and older NVDA — the explicit attributes make the relationship machine-readable independent of screen-reader traversal heuristics. Icon-only-button audit also done: zero gaps across the 30+ component files (the team had already been disciplined). Remaining items (status indicators with icons, 200% zoom resilience, axe-core in CI) documented on the issue as a follow-up.
- ✅ **song.link (Odesli) links on other services** (#295) - New enrichment Step 6c asks song.link where else a downloaded album is available (Spotify, YouTube Music, Tidal, Deezer, Amazon Music, SoundCloud, Bandcamp, Pandora, and others) and Step 6d writes what it finds as tags on every track (named `MeedyaMeta:SongLink<Service>Url` since #1444), plus a `cross_platform_urls` field on the album's `manifest.meedyadl`. Shipped: the on/off toggle (`odesli_lookup_enabled`, off by default) in Settings > Metadata, the access-key field (`odesli_api_key`) in Settings > Advanced > API Credentials, paced and cached lookups (`services/odesli_service.rs`), and answers remembered for 30 days so a re-download or a different codec of the same album costs no extra request. The code existed before this but had no switch anywhere in the app, so it had never actually run for anyone — that's what this closes. Needs an access key that Odesli (who run song.link) grant by application, since they closed free public access to the API in 2026.
- ✅ **Update checks for all five helper tools** (#273) - The Updates page now checks FFmpeg, mp4decrypt, N_m3u8DL-RE, MP4Box and MediaInfo, each against the place an update would actually come from (GitHub releases, the build source FFmpeg was installed from, or the MeedyaSuite mirror). Before this only N_m3u8DL-RE was really checked. When a check cannot give an answer (no internet, a tool that will not report its version, a source that records no usable version), the page says "could not check" for that tool instead of calling it up to date. A copy that belongs to a package manager or was found already on the system is left to its owner.
- ✅ **GAMDL 3.9.1 support** - Supported range raised to 3.9.1. GAMDL 3.9 is refused, because it cannot download Apple's web AAC formats, which are the last step in the fallback chain. Windows on ARM is held at 3.8.5 and Linux ARMv7 at 3.8.1, because newer releases cannot be installed there. GAMDL 3.9's second way of unlocking protected tracks (PlayReady, with a device file you supply) is offered in Settings > Advanced when GAMDL 3.9 or newer is installed. Full detail in `.github/audits/gamdl-v3.9-v3.9.1-audit.md`.
- ✅ **GAMDL 4 opt-in trial** (#1404, #1434) - GAMDL 4.x can be installed on purpose from Settings > Tools > GAMDL Version Management. It is untested, so routine installs stay on GAMDL 3.x (3.9.1 is still the tested and recommended version). 4.0.0 and 4.0.1 are refused because of known faults; 4.0.2 is the GAMDL 4 to use. People on GAMDL 3 are only offered GAMDL 3 updates. Linux ARMv7 and Windows on ARM stay held at their older limits. Making GAMDL 4 the routine install is follow-up #1438.
- ✅ **Notifications rebuilt** (#1431) - One rule decides every message. In-app messages always show. System notifications follow three settings: when (in the background or on another screen / only on another screen / always), which (important / important and errors / everything), and the style, plus a switch for each kind of event. Several downloads finishing together give one summary. "Play a sound" after the queue plays a real system sound. Needs a check on real machines for sounds and other-screen detection.
- ✅ **Word-by-word lyrics order** (#1435) - MeedyaDL's own word-timed lyrics are fetched first. A GAMDL 4.0.2+ word-timed file is the fallback for tracks that could not be fetched. Every lyrics conversion runs after both, and file renames run last.
- ✅ **Extra-format downloads made safe** (#1440, #1441, #1442) - Extra formats wait until the lyrics and renames are finished, and never overwrite anything. On mixed albums they ask only for the songs that need a copy. Only the files from this download are renamed, tagged or converted (disc folders are covered). Each extra copy gets the same lyrics files as the main download, and a better lyrics file from a copy can upgrade the main download. One app-wide lock allows only one writer per music file. An extra format's tags no longer spill into other files.
- ✅ **Library re-download fills gaps only** - A re-download adds missing songs and formats. An album marked "Content updated" follows the Overwrite setting. The page warns before a re-download could add a second copy beside renamed files. GAMDL's own settings file never contains `overwrite` any more.
- ✅ **GAMDL 4.1 and Wrapper v2 1.0.0 support** (#1456, in the combined `alpha` pull request #1495, merged 30 Nov; not yet run against a real wrapper) - stops sending the decryption options 4.1 removed, new pre-download wrapper check and Settings sign-in for 1.0.0, wrapper problems no longer reported as removed content, update warning when a GAMDL update needs a different wrapper, empty Wrapper URL means automatic (settings version 14), audit `.github/audits/gamdl-v4.1.0-v4.1.1-audit.md`. Decision list items D1 to D7 of #1459 are answered in `docs/decisions/` (D-002 onwards; file numbers differ from item numbers). Open: real-machine test (#1460).
- ✅ **GAMDL 4.1.2 and newer 1.x wrappers** (#1483, in the combined `alpha` pull request #1495, merged 30 Nov; reviewed by Opus, with the second assistant's check of the later changes still outstanding; not run against a real wrapper) - GAMDL 4.1.2 takes any finished Wrapper v2 1.x release; the advice, the check before a download, the update warning, Settings and the smoke-test script follow the installed GAMDL. 4.1.0 and 4.1.1 stay allowed (D-012). Audit `.github/audits/gamdl-v4.1.2-audit.md`. Open: real-machine test (#1460), Docker build kit (D-010, D-011).
- ✅ **GAMDL 4.1.3 looked at** (#1418, 30 Nov; a reading of the source, nothing run) - fixes a rare hang during wrapper downloads in 4.1.0 to 4.1.2; no MeedyaDL code change needed. Earlier 4.1 releases stay allowed (D-029). Audit `.github/audits/gamdl-v4.1.3-audit.md`. The tested limit stays at 3.9.1; open: real-machine test on 4.1.3 (#1460).
- ✅ **Security round, 2 Dec 2026** (#1529, #1536; **alpha only except the first item**) - the `minimatch` alert is fixed on all four channels; the review's fixes are on `alpha` (alpha.96 to .101): a shared settings bundle can only restore download records, the Apple Music login check looks at the real address, Python helpers no longer search the current folder, two macOS permissions were removed (#1538, not yet tried on a signed Mac build), and every helper-program and Python download is checked against a published fingerprint before use (#1537, #1543, #1544; needs real-machine checks on every platform, see #1522). Details in `.github/HANDOFF.md`.
- ✅ **Quick fixes** (#1433, #1267, #1237, #1235) - History retry, the wrapper decryption address worked out automatically (settings version 13), regional interface languages, and Settings can no longer be saved before they have loaded.
- ✅ **Old SQLite with a security notice removed** (#1413) - The database library is updated, and a patched copy of the browser-cookie reader lives in `src-tauri/vendor/rookie` until the original catches up. Not yet tested with a real browser cookie import on each system.
- ✅ **Polish pass (Oct 2026), help rewrite and code reformat (Nov 2026)** - Shared controls, one type scale, pages that load on demand, and an automatic check for anything that looks unfinished. All 20 in-app help pages rewritten. All code formatted with `cargo fmt` and Prettier, now checked in CI, and detailed comments added across the code. PR #1348's subtitle design note was folded in as `docs/media-preservation-integration.md`.
- ✅ **Spotify is a developer-only preview everywhere**, the release channels are Alpha, Beta, RC and Stable only, and the settings file is at version 14 (version 18 as of 1 Dec; see below).
- ✅ **Library check, first steps** (#1448 steps S0 to S3, #1437; on `next-alpha`, not in `alpha`; reviewed by Opus, never run against a real download) - hides MeedyaDL's working folders from searches, and compares an album with the library before downloading (default: compare only; "download only what is missing" is a testing setting).
- ✅ **One running copy on Linux and Windows** (#1508; on `next-alpha`; not run on a real Linux or Windows machine).
- ✅ **Shared tag names and safe saving** (#1444, #1513; on `next-alpha`) - the tag list comes from MeedyaSuite-core, and every file change is saved through one module (`utils/tag_save.rs`) onto a checked copy.
- ✅ **Checking and automatic repair of downloads** (#1508, #1519; on `next-alpha`; settings versions 17 and 18; no real download or repair run) - decisions D-101 and D-103 to D-105. Follow-ups #1518 and #1520. Open measurement: whether two downloads of one AAC song carry the same sound data.

---

## 🔮 Future Roadmap

### Overview

| Milestone | Version | Service | Backend Tool | Issue | Status |
| --- | --- | --- | --- | --- | --- |
| — | v2.0.0 | Multi-service architecture | — | [#107](https://github.com/MWBMPartners/MeedyaDL/issues/107) | ✅ Groundwork done |
| M8 | v2.0.0 | BBC iPlayer | [get_iplayer](https://github.com/get-iplayer/get_iplayer) / [yt-dlp](https://github.com/yt-dlp/yt-dlp) | [#102](https://github.com/MWBMPartners/MeedyaDL/issues/102) | 🔲 Planned |
| M9 | v2.1.0 | Spotify | [votify](https://github.com/glomatico/votify) | [#101](https://github.com/MWBMPartners/MeedyaDL/issues/101) | 🚧 In development — hidden behind a developer-only preview switch, not available to regular users yet |
| M10 | v2.2.0 | YouTube | [yt-dlp](https://github.com/yt-dlp/yt-dlp) | [#104](https://github.com/MWBMPartners/MeedyaDL/issues/104) | 🔲 Planned |
| v3.x | TBD | YouTube Music | [gytmdl](https://github.com/glomatico/gytmdl) | [#103](https://github.com/MWBMPartners/MeedyaDL/issues/103) | 🔮 Future |
| v3.x | TBD | Smart Download | Cross-platform | [#110](https://github.com/MWBMPartners/MeedyaDL/issues/110) | 🔮 Future |
| v3.x | TBD | Enhanced MusicKit | Server-side JWT | [#108](https://github.com/MWBMPartners/MeedyaDL/issues/108) | 🔮 Future |
| — | TBD | Full i18n | — | [#111](https://github.com/MWBMPartners/MeedyaDL/issues/111) | 🔮 Ongoing |
| — | TBD | Remote feature disable | — | [#106](https://github.com/MWBMPartners/MeedyaDL/issues/106) | ✅ Shipped (#106 closed) — availability client, in-app notice banner and download-start checks per service landed (fail-open, sticky cache, self-protection floor); whether it is switched on depends on the server side ([#1071](https://github.com/MWBMPartners/MeedyaDL/issues/1071) closed) |
| — | TBD | Native SwiftUI (macOS) | — | [#109](https://github.com/MWBMPartners/MeedyaDL/issues/109) | 🔮 Future |
| — | — | Anonymous crash relay | PHP | [#44](https://github.com/MWBMPartners/MeedyaDL/issues/44) | Not planned (closed) |

The architecture is designed with a `MediaService` trait pattern (`src-tauri/src/models/media_service.rs`) to support adding new platforms without restructuring the codebase. Each service runs as a separate program. GAMDL and votify are Python tools installed with pip; get_iplayer (planned) is not a Python tool.

---

### Milestone 9 — Spotify Support (v2.1.0) — [#101](https://github.com/MWBMPartners/MeedyaDL/issues/101)

**Status:** 🚧 Most of the plan below has already been built, but it sits behind a hidden developer-only preview switch. A regular user cannot turn Spotify downloading on yet, and pasting a Spotify link today is only accepted as far as the safety checks below — it does not produce a finished download for a normal user. Treat every "done" item here as "built, not yet released", not as "shipped."

Spotify integration via [votify](https://github.com/glomatico/votify), a Python CLI tool by the same developer as GAMDL. Follows the identical subprocess pattern (`python -m votify ...`), making it the natural first service to add.

#### Spotify Architecture Changes

- ✅ Added a `Spotify` variant to `MediaServiceId` enum
- ✅ `url_domains()` matches `open.spotify.com`
- ✅ `pip_package()` returns `"votify"`
- ✅ Download queue routes by `MediaServiceId` (no longer hardcoded to GAMDL)

#### Spotify Backend

- ✅ `services/spotify_service.rs` — votify CLI wrapper (install, version check, subprocess execution; named `spotify_service.rs` rather than the originally-planned `votify_service.rs`)
- ✅ `commands/spotify_anti_ban.rs` — Spotify-specific IPC commands (the anti-ban dispatch gate: developer-access check, first-run consent, daily download cap)
- ✅ votify installation in the setup wizard (installed alongside GAMDL)
- ✅ Spotify sign-in — turned out to be cookie-based, the same shape as Apple Music, **not** OAuth as originally planned here
- ✅ Spotify quality/codec options are modelled in `VotifyOptions`
- 🔲 Spotify fallback quality chain — not yet built
- ✅ Spotify URL parsing (tracks, albums, playlists — podcast-specific parsing not yet verified)
- ✅ Multi-service queue routing (service detected from the URL, routed to the matching engine)

#### Spotify Frontend

- ✅ URL parser detects `open.spotify.com` URLs
- ✅ Spotify settings tab exists, including session/sign-in options and the anti-ban safeguards (throttle, daily cap, consent)
- 🔲 Spotify-specific quality selector on the download form itself — not yet built
- 🔲 Service indicator in download form showing detected service — not yet built
- ✅ Setup wizard installs votify automatically alongside GAMDL

#### Spotify Capabilities

| Feature        | Supported                                    |
| -------------- | -------------------------------------------- |
| Lossless audio | No                                           |
| Spatial audio  | No                                           |
| Music videos   | No                                           |
| Synced lyrics  | Yes                                          |
| Cover art      | Yes                                          |
| Auth method    | Cookies (like Apple Music), not OAuth        |
| Content types  | Songs, Albums, Playlists (podcasts unverified) |

---

### Milestone 10 — YouTube Support (v2.2.0) — [#104](https://github.com/MWBMPartners/MeedyaDL/issues/104)

**Status:** 🔲 Planned

YouTube integration via [yt-dlp](https://github.com/yt-dlp/yt-dlp), the most widely-used media download tool. Supports YouTube videos, shorts, playlists, channels, and audio extraction. yt-dlp is also BBC iPlayer's fallback engine (Milestone 8), so it is installed once and shared.

#### YouTube Architecture Changes

- Add `YouTube` variant to `MediaServiceId` enum (or introduce a broader `MediaServiceId`)
- Update `url_domains()` to match `youtube.com`, `youtu.be`, `music.youtube.com`
- yt-dlp is not a pip package in the same pattern as GAMDL/votify — it's a standalone binary (or pip-installable). Decide: pip install or binary download via dependency manager
- Extend download queue to handle video-only, audio-only, and video+audio downloads

#### YouTube Backend

- 🔲 `services/ytdlp_service.rs` — yt-dlp CLI wrapper (install, version check, subprocess execution)
- 🔲 `commands/youtube.rs` — YouTube-specific IPC commands
- 🔲 yt-dlp installation (pip install or binary download per platform)
- 🔲 YouTube authentication (optional; cookies for age-restricted/private content)
- 🔲 Video quality options: 2160p, 1440p, 1080p, 720p, 480p, 360p, 240p (H.264/H.265)
- 🔲 Audio quality options: best audio, Opus, AAC, MP3 (yt-dlp format selection)
- 🔲 Audio-only extraction mode (download audio stream without video)
- 🔲 YouTube URL parsing (videos, shorts, playlists, channels, mixes)
- 🔲 Progress tracking (yt-dlp stdout parsing for download percentage)
- 🔲 Thumbnail/artwork download

#### YouTube Frontend

- 🔲 Update URL parser to detect `youtube.com`, `youtu.be`, `music.youtube.com` URLs
- 🔲 YouTube-specific quality selector (video resolution + codec + audio format)
- 🔲 Audio-only toggle in download form (extract audio without video container)
- 🔲 YouTube authentication UI (optional cookie import for restricted content)
- 🔲 Settings tab additions for YouTube-specific options (preferred format, audio extraction default)
- 🔲 Update setup wizard to optionally install yt-dlp

#### YouTube Capabilities

| Feature                | Supported                                               |
| ---------------------- | ------------------------------------------------------- |
| Lossless audio         | No (Opus up to 251kbps)                                 |
| Spatial audio          | No                                                      |
| Music videos           | Yes                                                     |
| Synced lyrics          | No (auto-generated subtitles via yt-dlp)                |
| Cover art / thumbnails | Yes                                                     |
| Auth method            | Cookies (optional)                                      |
| Content types          | Videos, Shorts, Playlists, Channels, Music, Mixes       |

---

### Milestone 8 — BBC iPlayer Support (v2.0.0) — [#102](https://github.com/MWBMPartners/MeedyaDL/issues/102)

**Status:** 🔲 Planned

BBC iPlayer integration for downloading TV programmes, films, and radio shows. Uses [get_iplayer](https://github.com/get-iplayer/get_iplayer) as the main engine, with yt-dlp (which also supports BBC iPlayer) as the fallback. yt-dlp is already installed alongside GAMDL, which depends on it, and YouTube (Milestone 10) uses it too.

**Important:** BBC iPlayer content is geographically restricted to the United Kingdom. Users outside the UK will need a VPN or BBC account with UK access.

#### BBC iPlayer Architecture Changes

- ✅ `MediaServiceId` already has a `BBCiPlayer` variant (`src-tauri/src/models/media_service.rs`; the enum itself was renamed in #314)
- Update `url_domains()` to match `bbc.co.uk/iplayer`, `bbc.co.uk/sounds`
- Extend content type detection for TV-specific models (series, episodes, categories)
- ~~Consider renaming `MusicService` trait to `MediaService`~~ Done in #314

#### BBC iPlayer Backend

- 🔲 BBC iPlayer service module (wrapper around yt-dlp with iPlayer-specific options, or get_iplayer)
- 🔲 `commands/iplayer.rs` — BBC iPlayer-specific IPC commands
- 🔲 BBC iPlayer URL parsing (programmes, series, episodes, films, radio/sounds)
- 🔲 Video quality options: HD (720p/1080p), SD (576p) — limited by BBC encoding
- 🔲 Audio/radio download support (BBC Sounds / Radio programmes)
- 🔲 Subtitle download (SRT — BBC provides subtitles for most content)
- 🔲 BBC iPlayer authentication (BBC account sign-in for full access)
- 🔲 Geographic availability detection and user warnings

#### BBC iPlayer Frontend

- 🔲 Update URL parser to detect `bbc.co.uk/iplayer` and `bbc.co.uk/sounds` URLs
- 🔲 BBC iPlayer-specific quality selector (HD/SD for video, audio bitrate for radio)
- 🔲 BBC iPlayer authentication UI (account sign-in)
- 🔲 Subtitle toggle for BBC programmes
- 🔲 Geographic restriction warning banner
- 🔲 Settings tab additions for BBC iPlayer-specific options

#### BBC iPlayer Capabilities

| Feature                | Supported                                                     |
| ---------------------- | ------------------------------------------------------------- |
| HD video               | Yes (720p/1080p)                                              |
| 4K video               | No (not available on iPlayer)                                 |
| Radio / audio          | Yes (BBC Sounds)                                              |
| Subtitles              | Yes (SRT)                                                     |
| Cover art / thumbnails | Yes                                                           |
| Auth method            | BBC account                                                   |
| Content types          | TV Programmes, Films, Series, Episodes, Radio, Podcasts       |
| Geographic restriction | UK only                                                       |

---

### Cross-Cutting Architectural Work

These tasks span multiple milestones and should be addressed incrementally:

- ✅ **Multi-service download queue** — `download_queue.rs` dispatches to the correct CLI tool based on `service` and `engine` fields on `QueueItem`. Apple Music enrichment guarded behind `is_apple_music` check (#107)
- ✅ **Service registry** — `EngineRegistry` in `engine_registry.rs` provides runtime query layer for `engines.toml` with `resolve_engine()`, `resolve_engine_chain()`, `detect_platform()`. `EngineCommandBuilder` trait + `run_engine()` in `engine_runner.rs` abstract subprocess spawning (#107)
- ✅ **Per-service settings** — `PerServiceSettings` in `settings.rs` nests per-service config (Apple Music, Spotify stub, YouTube stub) with `engine_priority` overrides per platform (#107)
- ✅ **Rename MusicService → MediaService** — reflect that BBC iPlayer and YouTube are not music-only services (#314)
- 🔲 **Shared dependency management** — yt-dlp used by both YouTube (M10) and BBC iPlayer (M8); install once, share across services
- ✅ **Service-aware fallback chains** — engine fallback via `try_engine_fallback()` for multi-engine platforms (e.g., BBC iPlayer: get_iplayer → yt-dlp) (#107)
- 🔲 **Help documentation** — add per-service help topics (e.g., `help/spotify.md`, `help/youtube.md`, `help/bbc-iplayer.md`)
- 🔲 **Per-service settings UI tabs** — infrastructure exists but needs React Settings page integration

---

### v3.x — Advanced Features

| Feature | Description | Status |
| --- | --- | --- |
| **Smart Download** | Cross-platform quality optimisation — search all enabled services for the same content and download the best available quality | 🔮 Future |
| **YouTube Music** | Dedicated YouTube Music support via [gytmdl](https://github.com/glomatico/gytmdl) for music-specific features (albums, playlists, lyrics) beyond what yt-dlp provides | 🔮 Future |
| **More languages** | German and French are partly translated and not offered yet; this tracks finishing them and adding further languages | 🔮 Future |
| ~~**Download history**~~ | ~~Persistent download history and statistics dashboard~~ | ✅ Complete (v0.32.0) — `history_service.rs` persists download history as JSON (max 1000 entries), `HistoryPage.tsx` with search, status icons, codec badges |

### Future (Beyond v3.x)

| Feature | Description | Status |
| --- | --- | --- |
| **Remote Service Status** | Developer-controlled ability to remotely enable/disable individual media services across all deployed app instances | ✅ Shipped (#106 closed) — availability client, in-app notice banner and download-start checks per service landed (fail-open, sticky cache, self-protection floor); whether it is switched on depends on the server side ([#1071](https://github.com/MWBMPartners/MeedyaDL/issues/1071) closed) |
| **Integration API** | REST or IPC API for external apps to trigger downloads programmatically | 🔮 Future |
| **Custom themes** | User-defined accent colours and theme presets | 🔮 Future |
| **Multi-track muxing** | Mux companion downloads (e.g. Atmos + AC3 + AAC) into a single MP4 with multiple audio streams and alternate-group metadata for codec-based fallback | 🔮 Future |
| **Native SwiftUI UI for macOS** | Replace the web-based frontend on Apple Silicon with a fully native SwiftUI interface for tighter macOS integration and performance | 🔮 Future |
| **PHP relay endpoint for crash reporting** | Server-side relay that accepts anonymous crash submissions without requiring a GitHub account, creating GitHub Issues on the user's behalf (GitHub Issue [#44](https://github.com/MWBMPartners/MeedyaDL/issues/44)) | Not planned (closed) |

---

## ⚠️ Known Issues / Blockers

The combined pull request #1495 into `alpha` was merged on 30 Nov, and #1481, #1485, #1486 and #1494, which it replaced, are closed. The earlier billing problem that stopped checks from starting (24 Nov) is no longer blocking them. Open follow-ups:

| Issue | What |
|-------|------|
| [#1437](https://github.com/MWBMPartners/MeedyaDL/issues/1437) | Re-download after files were renamed: addressed only by the testing "download only what is missing" setting (on `next-alpha`) |
| [#1438](https://github.com/MWBMPartners/MeedyaDL/issues/1438) | Make GAMDL 4 the routine install, after real-download tests on each platform |
| [#1444](https://github.com/MWBMPartners/MeedyaDL/issues/1444) | Which tags MeedyaDL really writes: the shared tag names and safe saving are on `next-alpha`; the issue is still open |
| [#1448](https://github.com/MWBMPartners/MeedyaDL/issues/1448) | Download into a hidden staging folder and move files into place only when finished — first steps on `next-alpha`; the file-moving steps are for the second `alpha` release (D-067) |
| [#1508](https://github.com/MWBMPartners/MeedyaDL/issues/1508) | The next pull request into `alpha` (from `next-alpha`): #1526, open, not merged; the real-machine checks (#1522) run on the published alpha build (D-108) |
| [#1450](https://github.com/MWBMPartners/MeedyaDL/issues/1450) | Later move of date handling from `time` to `jiff` |
| [#1451](https://github.com/MWBMPartners/MeedyaDL/issues/1451) | Make stuck-download and retry behaviour the same for every service |
| [#1452](https://github.com/MWBMPartners/MeedyaDL/issues/1452) | After a retry, the "did the download save anything?" check can count an earlier attempt's files |

Done and closed with #1420 (v1.13.0-alpha.91): 38 issues, including #1432, #1436, #1439, #1443, #1440-#1442, #1445-#1447 and #1449. Partly done at that time, still open then: #1233, #1437, #1444.

Still needing real machines: notification sounds and other-screen detection, a live download on each platform with GAMDL 3.9.1, a stuck-download check (#1432), and a browser cookie import on Windows after the #1413 and #1449 changes.

---

## 📝 Notes

- **All CLI tools are called as subprocesses** (`python -m gamdl`, `python -m votify`, `yt-dlp`, etc.) to maintain license compatibility
- **Nothing is installed system-wide, with one exception** (MP4Box, which MeedyaDL may install through Homebrew on a Mac or apt on Linux on ARM) — MeedyaDL's own copies of Python, GAMDL and the tools live in the app data directory; tools you already have (and, if you choose, a system Python via a private environment) are reused where they are rather than copied
- **Conventional commits** are used throughout for automated changelog generation
- **Every source file** includes copyright headers with automated year updates
- **yt-dlp is shared** between YouTube (M10) and BBC iPlayer (M8) — install once, configure per-service

---

*Last updated: 2026-12-01*

(c) 2024-2026 MeedyaSuite


## MacRemuxHelper proof of concept and adoption

Preserve authored Original Content, main and auxiliary roles, translation and accessibility characteristics when post-processing music videos. Keep download choices and post-processing separate. Reuse the Core contract and retain compatibility with the shared language policy. Use the helper’s caption and track-order fixtures to inform the opt-in CEA work in [#1323](https://github.com/MWBMPartners/MeedyaDL/issues/1323).

The helper’s signed local MP4 fixture showed Main Program Content and Original Content checked in Subler for original video and audio. The wider mux, audio and subtitle evidence is recorded in the [MacRemuxHelper project plan](https://github.com/MeedyaSuite/MacRemuxHelper/blob/main/docs/PROJECT_PLAN.md). This is evidence for implementation and tests in this project. Track adoption in [MeedyaDL #1244](https://github.com/MWBMPartners/MeedyaDL/issues/1244).
