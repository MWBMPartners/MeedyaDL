<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/logo.svg"><img src="assets/brand/logo.png" alt="MeedyaDL Logo" height="96">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="assets/brand/wordtype.svg"><img src="assets/brand/wordtype.png" alt="MeedyaDL" height="96">
  </picture>
</p>
<p align="center">
  <strong>A multiplatform media downloader</strong>
</p>
<p align="center">
  Download songs, albums, playlists, and music videos from Apple Music, with support for more services on the way.
</p>

<p align="center">
  <a href="https://github.com/MWBMPartners/MeedyaDL/releases"><img src="https://img.shields.io/github/v/release/MWBMPartners/MeedyaDL?include_prereleases&style=flat-square&label=Version" alt="Version"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-green?style=flat-square" alt="License: MIT"></a>
  <a href="https://github.com/MWBMPartners/MeedyaDL/actions/workflows/ci.yml"><img src="https://github.com/MWBMPartners/MeedyaDL/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI Status"></a>
  <a href="https://github.com/MWBMPartners/MeedyaDL/actions/workflows/codeql.yml"><img src="https://github.com/MWBMPartners/MeedyaDL/actions/workflows/codeql.yml/badge.svg?branch=main" alt="CodeQL"></a>
  <img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey?style=flat-square" alt="Platforms">
</p>

---

## ✨ Features

### 🎶 Music Downloads

- **Songs, Albums, Playlists, Artists, Music Videos** — download anything from Apple Music. Non-geographic URLs (without a storefront code) are auto-detected and normalized
- **Quality selection with smart fallback chain**: ALAC → Atmos → AC3 → AAC Binaural → AAC → AAC Legacy
- **Companion downloads** — configurable multi-format downloads: automatically download additional codec versions alongside the primary download. Choose from 5 preset modes (Disabled, Atmos→Lossless, Atmos→Lossless+Lossy, Specialist→Lossy, All Formats) or use **Custom** mode with multi-select checkboxes to pick exactly which codecs to download as companions. Extra-format downloads wait until the main download's lyrics and file renames are finished, never overwrite a file that is already there, and only touch files from the download that made them. Each extra copy gets the same lyrics files as the main download, and a better lyrics file found in an extra copy can improve the main download's too. **Music video companions** — optionally download the music video for each track alongside audio (requires MusicKit credentials)
- **Checks and repairs downloads** — after an Apple Music download, each new song and music video is checked (by default the sound is played through; a video's pictures get a quicker check). A file that fails a full check is downloaded again by itself, checked, and put in the damaged file's place; where MeedyaDL cannot be sure the new copy matches, the file is kept and the reason is given. Repair can be switched off in Settings > Advanced. Not yet tried on a real download
- **Library check** — before an album download MeedyaDL can compare the album with the music already in your library. By default it only compares; downloading just the missing songs is an opt-in setting still being tested
- **Persistent download queue** — queue survives app close/crash; auto-resumes on restart, failed downloads persist for manual retry. Queue header shows live statistics (active/queued/completed/failed counts) with an aggregate progress bar; album downloads display a "Track N of M" counter
- **Queue export/import** — save queue to `.meedyadl` file, transfer to another device
- **Library Scan** — point MeedyaDL at a music folder you already downloaded into; it lists every album it finds a record for, shows what is missing or has been updated on Apple Music, and re-downloads only the gaps. A re-download follows your "Overwrite Existing Files" setting for albums that were only updated, and warns first if it could add a second copy beside differently-named files
- **Download history** — every download is kept (up to 1,000), with search, and a failed one can be retried from the History page
- **Animated cover art** — automatically download motion artwork (FrontCover.mp4 / FrontCoverPortrait.mp4) via MusicKit API, with a configurable resolution ceiling (Standard ~1080p by default, High ~2160p, or Maximum/uncapped) and optional OS-level file hiding to keep folders clean

### 📝 Metadata & Extras

- **Enhanced LRC with word-by-word sync** — automatically converts Apple Music's TTML lyrics to Enhanced LRC with word-level synchronized timestamps for karaoke-style highlighting in compatible players (foobar2000, Poweramp, AIMP). MeedyaDL fetches the word-timed lyrics itself first; on GAMDL 4.0.2 or newer it can ask GAMDL for its word-timed file as a second try. All lyrics files are made after that, and files are renamed last. Falls back to standard line-level LRC for songs without word-level data. Companion lyrics formats (LRC, SRT) remain selectable alongside Enhanced LRC. A **Test word-level lyrics connection** button in Settings > Lyrics verifies your Apple Music credentials can fetch word-level timing before you start a download.
- **Lyricsfile (.lyrics) YAML sidecars** — opt-in support for the open, extensible Lyricsfile format endorsed by [LRCGET v2.0](https://github.com/tranxuanthang/lrcget/releases/tag/2.0.0) and [LRCLIB](https://lrclib.net/). Preserves Apple Music's word-level timing in a plain-text-editable YAML format that can be opened and edited in any text editor or in LRCGET itself. Toggle in **Settings → Lyrics**. Generated sidecars are never overwritten on re-download, so manual edits in LRCGET survive.
- **Lyrics format fallback** — if the primary lyrics format isn't available for some tracks, automatically tries alternatives (Audio: TTML → LRC → SRT; Video: TTML → SRT → LRC)
- **Lyrics embed + sidecar** — embed lyrics in file metadata AND save as separate LRC, SRT, or TTML files
- **Cover art** — save artwork as JPG, PNG, or raw format at full resolution. Optional cross-service upgrade (off by default) checks Deezer's public catalogue, matched by the release barcode, and swaps in Deezer's picture only when it has more pixels than the one already saved
- **Rich metadata tagging**
- **Safe saving** — every change to a file's tags is made on a copy that is checked before it takes the file's place; a change that cannot be saved leaves the file as it was and is reported
- **Comprehensive metadata enrichment** — extra tags in each music file, including quality, source and speaker-layout marks, ISRC, barcode, genre, content advisory, artist ID, record label, copyright, release dates, Apple Digital Master flag, composer, editorial notes and links to animated artwork. Details from Apple Music need your developer credentials. Tags are written in two groups, `com.apple.iTunes` and `MeedyaMeta`, under names shared with the other MeedyaSuite apps; the full list of names is in the [Metadata Mapping Reference](help/metadata-mapping.md)
- **AcoustID fingerprinting** (opt-in) — Chromaprint audio fingerprints with acoustid.org lookup for MusicBrainz identification. Built-in API key included in release builds; no registration required
- **ReplayGain analysis** (opt-in) — non-destructive loudness metadata for volume normalisation in compatible players
- **Rich SRT subtitles** (opt-in, default: on) — converts TTML to SRT with styling tags (`<b>`, `<i>`, `<u>`, `<font color>`)
- **ASS subtitles** (opt-in) — converts TTML/WebVTT to Advanced SubStation Alpha with colours, positioning, and background vocal styling
- **WebVTT subtitles** (opt-in) — generates `.vtt` subtitle files from lyrics sidecars (TTML, SRT, or LRC)
- **Subtitle embedding** (opt-in) — embeds SRT and WebVTT content directly in MP4 containers as freeform atoms
- **MusicBrainz video discovery** (opt-in) — discovers music videos via the MusicBrainz database using a 3-tier identifier lookup (Apple Music URL → ISRC → AcoustID recording ID; the ISRC tier is the live path today, the other two are latent groundwork), with an optional guarded text-search fallback (`musicbrainz_search_fallback` setting, default on, nested under the toggle above) for tracks the identifier tiers miss. No credentials required. Also discovers cross-platform URLs (YouTube, Spotify, etc., logged for diagnostics today). Search fallback improves after MusicBrainz's November 2026 service upgrade.
- **Links on other music services** (opt-in) — asks [song.link](https://song.link) where else each downloaded album is available: Spotify, YouTube Music, Tidal, Deezer, Amazon Music, SoundCloud, Bandcamp, Pandora, and others. The links it finds are saved into each track's tags and into the album's manifest file. Needs an access key from Odesli, who closed free public access to song.link in 2026 and now grant keys by application
- **API field audit tool** — developer diagnostic in Settings > Advanced > API Credentials that compares real API responses against known tag definitions, surfacing new fields for review

### 🔐 Authentication & Security

- **Browser cookie auto-import** — detect installed browsers and import Apple Music cookies automatically
- **Built-in Apple Music login** — sign in directly within the app to extract cookies (no browser extension needed)
- **Cookie file import** — manual Netscape-format cookie import with domain/expiry validation
- **Pre-download validation** — multi-provider internet connectivity check (Cloudflare, Google, Apple Music API), output path writability probe (catches disconnected cloud mounts), and cookie validation are checked before every download; offline downloads are queued but deferred until connectivity returns; expired cookies block the download with a link to Settings > Cookies
- **Wrapper support** — alternative authentication via a locally-running wrapper service for more reliable Dolby Atmos and DRM-protected format access, with optional **auto-retry without wrapper** when wrapper downloads fail (see [Wrapper Authentication](#wrapper-authentication) section below)
- **Secure credential storage** via OS-native keychains (macOS Keychain, Windows Credential Manager, Linux Secret Service). On Linux computers with no keyring you can choose to keep keys in a file only your account can open (not encrypted)

### 🖥️ Platform-Adaptive UI

- **macOS** — Liquid Glass-inspired design with frosted-glass effects
- **Windows** — styling inspired by Microsoft's Fluent Design
- **Linux** — Adwaita-inspired styling for GNOME integration

### ⚙️ Quality of Life

- **Auto-update checking** — stay on the latest version with full release notes in the Updates page. The same page also checks GAMDL and each of the five helper tools MeedyaDL installed itself (FFmpeg, mp4decrypt, N_m3u8DL-RE, MP4Box, MediaInfo) against the place an update would really come from, and says "could not check" for any it cannot get an answer for (for example, with no internet), rather than calling it up to date
- **Auto-start queue** — downloads start immediately by default, or toggle off to batch-add URLs and start manually from the Queue page
- **Configurable temp directory** — intermediate files stored in `{OS temp}/MeedyaDL` by default, customizable in Settings > Tools
- **First-run setup wizard** — installs Python and GAMDL automatically; reuses tools you already installed with a package manager (Homebrew, MacPorts, apt, dnf, pipx, Scoop or snap) in place instead of downloading duplicates. A tool that belongs to a package manager is left for that package manager to keep up to date: MeedyaDL does not check it for updates or replace it. If a reused system Python is later removed or relocated (which a `brew upgrade python` can sometimes do) and that leaves MeedyaDL's Python environment unable to start, the wizard explains what happened and offers a one-click rebuild — MeedyaDL's own bundled Python is unaffected
- **Built-in help documentation** — 20 topics with search, accessible in-app
- **Feature availability notices** — if we ever have to temporarily pause a feature (for example while an upstream service change is investigated), the app shows a clear in-app notice explaining that the pause is deliberate and temporary — a feature never just silently disappears. If the paused feature is a whole download service, MeedyaDL declines new downloads for it with an explanation while it's paused — anything already downloading finishes normally, and other services are unaffected. If MeedyaDL can't check availability (for example, offline), it simply carries on with the last known state — being offline never turns anything off, and a fresh install with no internet runs with everything enabled.
- **System tray support** for background operation
- **One running copy** — opening a `.meedyadl` file or a `meedyadl://` link while MeedyaDL is running uses the open window
- **Duplicate detection** (on by default) — when you pick several kinds of release for an artist, a song that appears in more than one is downloaded only once. Settings are in Settings > Codec & Resolution
- **Keyboard shortcuts** for moving around and common jobs; press **Cmd/Ctrl + Shift + ?** to see the list
- **Drag and drop** an Apple Music link or a `.meedyadl` file onto the window; `meedyadl://` links open the Download page with the address filled in
- **Backups** — export your settings, or a full copy of everything MeedyaDL holds, from Settings > General; automatic snapshots of settings, queue and history are listed in Settings > Tools
- **Smart notifications** — messages inside the app never stack up identical copies and go away by themselves when their cause is fixed (e.g., the wrapper warning clears when the wrapper becomes reachable). Finished and failed downloads, and the end of the queue, are always shown in the app with the album's name. Your computer shows them as system notifications too, but by default only while MeedyaDL is not in front or your pointer is on another screen, and when several finish close together the first is named and the rest are summed up in one notification. You choose when, for which messages, and for which events in Settings > General > Notifications
- **Crash reporting** — crash reports saved on your own machine, optional anonymous reporting that is off until you switch it on, and one-click reporting to GitHub Issues (a pre-filled issue opened in your browser, with a preview of exactly what would be sent)
- **Graceful shutdown** — background tasks (enrichment, companion downloads, lyrics) stop cleanly on window close or tray quit instead of being abruptly terminated
- **Supply chain hardening** — all CI/CD GitHub Actions pinned to immutable commit SHAs, `cargo-deny` licence scanning in CI (org-level source allowlist for `MWBMPartners` and `MeedyaSuite` GitHub orgs — see `src-tauri/deny.toml`). The app also has the code needed to check a downloaded tool against a saved checksum, but that check is not turned on for any download yet ([#987](https://github.com/MWBMPartners/MeedyaDL/issues/987))
- **Accessibility** — ARIA labels on interactive elements, `aria-live` regions for dynamic content updates, `prefers-reduced-motion` support, skip navigation, high-contrast mode, colour-blind themes (deuteranopia, protanopia, tritanopia)
- **Translations** — the app runs in English. German and French translations are under way but cover only part of the app, so they are not offered yet; a language is offered (and chosen automatically from your OS language) only once its translation covers every screen. Someone who chose German or French earlier keeps it, marked in Settings > General as an incomplete translation; help pages can also be translated, one Markdown file per page under `help/<language>/`, and a page with no translation yet falls back to the English original with a note explaining why
- **Pre-release version handling** — on an unfinished build (anything before 1.0, or any alpha, beta or release-candidate build such as `1.13.0-alpha.71`), verbose activity logging stays on across restarts for easier debugging, and a notice is shown the first time each new unfinished build is launched
- **Component version info** — the Help > About page shows the app version and a **Dependencies** table with the installed version of each tool (Python, GAMDL, FFmpeg, mp4decrypt, N_m3u8DL-RE, MP4Box, MediaInfo)
- **Collapsible Help > About sections** — Credits, Licence, Links, Open Source Acknowledgements, Third-Party Licences and Dependencies fold open and closed
- **CodeQL workflow** — GitHub CodeQL static analysis for Actions YAML, JavaScript/TypeScript and Rust (Rust is read without being built). Rust code quality is also covered by clippy and cargo test in CI
- **Brand assets** — a "Graphite levels" design: a downward play-triangle with media-equaliser levels on a save bar, as an animated SVG logo and wordtype. Brand kit page at `assets/brand/brandkit.html`. Colour mode support: light, dark, and 3 colour-blind variants (deuteranopia, protanopia, tritanopia) plus dark variants of each. Sidebar shows the animated SVG logo and wordtype through `<img>` tags rather than `<object>`, so nothing embedded in the SVG file can execute; if the wordtype fails to load, plain text is shown in its place

---

## 💻 Supported Platforms

| Platform | Architecture | Format | In-App Updates | Notes |
| -------- | ------------ | ------ | --------------- | ----- |
| 🍎 **macOS** | Apple Silicon (ARM64) | `.dmg` | ✅ Yes | Requires macOS 13.3 (Ventura) or later |
| 🪟 **Windows** | x64 (64-bit) | `.exe` (NSIS) | ✅ Yes | Also works on ARM64 via emulation |
| 🪟 **Windows** | ARM64 | `.exe` (NSIS) | ✅ Yes | Native ARM64 build |
| 🐧 **Linux** | x64 | `.deb`, `.AppImage`, `.rpm` | ✅ Yes¹ | Also works on ChromeOS via Crostini |
| 🐧 **Linux** | ARM64 | `.deb`, `.rpm` | ✅ Yes¹ | Raspberry Pi 4/5, ARM servers |
| 🐧 **Linux** | ARMv7 | `.deb`, `.rpm` | ✅ Yes¹ | Raspberry Pi 32-bit (experimental) |

¹ Until a fix that shipped in September 2026, the in-app updater didn't know how to offer a new version to anyone who had installed from a `.deb` or `.rpm` package — on an ordinary 64-bit machine as much as on ARM. It would silently try to hand over `.AppImage` bytes instead, which `dpkg`/`rpm` can't install. The `.AppImage` format itself was never affected. 32-bit ARM (Raspberry Pi 32-bit) had a second problem on top of that: its packages were being signed during the build but the signature file was never actually published, and the updater will not install anything it cannot check a signature for. 64-bit ARM was never affected by that part — its signatures were published all along. None of this needs anything from you: the first release built after the fix updates normally, on every install method, the same as macOS and Windows.

---

## 🧩 Component Support Matrix

MeedyaDL orchestrates several external components (a portable Python runtime, the GAMDL CLI, and a handful of media tools). Each MeedyaDL release is validated against a specific range of versions for every component. Running outside the validated range may work, but we cannot guarantee functional or security correctness.

| Component | Role | Supported range | Recommended | Source of truth |
| --- | --- | --- | --- | --- |
| **[Python](https://www.python.org/)** | Portable runtime that hosts GAMDL. MeedyaDL downloads it on first run, or uses a Python 3.10 or newer you already have. You never need to install it by hand. | 3.10+ | 3.12.x | `src-tauri/src/services/python_manager.rs` (`PYTHON_VERSION`) |
| **[GAMDL](https://github.com/glomatico/gamdl)** | Apple Music download engine. Installed via `pip` into MeedyaDL's own Python. GAMDL **v3** (and **4.0.2 and 4.1.0 to 4.1.3 as opt-in, untested trials** — see below) — v3.0–v3.5.x use [wrapper-v1](https://github.com/WorldObservationLog/wrapper), v3.6+ use [wrapper-v2](https://github.com/glomatico/wrapper-v2), and each GAMDL needs its own wrapper-v2 version: 3.6–3.8.1 → 0.0.1, 3.8.2–4.0.x → 0.0.2, 4.1.0–4.1.1 → 1.0.0 only, 4.1.2+ → 1.0.0 or any newer 1.x (all supported; the Settings UI adapts). | **3.0 – 3.9.1**, except 3.9 (Windows on ARM: up to 3.8.5; Linux ARMv7: up to 3.8.1) | 3.9.1 (Windows on ARM: 3.8.5; Linux ARMv7: 3.8.1) | `src-tauri/tool-versions.toml` → `[gamdl]` |
| **[FFmpeg](https://ffmpeg.org/)** | Audio codec conversion and video remuxing. Still used by MeedyaDL's own pipeline (ReplayGain loudness analysis) regardless of GAMDL version. Also used by N_m3u8DL-RE on GAMDL 3.7+ via `--ffmpeg-path`. | 5.0+ | No set version (minimum only) | `src-tauri/tool-versions.toml` → `[ffmpeg]` |
| **mp4decrypt** ([Bento4](https://github.com/axiomatic-systems/Bento4)) | Decrypts Widevine-protected streams. Required by GAMDL 3.0 – 3.5.x; **unused** by GAMDL 3.6+ (native decryption) but still shipped while older releases are in the support window. | 1.6.0+ | 1.6.0+ | `src-tauri/tool-versions.toml` → `[mp4decrypt]` |
| **[N_m3u8DL-RE](https://github.com/nilaoda/N_m3u8DL-RE)** | Alternative HLS/DASH downloader used by some codec paths. Depends on FFmpeg at HLS-stream time. | 0.4.0+ | No set version (minimum only) | `src-tauri/tool-versions.toml` → `[nm3u8dlre]` |
| **MP4Box** ([GPAC](https://github.com/gpac/gpac)) | Alternative MP4 muxer. **Unused** by GAMDL 3.6+ (native muxing); still shipped for older releases. | 2.0+ | No set version (minimum only) | `src-tauri/tool-versions.toml` → `[mp4box]` |
| **[MediaInfo](https://github.com/MediaArea/MediaInfo)** | Audio/video metadata inspection used by the enrichment pipeline. | 22.0+ | No set version (minimum only) | `src-tauri/tool-versions.toml` → `[mediainfo]` |
| **[votify](https://github.com/glomatico/votify)** | The program that would download from Spotify. In development and hidden behind a developer-only preview, so it does nothing in an ordinary build. Run as a separate program, the same way GAMDL is. | 1.9.0 – 1.9.9 | 1.9.9 | `src-tauri/tool-versions.toml` → `[votify]` |

### How the support window is enforced

- **Install flow**: the ordinary install asks pip for the newest GAMDL inside the tested range only, so it cannot quietly pull in a version we have not checked. The exceptions are deliberate. If you accept an upgrade that the app has labelled "Untested", it installs exactly the version the label named. If you type a version under Settings > Tools > GAMDL Version Management, it installs exactly that version. In both cases the version is refused if it is above what your platform can install, or on the refused list. And if you already chose GAMDL 4, installing again (for example from the setup wizard) keeps that GAMDL 4 version instead of moving you back to 3.x; use **Install recommended** to go back.
- **Update prompts**: the update banner (`services::update_checker`) only offers releases in the tested major version, or in a newer major version you already chose: someone on 3.x is offered 3.x releases, and only someone who already chose GAMDL 4 is offered 4.x releases. Within that major version it does show a release newer than `maximum_tested_version` (or newer than your platform's own lower ceiling), so you know it exists, but marks it with an amber "Untested" badge and a warning. Choosing Upgrade on that row installs exactly that version, with the same two refusals described above. The installer refuses any release on the refused list (3.9, 4.0.0 and 4.0.1) if you try to install it. Users who manually upgrade outside the range will still see their installed version, and a startup activity-log entry warns them that downloads may fail on CLI changes until the next MeedyaDL release catches up.
- **GAMDL 3.9.1 is supported and recommended** (admitted 2026-09-22, ceiling raised from 3.8.5). "Tested" here means the whole of its source was read against MeedyaDL's own code, not that every platform was exercised by hand — the audit lists exactly what was and was not tried. Two exceptions are worth knowing about:
  - **GAMDL 3.9 is refused.** It cannot download Apple's "web" AAC formats at all, and those are the last thing MeedyaDL falls back to when nothing else is available — so on 3.9 a download walks the whole fallback chain and fails at the bottom, looking like the track simply isn't available. 3.9.1, released the next day, fixes it. MeedyaDL will not install 3.9, and if you already have it, Settings > Tools says so and tells you what to do. (This was read out of the two releases' own code and the commit that fixes it, rather than reproduced against a real download — see the audit's own list of what it could not verify.)
  - **Windows on ARM stays on 3.8.5.** GAMDL 3.9 added a dependency that needs a package called `cryptography`, in a range of versions that has no Windows-on-ARM build. There is nothing to install there, so MeedyaDL holds that platform at the last version that works rather than offering an upgrade that cannot succeed. **Linux on 32-bit ARM** stays on 3.8.1 for the same kind of reason (no build of GAMDL itself above that).
  - 3.9.1 also brings fuller information for singles and music videos, taken from iTunes where Apple's own response is silent — which means **some music videos now land in the album folder** alongside the audio, rather than in a separate Music Videos folder. Nothing is deleted or overwritten; there is simply a second place to look for videos downloaded before and after upgrading. The same extra information can also change a track's filename, where iTunes says an album has more than one disc and Apple's own response did not: `01 Title.m4a` becomes `1-01 Title.m4a`. On a re-download that makes a second file rather than replacing the first.
  - GAMDL 3.9 also added a second way of unlocking copy-protected tracks, called PlayReady, which needs a device file you supply yourself. MeedyaDL offers it in Settings > Advanced, but **only when GAMDL 3.9 or newer is installed**, and leaves it switched off. (One deliberate exception: if you have already switched it on and later go back to an older GAMDL, the setting stays visible with a note explaining that it is not being used — a setting that is switched on but invisible is worse than one you can see and understand.) See [`.github/audits/gamdl-v3.9-v3.9.1-audit.md`](.github/audits/gamdl-v3.9-v3.9.1-audit.md).
- **CLI/INI emission**: `services::gamdl_capabilities` is consulted at every subprocess spawn and every `config.ini` write, so MeedyaDL never emits a flag (e.g. `--fetch-extra-tags`) the installed GAMDL release can't understand.

- **GAMDL 4 can be tried, but is not yet tested** (switched on 13 Nov 2026). GAMDL 4 is a rewrite, and MeedyaDL has a separate way of driving it, checked against real 4.0.0 and 4.0.1 installs and against 4.0.2's own source, but not yet against real downloads. **Use 4.0.2: 4.0.0 and 4.0.1 are refused.** 4.0.0 cannot save to drives without hard-link support (most portable drives and many network or cloud folders). Both 4.0.0 and 4.0.1 can save some short songs so that they will not play, while reporting them as downloaded. 4.0.2 fixes all of this, and from it MeedyaDL's Cover Size and Save Cover Art settings work as they do with GAMDL 3. It is installed only when you choose it, from Settings > Tools > GAMDL Version Management; the recommended version stays 3.9.1, and while you are on 3.x the Updates page offers 3.x updates only. It cannot be installed on Linux ARMv7 (no package) or Windows on ARM (held at 3.8.5). Your settings carry over without conversion; the few that GAMDL 4 does not use are marked in Settings. See [`help/tools.md`](help/tools.md) → *Trying GAMDL 4* and [`.github/audits/gamdl-v4.0-preview-audit.md`](.github/audits/gamdl-v4.0-preview-audit.md). **GAMDL 4.1.0 and 4.1.1** (audited 22 Nov 2026, [`.github/audits/gamdl-v4.1.0-v4.1.1-audit.md`](.github/audits/gamdl-v4.1.0-v4.1.1-audit.md)) can be tried the same way, also untested on real downloads. Cookie downloads are unaffected; wrapper downloads need Wrapper v2 1.0.0 and MeedyaDL no longer sends the decryption options 4.1 removed (before that change every wrapper download on 4.1 would have failed). 4.1.0 is not refused: it differs from 4.1.1 only in the address it uses when none is given, and MeedyaDL always gives one. **GAMDL 4.1.2** (audited 27 Nov 2026 from source and package lists only, [`.github/audits/gamdl-v4.1.2-audit.md`](.github/audits/gamdl-v4.1.2-audit.md)) changes one thing: it accepts any finished Wrapper v2 1.x release, such as 1.0.1. It has not been run against a real wrapper or a real download. **GAMDL 4.1.3** (audited 30 Nov 2026 from source and package lists only, [`.github/audits/gamdl-v4.1.3-audit.md`](.github/audits/gamdl-v4.1.3-audit.md)) fixes a rare hang during wrapper downloads; nothing else MeedyaDL relies on changed. 4.1.0 to 4.1.2 stay allowed. It has not been run either. A GAMDL 5 would be refused until MeedyaDL learns it.

If you're running MeedyaDL in production and GAMDL ships a new major version, please open an issue before upgrading so we can validate it.

---

## Wrapper Authentication

The **[wrapper](https://github.com/WorldObservationLog/wrapper)** is an alternative authentication method for advanced users. Instead of using browser cookies, it connects to a locally-running daemon that handles Apple ID authentication and DRM key exchange directly.

> **Two wrapper flavours, picked automatically based on your GAMDL version.**
> MeedyaDL supports BOTH **wrapper-v1** (the original three-socket service for GAMDL 3.0 – 3.5.x) and **wrapper-v2** (the new single-HTTP-endpoint daemon required by GAMDL 3.6+). The Settings UI renders the correct fields for whichever GAMDL is installed. See the full breakdown in [`help/wrapper.md`](help/wrapper.md).
>
> **Wrapper-v2 comes in three versions that go with your GAMDL.** GAMDL 3.6 to 3.8.1 works with wrapper-v2 0.0.1, GAMDL 3.8.2 to 4.0.x with 0.0.2, GAMDL 4.1.0 and 4.1.1 (opt-in, untested) with 1.0.0 only, and GAMDL 4.1.2 and newer (opt-in, untested) with 1.0.0 or any newer 1.x release. Keep the two suited to each other. With GAMDL 3.8.2 and later, MeedyaDL checks before each download, names a mismatch in plain words, and warns before a GAMDL update that may not work with your wrapper.
>
> **MeedyaDL requires GAMDL v3.x** (v2 support was dropped). If you're on GAMDL v2, upgrade to **v3.5** (if you use wrapper-v1) or the recommended latest **3.9.1** (if you're cookie-only; Windows on ARM stays on 3.8.5 and Linux ARMv7 on 3.8.1 — neither can install anything newer). See [`help/wrapper.md`](help/wrapper.md) → *Set it up* → *More detail: which GAMDL version to pick*.

### When to Use It

Most users should stick with **cookie-based authentication** (the default — works for the entire `aac-web` / `aac-he-web` codec family with no extra setup). **On GAMDL 3.8+ the wrapper is needed for ALAC (lossless) only** — a new HLS asset endpoint made every other non-web codec (including **Atmos** and **AC3**) work cookie-only. The wrapper is useful if you:

- Need **ALAC** (lossless) — the one codec that still requires a wrapper on GAMDL 3.8+
- Are on **GAMDL 3.0 – 3.7.x** and need **Atmos**, **AC3**, or the non-`aac-web` AAC variants (`aac`, `aac-he`, `aac-binaural`, …) — these need a wrapper on those older releases but *not* on 3.8+
- Experience frequent cookie expiration issues
- Are comfortable running local server software (or — on GAMDL 3.6+ — Docker on macOS/Windows; on a Mac, [OrbStack](https://orbstack.dev/) works in place of Docker Desktop)

### Setup ([wrapper-v2](https://github.com/glomatico/wrapper-v2), GAMDL 3.6+)

1. Clone and build [glomatico/wrapper-v2](https://github.com/glomatico/wrapper-v2) — this requires Docker on macOS/Windows (on a Mac, Docker Desktop or [OrbStack](https://orbstack.dev/)) or a Linux box with `SYS_ADMIN` capabilities. You must also extract Apple Music for Android's `.so` files and stage them per the wrapper-v2 README (the upstream image does **not** ship Apple's binaries).
2. `docker compose up -d` to run the daemon — exposes `http://localhost:80` by default on wrapper-v2 0.0.1 and 0.0.2, and `http://127.0.0.1:8080` on 1.x.
3. In MeedyaDL, **Settings > Advanced** → toggle **Use Wrapper** on. Leave **Wrapper URL** blank for the standard address (port 80 for GAMDL up to 4.0.x, port 8080 for GAMDL 4.1+), or type your own address and port. (If an older version of MeedyaDL saved the old default, `http://127.0.0.1`, as your **Wrapper URL**, it is changed to blank (automatic) when MeedyaDL starts; any other address you typed is kept.) Click **Sign in to wrapper** to authenticate; if Apple asks for a two-factor code, a second box takes the 6-digit code. MeedyaDL checks the wrapper before every download (that it answers and is signed in, and, with GAMDL 3.8.2 and later, its version) and shows a yellow toast naming whichever fails. With GAMDL 4.1 and newer, **Sign out** may not stick: the wrapper keeps its saved sign-in and may sign itself back in at the next download.
4. The **Wrapper Decryption Address** applies to wrapper-v2 0.0.2 only (GAMDL 3.8.2 to 4.0.x); GAMDL 4.1+ does not use it and Settings hides it.

> **Using OrbStack instead of Docker Desktop (Mac only).** [OrbStack](https://orbstack.dev/) is a lighter alternative to Docker Desktop for Macs, with Apple Silicon and Intel versions. It provides the same `docker` and `docker compose` commands, so the steps above are unchanged: install OrbStack, open it once, then run them as written. Other GAMDL users run wrapper-v2 this way. wrapper-v1's Docker image needs a privileged container, which OrbStack also supports. MeedyaDL itself has not been tested against either wrapper under OrbStack, so if something behaves differently from Docker Desktop, please tell us. OrbStack does not run on Windows or Linux: use Docker Desktop on Windows and Docker Engine on Linux.

> **Why "Sign In" matters:** GAMDL 3.6 added an interactive credential prompt (`InquirerPy`) at the CLI level. Without a pre-authenticated wrapper, the GAMDL subprocess would deadlock waiting on stdin — MeedyaDL's preflight catches this before the queue starts.

### Setup (wrapper-v1, GAMDL ≤ 3.5.x)

1. **Obtain and run the wrapper service** — [wrapper-v1](https://github.com/WorldObservationLog/wrapper) is a separate native program. Which platforms it has builds for is a question for that project, not MeedyaDL — check its own releases page before assuming one exists for yours. Once running, it listens on `http://127.0.0.1:30020` by default
2. **Enable in MeedyaDL** — go to **Settings > Advanced** and toggle **Use Wrapper** on
3. **Configure the URLs** — if the wrapper runs on another host or port, update the **Wrapper Account URL** (default `http://127.0.0.1:30020`) and the **Wrapper m3u8 Address** (default `127.0.0.1:20020`). Leave the **Wrapper Decryption Address** blank: MeedyaDL then works it out from the Account URL. Type one only if your wrapper uses a different decryption address. If you've moved the wrapper to a different device entirely, see [Running the wrapper on a different device](#running-the-wrapper-on-a-different-device-on-your-network) below.

### Auto-Retry without Wrapper

When a wrapper download fails (all retries exhausted), MeedyaDL normally shows a "Retry without Wrapper" button on the failed item. If you'd prefer this to happen automatically:

1. Go to **Settings > Advanced > Wrapper**
2. Enable **Auto-Retry without Wrapper**

When enabled, failed wrapper downloads are automatically re-queued with cookie-based authentication — no manual intervention needed. This is useful if your wrapper is intermittently unavailable and you want downloads to fall back gracefully.

### Re-authenticating the Wrapper

If the wrapper appears connected (the connection test passes, the pre-flight checks all clear) but every track skips with `Decryption is not available for media ID: …` in the Activity Log, the wrapper's stored Apple Music credentials have most likely gone stale and need re-authenticating.

With the newer wrapper (GAMDL 3.6 and newer), press **Sign in to wrapper** in Settings > Advanced > Wrapper. With the older wrapper, sign it in again following its own instructions. Full guidance is in the in-app help under [**Help > Troubleshooting > Every track is skipped when the wrapper is on**](help/troubleshooting.md#every-track-is-skipped-when-the-wrapper-is-on).

### Verifying Connectivity

MeedyaDL checks wrapper connectivity in two ways:

- **Manual test** — click **Test Connection** in Settings > Advanced. Shows "Connected (Xms)" on success, or a specific error (timeout, connection refused) on failure.
- **Automatic pre-flight check** — every time the download queue starts processing, MeedyaDL pings the wrapper and shows a yellow toast notification if it's unreachable (e.g., `Wrapper service at http://192.168.3.179:30020 timed out — check that it is running`). The notification auto-dismisses when the wrapper becomes reachable again. Downloads still proceed — the check is advisory.

### Running the wrapper on a different device on your network

> **This section is for the older wrapper-v1 (GAMDL 3.0 to 3.5.x).** With wrapper-v2 (GAMDL 3.6 and newer) there is one address to change, **Wrapper URL**; on GAMDL 3.8.2 to 4.0.x the blank **Wrapper Decryption Address** follows it automatically.

You don't have to run the wrapper on the same computer as MeedyaDL. A common setup is to run MeedyaDL on a Mac or Windows PC and the wrapper on a separate Linux box — for example, a Raspberry Pi sitting on the same home network.

This works, but the wrapper actually uses **three** connections — not just one — and MeedyaDL needs to know where each one is. If you update the Account URL but not the m3u8 address, downloads will appear to start successfully but then fail partway through.

In **Settings > Advanced > Wrapper**, you'll find three address fields. Point the first two at the device running the wrapper. Leave the third blank and MeedyaDL works it out from the Account URL:

| Setting                          | What it does                          | Default                  |
| -------------------------------- | ------------------------------------- | ------------------------ |
| **Wrapper Account URL**          | The wrapper's account / login service | `http://127.0.0.1:30020` |
| **Wrapper m3u8 Address**         | The wrapper's playlist service        | `127.0.0.1:20020`        |
| **Wrapper Decryption Address**   | The wrapper's decryption service      | Blank (automatic)        |

If your wrapper runs on a Raspberry Pi at `192.168.1.50`, change them to:

- **Wrapper Account URL:** `http://192.168.1.50:30020`
- **Wrapper m3u8 Address:** `192.168.1.50:20020`
- **Wrapper Decryption Address:** leave blank (it becomes `192.168.1.50:10020`), or type it if your wrapper uses a different one

Note that the host (`192.168.1.50`) is the same in all three — only the port number differs.

**MeedyaDL will warn you if anything's unreachable.** Before each download starts, MeedyaDL quietly checks all three services and shows a yellow warning toast if any of them can't be reached. The warning tells you which service failed and at what address, so you can fix the right setting.

#### Common gotchas

- **The wrapper service needs to accept network connections, not just local ones.** By default, many wrapper installs only listen on `127.0.0.1` (the device itself). If you've installed it via Docker, that usually means the container needs port-forwarding configured (the `ports:` section in your `compose.yaml`); if you've installed it natively, the wrapper's own configuration needs to listen on `0.0.0.0` instead of `127.0.0.1`.
- **A firewall on the wrapper's device may be blocking the ports.** On Linux, run something like `sudo ufw allow 30020/tcp` (and the same for `20020` and `10020`).
- **Forgetting to update the m3u8 address.** If the Account URL points at the Raspberry Pi but the m3u8 Address still says `127.0.0.1`, MeedyaDL will fetch metadata fine but downloads fail partway through. The pre-download warnings catch this.
- **You need three free ports on the same device.** The wrapper can't share its three ports with anything else on its host, but the host *can* run other services on different ports.

#### Quick alternative: SSH tunnel

If you'd rather not change MeedyaDL's settings at all, you can forward all three ports through SSH from your MeedyaDL machine. From a terminal on the Mac/PC running MeedyaDL:

```sh
ssh -L 10020:localhost:10020 -L 20020:localhost:20020 -L 30020:localhost:30020 user@your-pi-address
```

While the SSH session stays open, the three ports on the Mac/PC tunnel through to the same ports on the Raspberry Pi. MeedyaDL can keep its default `127.0.0.1` settings and everything just works. Useful for trying it out before committing to the address-change approach.

### Troubleshooting (Remote / Docker)

If MeedyaDL reports the wrapper is unreachable — especially when the wrapper runs on a separate device (e.g. a Raspberry Pi, VPS, or Docker container) — you can diagnose the issue from a terminal on the machine running MeedyaDL:

1. **Test with curl** — `curl -v http://192.168.x.x:30020` (use your actual wrapper URL). "Connection refused" means nothing is listening; "timed out" means the host is unreachable.
2. **Check the wrapper is running** on the host — `docker ps | grep wrapper` (Docker) or `ps aux | grep wrapper` (native). Check logs with `docker logs <container> --tail 50`.
3. **Check the port is accessible** — on the wrapper host, run `ss -tlnp | grep 30020`. If it shows `127.0.0.1:30020`, the wrapper only accepts local connections — configure it to bind to `0.0.0.0`. For Docker, verify port mapping with `docker port <container>`.
4. **Check firewalls** — `sudo ufw allow 30020/tcp` (Linux), or check your OS firewall settings. Devices on the same LAN usually don't need router port forwarding.

For the full step-by-step troubleshooting guide, see the in-app help (**Help > Wrapper > If something goes wrong**).

### Platform Support

MeedyaDL shows the wrapper settings on every platform it runs on — it just talks to whatever address you give it, and that address can be this machine or another one. What varies is whether a wrapper you can run **on this machine** exists for your platform: **wrapper-v1** is a native program, so whether it has a build for your OS is a question for that project (check its releases page); **wrapper-v2** runs natively on Linux, while macOS and Windows need Docker (on a Mac, Docker Desktop or [OrbStack](https://orbstack.dev/)). If there's no wrapper you can run locally, you can still point MeedyaDL at one running elsewhere — on another machine, in a container, or via a remote/Docker setup. See the in-app help (**Help > Wrapper**) for detailed remote setup instructions.

---

## 🏗️ Architecture

MeedyaDL is built with a modern, performance-first tech stack:

```text
┌─────────────────────────────────────────┐
│           React 19 + TypeScript         │  ← Frontend UI
│       Tailwind CSS v4 + Zustand         │
├─────────────────────────────────────────┤
│              Tauri 2.0 IPC              │  ← Bridge
├─────────────────────────────────────────┤
│            Rust Backend (Tokio)         │  ← Native Layer
│  Commands · Models · Services · Utils   │
├─────────────────────────────────────────┤
│          Engine Registry (TOML)         │  ← Per-platform routing
│      engines.toml · codecs.toml         │
├─────────────────────────────────────────┤
│       Embedded Python + pip Engines     │  ← Download Engines
│     GAMDL (more services planned)       │
└─────────────────────────────────────────┘
```

| Layer | Technology | Purpose |
| ----- | ---------- | ------- |
| **Frontend** | React 19, TypeScript, Tailwind CSS v4, Zustand | Reactive UI with platform-adaptive themes |
| **Framework** | Tauri 2.0 | Lightweight native shell, IPC, plugins |
| **Backend** | Rust, Tokio, Reqwest | Async process management, downloads, credential storage |
| **Registry** | TOML configs (engines, codecs, tags) | Declarative per-platform engine routing and metadata |
| **Engines** | Python (standalone) and GAMDL; votify (developer-only preview); yt-dlp (planned) | Service-specific downloads |

### Reference documentation

- **Apple Music TTML Lyrics Specification** — comprehensive reverse-engineered reference for Apple's syllable/word/line-level lyric TTML format (the format `meedya-lyrics` parses and MeedyaDL relies on for Enhanced LRC generation). Covers endpoint contract, namespaces, granularity tiers, full element/attribute schema, background-vocal handling, and cross-format conversion. Lives in MeedyaSuite-core, MWBM's private shared library, so it can be shared with sister projects (iLyricsDB, MeedyaConverter).

---

## 🚀 Quick Start

### Installation

1. **Download** the latest release for your platform from the [Releases](https://github.com/MWBMPartners/MeedyaDL/releases) page. Most users want the latest **Stable** release; if you want bleeding-edge builds, pick one of the pre-release channels (see [Release channels](#release-channels) below).
2. **Install** using your platform's standard method:
   - **macOS**: Open the `.dmg` and drag MeedyaDL to Applications
   - **Windows**: Run the `.exe` installer
   - **Linux**: Install the `.deb` or `.rpm`, or run the `.AppImage`
3. **Launch** the application.

> Windows builds are not code-signed yet, so Windows SmartScreen shows a warning when you install. Choose **More info**, then **Run anyway**.

### Release channels

MeedyaDL publishes across four channels, ordered from least to most stable. You pick one in **Settings > General > Preferences > Update Channel** and the in-app updater stays on that channel — it will never auto-downgrade you to a less-stable build, even if a more recent one exists. The discovery filter uses `>=`, so being on (e.g.) Beta will *also* surface RC and Stable releases — but never anything below Beta.

| Channel | Cadence | Trigger | Suffix | Audience |
| ------- | ------- | ------- | ------ | -------- |
| **Alpha** | Ad-hoc | push to `alpha` branch | `-alpha.N` (monotonic) | Feature-complete previews |
| **Beta** | Ad-hoc | push to `beta` branch | `-beta.N` (monotonic) | Polishing-stage features |
| **RC** | Ad-hoc | push to `release-candidate` branch | `-rc.N` (monotonic) | Release candidates |
| **Stable** | Per-version | release-please-action merge or `version-bump.yml` | *no suffix* | Production (recommended) |

Moving to a less-stable channel is an explicit action (Settings > General > Preferences > Update Channel). Moving back up is equally explicit. Within a channel, auto-updates behave exactly as before.

Only **Alpha** is hidden from the channel selector by default — it only appears once developer access is unlocked. Beta, RC, and Stable are always visible to all users. (MeedyaDL used to also publish daily/weekly/monthly test builds; those were retired in favour of the Alpha channel, which already covers the same "latest work-in-progress" need with far less noise.)

### First-Run Setup

On first launch, the setup wizard will guide you through:

1. 👋 **Welcome** — what the app does, and the disclaimer
2. 🐍 **Python** — downloads a standalone Python, or uses a compatible one you already have
3. 📦 **GAMDL** — installs the Apple Music download engine
4. 🔧 **Tools** — installs FFmpeg, mp4decrypt, N_m3u8DL-RE, MP4Box and MediaInfo, using compatible copies already on your system where it can
5. 🍪 **Cookies** — import your Apple Music cookies to sign in
6. ✅ **Finish**

The download folder and audio quality can be changed afterwards in Settings.

> 💡 The setup takes a few minutes on first run. Dependencies are sandboxed within the app's data directory, or reused from your system PATH if already installed.

---

## 🔨 Building from Source

### Prerequisites

> **Building needs access to a private MWBM library.** MeedyaDL uses MeedyaSuite-core, MWBM's shared code library, which is a private repository, so only MWBM developers can build the app from source. Everyone else should use the [released downloads](https://github.com/MWBMPartners/MeedyaDL/releases). MWBM developers sign in once with `gh auth login` and `gh auth setup-git`; the build then fetches the library with that sign-in. See [DEV_NOTES.md](DEV_NOTES.md), "Building with the private core library".

| Tool | Version | Notes |
| ---- | ------- | ----- |
| **[Node.js](https://nodejs.org)** | Current LTS release | Frontend build toolchain — CI installs whatever Node's current long-term-support release is (`node-version: 'lts/*'`), not a fixed version number, so pin to whatever LTS is current when you set up |
| **[npm](https://www.npmjs.com/)** | Comes with Node.js | — |
| **[Rust](https://github.com/rust-lang)** | Pinned — see [`src-tauri/rust-toolchain.toml`](src-tauri/rust-toolchain.toml) | Backend compilation. The exact version is pinned there (not "whatever stable is"), so CI and local builds always use the same compiler; `rustup` picks it up automatically inside `src-tauri/` |
| **[Tauri CLI](https://tauri.app/)** | 2.x | `npm install` handles this |

#### Linux Additional Dependencies

```bash
sudo apt-get install -y \
  libwebkit2gtk-4.1-dev \
  libappindicator3-dev \
  librsvg2-dev \
  patchelf \
  libssl-dev \
  libgtk-3-dev
```

### Build Steps

```bash

# Clone the repository

git clone https://github.com/MWBMPartners/MeedyaDL.git
cd MeedyaDL

# Install frontend dependencies

npm install

# Build the application (debug)

npm run tauri build -- --debug

# Build the application (release)

npm run tauri build
```

The built application will be in `src-tauri/target/release/bundle/`.

---

For the full project structure, see [DEV_NOTES.md](DEV_NOTES.md#-project-structure).

---

## 🛠️ Development

### Running in Dev Mode

```bash

# Start the frontend dev server + Tauri window with hot reload

npm run tauri dev
```

This launches:

- **Vite dev server** on `http://localhost:1420` with HMR
- **Tauri native window** that loads the dev server
- **Rust backend** with debug logging (set `RUST_LOG=debug` for verbose output)

### Available Scripts

| Command | Description |
| ------- | ----------- |
| `npm run dev` | Start Vite dev server only |
| `npm run build` | Build frontend (TypeScript + Vite) |
| `npm run tauri dev` | Full dev mode (frontend + backend) |
| `npm run tauri build` | Production build |
| `npm run type-check` | TypeScript type checking |
| `npm run lint` | ESLint for `src/` |
| `npm run format` | Prettier formatting |
| `npm run format:check` | Check formatting without changes |
| `npm run test` | Run frontend tests (Vitest) |
| `npm run test:watch` | Run tests in watch mode |

### Rust Backend

```bash

# Check compilation

cd src-tauri && cargo check

# Check formatting (run `cargo fmt` to fix)

cargo fmt --check

# Run clippy linter

cargo clippy -- -D warnings

# Run Rust unit tests

cargo test
```

---

## 🤝 Contributing

Contributions are welcome! Please follow these guidelines:

### Commit Convention

This project uses [Conventional Commits](https://www.conventionalcommits.org/) for automated version bumps and changelog generation:

```text
type(scope): description

# Examples:
feat(download): add fallback quality chain support   # → minor bump, in changelog
fix(settings): resolve cookie validation edge case   # → patch bump, in changelog
refactor(backend): simplify dependency management    # → no bump, in changelog as "Improvements"
chore(deps): update dependencies                     # → no bump, hidden from changelog
```

| Type | Version Bump | Changelog |
| ---- | ------------ | --------- |
| `feat` | Minor (0.**X**.0) | Features |
| `fix` | Patch (0.0.**X**) | Bug Fixes |
| `refactor` | None | Improvements |
| `perf` | None | Improvements |
| `test` | None | Improvements |
| `chore` | None | Hidden |
| `docs` | None | Hidden |
| `ci` | None | Hidden |

**Important:** Use `feat:` only for **user-visible** new functionality. Internal infrastructure, tooling, and config changes should use `chore:` or `refactor:` to avoid unnecessary version bumps.

### Development Workflow

1. 🍴 Fork the repository
2. 🌿 Create a feature branch: `git checkout -b feat/my-feature`
3. 💾 Commit changes using conventional commits
4. ✅ Ensure the checks CI will run actually pass. On the frontend: `npm run format:check && npm run lint && npm run type-check && npm run test`. On the backend, from inside `src-tauri/`: `cargo fmt --check && cargo clippy -- -D warnings && cargo test`. CI runs all of these and will fail the pull request on any one of them. The whole codebase is formatted, so run `npm run format` and `cargo fmt` before you commit.
5. 📬 Open a pull request against `alpha` (where all active development lands)

---

## 🗺️ Roadmap

### v1.x — Current (v1.10.7) <!-- x-release-please-version -->

- ✅ Tauri 2.0 + React 19 foundation with platform-adaptive UI
- ✅ Full Apple Music download workflow with queue, fallback quality, and retry
- ✅ Automatic dependency management with first-run setup wizard
- ✅ CI/CD pipeline with release-please, a four-tier channel ladder (Alpha → Beta → RC → Stable), and automated tag-and-release per channel
- ✅ Settings UI with 10 configuration tabs (General, Codec & Resolution, Codec Fallback Order, Tools, Cookies, Lyrics, Cover Art, Metadata, Templates, Advanced); a Spotify tab appears only in the developer-only preview
- ✅ Cookie import (browser auto-detect, built-in login, manual import)
- ✅ Auto-update checker with in-app download and install (on a pre-release build, the Updates page also links to the latest stable release; a one-click in-app rollback is not built)
- ✅ System tray integration
- ✅ Animated cover art via MusicKit API with OS-level file hiding
- ✅ Configurable companion downloads (5 preset modes + Custom multi-select)
- ✅ Multi-select artist auto-select (download multiple content types from artist URLs)
- ✅ Metadata enrichment (codec/source/channel tags, Apple Music API, AcoustID, ReplayGain, song.link cross-platform links)
- ✅ Enhanced LRC with word-by-word synchronized lyrics (TTML → Enhanced LRC conversion)
- ✅ Lyrics embed + sidecar (LRC, SRT, TTML)
- ✅ WebVTT subtitle generation from lyrics sidecars (TTML, SRT, LRC)
- ✅ MusicBrainz video discovery with 3-tier identifier lookup (URL → ISRC → AcoustID recording ID; ISRC is the live tier, the others are latent) plus a guarded text-search fallback tier for identifier misses
- ✅ Queue persistence, crash recovery, and export/import
- ✅ Updates page with rendered release notes
- ✅ In-app help viewer with 20 topics and search
- ✅ i18n (i18next, OS language detection, translatable help pages); German and French are partly translated and not offered until they cover every screen
- ✅ Smart re-download detection — checks download history and Apple Music `lastModifiedDate` to detect album changes
- ✅ **Library Scan page** — point MeedyaDL at an existing on-disk music library, find every album it has previously downloaded (via `manifest.meedyadl` files), surface the artist/album/track-count/codec inventory in a sortable table. Foundation for re-download gap-fill (#717 follow-ups for the smart-retry diff + music-video gap-fill prompts)
- ✅ Per-track activity log separators with codec and auth info
- ✅ MediaInfo CLI integration for accurate Atmos/AC3 codec detection
- ✅ Engine registry (`engines.toml`) for per-platform tool priority and fallback
- ✅ Activity log memory optimization — 10K entry cap, virtualized rendering (`@tanstack/react-virtual`), RAF-batched event ingestion, backend `\r` segment coalescing (fixes 14+ GB WebView RAM usage)
- ✅ macOS in-app updater fix — corrected updater artifact filename in release workflow so `darwin-aarch64` platform is included in `latest.json`
- ✅ Clipboard detection queues directly — clicking "Download" on the clipboard toast adds to queue in one click (no more pre-filling the URL input)
- ✅ System notifications for clipboard detection — one prompt inside the app with its Download button, plus a system notification when MeedyaDL is not in front (follows the notification settings)
- ✅ Activity Log auto-scroll switch — replaces the Pause/Resume button with a visible switch that turns itself off when you scroll up
- ✅ Album context in progress bar — shows "Downloading: Artist — Album — Track" with early metadata fetch; activity log track separators include artist/album context
- ✅ Notification controls in Settings > General > Notifications — when system notifications appear, which messages, the delivery style (in-app only / system and in-app / system only), and a switch for each kind of event
- ✅ Download history — persistent history with search, status icons, codec badges (max 1000 entries)
- ✅ Companion lyrics fix — all 4 lyrics conversion formats (LRC, SRT, VTT, ASS) now generated for every companion tier, not just the primary download
- ✅ Persistent on-disk activity log ([#541](https://github.com/MWBMPartners/MeedyaDL/issues/541)) — every Activity Log event is mirrored to a daily-rotating `activity-YYYY-MM-DD.log` file via a buffered background writer (no hot-path disk I/O, no memory leak). Complete forensic record for bug hunting, unaffected by the 10K in-memory cap or the Verbose filter. **Export the full log** and **Open the logs folder** in the Activity Log's **More** menu; optional custom log path in Settings > Advanced > Diagnostics. 7-day retention.

### v2.x — Multi-Service Expansion

| Milestone | Version | Service | Engine | Issue | Status |
| --- | --- | --- | --- | --- | --- |
| — | v2.0.0 | Multi-service architecture | — | [#107](https://github.com/MWBMPartners/MeedyaDL/issues/107) | ✅ Groundwork done |
| — | v2.0.0 | Engine priority system | — | [#268](https://github.com/MWBMPartners/MeedyaDL/issues/268) | ✅ Groundwork done |
| M8 | v2.0.0 | BBC iPlayer | [get_iplayer](https://github.com/get-iplayer/get_iplayer) / yt-dlp | [#102](https://github.com/MWBMPartners/MeedyaDL/issues/102) | 🔲 Planned |
| M9 | v2.1.0 | Spotify | [votify](https://github.com/glomatico/votify) | [#101](https://github.com/MWBMPartners/MeedyaDL/issues/101) | 🚧 In development — hidden behind a developer-only preview flag, not available to regular users yet |
| M10 | v2.2.0 | YouTube | [yt-dlp](https://github.com/yt-dlp/yt-dlp) | [#104](https://github.com/MWBMPartners/MeedyaDL/issues/104) | 🔲 Planned |

Each milestone adds a new media service with its own CLI subprocess engine, URL parser, settings tab, and help documentation. Engine priority per platform is defined in `engines.toml`. See [Project Plan](Project_Plan.md) for full milestone details.

### v3.x — Advanced Features

- 🔮 **Smart Download** ([#110](https://github.com/MWBMPartners/MeedyaDL/issues/110)) — cross-platform quality optimisation (search all services for the same content, download the best quality)
- 🔮 **YouTube Music** ([#103](https://github.com/MWBMPartners/MeedyaDL/issues/103)) via [gytmdl](https://github.com/glomatico/gytmdl) for music-specific features beyond yt-dlp
- 🔮 **More languages** ([#111](https://github.com/MWBMPartners/MeedyaDL/issues/111)) — German and French are partly translated and not offered yet; this tracks finishing them and adding further languages
- 🔮 **Enhanced MusicKit Integration** ([#108](https://github.com/MWBMPartners/MeedyaDL/issues/108)) — server-side token generation to remove Apple Developer credential requirement
- ✅ **Stable rollback** ([#267](https://github.com/MWBMPartners/MeedyaDL/issues/267)) — on a pre-release build, the Updates page links to the latest stable release; you install it by hand

### Future

- ✅ **Feature availability notices** ([#106](https://github.com/MWBMPartners/MeedyaDL/issues/106), [#1069](https://github.com/MWBMPartners/MeedyaDL/issues/1069), [#1071](https://github.com/MWBMPartners/MeedyaDL/issues/1071)) — shipped: the app displays a notice when a feature has been temporarily paused by the developers, and declines new downloads for a paused service with an explanation (anything already downloading finishes normally).
- ✅ **Opt-in crash reporting** — shipped (Settings > Advanced). A separate relay for people without a GitHub account ([#44](https://github.com/MWBMPartners/MeedyaDL/issues/44)) is not planned
- 🔮 **Native SwiftUI UI for macOS** ([#109](https://github.com/MWBMPartners/MeedyaDL/issues/109)) — fully native frontend on Apple Silicon

---

## 📄 License

```text
MIT License

Copyright (c) 2024-2026 MeedyaSuite
```

This project is licensed under the **MIT License** — see the [LICENSE](LICENSE) file for full details.

The verbatim upstream copyright notices and licence text for the third-party engines and tools that MeedyaDL uses (GAMDL, FFmpeg, MP4Box, MediaInfo, mp4decrypt, N_m3u8DL-RE, Python, etc.) are reproduced in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md), which also carries MeedyaDL's written offer for the complete corresponding source code of the LGPL/GPL components it covers. The [ACKNOWLEDGEMENTS.md](ACKNOWLEDGEMENTS.md) file lists the full dependency inventory with versions and one-line purposes.

**The MeedyaDL name, logo, wordmark, and icons are not covered by this MIT licence.** They are copyright MeedyaSuite, all rights reserved, and may not be reused outside this project without written permission — see [assets/brand/LICENSE](assets/brand/LICENSE). Everything else in this repository — all of the application's own source code — is MIT as above.

---

## 🙏 Credits & Acknowledgements

| Project | Role |
| ------- | ---- |
| [**GAMDL**](https://github.com/glomatico/gamdl) | Apple Music download engine |
| [**votify**](https://github.com/glomatico/votify) | Spotify download engine (developer-only preview) |
| [**yt-dlp**](https://github.com/yt-dlp/yt-dlp) | YouTube / general-purpose download engine (planned) |
| [**get_iplayer**](https://github.com/get-iplayer/get_iplayer) | BBC iPlayer specialist engine (planned) |
| [**Tauri**](https://tauri.app/) | Lightweight, secure framework for building native apps with web tech |
| [**python-build-standalone**](https://github.com/astral-sh/python-build-standalone) | Portable, self-contained Python builds, downloaded on first run |
| [**MediaInfo**](https://mediaarea.net/en/MediaInfo) | Accurate codec detection for enrichment pipeline |
| [**React**](https://react.dev/) | Frontend UI library |
| [**Zustand**](https://github.com/pmndrs/zustand) | Lightweight state management |
| [**Tailwind CSS**](https://tailwindcss.com/) | Utility-first CSS framework |
| [**Lucide**](https://lucide.dev/) | Beautiful, consistent icon set |

---

## 📖 Additional Documentation

For the full implementation plan, project status, architecture decisions, and development phases, see the [Project Plan](Project_Plan.md).

For planned work on preserving captions, timing, metadata and track relationships, shared with the other MeedyaSuite apps, see the [media preservation requirements](docs/media-preservation-integration.md). These are development requirements, not claims of what MeedyaDL does today.

---

<p align="center">
  Made with ❤️ by MeedyaSuite
</p>
