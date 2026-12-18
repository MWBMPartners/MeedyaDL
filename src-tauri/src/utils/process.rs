// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Subprocess output parsing utilities.
// ======================================
//
// When GAMDL runs as a subprocess, it (and its internal yt-dlp dependency)
// writes progress and status information to stdout/stderr in various
// human-readable formats. This module parses those raw text lines into
// structured `GamdlOutputEvent` values that the React frontend can
// consume to render:
//   - A progress bar with percentage, speed, and ETA
//   - Track title/artist information
//   - Post-processing step names (Remuxing, Tagging, etc.)
//   - Error messages with classification (auth, network, codec, etc.)
//   - Download completion with the output file path
//
// The parsing is regex-based. Each regex is compiled **once** using
// `std::sync::LazyLock` (stabilised in Rust 1.80) and reused for every
// line, amortising the compilation cost across the application's lifetime.
//
// Data flow:
//   GAMDL subprocess stdout/stderr
//     -> `services::gamdl_service` reads each line
//     -> `parse_gamdl_output(line)` returns a `GamdlOutputEvent`
//     -> event is serialised as JSON and emitted to the frontend via
//        Tauri's event system (`window.emit("gamdl-output", event)`)
//     -> React `useEffect` listener updates the download queue UI
//
// Reference: https://docs.rs/regex/latest/regex/
// Reference: https://v2.tauri.app/develop/calling-rust/#events
// Reference: https://doc.rust-lang.org/std/sync/struct.LazyLock.html

use regex::Regex;
// `Serialize` is needed because `GamdlOutputEvent` is sent over Tauri's
// IPC as JSON. The `#[serde(tag = "type")]` attribute makes the JSON
// output an externally tagged enum: `{ "type": "download_progress", ... }`.
// Reference: https://serde.rs/enum-representations.html
use serde::Serialize;
// `LazyLock` is a thread-safe lazy initialisation primitive. The value
// is computed on first access and then cached for all subsequent accesses.
// Unlike `lazy_static!`, it is part of the standard library (since 1.80).
// Reference: https://doc.rust-lang.org/std/sync/struct.LazyLock.html
use std::sync::LazyLock;

// ============================================================
// Compiled regex patterns (initialised once via LazyLock, reused for
// every line of GAMDL output throughout the application's lifetime)
// ============================================================
//
// Each `static LazyLock<Regex>` compiles the regex on first access.
// Subsequent calls to `.captures()` or `.is_match()` use the compiled
// automaton directly, making per-line matching very fast.
//
// Reference: https://docs.rs/regex/latest/regex/struct.Regex.html

/// Matches yt-dlp-style download progress output.
///
/// Capture groups:
///   1. `percent`  -- e.g. "45.2"
///   2. `size`     -- e.g. "5.12MiB" (total or estimated with ~)
///   3. `speed`    -- e.g. "2.51MiB/s"
///   4. `eta`      -- e.g. "00:01"
///
/// Example input: `[download]  45.2% of ~  5.12MiB at  2.51MiB/s ETA 00:01`
///
/// The `~?` makes the tilde optional (yt-dlp uses `~` for estimated sizes).
/// `\S+` matches any non-whitespace sequence, which is flexible enough to
/// handle varying size/speed/time formats.
static PROGRESS_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[download\]\s+(\d+\.?\d*)%\s+of\s+~?\s*(\S+)\s+at\s+(\S+)\s+ETA\s+(\S+)")
        .expect("Invalid progress regex")
});

/// Matches yt-dlp-style download completion output (100% reached).
///
/// Capture groups:
///   1. `size`     -- e.g. "5.12MiB" (final size)
///   2. `duration` -- e.g. "00:02" (total download time)
///
/// Example input: `[download] 100% of 5.12MiB in 00:02`
///
/// This is a separate pattern from `PROGRESS_REGEX` because the 100%
/// completion line uses "in" instead of "at ... ETA ..." syntax.
static PROGRESS_COMPLETE_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[download\]\s+100%\s+of\s+(\S+)\s+in\s+(\S+)")
        .expect("Invalid progress complete regex")
});

/// Matches GAMDL track information lines.
///
/// Capture groups:
///   1. `type`  -- either "song" or "track N of M" (e.g. "track 3 of 12")
///   2. `info`  -- the rest of the line (title, possibly "Title by Artist")
///
/// Example inputs:
///   - `Getting song: Song Title by Artist Name`
///   - `Getting track 3 of 12: Song Title`
///
/// The alternation `(song|track\s+\d+\s+of\s+\d+)` handles both
/// single-track and album-track formats that GAMDL outputs.
static TRACK_INFO_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Getting\s+(song|track\s+\d+\s+of\s+\d+):\s+(.+)")
        .expect("Invalid track info regex")
});

/// Matches GAMDL 2.9.x track information lines.
///
/// Capture groups:
///   1. `current` -- current track number (e.g. "1")
///   2. `total`   -- total track count (e.g. "15")
///   3. `title`   -- track title in quotes (e.g. "F1")
///
/// Example input: `[Track 1/15] Downloading "F1"`
///
/// GAMDL 2.9.x changed its output format from "Getting track N of M: Title"
/// to "[Track N/M] Downloading "Title"". This regex handles that format.
/// The `(?i)` flag handles case variations. The title quotes are optional
/// to handle edge cases.
///
/// GAMDL v3.0 began wrapping the bracket in padded structlog context:
/// `[Track   1/15 ]` — `action=f"Track {index:>3}/{total:<3}"` pads both
/// sides to width 3, so a trailing space can appear between the total
/// and the closing `]`. The `\s*` tolerances around the slash and
/// before the close bracket handle that (and any future upstream
/// spacing change) without breaking the numeric-only total contract.
///
/// GAMDL v3.7.1 (upstream commit `1d00e74`+) introduced a `-` placeholder
/// for the total when `download_item.media.total` is `None` (per
/// `gamdl/cli/cli.py:240` — `media_total = download_item.media.total or
/// "-"`). This fires on single-track URLs and any media-fetch path that
/// hasn't enumerated the total upfront. The regex now accepts `\d+` OR
/// a literal `-` in the total slot; the v2-event parser maps `-` to
/// `None` so downstream code (progress bar, queue label) can degrade
/// gracefully rather than the line being silently ignored.
static TRACK_INFO_V2_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\[Track\s+(\d+)\s*/\s*(\d+|-)\s*\]\s+Downloading\s+"?([^"]+)"?"#)
        .expect("Invalid track info v2 regex")
});

/// A GAMDL 4.x per-item result line.
///
/// Printed by `RipProgress.finish` (`gamdl/cli/progress.py` on the 4.0
/// branch) once per item, whether or not progress bars are on:
///
/// ```text
/// ✓ Song Title: downloaded → /Music/Artist/Album/01 Song Title.m4a
/// ✓ Song Title: overwritten → /Music/…
/// ✓ Song Title: media saved (finalization incomplete) → /Music/…
/// ↷ Song Title: skipped → /Music/…
/// ```
///
/// A skip reported by the downloader carries a path and no reason; a skip
/// caused by an error carries a reason in brackets and no path, and so
/// does not match (it is read as information further down; the run then
/// produces no new file for that item, which the queue already reports).
///
/// Capture groups: 1 the title, 2 the outcome, 3 the path. The title is
/// matched lazily so a title containing ": " still leaves the outcome
/// word to group 2.
static V4_RESULT_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:✓|↷)\s+(.+?):\s+(downloaded|overwritten|skipped|media saved \(finalization incomplete\))(?:\s+\(.*?\))?\s+→\s+(.+)$",
    )
    .expect("Invalid GAMDL 4 result regex")
});

/// Classifies a line printed by GAMDL 4.x, or returns `None` when the
/// line is not one of 4.x's shapes (every 3.x line returns `None`).
///
/// 4.x prints a small, fixed set of human-readable lines instead of log
/// records (`gamdl/cli/output.py`, `progress.py` and
/// `commands/runner.py` in GAMDL 4.0.0):
///
/// - `✓ / ↷ title: outcome → path` — one per item; becomes `Complete`
///   with the path, including for a file skipped because it is already
///   there (the file the person asked for is on disk at that path, which
///   is what everything after the download needs to know);
/// - `✗ label: message` — an error, either in the end-of-run error list
///   or a command-line problem; becomes `Error`;
/// - `✓ Authenticated`, `! …` notices, `Errors (N):` and the
///   `Finished: …` summary — information, so `Unknown` (shown, nothing
///   else; see the comment in the body for why not `ProcessingStep`);
/// - `No supported media found at this URL.` — an error (4.x exits 1).
pub fn parse_gamdl_v4_line(trimmed: &str) -> Option<GamdlOutputEvent> {
    if let Some(captures) = V4_RESULT_REGEX.captures(trimmed) {
        let path = captures
            .get(3)
            .map(|m| m.as_str().trim().to_string())
            .unwrap_or_default();
        return Some(GamdlOutputEvent::Complete { path });
    }
    // The second line 4.0 prints after a command-line mistake is a hint,
    // not the error. Treating it as one would make it the message the
    // queue shows, in place of the real cause printed just before it.
    if trimmed == "✗ Run 'gamdl rip --help' to see available options." {
        return Some(GamdlOutputEvent::Unknown {
            raw: trimmed.to_string(),
        });
    }
    if let Some(rest) = trimmed.strip_prefix('✗') {
        return Some(GamdlOutputEvent::Error {
            message: rest.trim().to_string(),
        });
    }
    // Information only, returned as `Unknown` so it is shown in the log
    // and changes nothing else. NOT `ProcessingStep`: that event moves the
    // item into its "post-processing" state and switches the stall
    // watchdog off for the rest of the run, and `✓ Authenticated` is the
    // first thing 4.x prints — so a stalled 4.x download would never have
    // been stopped (found in review round 2, 2 Nov 2026).
    if trimmed.starts_with('✓')
        || trimmed.starts_with('↷')
        || trimmed.starts_with("! ")
        || trimmed.starts_with("Finished: ")
        || (trimmed.starts_with("Errors (") && trimmed.ends_with("):"))
    {
        return Some(GamdlOutputEvent::Unknown {
            raw: trimmed.to_string(),
        });
    }
    if trimmed == "No supported media found at this URL." {
        return Some(GamdlOutputEvent::Error {
            message: trimmed.to_string(),
        });
    }
    None
}

/// GAMDL 4.x's end-of-run summary (`cli/commands/runner.py`):
/// `Finished: 12 downloaded, 0 overwritten, 1 skipped, 2 failed, 0
/// finalization failures (15 discovered)`. Groups: downloaded,
/// overwritten, skipped, failed, finalization failures.
static V4_SUMMARY_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^Finished: (\d+) downloaded, (\d+) overwritten, (\d+) skipped, (\d+) failed, (\d+) finalization failures? \(\d+ discovered\)$",
    )
    .expect("Invalid GAMDL 4 summary regex")
});

/// GAMDL 4.x's fixed per-item error messages (`cli/errors.py`,
/// `short_error`), longest-lived first. 4.x prints each failure as
/// `✗ <title>: <one of these>`, so the title comes first and is free
/// text; these are what the message part can be.
const GAMDL_V4_FIXED_ERRORS: &[&str] = &[
    "Interactive selection required",
    "Media is not streamable",
    "Media is unavailable in this storefront",
    "No music-video HLS stream available",
    "No music-video HLS rendition matches",
    "Video rendition has no separate audio HLS track",
    "Library song has no playable catalog equivalent",
    "Requested codec or stream unavailable",
    "Unsupported or unavailable media",
    "Authentication failed",
    "Apple Music rate limit reached",
    "Unable to acquire decryption key",
    // Added or reworded in the released 4.0.0 (`cli/errors.py`).
    "Unable to acquire or process decryption key",
    "Supply either a CDM or a device path",
    "PlayReady requires a device path or CDM",
    "Required DRM backend or default device is not available",
    "PlayReady backend not installed",
    "Widevine backend not installed",
    "DRM backend configuration failed",
    "No usable DRM initialization data for selected backend",
    "DRM initialization metadata invalid",
    "Apple Music or wrapper request failed",
    "Unexpected Apple Music or wrapper API response",
    "Only completed HLS media playlists are supported",
    "Selected HLS playlist contains no media segments",
    "AES-128 HLS transport decryption is not supported",
    "HLS discontinuities are not supported",
    "HLS gap segments are not supported",
    "Invalid HLS manifest",
    "Media metadata could not be resolved",
    "Network request failed",
    "Media saved, but couldn't",
    "Output already exists",
    "Unexpected download error",
    // The wrapper's own messages (`api/wrapper.py` in 4.0.2 and 4.1.1). The
    // command line hides them while tracebacks are off, but they are named
    // here so the song title is cut off correctly if they are ever shown.
    "Unsupported Wrapper v2",
    "Unsupported wrapper API version",
    "Invalid Wrapper v2 /info response",
    "Wrapper v2 does not support",
    "Wrapper requires a two-factor",
    "Wrapper two-factor authentication failed",
    "Wrapper login failed",
    "Wrapper returned an incompatible",
];

// ============================================================
// GAMDL 5.x messages, known in advance (preparation plan step 1.4).
//
// GAMDL 5 is refused, so nothing below is reached by the app: every use is
// behind a check that the installed GAMDL is a 5.x. The wording was read
// from the released GAMDL 5.0 (tag `v5.0`, 18 Dec 2026; it was first read
// from the preview branch at commit 6b6514d, and the Store refusal wording
// changed between the two), so it is all kept here. These lists are
// separate from the 4.x ones on purpose: adding to those could change how
// a 4.x line is read.
// ============================================================

/// The fixed messages that are new or reworded in 5.x: the three renamed
/// ones (`cli/errors.py`) and the account messages printed word for word
/// (`api/apple_music/app/client.py` and `state.py`). A message that carries
/// a number or other detail is given up to where that starts.
const GAMDL_V5_FIXED_ERRORS: &[&str] = &[
    "Authentication failed (check your Apple Music sign-in)",
    "Apple Music request failed",
    "Unexpected Apple Music API response",
    "Apple Account sign-in is required.",
    "An Apple Account email and password are required.",
    "Apple requested a verification code.",
    "An Apple verification code is required.",
    "Another process is using this Apple Account device.",
    "Could not access the Apple Account file.",
    "Could not read the saved Apple Account state.",
    "Invalid Apple Account file size.",
    "The legacy Apple Account device is missing its identity.",
    "Could not save the Apple Account file.",
    "The bundled Apple Account client is unavailable.",
    "An Android Music Store session is required.",
    "Could not read the saved Store session.",
    "The saved Store session is missing its device information.",
    "Store returned HTTP",
    "Store returned an invalid document.",
    "Store returned an unexpected document.",
    "Store reported a missing FairPlay token",
    // `store_document` in `app/client.py` at v5.0 builds
    // "Store <operation> request declined (...)" or "... request failed
    // (...)" for these four operations.
    "Store music token request declined (",
    "Store music token request failed (",
    "Store license request declined (",
    "Store license request failed (",
    "Store playback lease request declined (",
    "Store playback lease request failed (",
    "Store playback metadata request declined (",
    "Store playback metadata request failed (",
    "Store did not issue a music token.",
    "Store returned an invalid music token.",
    "Apple Store authentication was rejected.",
    "Apple Account device request failed",
    "The Apple Store client is closed.",
    "Store playback did not include the requested song.",
    "Store did not grant a valid playback lease duration.",
    // `app/playback.py`, `app/drm.py` and `media/stream.py` at v5.0.
    "The saved Store profile is missing.",
    "Store identity does not match the saved login.",
    "Invalid Store hardware binding.",
    "Invalid Store account identifier.",
    "Unexpected Store machine header.",
    "Could not read the Store playback identity.",
    "Could not create a Store playback proof.",
    "Unexpected Store playback packet.",
    "Could not retrieve the FairPlay certificate.",
    "Invalid FairPlay certificate response.",
    "Store did not return a valid FairPlay license.",
    "Could not process the FairPlay license.",
    "FairPlay key rotation is not supported",
];

/// 5.x messages that mean the person has to sign in (again) with their
/// Apple Account: `app/client.py`, and `Authentication failed` from
/// `cli/errors.py`.
const GAMDL_V5_SIGN_IN_NEEDED: &[&str] = &[
    "Apple Account sign-in is required.",
    "An Apple Account email and password are required.",
    "Apple requested a verification code.",
    "An Apple verification code is required.",
    "Authentication failed (check your Apple Music sign-in)",
    "Apple Store authentication was rejected.",
];

/// What 5.x asks for at a prompt when it has no usable saved sign-in
/// (`cli/session.py`). MeedyaDL runs it with no keyboard, so
/// `cli/prompts.py` answers "<label> requires an interactive terminal".
const GAMDL_V5_SIGN_IN_PROMPTS: &[&str] = &[
    "Apple Account email:",
    "Password:",
    "Two-factor authentication code:",
];

/// The sentence 5.0 adds to a Store refusal when Apple says the account has
/// reached its limit of devices (`store_document` in `app/client.py`).
const GAMDL_V5_OFFLINE_DEVICE_LIMIT: &str = "Apple reported an offline device limit.";

/// How 5.x ends the message when something needs an answer at the keyboard
/// and MeedyaDL has none to give (`require_terminal` in `cli/prompts.py`).
const GAMDL_V5_NEEDS_TERMINAL: &str = " requires an interactive terminal";

/// 5.0's lyrics-only run (`cli/commands/runner.py`): a song Apple has no
/// lyrics for, and media that is not a song.
const GAMDL_V5_LYRICS_NOT_OFFERED: &[&str] =
    &["Requested lyrics unavailable", "Lyrics require a song"];

/// Another GAMDL run holds the account file (`app/state.py`).
const GAMDL_V5_ACCOUNT_BUSY: &str = "Another process is using this Apple Account device.";

/// Messages about the account file itself (`app/state.py`, and the two
/// about the saved session in `app/client.py`).
const GAMDL_V5_ACCOUNT_FILE: &[&str] = &[
    "Could not access the Apple Account file.",
    "Could not read the saved Apple Account state.",
    "Invalid Apple Account file size.",
    "The legacy Apple Account device is missing its identity.",
    "Could not save the Apple Account file.",
    "Could not read the saved Store session.",
    "The saved Store session is missing its device information.",
];

/// [`gamdl_v4_error_core`] for a 5.x message: the new and reworded fixed
/// messages are looked for first, then everything 4.x already knew.
#[must_use]
pub fn gamdl_v5_error_core(message: &str) -> &str {
    for fixed in GAMDL_V5_FIXED_ERRORS {
        if let Some(i) = message.rfind(&format!(": {fixed}")) {
            return &message[i + 2..];
        }
    }
    gamdl_v4_error_core(message)
}

/// Sorts a 5.x failure that is about the Apple Account sign-in. `core` is
/// the message after [`gamdl_v5_error_core`]. `None` for anything else, so
/// the ordinary sorting applies.
///
/// Call it only when the installed GAMDL is a 5.x: some of these words
/// mean something else on 4.x.
#[must_use]
pub fn classify_gamdl_v5_session_failure(message: &str, core: &str) -> Option<&'static str> {
    let trimmed = message.trim_end();
    if message.contains(GAMDL_V5_OFFLINE_DEVICE_LIMIT) {
        Some("apple_account_device_limit")
    } else if core.starts_with(GAMDL_V5_ACCOUNT_BUSY) {
        Some("apple_account_busy")
    } else if GAMDL_V5_ACCOUNT_FILE.iter().any(|m| core.starts_with(m)) {
        Some("apple_account_file_problem")
    } else if GAMDL_V5_SIGN_IN_NEEDED.iter().any(|m| core.starts_with(m))
        || GAMDL_V5_SIGN_IN_PROMPTS
            .iter()
            .any(|p| trimmed.ends_with(&format!("{p} requires an interactive terminal")))
    {
        Some("apple_account_sign_in_needed")
    } else if trimmed.ends_with(GAMDL_V5_NEEDS_TERMINAL) {
        // Any other question (choosing a stream, for one): MeedyaDL cannot
        // answer it, and it is not a sign-in problem.
        Some("gamdl_needs_an_answer")
    } else {
        None
    }
}

/// Whether a GAMDL 5 output line says a lyrics-only run found nothing to
/// fetch for a song ("Requested lyrics unavailable") or was pointed at
/// something that is not a song ("Lyrics require a song"). Both mean "not
/// offered", not a failure. Call it only for a 5.x lyrics-only run.
#[must_use]
pub fn is_gamdl_v5_lyrics_not_offered_line(line: &str) -> bool {
    GAMDL_V5_LYRICS_NOT_OFFERED.iter().any(|m| line.contains(m))
}

/// The 4.x errors that mean "this item is not offered in the formats
/// asked for" — the case 3.x reported as a warning and moved past.
const GAMDL_V4_FORMAT_UNAVAILABLE: &[&str] = &[
    "Requested codec or stream unavailable",
    "No music-video HLS stream available",
    "No music-video HLS rendition matches",
    "Video rendition has no separate audio HLS track",
];

/// GAMDL 4.x messages that mean "the way of unlocking tracks is not set up"
/// (`cli/errors.py` in 4.0.0, `DrmConfigurationError`).
/// They fail the whole run the same way whatever format is asked for.
const GAMDL_V4_DRM_SETUP_ERRORS: &[&str] = &[
    "Supply either a CDM or a device path",
    "PlayReady requires a device path or CDM",
    "Required DRM backend or default device is not available",
    "PlayReady backend not installed",
    "Widevine backend not installed",
    "DRM backend configuration failed",
    // Deliberately NOT here: "No usable DRM initialization data for
    // selected backend" and "DRM initialization metadata invalid". Those
    // come from `DrmMetadataError`, raised for one stream's unlocking data;
    // another format's stream may be fine, so they stay codec problems and
    // the format fallback still runs (review round 2, 12 Nov 2026).
];

/// Is this GAMDL 4.x error (already stripped by [`gamdl_v4_error_core`]) a
/// problem with how unlocking is set up, rather than with the format asked
/// for?
///
/// `classify_error` reads the word "drm" as a codec problem, which sends the
/// queue through every format in the fallback chain — each run failing at
/// the same set-up step (found in review, 12 Nov 2026).
#[must_use]
pub fn is_gamdl_v4_drm_setup_error(core: &str) -> bool {
    GAMDL_V4_DRM_SETUP_ERRORS
        .iter()
        .any(|m| core.starts_with(m))
}

/// The fixed part of a GAMDL 4.x error, without the song title in front
/// of it, or the whole message when it is not one of 4.x's shapes.
///
/// 4.x puts the title first (`Song Name: Network request failed`), so
/// sorting the error into a kind by its words would also read the
/// title's — a song called "Login" would look like a sign-in problem.
/// Use this for sorting; keep the whole message for display.
#[must_use]
pub fn gamdl_v4_error_core(message: &str) -> &str {
    for fixed in GAMDL_V4_FIXED_ERRORS {
        let needle = format!(": {fixed}");
        if let Some(i) = message.rfind(&needle) {
            return &message[i + 2..];
        }
    }
    // 4.x's catch-all for any of its own errors not named above: the
    // error's type name with "Error" turned into " failed" —
    // `ApiResponse failed`, `Drm failed`, `StreamManifest failed`
    // (`short_error`'s last GamdlError case). One word, letters only, so
    // the last ": " before it is where the title ends (review round 6).
    if let Some(i) = message.rfind(": ") {
        let tail = &message[i + 2..];
        // Released 4.0.0 adds the error's type in brackets after an
        // unexpected error (`ApiResponse failed (GamdlApiResponseError)`).
        let bare = match tail.rsplit_once(" (") {
            Some((head, rest))
                if rest.ends_with(')')
                    && rest[..rest.len() - 1]
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric()) =>
            {
                head
            }
            _ => tail,
        };
        if let Some(word) = bare.strip_suffix(" failed") {
            if !word.is_empty() && word.chars().all(|c| c.is_ascii_alphabetic()) {
                return tail;
            }
        }
    }
    message
}

/// Did a GAMDL 4.x run that exited with a failure code actually save
/// what was available, failing only items not offered in the formats
/// asked for?
///
/// 3.x reports such an item as a warning and exits 0; 4.x counts it as a
/// failure and exits 1. Read naively, a 4.x album with one track missing
/// a format would be a failed download (and an extra-format run that
/// saved every other track would be thrown away). This reads 4.x's own
/// end-of-run summary and its error list: `true` only when something was
/// saved, nothing failed after saving, and every listed failure is
/// "format not available". Anything else stays a failure.
#[must_use]
pub fn gamdl_v4_run_was_partial_success<'a>(lines: impl IntoIterator<Item = &'a str>) -> bool {
    let mut summary: Option<[u64; 5]> = None;
    let mut errors: Vec<&str> = Vec::new();
    for raw in lines {
        let line = raw.trim();
        if let Some(c) = V4_SUMMARY_REGEX.captures(line) {
            let n = |i: usize| c.get(i).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
            summary = Some([n(1), n(2), n(3), n(4), n(5)]);
        } else if let Some(rest) = line.strip_prefix('✗') {
            let rest = rest.trim();
            if !rest.starts_with("Run 'gamdl rip --help'") {
                errors.push(rest);
            }
        }
    }
    let Some([downloaded, overwritten, skipped, failed, finalization]) = summary else {
        return false;
    };
    downloaded + overwritten + skipped > 0
        && failed > 0
        && finalization == 0
        && !errors.is_empty()
        && errors.iter().all(|e| {
            let core = gamdl_v4_error_core(e);
            GAMDL_V4_FORMAT_UNAVAILABLE
                .iter()
                .any(|fixed| core.starts_with(fixed))
        })
}

/// Whether a GAMDL output line says one song is not offered in the format
/// asked for. GAMDL 3.x: `Skipping "<title>": Requested format is not
/// available` ([`is_codec_skip_line`]). GAMDL 4.x (with `--no-progress`,
/// printed once per song in the end-of-run error list):
/// `  ✗ <title>: Requested codec or stream unavailable`, or one of the other
/// "not offered" messages in `GAMDL_V4_FORMAT_UNAVAILABLE`.
#[must_use]
pub fn is_format_not_offered_line(line: &str) -> bool {
    let trimmed = line.trim();
    if let Some(rest) = trimmed.strip_prefix('✗') {
        let core = gamdl_v4_error_core(rest.trim());
        return GAMDL_V4_FORMAT_UNAVAILABLE
            .iter()
            .any(|fixed| core.starts_with(fixed));
    }
    is_codec_skip_line(trimmed)
}

/// Matches GAMDL "Saved to" completion lines.
///
/// Capture groups:
///   1. `path` -- the output file path (e.g. "/path/to/output/file.m4a")
///
/// Example input: `Saved to: /path/to/output/file.m4a`
///
/// The `(?i)` flag makes the match case-insensitive ("Saved", "saved",
/// "SAVED" all match). The `:?` makes the colon optional to handle
/// minor formatting variations across GAMDL versions.
static SAVED_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)saved\s+to:?\s+(.+)").expect("Invalid saved regex"));

/// Matches lines containing explicit error indicators at the start.
///
/// Capture groups:
///   1. `message` -- the error message text after the prefix
///
/// Example inputs:
///   - `ERROR: Unable to download webpage`
///   - `Error: cookies file not found`
///   - `error: network timeout`
///   - `[ERROR    12:34:56] Error processing "https://...": 404 Not Found`
///     (GAMDL >= v3.0 structlog format — see `cli/utils.py`
///     `custom_structlog_formatter`)
///   - `[ERROR    23:02:03] [Track   1/14 ] Error downloading "Lavender Haze"`
///     (GAMDL >= v3.0 with per-track/URL bracketed infix — observed
///     in real v3.0 captures, see #521)
///
/// The `(?i)` flag makes the match case-insensitive. The `:?` makes the
/// trailing colon optional.
///
/// The optional `\[[A-Z]+\s+[\d:]+\]\s*` prefix accepts GAMDL v3.0's
/// structlog timestamp banner so we still catch real errors even when
/// they arrive wrapped as `[ERROR    HH:MM:SS] Error ...`. Without this,
/// the `^` anchor rejected the whole line, silently downgrading every
/// GAMDL error to Priority 7 keyword matching (which does not include
/// the word "error" on its own) and in the worst case to `Unknown`.
///
/// The optional `(?:\[[^\]]+\]\s*)*` allows zero or more bracketed
/// infixes between the structlog banner and the error keyword — real
/// v3.0 emits context prefixes like `[Track   1/14 ]` and `[URL   1/1 ]`
/// after the banner (#521 capture data, 2026-04-23).
static ERROR_PREFIX_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:\[[A-Z]+\s+[\d:]+\]\s*)?(?:\[[^\]]+\]\s*)*(?:ERROR|error|Error):?\s+(.+)")
        .expect("Invalid error regex")
});

/// Matches Python exception lines that appear as the final line of a traceback.
///
/// Python tracebacks end with a line like:
///   `TypeError: 'NoneType' object has no attribute 'foo'`
///   `ValueError: invalid literal for int() with base 10: 'abc'`
///   `KeyError: 'missing_key'`
///   `requests.exceptions.HTTPError: 403 Client Error`
///   `httpx.ConnectTimeout: Connection timed out`
///   `httpx.ReadTimeout: timed out`
///
/// The pattern matches lines that start with an optional dotted module path
/// followed by a CamelCase word ending in "Error", "Exception", or
/// "Timeout", then an optional colon with message. The `^` anchor prevents
/// false positives from mid-line occurrences.
///
/// `Timeout` was added alongside `Error`/`Exception` so httpx's typed
/// timeout hierarchy (`ConnectTimeout`, `ReadTimeout`, `WriteTimeout`,
/// `PoolTimeout`) is still captured. Without it these lines fell through
/// to `GamdlOutputEvent::Unknown` — a silent regression for every
/// network timeout raised by GAMDL's HTTP stack.
static PYTHON_EXCEPTION_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:[a-zA-Z_][a-zA-Z0-9_.]*\.)?[A-Z][a-zA-Z]*(?:Error|Exception|Timeout)(?::\s*.*)?$",
    )
    .expect("Invalid Python exception regex")
});

/// Matches ANSI escape sequences (color codes, cursor movement, etc.).
///
/// GAMDL and its Python dependencies (e.g., yt-dlp) may output ANSI
/// colour codes like `\x1b[32m` (green text) or `\x1b[0m` (reset).
/// These codes are intended for terminal rendering but display as raw
/// escape characters in the Activity Log's HTML-based view.
///
/// Pattern matches:
///   - `\x1b[32m`   -- SGR color (green)
///   - `\x1b[0m`    -- SGR reset
///   - `\x1b[2K`    -- erase entire line
///   - `\x1b[?25l`  -- hide cursor
///
/// Reference: <https://en.wikipedia.org/wiki/ANSI_escape_code>
static ANSI_ESCAPE_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1b\[[0-9;]*[a-zA-Z]|\x1b\].*?\x07").expect("Invalid ANSI escape regex")
});

// ---------------------------------------------------------------
// `humanise_codec_skip_line` regexes (#994).
//
// These were previously compiled fresh on every call via
// `regex::Regex::new(...)` inside the function body, each guarded by
// a defensive `match ... Err(_) => return ...` fallback. Hoisted to
// module-level `LazyLock` statics to match the compile-once
// convention used by every other regex in this module — this is a
// hot path (runs once per activity-log line during companion /
// fallback downloads), so per-call compilation was needless
// per-line CPU overhead. The `Err(_)` fallback arms are dropped
// because a `LazyLock::new` with `.expect(...)` fails fast at first
// access (effectively "at compile time" for a hard-coded pattern)
// rather than needing a runtime fallback.
// ---------------------------------------------------------------

/// Strips `(media ID: <digits>)` — the parens and any internal
/// whitespace. Tolerates variations in spacing.
static MEDIA_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s*\(media ID:\s*\d+\)").expect("Invalid media ID regex"));

/// #832: strips GAMDL 3.x's verbose `(Unavailable requested format
/// candidates: ...)` parenthetical. See `humanise_codec_skip_line`
/// for the full rationale on the greedy `.*\)$` match.
static UNAVAILABLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\s*\(Unavailable requested format candidates:.*\)$")
        .expect("Invalid unavailable-candidates regex")
});

/// Matches the Python-repr codec list block, e.g.
/// `[<SongCodec.AC3: 'ac3'>, <SongCodec.ATMOS: 'atmos'>]`.
static CODEC_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[\s*(?:<SongCodec\.[A-Z_0-9]+:\s*'([a-z0-9_-]+)'>\s*,?\s*)+\]")
        .expect("Invalid codec list regex")
});

/// Matches a single `<SongCodec.NAME: 'id'>` entry inside a matched
/// codec-list block (used to walk all entries via `captures_iter`).
static INNER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"<SongCodec\.[A-Z_0-9]+:\s*'([a-z0-9_-]+)'>").expect("Invalid inner codec regex")
});

/// GAMDL 3.x multi-codec line shape (companion mode "all formats
/// failed") — matches the lowercase comma-separated codec list
/// immediately preceding the literal `not available` tail.
static LC_LIST_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"([a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?:,\s*[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)+)\s+not available")
        .expect("Invalid lowercase codec list regex")
});

/// Strips ANSI escape sequences from a string.
///
/// Used to clean subprocess output before emitting it to the Activity Log
/// frontend, where HTML rendering cannot interpret terminal colour codes.
pub fn strip_ansi_codes(input: &str) -> String {
    ANSI_ESCAPE_REGEX.replace_all(input, "").to_string()
}

/// Returns `true` when `line` is part of a Python traceback that the
/// activity-log feed should hide in non-verbose mode (#660).
///
/// This is the cheap (string-ops-only) twin of the [`parse_gamdl_output`]
/// Priority 3c branch: it lets the stdout/stderr readers gate the
/// per-line `activity-log` Tauri event without paying the full parser
/// cost twice. The on-disk activity-log writer still records the line
/// regardless of verbose mode, so the forensic record stays complete.
///
/// Detected forms:
///   - the bare `Traceback (most recent call last):` header,
///   - a `File "<path>", line N, in <fn>` stack-frame line,
///   - a caret highlight line (`^^^^^^^^^^`).
///
/// The actual exception summary line (`TypeError: ...`) is *not* matched
/// here — that one is meaningful and must remain visible.
pub fn is_python_traceback_noise(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed == "Traceback (most recent call last):" {
        return true;
    }
    if trimmed.starts_with("File \"") && trimmed.contains("\", line ") && trimmed.contains(", in ")
    {
        return true;
    }
    trimmed.chars().all(|c| c == '^')
}

/// Reports whether `line` is a recurring ffprobe demuxing-error noise
/// line that should be suppressed from the user-facing activity log
/// when verbose mode is off (#847).
///
/// During enrichment, MeedyaDL runs ffprobe several times per track
/// (codec detection, ReplayGain, mediainfo, …). Each invocation against
/// a freshly-written M4A occasionally trips an
/// "Invalid data found when processing input" warning that ffmpeg's
/// stderr emits for the partial-moov-atom case at byte 0. Downloads
/// complete fine; ffprobe falls through to a valid result on retry.
/// But the noise produces ~20 entries per album in the activity log —
/// reported in #847 as the most-aggravating recurring log noise.
///
/// Modelled exactly on [`is_python_traceback_noise`] (#660): the
/// on-disk activity-log writer still records the line regardless so
/// the forensic record stays complete; this helper just gates the
/// per-line `activity-log` Tauri event when verbose is off.
///
/// The match is intentionally tight on the recognisable prefix —
/// `[in#0/<demuxer-list> @ 0x…] Error during demuxing: ` — to avoid
/// suppressing genuine ffmpeg errors that happen to share the
/// "demuxing" / "invalid data" wording. The hex pointer in the
/// bracket varies per invocation so we match by structure
/// (`[in#0/…@ 0x…]` substring) rather than literal.
#[must_use]
pub fn is_ffprobe_demux_noise(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    // Required prefix shape — `[in#<digit>/<demuxer-list> @ 0x<hex>]`.
    // `in#0/mov,mp4,m4a,3gp,3g2,mj2` is the typical demuxer-list ffmpeg
    // selects for Apple-Music-shipped M4A files, but we keep this
    // generic so future demuxer-list shifts don't slip past the gate.
    let Some(after_in_marker) = trimmed.strip_prefix("[in#") else {
        return false;
    };
    let Some(after_at_sign) = after_in_marker.split_once(" @ 0x").map(|(_, r)| r) else {
        return false;
    };
    let Some(after_close_bracket) = after_at_sign.split_once("] ").map(|(_, r)| r) else {
        return false;
    };
    // Required tail — both substrings present (order-flexible). Apple's
    // ffmpeg has been stable on this exact wording since 5.x; if it
    // changes upstream this gate fails open and noise resumes — which
    // is the safe default vs accidentally suppressing genuine errors.
    after_close_bracket.starts_with("Error during demuxing: ")
        && after_close_bracket.contains("Invalid data found when processing input")
}

/// Reports whether `line` matches the Python exception summary pattern
/// (e.g. `TypeError: …`, `httpx.ConnectError: Connection refused`).
///
/// Wraps [`PYTHON_EXCEPTION_REGEX`] for callers outside this module — the
/// traceback diagnostic capture (#758) needs to recognise the closing
/// line of a traceback group so it can package the header + frames + tail
/// into a single forensic record.
#[must_use]
pub fn is_python_exception_summary(line: &str) -> bool {
    let trimmed = line.trim();
    PYTHON_EXCEPTION_REGEX.is_match(trimmed)
}

// ============================================================
// Event types emitted to the frontend
// ============================================================
//
// These events cross the Rust -> TypeScript boundary via Tauri's event
// system. The `Serialize` derive generates JSON like:
//   { "type": "download_progress", "percent": 45.2, "speed": "2.51MiB/s", "eta": "00:01" }
//
// The `#[serde(tag = "type")]` attribute uses "internally tagged" enum
// representation: the discriminant becomes a `"type"` field in the JSON
// object, and the variant fields are flattened into the same object.
// The `rename_all = "snake_case"` converts PascalCase variant names to
// snake_case (e.g., `DownloadProgress` -> `"download_progress"`).
//
// Reference: https://serde.rs/enum-representations.html#internally-tagged

/// A structured event parsed from a single line of GAMDL's stdout/stderr
/// output. The frontend listens for these events (via `listen("gamdl-output")`)
/// to update the download progress UI in real time.
///
/// Each variant corresponds to a different kind of output line. The parser
/// ([`parse_gamdl_output`]) tries patterns in priority order and returns
/// the first match, or `Unknown` if no pattern matches.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GamdlOutputEvent {
    /// Information about the track currently being processed
    TrackInfo {
        /// Track title (or the full info string if title/artist can't be separated)
        title: String,
        /// Artist name (empty string if not parsed)
        artist: String,
        /// Album name (empty string if not parsed - album info often comes separately)
        album: String,
        /// Current track number (1-based), if available from "[Track N/M]" format
        #[serde(skip_serializing_if = "Option::is_none")]
        track_number: Option<u32>,
        /// Total track count, if available from "[Track N/M]" format
        #[serde(skip_serializing_if = "Option::is_none")]
        track_total: Option<u32>,
    },

    /// Download progress update from yt-dlp's output
    DownloadProgress {
        /// Progress percentage (0.0 to 100.0)
        percent: f64,
        /// Current download speed (e.g., "2.51MiB/s")
        speed: String,
        /// Estimated time remaining (e.g., "00:01")
        eta: String,
    },

    /// A post-download processing step (remuxing, tagging, etc.)
    ProcessingStep {
        /// Description of the current step (e.g., "Remuxing to M4A")
        step: String,
    },

    /// An error occurred during the download
    Error {
        /// Error message from GAMDL or its subprocesses
        message: String,
    },

    /// Download completed successfully for a track/file
    Complete {
        /// Path to the output file (if available)
        path: String,
    },

    /// Unrecognized output line (included for debugging/logging in the UI)
    Unknown {
        /// The raw output line that couldn't be categorized
        raw: String,
    },

    /// A line that is part of a Python traceback emitted by GAMDL or one of
    /// its dependencies — the `Traceback (most recent call last):` header,
    /// a `File "..."` stack frame, or a caret highlight line (`^^^^^^^^`).
    ///
    /// Tracebacks originate inside upstream Python code (gamdl, httpx,
    /// async_lru, etc.) and MeedyaDL cannot prevent them being printed.
    /// What MeedyaDL **can** do is stop misclassifying the header as an
    /// `Error` event (Priority 7's `traceback` keyword used to do that)
    /// and instead route this noise to a dedicated variant that the
    /// activity-log consumer only forwards to the user-visible feed when
    /// `verbose_activity_log` is enabled (#660).
    ///
    /// The actual exception summary (e.g. `TypeError: ...`) is still
    /// captured by [`PYTHON_EXCEPTION_REGEX`] and emitted as `Error`, so
    /// the user always sees the meaningful one-line error even when the
    /// surrounding frames are suppressed.
    TracebackFrame {
        /// The raw frame / header line as printed by Python.
        raw: String,
    },

    /// A per-track codec-availability skip emitted by GAMDL when Apple
    /// Music's catalog does not offer the requested format(s) for a
    /// specific track (#698). Canonical shape:
    ///
    /// ```text
    /// [WARNING 22:32:23] [Track 23/24] Skipping "Die Young (Deconstructed Mix)":
    /// Requested format is not available (media ID: 592365442):
    /// [<SongCodec.ATMOS: 'atmos'>, <SongCodec.ALAC: 'alac'>, ...]
    /// ```
    ///
    /// This is **not** a download failure — it's normal catalog behaviour
    /// (live mixes, deconstructed mixes, anniversary editions etc. often
    /// don't have ATMOS / Lossless variants). Routing this to a dedicated
    /// variant lets the queue distinguish "Apple does not offer this in
    /// the requested format" from "the download infrastructure failed",
    /// which materially changes the user-facing terminal-state message.
    ///
    /// Previously these lines were caught by Priority 7's `"skipping"`
    /// keyword and emitted as `Error`, polluting the queue item's error
    /// field with the misleading text "Download completed but no output
    /// files were produced: [WARNING] ...". With this variant, the
    /// downstream classifier can produce a meaningful "No audio available
    /// in your requested formats" message instead.
    CodecSkip {
        /// The raw warning line, with the `[WARNING ...]` banner
        /// stripped so the message reads cleanly in the activity log.
        message: String,
    },
}

/// Parses a single line of GAMDL output into a structured event.
///
/// GAMDL and its subprocesses (yt-dlp, `FFmpeg`) output progress and status
/// information in various formats. This parser applies regex patterns in
/// priority order to categorize each line:
///
/// 1. Download progress (yt-dlp format)
/// 2. Download completion (yt-dlp format)
/// 3. Track information (GAMDL "Getting song/track" lines)
///    - 3c. Python traceback frames (header / `File "..."` / caret lines) — #660
/// 4. Explicit errors (ERROR/Error prefix)
///    - 4b. Python exception summary line (`TypeError: ...`)
/// 5. Post-processing steps (Remuxing/Tagging/Embedding)
/// 6. File save completion (Saved to ...)
/// 7. Common error patterns (case-insensitive "failed", "not found", etc.)
/// 8. Unknown (everything else)
///
/// # Arguments
/// * `line` - A single line from GAMDL's stdout or stderr
///
/// # Returns
/// A `GamdlOutputEvent` representing the parsed content of the line.
pub fn parse_gamdl_output(line: &str) -> GamdlOutputEvent {
    let trimmed = line.trim();

    // Skip empty lines
    if trimmed.is_empty() {
        return GamdlOutputEvent::Unknown { raw: String::new() };
    }

    // GAMDL 4.x result lines. Checked first because their shapes are
    // unambiguous (they start with a symbol no 3.x line starts with) and
    // because the end-of-run summary contains the word "failed", which the
    // keyword match further down would otherwise report as an error even
    // when nothing failed.
    if let Some(event) = parse_gamdl_v4_line(trimmed) {
        return event;
    }

    // Priority 1: yt-dlp download progress (most frequent during downloads).
    // Checked first because during an active download, the vast majority of
    // output lines are progress updates. Matching this first avoids running
    // all other regex patterns on every progress line.
    if let Some(captures) = PROGRESS_REGEX.captures(trimmed) {
        // Extract capture group 1 (percent) and parse as f64.
        // `.and_then()` chains the Option: if the group exists, try parsing.
        // Falls back to 0.0 if the group is missing or unparseable.
        let percent = captures
            .get(1)
            .and_then(|m| m.as_str().parse::<f64>().ok())
            .unwrap_or(0.0);
        // Capture group 3 = download speed (e.g. "2.51MiB/s")
        let speed = captures
            .get(3)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        // Capture group 4 = estimated time remaining (e.g. "00:01")
        let eta = captures
            .get(4)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        return GamdlOutputEvent::DownloadProgress {
            percent,
            speed,
            eta,
        };
    }

    // Priority 2: yt-dlp download completion (100%)
    if PROGRESS_COMPLETE_REGEX.is_match(trimmed) {
        return GamdlOutputEvent::DownloadProgress {
            percent: 100.0,
            speed: String::new(),
            eta: "00:00".to_string(),
        };
    }

    // Priority 3: Track information from GAMDL.
    // When GAMDL starts processing a new track, it prints a line like
    // "Getting song: Title by Artist" or "Getting track 3 of 12: Title".
    if let Some(captures) = TRACK_INFO_REGEX.captures(trimmed) {
        // Capture group 2 contains the info string after the colon.
        let info = captures
            .get(2)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();

        // Attempt to split "Title by Artist" using the **last** occurrence
        // of " by " (via `rfind`). Using the last occurrence handles cases
        // where the title itself contains " by " (e.g. "Stand by Me by
        // Ben E. King"). If no " by " separator is found, the entire info
        // string is treated as the title with an empty artist.
        let (title, artist) = if let Some(idx) = info.rfind(" by ") {
            (info[..idx].to_string(), info[idx + 4..].to_string())
        } else {
            (info, String::new())
        };

        return GamdlOutputEvent::TrackInfo {
            title,
            artist,
            // Album info typically comes from a separate GAMDL output line
            // and is not available in the "Getting song/track" line.
            album: String::new(),
            track_number: None,
            track_total: None,
        };
    }

    // Priority 3b: GAMDL 2.9.x track information format.
    // "[Track 1/15] Downloading "F1"" — new format introduced in GAMDL 2.9.x.
    // The line often arrives wrapped in an [INFO timestamp] prefix from GAMDL's
    // logging, so we match on the [Track N/M] portion within the line.
    if let Some(captures) = TRACK_INFO_V2_REGEX.captures(trimmed) {
        let title = captures
            .get(3)
            .map(|m| m.as_str().trim().to_string())
            .unwrap_or_default();
        let track_number = captures.get(1).and_then(|m| m.as_str().parse::<u32>().ok());
        let track_total = captures.get(2).and_then(|m| m.as_str().parse::<u32>().ok());

        return GamdlOutputEvent::TrackInfo {
            title,
            artist: String::new(),
            album: String::new(),
            track_number,
            track_total,
        };
    }

    // Priority 3c: Python traceback noise (#660).
    // Detect three benign forms that should never be rendered as an Error:
    //   - the `Traceback (most recent call last):` header,
    //   - a `File "<path>", line N, in <fn>` stack-frame line,
    //   - a caret highlight line (`^^^^^^^^^^^^`).
    // The actual exception summary (`TypeError: ...`) is handled below by
    // PYTHON_EXCEPTION_REGEX and still surfaces as a real Error event.
    if trimmed == "Traceback (most recent call last):"
        || (trimmed.starts_with("File \"")
            && trimmed.contains("\", line ")
            && trimmed.contains(", in "))
        || (!trimmed.is_empty() && trimmed.chars().all(|c| c == '^'))
    {
        return GamdlOutputEvent::TracebackFrame {
            raw: trimmed.to_string(),
        };
    }

    // Priority 4: Explicit error messages with ERROR/Error prefix
    if let Some(captures) = ERROR_PREFIX_REGEX.captures(trimmed) {
        let message = captures
            .get(1)
            .map_or_else(|| trimmed.to_string(), |m| m.as_str().to_string());
        return GamdlOutputEvent::Error { message };
    }

    // Priority 4b: Python exception lines (final line of a traceback).
    // Catches lines like "TypeError: ...", "ValueError: ...", "KeyError: ...",
    // "requests.exceptions.HTTPError: 403 Client Error", etc.
    // These are the actual error descriptions that follow the "Traceback
    // (most recent call last):" header and stack frame lines.
    if PYTHON_EXCEPTION_REGEX.is_match(trimmed) {
        return GamdlOutputEvent::Error {
            message: trimmed.to_string(),
        };
    }

    // Priority 5: Post-processing steps (remuxing, tagging, embedding artwork).
    // After the raw download completes, GAMDL runs post-processing steps:
    //   - Remuxing:   converting container format (e.g. WebM -> M4A)
    //   - Tagging:    writing ID3/MP4 metadata tags
    //   - Embedding:  adding album artwork to the output file
    //   - Applying:   applying ReplayGain or other audio adjustments
    //   - Converting: converting between audio codecs
    //   - Decrypting: decrypting DRM-protected streams via mp4decrypt
    // These are matched by simple prefix checks (no regex needed) since
    // GAMDL always starts these lines with the step name.
    if trimmed.starts_with("Remuxing")
        || trimmed.starts_with("Tagging")
        || trimmed.starts_with("Embedding")
        || trimmed.starts_with("Applying")
        || trimmed.starts_with("Converting")
        || trimmed.starts_with("Decrypting")
    {
        return GamdlOutputEvent::ProcessingStep {
            step: trimmed.to_string(),
        };
    }

    // Priority 6: File save completion
    if let Some(captures) = SAVED_REGEX.captures(trimmed) {
        let path = captures
            .get(1)
            .map(|m| m.as_str().trim().to_string())
            .unwrap_or_default();
        return GamdlOutputEvent::Complete { path };
    }

    // Priority 6b: Per-track codec-availability skip (#698).
    //
    // GAMDL emits lines like:
    //   `[WARNING 22:32:23] [Track 23/24] Skipping "Die Young (...)":
    //   Requested format is not available (media ID: ...): [...codecs...]`
    //
    // when Apple Music's catalog does not offer the requested format(s)
    // for a specific track. This is normal catalog behaviour, not a
    // download failure — many tracks (live mixes, deconstructed mixes,
    // anniversary editions) don't have ATMOS / Lossless variants.
    //
    // Catching this before Priority 7's keyword match prevents the line
    // from being emitted as `Error`, which would otherwise pollute the
    // queue's error field with the misleading text "Download completed
    // but no output files were produced: [WARNING] ...".
    if is_codec_skip_line(trimmed) {
        return GamdlOutputEvent::CodecSkip {
            message: trimmed.to_string(),
        };
    }

    // Priority 7: Common error patterns detected by keyword matching.
    // These catch errors that don't have an explicit "ERROR:" prefix but
    // contain well-known error indicators. The lowercase conversion ensures
    // case-insensitive matching without regex overhead.
    //
    // Keywords:
    //   - "failed"           -- generic failure messages from any tool
    //   - "not found"        -- missing files, URLs, or resources
    //   - "permission denied"-- filesystem permission errors
    //   - "codec not available" -- requested audio/video codec not offered
    //   - "format is not available" -- GAMDL 2.8.x: "Requested format is not available"
    //   - "no entry"         -- missing archive entries or config keys
    //   - "exception"        -- Python exception messages
    //
    // The `"skipping"` keyword used to live here too, but it was too
    // broad — every per-track codec-availability warning matched and
    // bubbled up as `Error`. Those warnings are now classified by
    // Priority 6b above as `CodecSkip` and routed through a dedicated
    // path that does not pollute the queue's error field (#698). Other
    // GAMDL "Skipping" emissions (rate-limit retries, pre-existing
    // file detection, etc.) do not contain the canonical "format is
    // not available" / "requested format" phrase and so still fall
    // through to the keyword match below if they're truly errors.
    //
    // The `traceback` keyword used to live here too, but the bare
    // `Traceback (most recent call last):` header is just the start of a
    // multi-line Python trace, not an error itself — the actual exception
    // is caught by Priority 4b (PYTHON_EXCEPTION_REGEX) and the header is
    // now classified as `TracebackFrame` by Priority 3c (#660). Keeping
    // `traceback` here would re-emit the header as a duplicate Error event
    // alongside the legitimate exception line.
    let lower = trimmed.to_lowercase();
    if lower.contains("failed")
        || lower.contains("not found")
        || lower.contains("permission denied")
        || lower.contains("codec not available")
        || lower.contains("format is not available")
        || lower.contains("no entry")
        || lower.contains("exception")
    {
        return GamdlOutputEvent::Error {
            message: trimmed.to_string(),
        };
    }

    // Default: unrecognized output line
    GamdlOutputEvent::Unknown {
        raw: trimmed.to_string(),
    }
}

// ============================================================
// Error Classification
// ============================================================

/// Checks if a GAMDL error message indicates a codec-related failure.
///
/// This is used by the **fallback quality system** in `services::download_queue`
/// to decide whether to retry the download with a different audio codec or
/// video resolution. The quality fallback chain is:
///   AAC-HE -> AAC-LC -> (give up)   for audio
///   2160p  -> 1080p  -> 720p        for video (music videos)
///
/// Codec errors mean the content is not available in the requested format
/// on the server side, so retrying with the same format would fail again.
/// Other error types (network, auth, not-found) are transient or
/// configuration issues and should **not** trigger codec fallback.
///
/// # Arguments
/// * `error_message` - The error message string to classify.
///
/// # Returns
/// `true` if the error is codec-related and a quality fallback should be
/// attempted; `false` otherwise.
///
/// # Connection
/// Called by `services::download_queue` after a download fails, before
/// deciding whether to enqueue a retry with a lower-quality codec.
/// Detects per-track codec-availability skip lines emitted by GAMDL (#698).
///
/// Canonical shape:
/// ```text
/// [WARNING 22:32:23] [Track 23/24] Skipping "Die Young (Deconstructed Mix)":
///     Requested format is not available (media ID: 592365442):
///     [<SongCodec.ATMOS: 'atmos'>, <SongCodec.ALAC: 'alac'>, ...]
/// ```
///
/// This is **not** a download failure — it's normal Apple Music catalog
/// behaviour. Detecting these lines upstream of Priority 7's generic error
/// keyword match lets us route them to a dedicated `CodecSkip` event so
/// the queue's terminal-state classifier can produce a meaningful "no
/// audio available in your requested formats" message instead of the
/// misleading "Download completed but no output files were produced".
///
/// The match conditions are deliberately narrow: the line must contain
/// **both** a `Skipping`-style verb AND a phrase indicating format
/// unavailability. Any other "Skipping" line (rate-limit retries,
/// pre-existing file detection, etc.) falls through to other parser
/// branches and is classified normally.
#[must_use]
pub fn is_codec_skip_line(line: &str) -> bool {
    let lower = line.to_lowercase();
    let has_skip_verb = lower.contains("skipping") || lower.contains("skipped");
    let has_format_unavailable = lower.contains("requested format is not available")
        || lower.contains("format is not available")
        || lower.contains("format not available")
        || lower.contains("requested format");
    has_skip_verb && has_format_unavailable
}

/// Detects whether an already-collected error/warning message is a codec
/// skip — used by the queue's terminal-state classifier to decide whether
/// every recorded "error" is actually just a normal Apple Music catalog
/// limitation. Same predicate as [`is_codec_skip_line`]; aliased here so
/// the queue's intent reads clearly at the call site.
#[must_use]
pub fn is_codec_skip_message(message: &str) -> bool {
    is_codec_skip_line(message)
}

/// Maps a GAMDL codec CLI identifier (lowercase `atmos`, `aac-legacy`, etc.)
/// to a user-facing display label (`Atmos`, `AAC Legacy`, etc.) for use in
/// the activity log.
///
/// Mirrors the labels in [`crate::models::gamdl_options::SongCodec::display_name`]
/// but without the trailing `(Experimental)` annotation that GAMDL adds
/// internally and that's redundant noise in the activity log (the line is
/// ALREADY telling the user the codec isn't available, so the
/// "Experimental" tag adds zero information). Codecs not in the
/// lookup table fall back to a defensive title-cased form — keeps the
/// function future-proof if upstream adds a new codec we haven't
/// registered yet.
///
/// Used by [`humanise_codec_skip_line`] (#832) to replace lowercase
/// enum identifiers with the proper display labels users see elsewhere
/// in the UI.
#[must_use]
fn pretty_codec_label(cli_id: &str) -> String {
    match cli_id {
        "atmos" => "Atmos".to_string(),
        "alac" => "ALAC".to_string(),
        "ac3" => "AC3".to_string(),
        "aac" => "AAC".to_string(),
        "aac-legacy" => "AAC Legacy".to_string(),
        "aac-he" => "HE-AAC".to_string(),
        "aac-binaural" => "AAC Binaural".to_string(),
        "aac-downmix" => "AAC Downmix".to_string(),
        // Defensive fallback: title-case and replace `-` with space.
        // Means a new codec upstream produces `Some-New-Codec` rather
        // than the raw `some-new-codec` if it sneaks through before
        // we add a mapping.
        other => other
            .split('-')
            .map(|w| {
                let mut chars = w.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// Humanises a GAMDL "codec skip" line for the activity log UI.
///
/// GAMDL emits these as:
///
/// ```text
/// [WARNING 13:21:56] [Track 1/1] Skipping "Pickle (3ballMTY Remix)":
///     Requested format is not available (media ID: 1578734917):
///     [<SongCodec.AC3: 'ac3'>]
/// ```
///
/// The track title is already in quotes earlier on the line, so the
/// `(media ID: <numeric_id>)` portion is informational noise — it
/// gives a downstream debugger a way to look up the song in Apple's
/// catalog but provides no signal to a regular user reading the log.
/// The `[<SongCodec.AC3: 'ac3'>]` list is also Python's repr format
/// rather than a friendly codec name.
///
/// Transformation (Phase 3.5h, 2026-05-08 user request):
/// ```text
/// [WARNING 13:21:56] [Track 1/1] Skipping "Pickle (3ballMTY Remix)":
///     ac3 not available
/// ```
///
/// Idempotent: running this on an already-humanised line is a no-op.
/// Returns the unchanged input when the line doesn't match the codec-
/// skip shape, so callers can apply it unconditionally.
#[must_use]
pub fn humanise_codec_skip_line(line: &str) -> String {
    if !is_codec_skip_line(line) {
        return line.to_string();
    }

    // Strip "(media ID: <digits>)" — the parens and any internal
    // whitespace. Tolerate variations in spacing.
    let mut out = MEDIA_ID_RE.replace_all(line, "").to_string();

    // #832: also strip GAMDL 3.x's verbose
    // `(Unavailable requested format candidates: Dolby Atmos
    // (Experimental) [atmos] -> Lossless (ALAC) (Experimental)
    // [alac] -> …)` parenthetical. Pre-fix this line was 200+
    // characters wide in the activity log and contained the exact
    // same codec list a second time, just with the verbose
    // "(Experimental)" annotations. The shorter
    // `atmos, alac, ac3, aac, aac-legacy not available` summary at
    // the start of the line already communicates everything.
    // Greedy `.*\)$` rather than `[^)]*\)` because GAMDL 3.x nests
    // parens inside the parenthetical itself (e.g. "Dolby Atmos
    // (Experimental)"). The greedy match anchored at end-of-line
    // consumes the whole verbose block in one go. The activity-log
    // is line-delimited so there's no risk of swallowing content
    // from a following line.
    out = UNAVAILABLE_RE.replace_all(&out, "").to_string();

    // Replace the Python-repr codec list with friendly display labels.
    // `[<SongCodec.AC3: 'ac3'>, <SongCodec.ATMOS: 'atmos'>]`
    // → `AC3, Atmos`. Single-quoted name inside each entry is the
    // GAMDL CLI identifier; pass each through `pretty_codec_label` so
    // users see "Atmos" / "AAC Legacy" / etc. rather than the raw
    // enum forms.
    if let Some(captures_iter) = CODEC_RE.captures_iter(&out.clone()).next() {
        // Walk all captures inside the matched bracket region by
        // re-running a simpler per-codec regex.
        let codecs: Vec<String> = INNER_RE
            .captures_iter(captures_iter.get(0).map_or("", |m| m.as_str()))
            .filter_map(|c| c.get(1).map(|m| m.as_str().to_string()))
            .collect();
        if !codecs.is_empty() {
            let pretty: Vec<String> = codecs.iter().map(|c| pretty_codec_label(c)).collect();
            let friendly = format!("{} not available", pretty.join(", "));
            out = CODEC_RE.replace(&out, friendly.as_str()).to_string();
        }
    }

    // GAMDL 3.x multi-codec line shape (companion mode "all formats
    // failed"): the codec list appears as a lowercase comma-separated
    // run BEFORE the parenthetical we already stripped — e.g.
    // `Requested format is not available: atmos, alac, ac3, aac,
    // aac-legacy not available`. Match the exact "<list> not available"
    // suffix and rewrite the list with pretty labels. Pinning to the
    // "not available" tail keeps this from accidentally rewriting other
    // codec-shaped substrings elsewhere in the line.
    if let Some(caps) = LC_LIST_RE.captures(&out.clone()) {
        if let Some(list_match) = caps.get(1) {
            let list_text = list_match.as_str();
            let codec_tokens: Vec<&str> = list_text
                .split(',')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .collect();
            // Only rewrite when every token is a known codec — avoids
            // accidentally rewriting e.g. "errno 1, errno 2" or any other
            // comma-separated lowercase run that happens to share the
            // pattern.
            let all_known_codecs = !codec_tokens.is_empty()
                && codec_tokens.iter().all(|t| {
                    matches!(
                        *t,
                        "atmos"
                            | "alac"
                            | "ac3"
                            | "aac"
                            | "aac-legacy"
                            | "aac-he"
                            | "aac-binaural"
                            | "aac-downmix"
                    )
                });
            if all_known_codecs {
                let pretty: Vec<String> =
                    codec_tokens.iter().map(|t| pretty_codec_label(t)).collect();
                let replacement = format!("{} not available", pretty.join(", "));
                out = LC_LIST_RE.replace(&out, replacement.as_str()).to_string();
            }
        }
    }

    // Tidy up the leftover ": :" pattern that results from stripping
    // "(media ID: …)" between two colons. (Don't try to collapse runs
    // of whitespace here — `str::replace("  ", " ")` is non-idempotent
    // for runs of 3+ spaces, which would break the
    // `humanise_is_idempotent` invariant. GAMDL's original spacing is
    // good enough for the activity log.)
    out = out.replace(": :", ":");

    // Strip trailing colon when nothing follows the explanation
    // (cosmetic; e.g. when the bracket part wasn't matched and got
    // stripped some other way).
    out.trim_end_matches([':', ' ']).to_string()
}

/// Says whether an error/warning line means "the format the user asked
/// for isn't available for this track" rather than some other kind of
/// failure (network, cookies, filesystem, and so on).
///
/// This is the test both `classify_error` (which labels an error `"codec"`
/// for display) and the fallback-quality chain rely on to decide "should
/// we retry this track with the next codec down the user's priority
/// list, or is this a different problem that retrying with a different
/// codec won't fix?" Matches on wording from both GAMDL and yt-dlp, since
/// the two engines phrase the same situation differently.
#[must_use]
pub fn is_codec_error(error_message: &str) -> bool {
    let lower = error_message.to_lowercase();
    lower.contains("codec not available")      // yt-dlp: requested codec not in manifest
        || lower.contains("no matching codec") // GAMDL: no codec matches quality preference
        || lower.contains("format not available") // yt-dlp/GAMDL: requested format ID not found
        || lower.contains("format is not available") // GAMDL 2.8.x: "Requested format is not available"
        || lower.contains("unable to find matching codec") // GAMDL variant
        || lower.contains("requested codec")   // GAMDL: "requested codec X not available"
        || lower.contains("requested format")  // GAMDL 2.8.x: "Requested format is not available"
        || lower.contains("drm") // DRM-protected content (cannot be decoded)
}

/// Checks if a GAMDL error message indicates a filesystem I/O error.
///
/// Used to distinguish filesystem timeouts (e.g., cloud-mounted drives
/// timing out when writing cover art or output files) from network timeouts
/// or codec errors. Cloud storage paths like `CloudMounter`, Google Drive
/// File Stream, `OneDrive`, or iCloud Drive may experience I/O timeouts when
/// the remote service is slow or unreachable, while the actual audio
/// download (to a local temp directory) may have succeeded.
///
/// # Arguments
/// * `error_message` - The error message string to check.
///
/// # Returns
/// `true` if the error indicates a filesystem I/O issue; `false` otherwise.
///
/// # Connection
/// Called by `services::download_queue` in the success path to determine
/// whether "no output" is due to a filesystem issue (recoverable — files
/// may exist) vs. a codec issue (needs fallback) vs. a genuine failure.
#[must_use]
pub fn is_io_error(error_message: &str) -> bool {
    let lower = error_message.to_lowercase();
    lower.contains("operation timed out")       // macOS ETIMEDOUT (errno 60)
        || lower.contains("[errno 60]")         // macOS ETIMEDOUT errno
        || lower.contains("no space left")      // Disk full (ENOSPC)
        || lower.contains("read-only file system") // Read-only mount (EROFS)
        || lower.contains("input/output error") // Generic I/O error (EIO)
        || lower.contains("[errno 5]")          // Linux EIO
        || lower.contains("stale file handle")  // NFS stale handle (ESTALE)
        || lower.contains("[errno 116]") // ESTALE on Linux
}

/// The fixed wording at the heart of MeedyaDL's own refusal of a download
/// folder containing ".." (#1419; built in `config_service::download_folder_refusal`).
/// `classify_error` looks for it first, because the refusal also contains
/// the person's folder name, and a folder such as "/Users/author/network"
/// would otherwise be sorted as a sign-in or network problem.
pub const DOWNLOAD_FOLDER_REFUSAL_MARK: &str = "cannot be used, because it contains \"..\"";

/// Classifies an error message into a named category for the React UI.
///
/// Error categories serve two purposes:
///   1. **Visual feedback** -- the React download queue component uses the
///      category to select an icon, colour, and user-friendly description.
///   2. **Retry logic** -- the download queue manager checks the category
///      to decide whether automatic retry or quality fallback is appropriate
///      (e.g., "auth" errors should not be retried automatically, but
///      "network" errors might be).
///
/// Categories are returned as `&'static str` (compile-time string literals)
/// to avoid heap allocation. The frontend matches on these exact strings.
///
/// # Category mapping
/// | Category       | Keywords matched                          | Retry? |
/// |----------------|-------------------------------------------|--------|
/// | `"auth"`       | cookie, auth, login                       | No     |
/// | `"network"`    | network, timeout, timed out, connection, connecterror, dns, httpx, httpcore | Yes |
/// | `"codec"`      | (delegated to `is_codec_error`)           | Fallback|
/// | `"not_found"`  | not found, 404, no results                | No     |
/// | `"rate_limit"` | rate limit, 429, too many                 | Delayed|
/// | `"tool"`       | ffmpeg, mp4decrypt, mp4box, nm3u8dl       | No     |
/// | `"unknown"`    | (default)                                 | No     |
///
/// # Arguments
/// * `error_message` - The error message string to classify.
///
/// # Returns
/// A `&'static str` category identifier.
///
/// # Connection
/// Called by `services::download_queue` and `commands::gamdl` when reporting
/// errors to the frontend.
#[must_use]
pub fn classify_error(error_message: &str) -> &'static str {
    let lower = error_message.to_lowercase();

    // MeedyaDL refused the download folder itself (#1419): a settings
    // problem the person must fix, never retried and never sent down the
    // format fallback chain, whatever words the folder name contains.
    if error_message.contains(DOWNLOAD_FOLDER_REFUSAL_MARK) {
        "io"
    // GAMDL 4.1 reads any link that does not start with http(s):// or isrc:
    // as the name of a file of links. MeedyaDL never sends a file, so this
    // is a fault in MeedyaDL, not in the content. Matched first because the
    // first message contains "not found", which would read as removed content.
    } else if is_gamdl_url_file_error(error_message) {
        "unknown"
    // The wrapper could not be reached at all (not running, wrong address).
    // Matched before the sign-in, network and session wording below, so the
    // person is told to check the wrapper itself (#1466).
    } else if is_wrapper_unreachable_error(error_message) {
        "wrapper_unreachable"
    // The wrapper wants a sign-in or a two-factor code. Matched before the
    // general sign-in arm below, which would send it to the cookie advice.
    } else if is_wrapper_sign_in_error(error_message) {
        "wrapper_sign_in_needed"
    // Authentication / cookie errors: user needs to provide valid credentials.
    } else if lower.contains("cookie") || lower.contains("auth") || lower.contains("login") {
        "auth"
    // Filesystem I/O errors: cloud storage timeout, disk full, etc.
    // Checked before network because "operation timed out" contains "timed"
    // which would otherwise match the network check's "timeout" pattern.
    // These indicate the output path is unreachable or slow (e.g., a
    // CloudMounter-mounted MEGA drive timing out on cover art writes).
    } else if is_io_error(error_message) {
        "io"
    // Permission-denied (EACCES / [Errno 13]) has two flavours (#323):
    //   * On GAMDL's own temp staging file (`gamdl_temp…`) it's almost always a
    //     TRANSIENT lock — antivirus or a file indexer scanning the just-written
    //     file on Windows — and an immediate re-download succeeds. Classify as
    //     `io_transient` so the queue retries it (bounded).
    //   * Anywhere else (e.g. the output directory) it's a real, persistent
    //     permission problem → `io`, not retried.
    } else if lower.contains("[errno 13]") || lower.contains("permission denied") {
        if lower.contains("gamdl_temp") {
            "io_transient"
        } else {
            "io"
        }
    // Network errors: transient, may resolve on retry.
    // Includes Python httpx/httpcore exceptions (ConnectError, ReadTimeout, etc.),
    // common socket-level messages (connection refused, timed out, etc.), and
    // the httpx/httpcore library names themselves (any error from these HTTP
    // transport libraries indicates a network/connectivity issue).
    //
    // GAMDL v3.7.1 (upstream commit `1d00e74`) refactored its yt-dlp call
    // path to use `HlsFD` / `HttpFD` directly and raise bare RuntimeError
    // strings on failure:
    //   * "yt-dlp HLS download failed"
    //   * "yt-dlp HTTP download failed"
    // These represent transport-level failures (the underlying cause —
    // 403, connection refused, DNS, etc. — appears in the traceback but
    // the surface message is just the RuntimeError text). Classify as
    // network so the existing retry-on-network logic kicks in and the
    // user sees the right "Check your connection" guidance.
    } else if lower.contains("network")
        || lower.contains("timeout")
        || lower.contains("timed out")
        || lower.contains("connection")
        || lower.contains("connecterror")
        || lower.contains("dns")
        || lower.contains("httpx")
        || lower.contains("httpcore")
        || lower.contains("yt-dlp hls download failed")
        || lower.contains("yt-dlp http download failed")
    {
        "network"
    // Codec/format errors: the requested quality is not available; try fallback.
    } else if is_codec_error(error_message) {
        "codec"
    // GAMDL playlist template KeyError (#588). Specific to classical /
    // cross-work Apple Music Classical playlists where some tracks
    // lack a `title` attribute in the catalog response — GAMDL's
    // `get_playlist_file_path` template renderer unconditionally
    // dereferences `kwargs["title"]` and raises `KeyError: 'title'`.
    // Matched before the generic "unknown" bucket so users get a
    // specific "this is a known upstream limitation" message rather
    // than a raw Python traceback excerpt.
    } else if is_playlist_title_keyerror(error_message) {
        "playlist_title_keyerror"
    // Library webplayback KeyError (#570). Apple Music's library
    // webplayback endpoint returns a different response shape than
    // the catalog endpoint, and GAMDL's `interface_song.py:179`
    // unconditionally dereferences `webplayback["songList"][0]…` —
    // raises `KeyError: 'songList'` on every library track. Matched
    // before the generic "unknown" bucket so users get an
    // actionable message rather than a raw Python traceback excerpt.
    } else if is_library_webplayback_keyerror(error_message) {
        "library_webplayback_keyerror"
    // Media unstreamable (#898): GAMDL 3.7.2 (songs) and 3.7.3 (music-videos)
    // added defensive `.get("playParams", {})` access so the existing
    // `GamdlInterfaceMediaNotStreamableError` now surfaces reliably for
    // content that's been removed, region-locked, or is library-only.
    // Matched before the generic `not_found` substring fallback so the
    // user sees the specific "not streamable" guidance instead of the
    // broader "content may be removed" message.
    } else if is_media_not_streamable_error(error_message) {
        "media_not_streamable"
    // Wrapper-v2 / GAMDL version skew: each GAMDL release takes only some
    // Wrapper v2 versions (3.6 to 3.8.1: 0.0.1, 3.8.2 to 4.0.x: 0.0.2, 4.1.0
    // and 4.1.1: 1.0.0 exactly, 4.1.2 and newer: any 1.x), and 3.8.2 moved
    // decrypt off HTTP `POST /decrypt`.
    // Matched before the generic `not_found` fallback (same ordering
    // discipline as `media_not_streamable`) so a reverse-skew "404" on the
    // removed `/decrypt` endpoint gets the specific wrapper-version guidance
    // instead of the generic "content not found" message.
    } else if is_wrapper_version_mismatch_error(error_message) {
        "wrapper_version_mismatch"
    // Wrapper-v2 decrypt not ready (#319): the daemon is up + authenticated
    // but FairPlay playback isn't initialised (`runtime.playback_ready` is
    // false), so GAMDL 3.8.2+ raises `wrapper-v2: decrypt unavailable (503)`
    // mid-download for non-web codecs. Distinct from a version mismatch — the
    // daemon version is fine, it just isn't ready. Matched before the generic
    // fallback so the user gets "restart the daemon" guidance, not a raw error.
    } else if lower.contains("decrypt unavailable") {
        "wrapper_decrypt_unavailable"
    // Native decryption got unreadable audio back from the wrapper.
    } else if is_wrapper_unexpected_answer_error(error_message) {
        "wrapper_session_failed"
    // Content not found: the URL is invalid or the content was removed.
    } else if lower.contains("not found") || lower.contains("404") || lower.contains("no results") {
        "not_found"
    // Rate limiting: the server is throttling requests; retry after delay.
    } else if lower.contains("rate limit") || lower.contains("429") || lower.contains("too many") {
        "rate_limit"
    // License declined (#307): Apple's license-exchange endpoint refused a
    // playback license for a specific track with a NON-429 status (e.g.
    // `Status code: 200` carrying `status:-1002`). The 429 rate-limit case is
    // already caught above; this catches the "Apple just won't license this
    // one track" case so the user gets codec/storefront guidance instead of a
    // raw traceback. Keyed on the endpoint phrase GAMDL surfaces.
    } else if lower.contains("license exchange") {
        "license_declined"
    // External tool errors: FFmpeg, mp4decrypt, etc. failed during post-processing.
    } else if lower.contains("ffmpeg")
        || lower.contains("mp4decrypt")
        || lower.contains("mp4box")
        || lower.contains("nm3u8dl")
    {
        "tool"
    // Default: unclassified error.
    } else {
        "unknown"
    }
}

/// What to do when GAMDL and the wrapper are not a matching pair, without
/// knowing which GAMDL is installed.
///
/// The versions are typed out here in words; the one table is
/// `[gamdl.wrapper_requirements]` in `tool-versions.toml`, and a test
/// (`pairing_advice_names_every_version_in_the_era_table`) fails if this
/// text and the table disagree.
const WRAPPER_PAIRING_ADVICE: &str = "GAMDL and the wrapper must be versions that go together. GAMDL 4.1.2 and newer needs Wrapper v2 1.0.0 or a newer 1.x release; GAMDL 4.1.0 and 4.1.1 need exactly Wrapper v2 1.0.0; GAMDL 3.8.2 to 4.0.2 needs Wrapper v2 0.0.2; GAMDL 3.6 to 3.8.1 needs Wrapper v2 0.0.1. Update the wrapper, or change GAMDL to a version that goes with it, so they match.";

/// Like [`error_guidance`], but for the wrapper problems it names the
/// Wrapper v2 version or versions the installed GAMDL needs, when that is
/// known. `required_wrapper` is the requirement in words
/// (`gamdl_capabilities::WrapperRequirement::label`), written to follow
/// "Wrapper v2 ". Any other category, or an unknown requirement, gives the
/// plain text.
#[must_use]
pub fn error_guidance_for_wrapper(category: &str, required_wrapper: Option<&str>) -> String {
    match (category, required_wrapper) {
        ("wrapper_version_mismatch", Some(v)) => {
            format!("The GAMDL you have installed needs Wrapper v2 {v}, and the wrapper in use does not match. {WRAPPER_PAIRING_ADVICE}")
        }
        ("wrapper_session_failed", Some(v)) => {
            format!("The wrapper did not answer the way GAMDL expected. Check that it is running, that the Wrapper URL in Settings > Advanced is right, and that its version suits the GAMDL you have installed, which needs Wrapper v2 {v}.")
        }
        _ => error_guidance(category).to_string(),
    }
}

/// Returns a user-friendly recovery suggestion for the given error category.
///
/// Used by the activity log and error display to help users understand
/// what to do when a download fails, rather than just showing the raw error.
pub fn error_guidance(category: &str) -> &'static str {
    match category {
        "auth" => "Try refreshing your cookies (Settings > Authentication) or check your wrapper connection.",
        "network" => "Check your internet connection. The download will auto-retry when connectivity is restored.",
        "io" => "Check that your output directory is accessible and has sufficient disk space.",
        "damaged" => "Every file in this download failed its check, so they may be damaged. MeedyaDL keeps them and repairs them by itself where it can.",
        "io_transient" => "A file was briefly locked (permission denied) while GAMDL wrote to its temp folder — usually antivirus or a file indexer scanning the new file. MeedyaDL retries automatically. If it keeps happening, add MeedyaDL's Temp folder (Settings > Tools > Temp path) to your antivirus exclusions.",
        "codec" => "This format may not be available for this content. Try a different quality setting.",
        "not_found" => "This content may have been removed from Apple Music or the URL may be incorrect.",
        "rate_limit" => "Apple Music is rate-limiting license requests (HTTP 429) — a per-account, server-side throttle that usually clears after 1–2+ hours, not minutes. MeedyaDL has paused the queue so it stops adding to the throttle; resume it from the Queue page once the cooldown lifts. Smaller batches help avoid it, and already-downloaded files are preserved (so a later run only re-fetches what's missing).",
        "license_declined" => "Apple declined a playback license for this track — this is NOT a rate limit. It's usually codec- or region-specific: try a different codec (e.g. AAC), a different storefront, or skip this track.",
        "tool" => "A required tool (FFmpeg, mp4decrypt, etc.) may be missing or outdated. Check Settings > Tools.",
        "playlist_title_keyerror" => "Some tracks in this playlist are missing required metadata — this is a known upstream GAMDL limitation with certain Apple Music Classical playlists (see issue #588). Try downloading the individual albums instead, or report it upstream at https://github.com/glomatico/gamdl/issues.",
        "library_webplayback_keyerror" => "Library URLs (music.apple.com/.../library/albums/l.XXXX) use a different Apple Music API endpoint than catalog URLs and aren't fully supported by GAMDL yet — it expects a 'songList' field that the library endpoint doesn't return (issue #570). Download the catalog version of the album instead by searching for it on music.apple.com, or report the gap upstream at https://github.com/glomatico/gamdl/issues.",
        "media_not_streamable" => "Apple Music says this content isn't streamable — it may have been removed, isn't licensed in your storefront, or is a personal-library upload that catalog tooling can't fetch. Try the catalog URL for the same album in a different storefront, or pick a release that's still available.",
        // GAMDL 5 only (see `classify_gamdl_v5_session_failure`).
        "apple_account_sign_in_needed" => "Apple needs you to sign in with your Apple Account again. Sign in, then retry the download.",
        "apple_account_busy" => "Your Apple Account sign-in was already in use by another download. Wait for that one to finish, then retry.",
        "apple_account_file_problem" => "The saved Apple Account sign-in could not be read or written. Check there is free disk space, then sign in again.",
        "apple_account_device_limit" => "Apple says this Apple Account has reached its limit of devices. In Apple Music, open your account's authorizations and remove devices you no longer use, then retry.",
        "gamdl_needs_an_answer" => "GAMDL stopped to ask a question that MeedyaDL cannot answer for it, so nothing was downloaded. Retry the download; if it keeps happening, report it from Settings > Advanced > Error Reporting.",
        "wrapper_version_mismatch" => WRAPPER_PAIRING_ADVICE,
        "wrapper_session_failed" => "The wrapper did not answer the way GAMDL expected. Check that it is running, that the Wrapper URL in Settings > Advanced is right, and that the wrapper is the version this GAMDL needs. GAMDL 4.1.2 and newer needs Wrapper v2 1.0.0 or a newer 1.x release; GAMDL 4.1.0 and 4.1.1 need exactly 1.0.0; GAMDL 3.8.2 to 4.0.2 needs 0.0.2; GAMDL 3.6 to 3.8.1 needs 0.0.1.",
        "wrapper_unreachable" => "MeedyaDL could not connect to the wrapper. Check that the wrapper is running, that the Wrapper URL in Settings > Advanced is right, and that nothing (a firewall, a different network) is blocking it. Then try again.",
        "wrapper_sign_in_needed" => "The wrapper is not signed in to Apple Music, or it wants a two-factor code. Sign in again (Settings > Advanced > Wrapper, or in the wrapper itself) and try again.",
        "wrapper_decrypt_unavailable" => "The wrapper-v2 daemon is signed in but its FairPlay decryptor isn't ready, so ALAC/Atmos/AC3 (non-web codecs) can't be decrypted. Restart the wrapper-v2 daemon and check its logs for Apple-library initialisation, then retry. AAC (aac-web) downloads without the decryptor and is unaffected.",
        _ => "Check the Activity Log for more details. If this persists, report it via Settings > Advanced > Error Reporting.",
    }
}

/// Detect a "wrong storefront" failure shape from GAMDL (#666).
///
/// Returns `true` when the error message looks like the AMP API responded
/// with `Resource Not Found` to a catalog query keyed by storefront — i.e.
/// the album / song / video isn't published in the URL's storefront
/// (typically because the user pasted a `/us/` link while their account
/// is in another region).
///
/// Captured shapes this matches (real user history, 2026-04-30):
/// * `gamdl.api.exceptions.GamdlApiResponseError: Error fetching from AMP API (Status code: 404): {"errors":[{"id":"…","title":"Resource Not Found","detail":"Resource with requested key …"}]}`
/// * Plain stderr `404 Resource Not Found` lines from the catalog probe.
///
/// Deliberately narrower than [`classify_error`]'s `not_found` bucket —
/// that bucket also covers user-typed bad URLs, deleted content, and
/// stale shared links where a storefront retry won't help. The retry
/// path uses *this* helper to gate the rewrite, so we only retry when
/// the evidence specifically suggests "the URL is fine, the storefront
/// is wrong."
///
/// We require BOTH `404` AND `Resource Not Found` (case-insensitive) so
/// that a generic "404 page not found" from an unrelated subprocess
/// (e.g. an updater asset fetch) doesn't trigger the rewrite.
#[must_use]
pub fn is_storefront_mismatch_error(error_message: &str) -> bool {
    let lower = error_message.to_lowercase();
    (lower.contains("404") || lower.contains("status code: 404"))
        && lower.contains("resource not found")
}

/// Detect GAMDL's playlist-template `KeyError: 'title'` traceback (#588).
///
/// Pattern captured 2026-04-23 during #547 scenario 4 repro on an Apple
/// Music Classical cross-work playlist. GAMDL's `get_playlist_file_path`
/// unconditionally dereferences `kwargs["title"]` even when the track's
/// catalog entry lacks a `name` attribute, raising `KeyError: 'title'`
/// on every affected track.
///
/// Matches the exact traceback signature to avoid false positives on
/// other `KeyError: 'title'` causes (e.g. an unrelated metadata-parser
/// failure).
#[must_use]
pub fn is_playlist_title_keyerror(error_message: &str) -> bool {
    let lower = error_message.to_lowercase();
    lower.contains("keyerror: 'title'")
        && (lower.contains("get_playlist_file_path")
            || lower.contains("downloader_base")
            || lower.contains("playlist_file_path"))
}

/// Detect GAMDL's library-URL `KeyError: 'songList'` traceback (#570).
///
/// Captured 2026-04-23 during #546 scenario 1 repro on a personal-
/// library album URL (`music.apple.com/.../library/albums/l.XXXX`).
/// Apple Music's library webplayback endpoint returns a different
/// response shape than the catalog endpoint, but GAMDL's
/// `interface_song.py:179` unconditionally dereferences
/// `webplayback["songList"][0]["assets"][0]["metadata"]` regardless
/// of which endpoint produced the response — raises
/// `KeyError: 'songList'` on every library track.
///
/// Matches the exact traceback signature to avoid false positives on
/// other `KeyError: 'songList'` causes — we require BOTH the key
/// name and the GAMDL-side filepath token so unrelated key-error
/// shapes from a downstream tool aren't misclassified.
#[must_use]
pub fn is_library_webplayback_keyerror(error_message: &str) -> bool {
    let lower = error_message.to_lowercase();
    lower.contains("keyerror: 'songlist'")
        && (lower.contains("interface_song")
            || lower.contains("get_tags")
            || lower.contains("webplayback"))
}

/// Detect GAMDL's `GamdlInterfaceMediaNotStreamableError` (#898).
///
/// `GamdlInterfaceMediaNotStreamableError("Media is not streamable: <id>")`
/// fires from `interface/song.py` and `interface/music_video.py` whenever
/// `is_media_streamable(media_metadata)` returns false — typically because
/// the song / video has been removed from Apple Music, is region-locked
/// out of the user's storefront, or is a library-only upload (for
/// music-videos, the `is_library` branch also raises this same error).
///
/// The error string has existed since at least GAMDL 3.5.2, but on
/// 3.7.1 and earlier it was masked for songs / library-only MVs by an
/// upstream `KeyError: 'playParams'` traceback. GAMDL 3.7.2 (songs) and
/// 3.7.3 (music-videos) added defensive `.get("playParams", {})` access,
/// so this user-facing message now surfaces reliably for affected items.
///
/// Without this matcher the error falls through `classify_error` to the
/// generic `unknown` bucket, leaving the user with no actionable guidance.
/// We classify it as `media_not_streamable` so the activity log can
/// surface a specific recovery suggestion (try a different URL or
/// storefront; the content may be removed / region-locked / library-only).
///
/// Matches the case-insensitive literal `media is not streamable` so it
/// catches the raw exception message regardless of whether it appears
/// inside a Python traceback (`GamdlInterfaceMediaNotStreamableError:
/// Media is not streamable: 1234567890`) or a bare stderr line from
/// `extract_python_exception`.
#[must_use]
pub fn is_media_not_streamable_error(error_message: &str) -> bool {
    error_message
        .to_lowercase()
        .contains("media is not streamable")
}

/// Detect a wrapper-v2 / GAMDL version-skew failure (2026-07).
///
/// GAMDL 3.8.2 hard-requires wrapper-v2 0.0.2 — it exact-matches the
/// `version` field of `GET /me`'s response at CLI startup and exits
/// immediately on a mismatch. The same release also moved decryption
/// from the HTTP `POST /decrypt` endpoint to a native TCP protocol.
/// Because GAMDL and wrapper-v2 are independent projects with no shared
/// release cadence, users can easily end up with a mismatched pair:
///
/// * **Forward skew** — GAMDL 3.8.2 against wrapper-v2 <= 0.0.1: GAMDL
///   exits at startup with `Unsupported wrapper-v2 API version. gamdl
///   requires wrapper-v2 0.0.2`.
/// * **Reverse skew** — GAMDL <= 3.8.1 (MeedyaDL's current ceiling)
///   against wrapper-v2 0.0.2: the removed HTTP endpoint yields
///   something like `wrapper-v2: POST /decrypt failed HTTP 404` at
///   decrypt time.
///
/// Without this matcher both shapes fall through `classify_error` to
/// the generic `unknown` bucket, leaving the user with no signal that
/// the fix is to align GAMDL and wrapper-v2 versions rather than retry
/// or swap codecs. We classify both as `wrapper_version_mismatch` so
/// the activity log can surface the specific upgrade-together guidance.
///
/// Matches either the literal forward-skew message, or the combination
/// of `/decrypt` + `404` for the reverse-skew shape — requiring both
/// substrings avoids false positives on unrelated 404s (e.g. a wrong
/// storefront `Resource Not Found`) that happen to also mention
/// `/decrypt` in a stack frame path.
#[must_use]
pub fn is_wrapper_version_mismatch_error(error_message: &str) -> bool {
    let lower = error_message.to_lowercase();
    // 3.8.2 to 3.9.1 wording.
    lower.contains("unsupported wrapper-v2 api version")
        // 4.0.x wording: "Unsupported wrapper API version (expected 0.0.2)".
        || lower.contains("unsupported wrapper api version")
        // 4.1 wording: "Unsupported Wrapper v2 version / protocol version /
        // architecture / Temari profile / context format / decryption mode"
        // and "Gamdl requires Wrapper v2 1.0.0" (4.1.2 and newer end it
        // with ">=1.0.0,<2.0.0" instead).
        || lower.contains("unsupported wrapper v2 ")
        || lower.contains("requires wrapper v2 ")
        || lower.contains("invalid wrapper v2 /info response")
        || lower.contains("wrapper v2 does not support")
        || lower.contains("wrapper returned an incompatible")
        // Old removed decryption address answering "not found".
        || (lower.contains("/decrypt") && lower.contains("404"))
}

/// GAMDL could not connect to the wrapper at all (#1466).
///
/// Read from GAMDL's own source at the tagged release v4.1.3: a failed
/// connection to the wrapper is raised as a transport error, and the sign-in
/// step (`cli/session.py`, `_auth_error`) turns it into the fixed sentence
/// "Unable to connect. Check the wrapper address and your connection."
/// That sentence is what this matches for 4.x. GAMDL 4 prints no other
/// distinguishable text; the plain "Network request failed" it prints in
/// other places is left as an ordinary network fault on purpose (it cannot
/// be told from a fault with Apple Music, and network faults are retried).
/// For GAMDL 3 there is no fixed sentence,
/// so a refused or failed connection that names the wrapper is used
/// (`connection refused`, `all connection attempts failed`, `connecterror`,
/// `unable to connect`, `cannot connect`). Not seen against a real wrapper.
#[must_use]
pub fn is_wrapper_unreachable_error(error_message: &str) -> bool {
    let lower = error_message.to_lowercase();
    lower.contains("unable to connect. check the wrapper address")
        || (lower.contains("wrapper")
            && [
                "connection refused",
                "all connection attempts failed",
                "connecterror",
                "unable to connect",
                "cannot connect",
            ]
            .iter()
            .any(|w| lower.contains(w)))
}

/// The wrapper wants the person to sign in again, or to give a two-factor
/// code (`api/wrapper.py`: "Wrapper requires a two-factor code" in 4.1,
/// "Wrapper requires a two-factor authentication code" in 4.0.x, and
/// "Wrapper login failed" / "Wrapper two-factor authentication failed").
#[must_use]
pub fn is_wrapper_sign_in_error(error_message: &str) -> bool {
    let lower = error_message.to_lowercase();
    lower.contains("wrapper requires a two-factor")
        || lower.contains("wrapper two-factor authentication failed")
        || lower.contains("wrapper login failed")
}

/// Is this one of GAMDL 4.1's messages about a file of links
/// (`cli/commands/input_urls.py`)? MeedyaDL never passes a file, so seeing
/// one means MeedyaDL sent GAMDL something it should not have.
#[must_use]
pub fn is_gamdl_url_file_error(error_message: &str) -> bool {
    error_message.contains("Invalid URL or file containing URLs not found:")
        || error_message.contains("Could not read URL file:")
        || error_message.contains("Invalid URL or ISRC in ")
        || error_message.contains("No URLs or ISRCs found in file:")
}

/// "The wrapper did not answer as GAMDL expected" shapes that are not a
/// plain version mismatch: the native decryption refusing to hand back
/// readable audio (`native/src/decrypt.rs`, 4.1).
#[must_use]
pub fn is_wrapper_unexpected_answer_error(error_message: &str) -> bool {
    error_message
        .to_lowercase()
        .contains("temari returned encrypted samples unchanged")
}

/// Sorts a GAMDL 4.x failure printed with the `Session:` label (the run
/// could not even start talking to Apple Music or the wrapper) when the
/// wrapper is switched on.
///
/// With tracebacks off, GAMDL 4 prints only a short fixed sentence for these
/// (`cli/errors.py`), so the real cause cannot be read from the output: an
/// old wrapper, a wrong wrapper address and a content problem all arrive as
/// "request failed (HTTP 404)". Reading that as "content removed" sent
/// people the wrong way. The safest honest answer when the wrapper is in use
/// is "the wrapper did not answer as expected".
///
/// `core` is the message after [`gamdl_v4_error_core`]. Returns `None` when
/// this is not such a line, so the ordinary sorting applies.
#[must_use]
pub fn classify_gamdl_v4_session_failure(
    message: &str,
    core: &str,
    use_wrapper: bool,
) -> Option<&'static str> {
    if !use_wrapper || !message.trim_start().starts_with("Session: ") {
        return None;
    }
    if core.starts_with("Apple Music or wrapper request failed")
        || core.starts_with("Unexpected Apple Music or wrapper API response")
    {
        Some("wrapper_session_failed")
    } else if core.starts_with("Authentication failed") || is_credentials_prompt_refused(message) {
        Some("wrapper_sign_in_needed")
    } else {
        None
    }
}

/// GAMDL 4.x's real signed-out line. With the wrapper on and nothing saved,
/// GAMDL asks for the Apple ID (then the password, then the code) at a
/// prompt (`cli/session.py`); MeedyaDL runs it with no keyboard, so
/// `cli/prompts.py` refuses with "<what it asked for> requires an
/// interactive terminal". Only the three sign-in prompts count.
fn is_credentials_prompt_refused(message: &str) -> bool {
    let trimmed = message.trim_end();
    trimmed.ends_with("requires an interactive terminal")
        && ["Apple ID:", "Password:", "Two-factor authentication code:"]
            .iter()
            .any(|p| trimmed.contains(&format!("{p} requires an interactive terminal")))
}

/// The one exact prefix every backend message about a known,
/// already-identified defect *in GAMDL itself* must start with.
///
/// This exists because the option to report a failure straight to
/// GAMDL's own GitHub page only makes sense for a handful of failures
/// MeedyaDL can already name as GAMDL's fault (not a content problem,
/// not something MeedyaDL got wrong) — the music-video cover-art bug
/// just below. Before this constant existed the two sides of that
/// connection had drifted: the frontend looked for a prefix ("GAMDL bug")
/// that no backend message actually started with (issue #1231), so the
/// option could never appear at all.
///
/// **The frontend's `isGamdlBug()` in
/// `src/components/common/ErrorMessageDisplay.tsx` must match this
/// exact string.** Rust and TypeScript cannot share a constant across
/// the IPC boundary, so it is duplicated by value on both sides — each
/// copy carries a comment pointing at the other file. The real backend
/// message that uses this marker has a test pinning its exact wording
/// against it: `gamdl_mv_cover_template_bug_message_starts_with_the_marker`
/// below. A future edit here is caught by it, rather than silently
/// un-linking the feature a second time.
pub const GAMDL_BUG_MARKER: &str = "GAMDL bug — ";

/// Detect GAMDL's music-video cover-art URL templating bug.
///
/// GAMDL fetches per-track cover art for music videos from
/// `https://a1.mzstatic.com/Video.../<id>.jpg/{w}x{h}mv.jpg`, where
/// `{w}` and `{h}` are placeholder tokens GAMDL is supposed to
/// substitute with concrete pixel dimensions before issuing the HTTP
/// request. On music-video albums (or any album whose tracks include
/// a (Visualizer) entry) GAMDL skips that substitution and sends the
/// literal `{w}x{h}` to Apple's CDN, which responds with
/// `400 Bad Request`. Every track that hits this code path fails
/// without ever attempting the audio download, so the user's run
/// produces 0 output files and a `GAMDL reported N per-track error(s)`
/// soft-error count where N == the music-video track count.
///
/// Captured shape (from a real user run, 2026-05-02):
/// ```text
/// httpx.HTTPStatusError: Client error '400 Bad Request' for url
/// 'https://a1.mzstatic.com/Video221/v4/.../1968719474350101.jpg/%7Bw%7Dx%7Bh%7Dmv.jpg'
/// ```
/// Note `%7B` / `%7D` are the URL-encoded `{` / `}`. We match BOTH
/// the encoded and the raw forms since either could appear depending
/// on whether httpx percent-encoded before raising.
///
/// Returns `true` when the buffer contains the bug's signature so the
/// caller can surface a focused message ("known GAMDL bug — music-
/// video cover URL not templated; report to glomatico/gamdl") instead
/// of the generic per-track-error count.
#[must_use]
pub fn is_gamdl_mv_cover_template_bug(error_message: &str) -> bool {
    let lower = error_message.to_lowercase();
    let has_400 = lower.contains("400 bad request") || lower.contains("status code: 400");
    let has_mv_url = lower.contains("mzstatic.com/video");
    let has_unsubstituted_template = lower.contains("%7bw%7dx%7bh%7d") || lower.contains("{w}x{h}");
    has_400 && has_mv_url && has_unsubstituted_template
}

/// Builds the exact user-facing message for
/// [`is_gamdl_mv_cover_template_bug`]'s defect.
///
/// Kept as its own function — rather than an inline `format!` at the
/// one call site in `download_queue::processing` — so the wording
/// lives in exactly one place and a test can pin it directly instead
/// of duplicating the sentence. The message starts with
/// [`GAMDL_BUG_MARKER`] because this is a defect in GAMDL itself
/// (Apple's own server is sent a literal, un-filled-in template
/// instead of real numbers) — that prefix is what lets the
/// History/Queue error display offer "Report this bug to GAMDL" for
/// this specific failure (issue #1231).
#[must_use]
pub fn gamdl_mv_cover_template_bug_message(soft_errors: u32) -> String {
    format!(
        "{GAMDL_BUG_MARKER}music video cover art: {soft_errors} track(s) \
         skipped. Audio for those tracks did not download. This is an \
         upstream bug (Apple returns 400 Bad Request because GAMDL sends \
         literal `{{w}}x{{h}}` placeholders instead of real dimensions). \
         The album cover is still attached separately during MeedyaDL's \
         enrichment pass. Please report at \
         https://github.com/glomatico/gamdl/issues."
    )
}

// ============================================================
// GAMDL output classification helpers (companion download safety)
// ============================================================
//
// GAMDL exits with code 0 even when individual tracks fail — the per-track
// exception is caught by its main loop, the traceback is printed to stderr,
// and the process keeps running. The summary line `Finished with N error(s)`
// is the authoritative signal that something went wrong inside an apparently
// "successful" run.
//
// These helpers let the companion download supervisor convert that "soft
// error" into a real failure (so the next codec / tier is tried) and turn
// known Python tracebacks into a single user-facing line, instead of dumping
// the raw traceback into the activity log.

/// Compiled regex for GAMDL's per-run summary line.
///
/// Matches `Finished with N error(s)` for any non-negative N. The summary
/// is emitted on stdout (not stderr) so the parser must scan both.
static GAMDL_FINISHED_SUMMARY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Finished with (\d+) error\(s\)")
        .expect("GAMDL_FINISHED_SUMMARY regex must compile")
});

/// Parses GAMDL's `Finished with N error(s)` summary line and returns N.
///
/// Returns `None` when the summary is absent (e.g., GAMDL crashed early
/// without printing the summary). Returns `Some(0)` when the summary is
/// present and reports zero errors. Callers should treat `None` as
/// "couldn't tell" and rely on the exit code in that case.
pub fn parse_gamdl_error_count(output: &str) -> Option<u32> {
    GAMDL_FINISHED_SUMMARY
        .captures(output)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<u32>().ok())
}

/// Translates a known GAMDL Python traceback into a single user-friendly
/// activity-log line. Returns `None` for tracebacks we don't recognise so
/// the caller can fall back to a generic "GAMDL reported an error" message.
///
/// Currently handled:
///   - `AttributeError: 'NoneType' object has no attribute 'audio_track'`
///     and the related `'NoneType' has no attribute 'stream_info'` paths,
///     both of which mean Apple Music's manifest didn't return any stream
///     for the requested codec on this track. Surfaces as a "codec not
///     available for this track" message rather than a Python crash.
pub fn classify_gamdl_traceback(output: &str) -> Option<&'static str> {
    let lower = output.to_ascii_lowercase();
    if lower.contains("'nonetype' object has no attribute 'audio_track'")
        || lower.contains("'nonetype' object has no attribute 'stream_info'")
        || lower.contains("'nonetype' object has no attribute 'audio'")
    {
        return Some("this codec is not available for this track on Apple Music — skipping");
    }
    None
}

// ============================================================
// Unit Tests
// ============================================================

/// Removes anything secret from a list of command-line arguments before
/// it is written to a log.
///
/// **Why this is one function rather than a check at each place that
/// logs.** Two places used to do their own: one redacted exactly one
/// argument by name, and the other redacted nothing at all. When the
/// download engine gained a second address option for its newer sign-in
/// service, the name-based one did not know about it, and the whole
/// address — including any token in it — went into the log. A rule
/// written as a list of names goes stale the moment somebody adds an
/// option, and nothing says so.
///
/// So the rule here is about the SHAPE of a value, not its name: any
/// argument that looks like a web address has its query string and any
/// embedded sign-in details removed, leaving the part that is actually
/// useful when somebody is trying to work out what went wrong — which
/// machine, which port, which path. A new option carrying an address is
/// covered the day it is added, without anyone remembering to come here.
///
/// What this does NOT do: it leaves file paths alone, so a log can still
/// contain a folder name that includes somebody's account name on their
/// own computer. That is deliberate — those paths are what make a report
/// useful — and the separate step that prepares a report for sharing
/// removes them.
#[must_use]
pub fn redact_cli_args(args: &[String]) -> Vec<String> {
    args.iter()
        .map(|arg| {
            // Case does not matter. `HTTPS://…` is the same address as
            // `https://…`, and a settings field keeps whatever spelling
            // was typed into it.
            //
            // The first version of this compared exactly, so an address
            // typed in capitals went into the log complete with its
            // token. That was WORSE than the name-based check it
            // replaced, which caught the option whatever its value
            // looked like — a reviewer put it plainly, and they were
            // right. A rule about the shape of a value has to consider
            // every shape the value can take.
            let lowered = arg.to_ascii_lowercase();
            if lowered.starts_with("http://") || lowered.starts_with("https://") {
                crate::services::crash_report_service::redact_single_url(arg)
            } else {
                arg.clone()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_advice_names_every_version_in_the_era_table() {
        use crate::services::gamdl_capabilities::support_window;
        let req = &support_window().wrapper_requirements;
        for v in [
            &req.v2_http,
            &req.v2_socket,
            &req.v2_session,
            &req.v2_session_any_1x_from,
        ] {
            assert!(WRAPPER_PAIRING_ADVICE.contains(v), "advice lacks {v}");
            assert!(
                error_guidance("wrapper_session_failed").contains(v),
                "session advice lacks {v}"
            );
        }
    }

    /// Each GAMDL release is told exactly which wrapper it takes.
    #[test]
    fn wrapper_advice_follows_the_gamdl_version() {
        use crate::services::gamdl_capabilities::wrapper_requirement_of;
        for (gamdl, label) in [
            ("4.1.2", "1.0.0 or a newer 1.x release"),
            ("4.2.0", "1.0.0 or a newer 1.x release"),
            ("4.1.1", "1.0.0"),
            ("4.1.0", "1.0.0"),
            ("4.0.2", "0.0.2"),
            ("3.8.2", "0.0.2"),
            ("3.8.1", "0.0.1"),
            ("3.6", "0.0.1"),
        ] {
            let required = wrapper_requirement_of(gamdl).map(|r| r.label());
            assert_eq!(required.as_deref(), Some(label), "{gamdl}");
            for category in ["wrapper_version_mismatch", "wrapper_session_failed"] {
                let advice = error_guidance_for_wrapper(category, required.as_deref());
                assert!(
                    advice.contains(&format!("needs Wrapper v2 {label}")),
                    "{gamdl}: {advice}"
                );
            }
        }
    }

    /// GAMDL 4.1.2's own wording, bare, behind a label and behind a song
    /// title, with versions that could be mistaken for other problems.
    #[test]
    fn gamdl_4_1_2_version_refusal_is_a_version_mismatch() {
        for found in ["2.0.0", "0.0.2", "1.0.1-rc.1", "404"] {
            let message = format!(
                "Unsupported Wrapper v2 version: {found}. Gamdl requires Wrapper v2 >=1.0.0,<2.0.0."
            );
            assert_eq!(
                classify_error(&message),
                "wrapper_version_mismatch",
                "{message}"
            );
            for prefix in ["Session", "Network Login: Song"] {
                let labelled = format!("{prefix}: {message}");
                let core = gamdl_v4_error_core(&labelled);
                assert_eq!(core, message, "{labelled}");
                assert_eq!(
                    classify_error(core),
                    "wrapper_version_mismatch",
                    "{labelled}"
                );
            }
        }
    }

    /// #1419: MeedyaDL's own folder refusal is a settings problem, sorted as
    /// "io" (never retried, never a format fallback) even when the folder
    /// name contains words the other categories look for.
    #[test]
    fn folder_refusal_is_io_whatever_the_folder_is_called() {
        for folder in [
            "/Users/author/../x",
            "/network/../dns",
            "/drm/../connection",
        ] {
            let why = crate::services::config_service::download_folder_refusal(folder).unwrap();
            assert_eq!(classify_error(&why), "io", "{why}");
        }
    }

    // ----------------------------------------------------------
    // parse_gamdl_output: Progress events
    // ----------------------------------------------------------

    #[test]
    fn parses_ytdlp_progress_line() {
        let line = "[download]  45.2% of ~  5.12MiB at  2.51MiB/s ETA 00:01";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::DownloadProgress {
                percent,
                speed,
                eta,
            } => {
                assert!((percent - 45.2).abs() < 0.01);
                assert_eq!(speed, "2.51MiB/s");
                assert_eq!(eta, "00:01");
            }
            other => panic!("Expected DownloadProgress, got {:?}", other),
        }
    }

    #[test]
    fn parses_ytdlp_progress_without_tilde() {
        let line = "[download]  78.0% of 12.34MiB at 5.00MiB/s ETA 00:03";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::DownloadProgress { percent, .. } => {
                assert!((percent - 78.0).abs() < 0.01);
            }
            other => panic!("Expected DownloadProgress, got {:?}", other),
        }
    }

    #[test]
    fn parses_ytdlp_100_percent_completion() {
        let line = "[download] 100% of 5.12MiB in 00:02";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::DownloadProgress { percent, eta, .. } => {
                assert!((percent - 100.0).abs() < 0.01);
                assert_eq!(eta, "00:00");
            }
            other => panic!("Expected DownloadProgress, got {:?}", other),
        }
    }

    // ----------------------------------------------------------
    // parse_gamdl_output: Track info
    // ----------------------------------------------------------

    #[test]
    fn parses_song_track_info_with_artist() {
        let line = "Getting song: Anti-Hero by Taylor Swift";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::TrackInfo { title, artist, .. } => {
                assert_eq!(title, "Anti-Hero");
                assert_eq!(artist, "Taylor Swift");
            }
            other => panic!("Expected TrackInfo, got {:?}", other),
        }
    }

    #[test]
    fn parses_track_info_without_artist() {
        let line = "Getting song: Bohemian Rhapsody";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::TrackInfo { title, artist, .. } => {
                assert_eq!(title, "Bohemian Rhapsody");
                assert_eq!(artist, "");
            }
            other => panic!("Expected TrackInfo, got {:?}", other),
        }
    }

    #[test]
    fn parses_v2_track_info_with_dash_total_from_gamdl_v3_7_1() {
        // GAMDL v3.7.1 renders `download_item.media.total or "-"` so a
        // single-track URL produces `[Track 1/-]` instead of `[Track 1/12]`.
        // Pre-fix TRACK_INFO_V2_REGEX rejected this line outright; the
        // queue label + progress-bar caption stayed blank for the whole
        // download. Now the regex matches and `track_total` parses to
        // None, which downstream consumers already handle.
        let line = "[INFO     12:34:56] [Track   1/-  ] Downloading \"Anti-Hero\"";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::TrackInfo {
                title,
                track_number,
                track_total,
                ..
            } => {
                assert_eq!(title, "Anti-Hero");
                assert_eq!(track_number, Some(1));
                assert_eq!(track_total, None, "`-` total must parse to None");
            }
            other => panic!("Expected TrackInfo, got {:?}", other),
        }
    }

    #[test]
    fn parses_v2_track_info_with_numeric_total_still_works() {
        // Regression-guard: the v3.7.1 fix must not break the
        // pre-existing numeric-total path.
        let line = "[INFO     12:34:56] [Track   2/12 ] Downloading \"Some Track\"";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::TrackInfo {
                title,
                track_number,
                track_total,
                ..
            } => {
                assert_eq!(title, "Some Track");
                assert_eq!(track_number, Some(2));
                assert_eq!(track_total, Some(12));
            }
            other => panic!("Expected TrackInfo, got {:?}", other),
        }
    }

    #[test]
    fn parses_numbered_track_info() {
        let line = "Getting track 3 of 12: Song Title by Artist";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::TrackInfo { title, artist, .. } => {
                assert_eq!(title, "Song Title");
                assert_eq!(artist, "Artist");
            }
            other => panic!("Expected TrackInfo, got {:?}", other),
        }
    }

    #[test]
    fn handles_title_containing_by() {
        // "Stand by Me by Ben E. King" -- the last "by" is the separator
        let line = "Getting song: Stand by Me by Ben E. King";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::TrackInfo { title, artist, .. } => {
                assert_eq!(title, "Stand by Me");
                assert_eq!(artist, "Ben E. King");
            }
            other => panic!("Expected TrackInfo, got {:?}", other),
        }
    }

    // ----------------------------------------------------------
    // parse_gamdl_output: Error detection
    // ----------------------------------------------------------

    #[test]
    fn parses_error_prefix() {
        let line = "ERROR: Unable to download webpage";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { message } => {
                assert_eq!(message, "Unable to download webpage");
            }
            other => panic!("Expected Error, got {:?}", other),
        }
    }

    #[test]
    fn parses_error_case_insensitive() {
        let line = "error: something went wrong";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { message } => {
                assert_eq!(message, "something went wrong");
            }
            other => panic!("Expected Error, got {:?}", other),
        }
    }

    #[test]
    fn parses_keyword_error_failed() {
        let line = "Download failed for track 5";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { message } => {
                assert_eq!(message, "Download failed for track 5");
            }
            other => panic!("Expected Error, got {:?}", other),
        }
    }

    #[test]
    fn parses_traceback_header_as_traceback_frame() {
        // The bare `Traceback (most recent call last):` header used to be
        // promoted to an Error event by Priority 7's `traceback` keyword,
        // which produced a duplicate red entry in the Activity Log next
        // to the genuine exception line (PYTHON_EXCEPTION_REGEX). It now
        // reaches the dedicated TracebackFrame variant so the consumer
        // can suppress it from the user-facing feed in non-verbose mode
        // while still mirroring the line to the on-disk log (#660).
        let line = "Traceback (most recent call last):";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::TracebackFrame { raw } => {
                assert_eq!(raw, line);
            }
            other => panic!("Expected TracebackFrame, got {:?}", other),
        }
    }

    #[test]
    fn parses_traceback_file_frame_as_traceback_frame() {
        // Stack-frame lines from upstream Python (gamdl, httpx, async_lru,
        // etc.) used to fall through to `Unknown` and were silently
        // dropped — a quiet win — but the explicit classification makes
        // the contract testable and documents the suppression intent.
        let line = r#"File "/path/to/gamdl/cli/cli.py", line 272, in main"#;
        match parse_gamdl_output(line) {
            GamdlOutputEvent::TracebackFrame { raw } => {
                assert_eq!(raw, line);
            }
            other => panic!("Expected TracebackFrame, got {:?}", other),
        }
    }

    #[test]
    fn parses_traceback_caret_line_as_traceback_frame() {
        let line = "^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::TracebackFrame { raw } => {
                assert_eq!(raw, line);
            }
            other => panic!("Expected TracebackFrame, got {:?}", other),
        }
    }

    #[test]
    fn is_python_traceback_noise_recognises_three_forms() {
        assert!(is_python_traceback_noise(
            "Traceback (most recent call last):"
        ));
        assert!(is_python_traceback_noise(
            r#"  File "/foo/bar.py", line 10, in baz"#
        ));
        assert!(is_python_traceback_noise("^^^^"));
        assert!(is_python_traceback_noise("    ^^^^^^^^^^^^^^^^"));
    }

    #[test]
    fn is_python_traceback_noise_rejects_meaningful_lines() {
        // These three are precisely the lines we *do* want to keep visible.
        assert!(!is_python_traceback_noise(
            "TypeError: 'NoneType' object has no attribute 'foo'"
        ));
        assert!(!is_python_traceback_noise("Downloading album..."));
        assert!(!is_python_traceback_noise(
            "[INFO     12:34:56] [Track 1/12] Downloading \"Hello\""
        ));
    }

    // ----------------------------------------------------------
    // ffprobe demuxing-noise detector tests (#847)
    // ----------------------------------------------------------

    #[test]
    fn is_ffprobe_demux_noise_recognises_canonical_apple_music_shape() {
        // Verbatim from the #847 issue report — fires every track during
        // enrichment.
        assert!(is_ffprobe_demux_noise(
            "[in#0/mov,mp4,m4a,3gp,3g2,mj2 @ 0x954c14000] Error during demuxing: Invalid data found when processing input"
        ));
    }

    #[test]
    fn is_ffprobe_demux_noise_tolerates_leading_whitespace_and_alt_hex_widths() {
        // Some ffmpeg builds prefix the line with a single space; some
        // hex pointers are wider on 64-bit platforms.
        assert!(is_ffprobe_demux_noise(
            "  [in#0/mov,mp4,m4a,3gp,3g2,mj2 @ 0x7b8c1c000] Error during demuxing: Invalid data found when processing input"
        ));
        assert!(is_ffprobe_demux_noise(
            "[in#0/mov,mp4,m4a,3gp,3g2,mj2 @ 0xff00ff00ff00ff00] Error during demuxing: Invalid data found when processing input"
        ));
    }

    #[test]
    fn is_ffprobe_demux_noise_recognises_alternate_demuxer_lists() {
        // Future-proofing — ffmpeg's auto-selected demuxer list may
        // change as more formats are added. The match keys on the
        // structural `[in#<digit>/<list> @ 0x<hex>]` shape, not the
        // exact comma-separated demuxer names.
        assert!(is_ffprobe_demux_noise(
            "[in#0/aac @ 0xabc123] Error during demuxing: Invalid data found when processing input"
        ));
        assert!(is_ffprobe_demux_noise(
            "[in#1/wav,mp3 @ 0x1234] Error during demuxing: Invalid data found when processing input"
        ));
    }

    #[test]
    fn is_ffprobe_demux_noise_rejects_genuine_ffmpeg_errors() {
        // Other ffmpeg errors that happen to share words must NOT be
        // suppressed — they're rare but actionable when they fire.
        // Pattern requires BOTH "Error during demuxing:" prefix AND
        // "Invalid data found when processing input" — so e.g. a
        // muxer error or a generic "Invalid data" without the demuxing
        // prefix passes through.
        assert!(!is_ffprobe_demux_noise(
            "[in#0/mov,mp4,m4a,3gp,3g2,mj2 @ 0x954c14000] Error muxing packet (track 2)"
        ));
        assert!(!is_ffprobe_demux_noise(
            "[in#0/mov @ 0x1234] Could not find codec parameters for stream 0"
        ));
        assert!(!is_ffprobe_demux_noise(
            "Invalid data found when processing input"
        ));
        // No `[in#…]` prefix → not the noise we're after.
        assert!(!is_ffprobe_demux_noise(
            "Error during demuxing: Invalid data found when processing input"
        ));
    }

    #[test]
    fn is_ffprobe_demux_noise_rejects_unrelated_lines() {
        assert!(!is_ffprobe_demux_noise(""));
        assert!(!is_ffprobe_demux_noise("  "));
        assert!(!is_ffprobe_demux_noise(
            "[INFO     12:34:56] [Track 1/12] Downloading \"Hello\""
        ));
        assert!(!is_ffprobe_demux_noise(
            "Traceback (most recent call last):"
        ));
        // Line that LOOKS like a bracketed prefix but uses a different
        // shape (e.g. structlog's `[level    HH:MM:SS]` prefix on
        // GAMDL v3.0+ wrapped lines).
        assert!(!is_ffprobe_demux_noise(
            "[INFO     12:34:56] [in#0/mov,mp4 @ 0x1234] Error during demuxing: Invalid data found when processing input"
        ));
    }

    #[test]
    fn is_ffprobe_demux_noise_requires_zero_x_hex_pointer_form() {
        // ffmpeg always prints the pointer as `0x<hex>`; if upstream
        // ever switches format the gate fails open (noise resumes)
        // rather than over-suppressing.
        assert!(!is_ffprobe_demux_noise(
            "[in#0/mov,mp4,m4a,3gp,3g2,mj2 @ 12345] Error during demuxing: Invalid data found when processing input"
        ));
    }

    // ----------------------------------------------------------
    // Storefront-mismatch detector tests (#666)
    // ----------------------------------------------------------

    #[test]
    fn is_storefront_mismatch_recognises_amp_404_shape() {
        // Captured user evidence (2026-04-30, history.json line 23 Apr 23:17):
        let msg = r#"Download completed but no output files were produced: gamdl.api.exceptions.GamdlApiResponseError: Error fetching from AMP API (Status code: 404): {"errors":[{"id":"NJWPW6PVGQY53KULKAYYOVHBMI","title":"Resource Not Found","detail":"Resource with requeste..."#;
        assert!(is_storefront_mismatch_error(msg));
    }

    #[test]
    fn is_storefront_mismatch_recognises_plain_404_resource_not_found() {
        assert!(is_storefront_mismatch_error("404 Resource Not Found"));
        assert!(is_storefront_mismatch_error(
            "status code: 404 — Resource Not Found"
        ));
    }

    #[test]
    fn is_storefront_mismatch_requires_both_signals() {
        // Plain 404 without "Resource Not Found" must NOT trigger the rewrite —
        // could be an updater asset 404, a help-server 404, or any unrelated
        // HTTP failure. We don't want to burn the budget on those.
        assert!(!is_storefront_mismatch_error("HTTP 404 Page Not Found"));
        // "Resource Not Found" alone (without 404) shouldn't trigger either —
        // it's a strong AMP signal but the status code is the canonical proof.
        assert!(!is_storefront_mismatch_error("Resource Not Found"));
    }

    #[test]
    fn is_storefront_mismatch_rejects_unrelated_errors() {
        assert!(!is_storefront_mismatch_error("network timeout"));
        assert!(!is_storefront_mismatch_error("codec atmos not available"));
        assert!(!is_storefront_mismatch_error(
            "GAMDL reported 1 per-track error(s) even though the process exited 0"
        ));
    }

    // ----------------------------------------------------------
    // GAMDL music-video cover-template bug detector tests
    // ----------------------------------------------------------

    #[test]
    fn is_gamdl_mv_cover_template_bug_recognises_url_encoded_placeholders() {
        // Captured user evidence (2026-05-02) — httpx percent-encoded the URL:
        let msg = "httpx.HTTPStatusError: Client error '400 Bad Request' for url 'https://a1.mzstatic.com/Video221/v4/78/43/07/78430707-4e2a-0d51-0fb0-c49607dfe652/1968719474350101.jpg/%7Bw%7Dx%7Bh%7Dmv.jpg'";
        assert!(is_gamdl_mv_cover_template_bug(msg));
    }

    #[test]
    fn is_gamdl_mv_cover_template_bug_recognises_raw_placeholders() {
        // Defensive: same shape with raw `{w}x{h}` (e.g. if a future
        // GAMDL version skips the percent-encoding pass).
        let msg = "Client error '400 Bad Request' for url 'https://a1.mzstatic.com/Video112/v4/abc/{w}x{h}mv.jpg'";
        assert!(is_gamdl_mv_cover_template_bug(msg));
    }

    #[test]
    fn is_gamdl_mv_cover_template_bug_requires_all_three_signals() {
        // 400 alone is not enough — many things can 400.
        assert!(!is_gamdl_mv_cover_template_bug("400 Bad Request"));
        // Video URL alone with no 400 isn't the bug shape.
        assert!(!is_gamdl_mv_cover_template_bug(
            "200 OK from mzstatic.com/Video221"
        ));
        // 400 + Video URL but with substituted dimensions = a different bug.
        assert!(!is_gamdl_mv_cover_template_bug(
            "400 Bad Request for url https://a1.mzstatic.com/Video221/v4/abc/1920x1080mv.jpg"
        ));
    }

    #[test]
    fn is_gamdl_mv_cover_template_bug_rejects_storefront_404_shape() {
        // Storefront mismatch is a different bug — must not double-classify.
        let msg = r#"gamdl.api.exceptions.GamdlApiResponseError: Error fetching from AMP API (Status code: 404): {"errors":[{"id":"X","title":"Resource Not Found"}]}"#;
        assert!(!is_gamdl_mv_cover_template_bug(msg));
    }

    /// Pins the real, shipped wording of the music-video cover-art bug
    /// message against `GAMDL_BUG_MARKER` (#1231). This is the test the
    /// task asked for: a drift between this message and the frontend's
    /// `isGamdlBug()` (`src/components/common/ErrorMessageDisplay.tsx`)
    /// must fail here first, not go unnoticed the way it did before
    /// #1231 — nothing in the backend ever started with the string the
    /// frontend was checking for, so the "Report this bug to GAMDL"
    /// option could never appear.
    #[test]
    fn gamdl_mv_cover_template_bug_message_starts_with_the_marker() {
        let msg = gamdl_mv_cover_template_bug_message(3);
        assert!(
            msg.starts_with(GAMDL_BUG_MARKER),
            "expected the message to start with {GAMDL_BUG_MARKER:?}, got: {msg:?}"
        );
        // The rest of the sentence still needs to survive — the marker
        // must not have eaten the useful detail.
        assert!(msg.contains("3 track(s)"));
        assert!(msg.contains("glomatico/gamdl/issues"));
    }

    #[test]
    fn parses_structlog_wrapped_error_line() {
        // GAMDL v3.0 migrated to structlog: every user-facing log line
        // is rendered via `cli/utils.py::custom_structlog_formatter` as
        // `[LEVEL    HH:MM:SS] message`. The `[ERROR ...]` wrapper used
        // to cause Priority 4 to miss real errors, downgrading them to
        // `Unknown` in the activity log (Priority 7 only matches the
        // word "error" when combined with "failed"/"exception"/etc.).
        //
        // The regex captures everything after the `Error` prefix, so
        // the captured message is `processing "...": 404 Not Found`.
        // The URL and the reason ("404 Not Found") must survive — they
        // are what `classify_error` and the activity log display keys on.
        let line = r#"[ERROR    12:34:56] Error processing "https://music.apple.com/us/album/...": 404 Not Found"#;
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { message } => {
                assert!(
                    message.contains("music.apple.com") && message.contains("404 Not Found"),
                    "Expected the structlog prefix + `Error` keyword to be \
                     stripped while URL and reason are preserved. \
                     Got: {message}"
                );
            }
            other => panic!("Expected Error, got {other:?}"),
        }
    }

    #[test]
    fn parses_structlog_wrapped_error_variable_spacing() {
        // Structlog's level field is left-padded to 8 chars via
        // `f"[{level:<8} {timestamp}]"`. "ERROR" is 5 chars and gets
        // three trailing spaces, "INFO" is 4 and gets four — the regex
        // must tolerate the variable width.
        let line = "[ERROR    09:01:02] ERROR: cookies file not found";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { message } => {
                assert!(
                    message.contains("cookies file not found"),
                    "Expected structlog + embedded ERROR: prefix to be \
                     stripped. Got: {message}"
                );
            }
            other => panic!("Expected Error, got {other:?}"),
        }
    }

    // ----------------------------------------------------------
    // parse_gamdl_output: Processing steps
    // ----------------------------------------------------------

    #[test]
    fn parses_remuxing_step() {
        let line = "Remuxing to M4A";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::ProcessingStep { step } => {
                assert_eq!(step, "Remuxing to M4A");
            }
            other => panic!("Expected ProcessingStep, got {:?}", other),
        }
    }

    #[test]
    fn parses_tagging_step() {
        let line = "Tagging track 5 of 12";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::ProcessingStep { step } => {
                assert!(step.starts_with("Tagging"));
            }
            other => panic!("Expected ProcessingStep, got {:?}", other),
        }
    }

    #[test]
    fn parses_decrypting_step() {
        let line = "Decrypting with mp4decrypt";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::ProcessingStep { step } => {
                assert!(step.starts_with("Decrypting"));
            }
            other => panic!("Expected ProcessingStep, got {:?}", other),
        }
    }

    // ----------------------------------------------------------
    // parse_gamdl_output: Completion
    // ----------------------------------------------------------

    #[test]
    fn parses_saved_to_path() {
        let line = "Saved to: /path/to/output/song.m4a";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Complete { path } => {
                assert_eq!(path, "/path/to/output/song.m4a");
            }
            other => panic!("Expected Complete, got {:?}", other),
        }
    }

    #[test]
    fn parses_saved_to_case_insensitive() {
        let line = "SAVED TO /another/path.m4a";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Complete { path } => {
                assert_eq!(path, "/another/path.m4a");
            }
            other => panic!("Expected Complete, got {:?}", other),
        }
    }

    // ----------------------------------------------------------
    // parse_gamdl_output: Unknown
    // ----------------------------------------------------------

    #[test]
    fn returns_unknown_for_unrecognized_line() {
        let line = "Some random log output that doesn't match anything";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Unknown { raw } => {
                assert_eq!(raw, line);
            }
            other => panic!("Expected Unknown, got {:?}", other),
        }
    }

    #[test]
    fn returns_unknown_for_empty_line() {
        match parse_gamdl_output("") {
            GamdlOutputEvent::Unknown { raw } => {
                assert_eq!(raw, "");
            }
            other => panic!("Expected Unknown, got {:?}", other),
        }
    }

    #[test]
    fn trims_whitespace_before_parsing() {
        let line = "  Remuxing to M4A  ";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::ProcessingStep { step } => {
                assert_eq!(step, "Remuxing to M4A");
            }
            other => panic!("Expected ProcessingStep, got {:?}", other),
        }
    }

    // ----------------------------------------------------------
    // is_codec_error
    // ----------------------------------------------------------

    #[test]
    fn detects_codec_not_available() {
        assert!(is_codec_error("Codec not available for this track"));
    }

    #[test]
    fn detects_no_matching_codec() {
        assert!(is_codec_error("No matching codec found"));
    }

    #[test]
    fn detects_format_not_available() {
        assert!(is_codec_error("Format not available: alac"));
    }

    #[test]
    fn detects_drm_error() {
        assert!(is_codec_error("DRM protected content cannot be processed"));
    }

    #[test]
    fn does_not_detect_network_error_as_codec() {
        assert!(!is_codec_error("Network timeout occurred"));
    }

    #[test]
    fn does_not_detect_auth_error_as_codec() {
        assert!(!is_codec_error("Cookie authentication failed"));
    }

    // ----------------------------------------------------------
    // is_io_error
    // ----------------------------------------------------------

    #[test]
    fn detects_macos_timeout_error() {
        assert!(is_io_error(
            "TimeoutError: [Errno 60] Operation timed out: '/path/to/Cover.jpg'"
        ));
    }

    #[test]
    fn detects_errno_60() {
        assert!(is_io_error("[Errno 60] Operation timed out"));
    }

    #[test]
    fn detects_disk_full() {
        assert!(is_io_error("No space left on device"));
    }

    #[test]
    fn detects_read_only_fs() {
        assert!(is_io_error("Read-only file system: '/mnt/external'"));
    }

    #[test]
    fn detects_generic_io_error() {
        assert!(is_io_error("Input/output error writing file"));
    }

    #[test]
    fn does_not_detect_network_as_io() {
        assert!(!is_io_error("Network timeout"));
    }

    #[test]
    fn does_not_detect_codec_as_io() {
        assert!(!is_io_error("Codec not available"));
    }

    // ----------------------------------------------------------
    // classify_error
    // ----------------------------------------------------------

    #[test]
    fn classifies_auth_errors() {
        assert_eq!(classify_error("Cookie file expired"), "auth");
        assert_eq!(classify_error("Authentication failed"), "auth");
        assert_eq!(classify_error("Login required"), "auth");
    }

    #[test]
    fn classifies_gamdl_v3_7_1_ytdlp_runtime_errors_as_network() {
        // GAMDL v3.7.1 (upstream commit `1d00e74`) refactored the yt-dlp
        // call path to use HlsFD / HttpFD directly and raise bare
        // RuntimeError strings on failure. Both error shapes must
        // classify as network so the retry-on-network loop engages
        // and the user sees "Check your connection" guidance, not the
        // generic "unknown" fallback.
        assert_eq!(
            classify_error("RuntimeError: yt-dlp HLS download failed"),
            "network"
        );
        assert_eq!(classify_error("yt-dlp HTTP download failed"), "network");
        // Surface-form variations (different case + extra surrounding context).
        assert_eq!(
            classify_error("error: yt-dlp HLS download failed during music-video fetch"),
            "network"
        );
    }

    #[test]
    fn classifies_gamdl_playlist_title_keyerror() {
        // The exact traceback signature captured 2026-04-23 during
        // #547 scenario 4 repro (#588). Must route to the dedicated
        // category, not fall through to "unknown".
        let stderr = "Traceback (most recent call last):\n\
            File \".../gamdl/downloader/downloader_base.py\", line 377, in get_playlist_file_path\n\
            formatted_part = CustomStringFormatter().format(\n\
            KeyError: 'title'";
        assert_eq!(classify_error(stderr), "playlist_title_keyerror");
    }

    #[test]
    fn classifies_unrelated_keyerror_title_as_unknown() {
        // Regression canary: a `KeyError: 'title'` without the
        // playlist-renderer frame must NOT be mis-classified as a
        // playlist bug. Some unrelated upstream code path could
        // legitimately raise the same error with a different cause.
        let stderr = "KeyError: 'title' in unrelated module";
        assert_eq!(classify_error(stderr), "unknown");
    }

    #[test]
    fn classifies_gamdl_library_webplayback_keyerror() {
        // The traceback signature captured 2026-04-23 during #546
        // scenario 1 repro on a personal-library album URL (#570).
        // GAMDL's `interface_song.py:179` unconditionally dereferences
        // `webplayback["songList"][0]…`, but the library endpoint
        // returns a different response shape — raises
        // `KeyError: 'songList'` on every library track. Must route
        // to the dedicated category so users get an actionable error.
        let stderr = "Traceback (most recent call last):\n\
            File \".../gamdl/interface/interface_song.py\", line 179, in get_tags\n\
            webplayback_metadata = webplayback[\"songList\"][0][\"assets\"][0][\"metadata\"]\n\
            KeyError: 'songList'";
        assert_eq!(classify_error(stderr), "library_webplayback_keyerror");
    }

    #[test]
    fn classifies_unrelated_keyerror_songlist_as_unknown() {
        // Regression canary: a `KeyError: 'songList'` without the
        // `interface_song` / `webplayback` frame must NOT be
        // misclassified as the library-URL bug. Some unrelated
        // upstream code could raise the same key error.
        let stderr = "KeyError: 'songList' in unrelated module";
        assert_eq!(classify_error(stderr), "unknown");
    }

    #[test]
    fn playlist_keyerror_guidance_points_users_upstream() {
        // Users hitting this should be told (a) it's a known limitation
        // and (b) where to escalate — not just "check the log".
        let guidance = error_guidance("playlist_title_keyerror");
        assert!(guidance.contains("Apple Music Classical"));
        assert!(guidance.contains("glomatico/gamdl"));
    }

    #[test]
    fn detects_media_not_streamable_error() {
        // The bare exception message from `GamdlInterfaceMediaNotStreamableError`,
        // as it appears in stderr after the GAMDL 3.7.2 (songs) / 3.7.3
        // (music-videos) defensive `.get("playParams", {})` fix routes
        // unstreamable items through the proper streamable check.
        assert!(is_media_not_streamable_error(
            "GamdlInterfaceMediaNotStreamableError: Media is not streamable: 1234567890"
        ));
        // Also matches the bare message extracted by `extract_python_exception`.
        assert!(is_media_not_streamable_error(
            "Media is not streamable: 1568443843"
        ));
        // Case-insensitive — should match even when nested in a traceback
        // with mixed casing or wrapped log decoration.
        assert!(is_media_not_streamable_error(
            "ERROR    12:34:56 Media is not streamable: 999"
        ));
    }

    #[test]
    fn does_not_misclassify_streamable_phrasing() {
        // Defensive guard: matcher must not collide with messages that
        // talk about streamability in a different sense (e.g. health
        // checks reporting on stream availability or future GAMDL log
        // lines that mention "streamable" as a noun-adjective).
        assert!(!is_media_not_streamable_error("Media is streamable"));
        assert!(!is_media_not_streamable_error(
            "Checking whether the media stream is available"
        ));
    }

    #[test]
    fn classifies_media_not_streamable_error() {
        // GAMDL 3.7.2 (songs) — defensive playParams access lets the
        // existing streamable check fire reliably; the surfaced error
        // must route to its own bucket so the user sees the dedicated
        // "removed / region-locked / library-only" guidance instead of
        // the generic `unknown` fallback.
        let stderr = "GamdlInterfaceMediaNotStreamableError: Media is not streamable: 1568443843";
        assert_eq!(classify_error(stderr), "media_not_streamable");
    }

    #[test]
    fn classifies_music_video_not_streamable_error() {
        // Same shape for music-videos after the 3.7.3 defensive fix.
        // `media.is_library = true` branch also raises this exception
        // class (`music_video.py:456`).
        let stderr = "gamdl.interface.exceptions.GamdlInterfaceMediaNotStreamableError: Media is not streamable: 1568443895";
        assert_eq!(classify_error(stderr), "media_not_streamable");
    }

    #[test]
    fn media_not_streamable_takes_precedence_over_not_found() {
        // The error string contains neither "not found" nor "404", but
        // even if the wider exception text happens to include "not found"
        // we want the specific `media_not_streamable` classification —
        // the bucket order is asserted here to guard against future
        // re-ordering regressions.
        let stderr = "Media is not streamable: 9876 — content not found in catalog";
        assert_eq!(classify_error(stderr), "media_not_streamable");
    }

    #[test]
    fn media_not_streamable_guidance_is_actionable() {
        // Users hitting this should know the content can't be played —
        // not retried, not codec-swapped — and what to try instead.
        let guidance = error_guidance("media_not_streamable");
        assert!(guidance.contains("storefront") || guidance.contains("region"));
        assert!(guidance.contains("removed") || guidance.contains("library"));
    }

    #[test]
    fn detects_wrapper_version_mismatch_forward_skew() {
        // GAMDL 3.8.2 exits immediately at CLI startup when wrapper-v2
        // reports anything other than "0.0.2" from `GET /me`.
        assert!(is_wrapper_version_mismatch_error(
            "Unsupported wrapper-v2 API version. gamdl requires wrapper-v2 0.0.2"
        ));
        // Case-insensitive — should match regardless of log wrapping.
        assert!(is_wrapper_version_mismatch_error(
            "ERROR    12:34:56 Unsupported wrapper-v2 API version. gamdl requires wrapper-v2 0.0.2"
        ));
    }

    #[test]
    fn detects_wrapper_version_mismatch_reverse_skew() {
        // GAMDL <= 3.8.1 still calls the HTTP `POST /decrypt` endpoint,
        // which wrapper-v2 0.0.2 removed in favour of a native TCP
        // protocol — surfaces as a 404 against that path.
        assert!(is_wrapper_version_mismatch_error(
            "wrapper-v2: POST /decrypt failed HTTP 404"
        ));
        assert!(is_wrapper_version_mismatch_error(
            "httpx.HTTPStatusError: Client error '404 Not Found' for url 'http://127.0.0.1:10020/decrypt'"
        ));
    }

    #[test]
    fn does_not_misclassify_unrelated_errors_as_wrapper_version_mismatch() {
        // A generic 404 with no `/decrypt` in it must not match — this
        // is what routes ordinary "content not found" errors to the
        // `not_found` bucket instead.
        assert!(!is_wrapper_version_mismatch_error("404 Not Found"));
        // `/decrypt` alone (e.g. a successful decrypt log line) must
        // not match without an accompanying 404.
        assert!(!is_wrapper_version_mismatch_error(
            "Connecting to wrapper-v2 /decrypt endpoint"
        ));
        assert!(!is_wrapper_version_mismatch_error(
            "wrapper-v2 API version supported"
        ));
    }

    #[test]
    fn classifies_wrapper_version_mismatch_forward_skew() {
        let stderr = "Unsupported wrapper-v2 API version. gamdl requires wrapper-v2 0.0.2";
        assert_eq!(classify_error(stderr), "wrapper_version_mismatch");
    }

    #[test]
    fn classifies_wrapper_version_mismatch_reverse_skew() {
        let stderr = "wrapper-v2: POST /decrypt failed HTTP 404";
        assert_eq!(classify_error(stderr), "wrapper_version_mismatch");
    }

    #[test]
    fn wrapper_version_mismatch_takes_precedence_over_not_found() {
        // The message also contains a generic "not found"-ish token —
        // the bucket order is asserted here to guard against future
        // re-ordering regressions putting the generic `not_found`
        // classification ahead of the specific version-mismatch one.
        let stderr =
            "Unsupported wrapper-v2 API version. gamdl requires wrapper-v2 0.0.2 — resource not found";
        assert_eq!(classify_error(stderr), "wrapper_version_mismatch");
    }

    #[test]
    fn wrapper_version_mismatch_guidance_is_actionable() {
        // Users hitting this should be told to line the two projects'
        // versions up, not to retry or swap codecs, and the advice must
        // name every era, not just the older ones.
        let guidance = error_guidance("wrapper_version_mismatch");
        assert!(guidance.contains("go together"));
        assert!(guidance.contains("1.0.0"));
        assert!(guidance.contains("0.0.2"));
        assert!(guidance.contains("0.0.1"));
        // With the installed GAMDL's own requirement known, it is named.
        let specific = error_guidance_for_wrapper("wrapper_version_mismatch", Some("1.0.0"));
        assert!(specific.contains("needs Wrapper v2 1.0.0"));
        let session = error_guidance_for_wrapper("wrapper_session_failed", Some("0.0.2"));
        assert!(session.contains("Wrapper v2 0.0.2"));
        // Other kinds are unchanged by the requirement.
        assert_eq!(
            error_guidance_for_wrapper("io", Some("1.0.0")),
            error_guidance("io")
        );
    }

    /// The exact wording of each 4.0.2 / 4.1.1 wrapper message, read from
    /// GAMDL's source (`api/wrapper.py`, `native/src/decrypt.rs`,
    /// `cli/commands/input_urls.py`).
    #[test]
    fn sorts_gamdl_4_wrapper_and_link_file_messages() {
        let cases: &[(&str, &str)] = &[
            (
                "Unsupported wrapper API version (expected 0.0.2)",
                "wrapper_version_mismatch",
            ),
            (
                "Unsupported Wrapper v2 version: 0.0.2. Gamdl requires Wrapper v2 1.0.0.",
                "wrapper_version_mismatch",
            ),
            (
                "Unsupported Wrapper v2 protocol version: 2. Gamdl requires protocol 1.",
                "wrapper_version_mismatch",
            ),
            (
                "Unsupported Wrapper v2 architecture: mips. Supported architectures: x86_64, arm64-v8a.",
                "wrapper_version_mismatch",
            ),
            (
                "Unsupported Wrapper v2 Temari profile: x. Expected apple-music-1109-arm64-v8a for arm64-v8a.",
                "wrapper_version_mismatch",
            ),
            ("Invalid Wrapper v2 /info response", "wrapper_version_mismatch"),
            (
                "Wrapper v2 does not support Temari contexts",
                "wrapper_version_mismatch",
            ),
            (
                "Unsupported Wrapper v2 context format: x. Expected temari.",
                "wrapper_version_mismatch",
            ),
            (
                "Unsupported Wrapper v2 decryption mode: x. Expected client_side.",
                "wrapper_version_mismatch",
            ),
            (
                "Wrapper returned an incompatible Temari context",
                "wrapper_version_mismatch",
            ),
            ("Wrapper requires a two-factor code", "wrapper_sign_in_needed"),
            (
                "Wrapper requires a two-factor authentication code",
                "wrapper_sign_in_needed",
            ),
            (
                "Wrapper two-factor authentication failed",
                "wrapper_sign_in_needed",
            ),
            ("Wrapper login failed", "wrapper_sign_in_needed"),
            (
                "Temari returned encrypted samples unchanged",
                "wrapper_session_failed",
            ),
            (
                "Invalid URL or file containing URLs not found: song.txt",
                "unknown",
            ),
            ("Could not read URL file: links.txt", "unknown"),
            ("Invalid URL or ISRC in links.txt at line 3", "unknown"),
            ("No URLs or ISRCs found in file: links.txt", "unknown"),
        ];
        for (message, expected) in cases {
            assert_eq!(classify_error(message), *expected, "{message}");
            // The same text behind a label, the way 4.x prints it.
            let labelled = format!("Session: {message}");
            assert_eq!(
                classify_error(gamdl_v4_error_core(&labelled)),
                *expected,
                "{labelled}"
            );
        }
    }

    #[test]
    fn an_unreachable_wrapper_has_its_own_category_before_the_session_wording() {
        // GAMDL 4.1.3's own sentence (`cli/session.py`, `_auth_error`).
        let real = "Unable to connect. Check the wrapper address and your connection.";
        assert_eq!(classify_error(real), "wrapper_unreachable");
        assert_eq!(
            classify_error(&format!("Session: {real}")),
            "wrapper_unreachable"
        );
        // GAMDL 3 has no fixed sentence: a refused connection naming the wrapper.
        assert_eq!(
            classify_error("httpx.ConnectError: wrapper at 127.0.0.1: connection refused"),
            "wrapper_unreachable"
        );
        // Not the neighbours.
        assert_eq!(
            classify_error("Wrapper login failed"),
            "wrapper_sign_in_needed"
        );
        assert_eq!(classify_error("connection refused"), "network");
        assert!(error_guidance("wrapper_unreachable").contains("Wrapper URL"));
    }

    #[test]
    fn session_failures_with_the_wrapper_on_are_wrapper_problems() {
        let cases: &[(&str, &str)] = &[
            (
                "Session: Apple Music or wrapper request failed (HTTP 404)",
                "wrapper_session_failed",
            ),
            (
                "Session: Apple Music or wrapper request failed (HTTP 502)",
                "wrapper_session_failed",
            ),
            (
                "Session: Unexpected Apple Music or wrapper API response (GamdlApiResponseError)",
                "wrapper_session_failed",
            ),
            (
                "Session: Authentication failed (check cookies or wrapper login)",
                "wrapper_sign_in_needed",
            ),
            // The real signed-out line on 4.0.2 and 4.1.1 (no keyboard to
            // answer GAMDL's sign-in prompt).
            (
                "Session: Apple ID: requires an interactive terminal",
                "wrapper_sign_in_needed",
            ),
            (
                "Session: Password: requires an interactive terminal",
                "wrapper_sign_in_needed",
            ),
            (
                "Session: Two-factor authentication code: requires an interactive terminal",
                "wrapper_sign_in_needed",
            ),
        ];
        for (message, expected) in cases {
            let core = gamdl_v4_error_core(message);
            assert_eq!(
                classify_gamdl_v4_session_failure(message, core, true),
                Some(*expected),
                "{message}"
            );
            // Without the wrapper the ordinary sorting is left alone.
            assert_eq!(
                classify_gamdl_v4_session_failure(message, core, false),
                None,
                "{message}"
            );
        }
        // A failure for one song, a network failure and a non-session line
        // are not touched.
        for message in [
            "Some Song: Apple Music or wrapper request failed (HTTP 404)",
            "Session: Network request failed",
            "Session: Media is unavailable in this storefront",
            // Other prompts are not the sign-in.
            "Session: Stream selection requires an interactive terminal",
        ] {
            let core = gamdl_v4_error_core(message);
            assert_eq!(
                classify_gamdl_v4_session_failure(message, core, true),
                None,
                "{message}"
            );
        }
    }

    #[test]
    fn wrapper_problems_are_never_codec_problems() {
        // The format-fallback loop runs only for "codec"; none of these
        // may land there, or every format is tried against the same fault.
        for message in [
            "Unsupported Wrapper v2 version: 0.0.2. Gamdl requires Wrapper v2 1.0.0.",
            "Wrapper requires a two-factor code",
            "Temari returned encrypted samples unchanged",
            "Session: Apple Music or wrapper request failed (HTTP 404)",
        ] {
            assert_ne!(classify_error(message), "codec", "{message}");
        }
    }

    #[test]
    fn classifies_io_errors() {
        // macOS CloudMounter timeout (the exact error from the user's test)
        assert_eq!(
            classify_error("TimeoutError: [Errno 60] Operation timed out: '/path/Cover.jpg'"),
            "io"
        );
        // Disk full
        assert_eq!(classify_error("No space left on device"), "io");
        // Read-only filesystem
        assert_eq!(classify_error("Read-only file system"), "io");
        // Generic I/O error
        assert_eq!(classify_error("Input/output error"), "io");
        // NFS stale handle
        assert_eq!(classify_error("Stale file handle"), "io");
    }

    #[test]
    fn classifies_network_errors() {
        assert_eq!(classify_error("Network timeout"), "network");
        assert_eq!(classify_error("Connection refused"), "network");
        assert_eq!(classify_error("DNS resolution failed"), "network");
        // Python httpx/httpcore exceptions from wrapper connectivity issues
        assert_eq!(
            classify_error("httpx.ConnectError: [Errno 61] Connection refused"),
            "network"
        );
        assert_eq!(
            classify_error("httpcore.ConnectError: All connection attempts failed"),
            "network"
        );
        assert_eq!(classify_error("httpx.ConnectTimeout: timed out"), "network");
        // Bare ConnectError without message context
        assert_eq!(classify_error("httpcore.ConnectError:"), "network");
        // "timed out" without "operation" prefix (network, not IO)
        assert_eq!(classify_error("Read timed out"), "network");
        // Raw traceback frame line containing httpx library path — the exact
        // error from the user's screenshot when wrapper is unreachable
        assert_eq!(
            classify_error(
                r#"File "/Users/user/Library/Application Support/io.github.meedyadl/python/lib/python3.12/site-packages/httpx/_transports/default.py", line 118, in map_httpcore_exceptions"#
            ),
            "network"
        );
        // httpcore frame line
        assert_eq!(
            classify_error(
                r#"File "/path/to/httpcore/_exceptions.py", line 10, in map_exceptions"#
            ),
            "network"
        );
    }

    #[test]
    fn classifies_codec_errors() {
        assert_eq!(classify_error("Codec not available"), "codec");
        assert_eq!(classify_error("No matching codec"), "codec");
    }

    #[test]
    fn classifies_not_found_errors() {
        assert_eq!(classify_error("Resource not found"), "not_found");
        assert_eq!(classify_error("HTTP 404 error"), "not_found");
    }

    #[test]
    fn classifies_rate_limit_errors() {
        assert_eq!(classify_error("Rate limit exceeded"), "rate_limit");
        assert_eq!(classify_error("HTTP 429 too many requests"), "rate_limit");
        // The upstream gamdl#306 shape: a 429 on the license-exchange endpoint
        // must classify as rate_limit (429 wins over the license-declined
        // branch), so the queue-pause guard fires.
        assert_eq!(
            classify_error("Error fetching license exchange data (Status code: 429)"),
            "rate_limit"
        );
    }

    #[test]
    fn classifies_non_429_license_refusal_as_license_declined() {
        // gamdl#307: Apple refused a license for one track with a non-429 status.
        assert_eq!(
            classify_error(
                "Error fetching license exchange data (Status code: 200): {\"status\":-1002}"
            ),
            "license_declined"
        );
        // Guidance must exist and NOT claim it's a rate limit.
        let g = error_guidance("license_declined");
        assert!(g.to_lowercase().contains("license"));
        assert!(g.to_lowercase().contains("not a rate limit"));
    }

    #[test]
    fn classifies_transient_temp_permission_denied() {
        // gamdl#323: EACCES on GAMDL's temp staging file = transient AV/indexer lock.
        let temp = "mutagen.MutagenError: [Errno 13] Permission denied: \
                    'C:/Users/x/AppData/Local/Temp/gamdl_temp_abc/track_staged.m4a'";
        assert_eq!(classify_error(temp), "io_transient");
        // Persistent EACCES elsewhere (output dir) stays io — NOT retried.
        assert_eq!(
            classify_error("[Errno 13] Permission denied: '/Volumes/Music/out.m4a'"),
            "io"
        );
        assert!(error_guidance("io_transient")
            .to_lowercase()
            .contains("antivirus"));
    }

    #[test]
    fn classifies_wrapper_decrypt_unavailable() {
        // gamdl#319: daemon up + authenticated but FairPlay not ready.
        assert_eq!(
            classify_error("OSError: wrapper-v2: decrypt unavailable (503)"),
            "wrapper_decrypt_unavailable"
        );
        let g = error_guidance("wrapper_decrypt_unavailable");
        assert!(g.to_lowercase().contains("restart"));
        assert!(g.to_lowercase().contains("aac-web"));
    }

    #[test]
    fn classifies_tool_errors() {
        assert_eq!(classify_error("FFmpeg process crashed"), "tool");
        assert_eq!(classify_error("mp4decrypt returned error"), "tool");
    }

    #[test]
    fn classifies_unknown_errors() {
        assert_eq!(classify_error("Something completely unexpected"), "unknown");
    }

    // ---- Python exception line detection (Priority 4b) ----

    #[test]
    fn parses_python_type_error() {
        let line = "TypeError: 'NoneType' object has no attribute 'foo'";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { message } => {
                assert!(message.contains("TypeError"));
            }
            other => panic!("Expected Error, got {:?}", other),
        }
    }

    #[test]
    fn parses_python_value_error() {
        let line = "ValueError: invalid literal for int() with base 10: 'abc'";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { message } => {
                assert!(message.contains("ValueError"));
            }
            other => panic!("Expected Error, got {:?}", other),
        }
    }

    #[test]
    fn parses_python_key_error() {
        let line = "KeyError: 'missing_key'";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { message } => {
                assert!(message.contains("KeyError"));
            }
            other => panic!("Expected Error, got {:?}", other),
        }
    }

    #[test]
    fn parses_dotted_python_exception() {
        let line = "requests.exceptions.HTTPError: 403 Client Error";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { message } => {
                assert!(message.contains("HTTPError"));
            }
            other => panic!("Expected Error, got {:?}", other),
        }
    }

    #[test]
    fn parses_bare_exception_without_message() {
        // A bare exception class name (no colon/message) should still match
        // if it ends with "Error" or "Exception"
        let line = "RuntimeError";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { message } => {
                assert_eq!(message, "RuntimeError");
            }
            other => panic!("Expected Error, got {:?}", other),
        }
    }

    #[test]
    fn does_not_match_non_exception_line() {
        // A regular lowercase word should not match the Python exception regex
        let line = "downloading file from server";
        if let GamdlOutputEvent::Error { .. } = parse_gamdl_output(line) {
            panic!("Should not match as Python exception");
        }
    }

    #[test]
    fn traceback_frame_not_captured_as_error() {
        // Python traceback frame lines start with `File "` and should NOT be
        // captured as Error events, even when they contain "exception" in a
        // function name (e.g., `map_httpcore_exceptions`). These are stack
        // frames, not error messages.
        let line =
            r#"File "/path/to/httpx/_transports/default.py", line 118, in map_httpcore_exceptions"#;
        if let GamdlOutputEvent::Error { .. } = parse_gamdl_output(line) {
            panic!("Traceback frame should not be captured as Error");
        }
    }

    #[test]
    fn traceback_frame_with_indentation_not_captured() {
        // Same as above but with leading whitespace (how it appears in actual tracebacks)
        let line = r#"  File "/path/to/httpcore/_exceptions.py", line 10, in map_exceptions"#;
        if let GamdlOutputEvent::Error { .. } = parse_gamdl_output(line) {
            panic!("Indented traceback frame should not be captured as Error");
        }
    }

    // ----------------------------------------------------------
    // GAMDL companion-soft-error helpers
    // ----------------------------------------------------------

    #[test]
    fn parse_gamdl_error_count_finds_summary() {
        let output = "[INFO  21:57:04] Starting Gamdl 2.9.3\n\
                      [ERROR 21:57:04] [Track 1/1] Error downloading \"PSYCHO\"\n\
                      [INFO  21:57:04] Finished with 1 error(s)\n";
        assert_eq!(parse_gamdl_error_count(output), Some(1));
    }

    #[test]
    fn parse_gamdl_error_count_zero() {
        let output = "[INFO 12:00:00] Finished with 0 error(s)\n";
        assert_eq!(parse_gamdl_error_count(output), Some(0));
    }

    #[test]
    fn parse_gamdl_error_count_missing_returns_none() {
        let output = "[INFO 12:00:00] Starting Gamdl 2.9.3\n";
        assert_eq!(parse_gamdl_error_count(output), None);
    }

    #[test]
    fn classify_gamdl_traceback_recognises_audio_track_none() {
        let trace = "Traceback (most recent call last):\n  \
                     File \"downloader_song.py\", line 90, in get_download_item\n    \
                     if download_item.stream_info.audio_track.legacy:\n\
                     AttributeError: 'NoneType' object has no attribute 'audio_track'";
        let msg = classify_gamdl_traceback(trace).expect("should be classified");
        assert!(msg.contains("not available"));
    }

    #[test]
    fn classify_gamdl_traceback_unknown_returns_none() {
        let trace = "Traceback (most recent call last):\n\
                     KeyError: 'foo'";
        assert!(classify_gamdl_traceback(trace).is_none());
    }

    // ======================================================================
    // GAMDL v3.0 output fixtures — derived from real live-fire capture data
    // ======================================================================
    //
    // The happy-path, bracketed-track-error, and double-traceback fixtures
    // are verbatim transcriptions of stderr from a v3.0 run on macOS
    // (2026-04-23, see #521 capture comment). The codec-skip fixture is
    // still synthetic — no capture exercised a real codec-unavailable
    // scenario (all four captures errored pre-download on cover-fetch or
    // catalog 404). The wording for `Skipping "{title}": {e}` comes from
    // upstream source at `cli/cli.py`.
    //
    // Key v3.0 formatting patterns verified against real output:
    //
    //   * `cli/utils.py::custom_structlog_formatter` pads the level name
    //     to 8 characters: `[INFO     HH:MM:SS]`, `[WARNING  HH:MM:SS]`,
    //     `[ERROR    HH:MM:SS]`.
    //   * Per-URL/per-track context prefixes have an internal-padded form:
    //     `[URL   1/1  ]`, `[Track   1/14 ]`, `[Track   2/4  ]`.
    //   * Track-scoped errors stack TWO bracket groups:
    //     `[ERROR    HH:MM:SS] [Track   N/M ] Error downloading "Title"`.
    //   * When a previous exception is re-raised, Python emits the marker:
    //     `During handling of the above exception, another exception occurred:`
    //     followed by a second traceback.
    //   * The final line is always `[INFO     HH:MM:SS] Finished with N error(s)`.
    //   * Startup line is `[INFO     HH:MM:SS] Starting Gamdl 3.0`
    //     (just major.minor, no patch).

    /// Happy-path album download — structlog INFO lines only.
    ///
    /// Uses the real v3.0 formatting verified from capture data:
    /// `Starting Gamdl 3.0`, `[URL   1/1  ]` prefix, `[Track   N/M ]` prefix.
    const FIXTURE_V3_SUCCESSFUL_ALBUM: &str =
        "[INFO     12:00:00] Starting Gamdl 3.0\n\
         [INFO     12:00:01] [URL   1/1  ] Processing \"https://music.apple.com/us/album/example/1234567890\"\n\
         [INFO     12:00:02] [Track   1/2  ] Downloading \"Track One\"\n\
         [INFO     12:00:05] [Track   2/2  ] Downloading \"Track Two\"\n\
         [INFO     12:00:08] Finished with 0 error(s)\n";

    /// Codec-skip scenario — triggers gap-fill retry in
    /// `download_queue::count_codec_skip_warnings`. Structlog prefixes
    /// every warning. Exact wording inherited from the exception raised
    /// by the downloader when a requested codec isn't offered.
    ///
    /// NOTE: still synthetic as of 2026-04-23 (#521). The live-fire
    /// captures all errored on cover-fetch or catalog 404 before
    /// reaching a track-download stage, so we haven't verified the exact
    /// `Skipping "..."` wording against a real v3.0 run.
    const FIXTURE_V3_CODEC_SKIPS: &str =
        "[INFO     12:10:00] [URL   1/1  ] Processing \"https://music.apple.com/us/album/example/1234567890\"\n\
         [WARNING  12:10:01] You have chosen an experimental song codec without enabling wrapper. They're not guaranteed to work due to API limitations.\n\
         [INFO     12:10:02] [Track   1/4  ] Downloading \"Track One\"\n\
         [WARNING  12:10:05] [Track   2/4  ] Skipping \"Track Two\": Requested format is not available\n\
         [INFO     12:10:06] [Track   3/4  ] Downloading \"Track Three\"\n\
         [WARNING  12:10:09] [Track   4/4  ] Skipping \"Track Four\": Requested format is not available\n\
         [INFO     12:10:10] Finished with 2 error(s)\n";

    /// Auth / URL error — 404 from the Apple Music catalog, as a
    /// nested-exception traceback. Real v3.0 capture data (#521,
    /// Capture D, 2026-04-23).
    ///
    /// Two distinctive features only present in real v3.0:
    ///   1. The error line carries a `[Track   1/1  ]` bracketed infix
    ///      between the structlog banner and `Error downloading`.
    ///   2. `During handling of the above exception, another exception
    ///      occurred:` boundary between an httpx 404 and the wrapping
    ///      `GamdlApiResponseError`.
    const FIXTURE_V3_AUTH_ERROR: &str = concat!(
        "[INFO     12:20:00] Starting Gamdl 3.0\n",
        "[WARNING  12:20:01] You have chosen an experimental song codec without enabling wrapper. They're not guaranteed to work due to API limitations.\n",
        "[INFO     12:20:01] [URL   1/1  ] Processing \"https://music.apple.com/gb/album/fake-album-test/999999999999\"\n",
        "[INFO     12:20:01] [Track   1/1  ] Downloading \"Unknown Title\"\n",
        "[ERROR    12:20:01] [Track   1/1  ] Error downloading \"Unknown Title\"\n",
        "Traceback (most recent call last):\n",
        "  File \"/site-packages/gamdl/api/apple_music.py\", line 274, in _amp_request\n",
        "    response.raise_for_status()\n",
        "  File \"/site-packages/httpx/_models.py\", line 829, in raise_for_status\n",
        "    raise HTTPStatusError(message, request=request, response=self)\n",
        "httpx.HTTPStatusError: Client error '404 Not Found' for url 'https://amp-api.music.apple.com/v1/catalog/gb/albums/999999999999?extend=extendedAssetUrls'\n",
        "For more information check: https://developer.mozilla.org/en-US/docs/Web/HTTP/Status/404\n",
        "During handling of the above exception, another exception occurred:\n",
        "Traceback (most recent call last):\n",
        "  File \"/site-packages/gamdl/cli/cli.py\", line 279, in main\n",
        "    await downloader.download(download_item)\n",
        "  File \"/site-packages/gamdl/api/apple_music.py\", line 277, in _amp_request\n",
        "    raise GamdlApiResponseError(\n",
        "gamdl.api.exceptions.GamdlApiResponseError: Error fetching from AMP API (Status code: 404): {\"errors\":[{\"id\":\"NJWPW6PVGQY53KULKAYYOVHBMI\",\"title\":\"Resource Not Found\",\"detail\":\"Resource with requested id was not found\",\"status\":\"404\",\"code\":\"40400\"}]}\n",
        "[INFO     12:20:01] Finished with 1 error(s)\n",
    );

    /// Network failure with a verbose traceback (happens when the user
    /// has flipped `verbose_gamdl_exceptions` on or MeedyaDL is running
    /// against an older GAMDL that didn't set `--no-exceptions`).
    const FIXTURE_V3_NETWORK_TRACEBACK: &str =
        "[INFO     12:30:00] Processing \"https://music.apple.com/us/album/example/1234567890\"\n\
         [ERROR    12:30:05] Error processing \"https://music.apple.com/us/album/example/1234567890\": \
         Connection timed out\n\
         Traceback (most recent call last):\n  \
         File \"gamdl/cli/cli.py\", line 142, in main\n    \
         downloader.download(url)\n  \
         File \"httpx/_transports/default.py\", line 118, in map_httpcore_exceptions\n    \
         raise mapped_exc(message) from exc\n\
         httpx.ConnectTimeout: Connection timed out\n\
         [INFO     12:30:05] Finished with 1 error(s)\n";

    /// Helper: walk every non-empty line in `output` through
    /// `parse_gamdl_output` and return the classifications. Keeps the
    /// per-fixture assertions focused on the interesting events.
    fn classify_lines(output: &str) -> Vec<GamdlOutputEvent> {
        output
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(parse_gamdl_output)
            .collect()
    }

    #[test]
    fn v3_successful_album_classifies_cleanly() {
        // Every line in the happy-path fixture is either a TrackInfo
        // (from "Downloading \"...\"" — actually no, that's an INFO
        // string which doesn't match our regex, so Unknown is fine) or
        // a plain INFO status line. What matters is that NONE of them
        // get misclassified as Error.
        let events = classify_lines(FIXTURE_V3_SUCCESSFUL_ALBUM);
        let errors: Vec<_> = events
            .iter()
            .filter(|e| matches!(e, GamdlOutputEvent::Error { .. }))
            .collect();
        assert!(
            errors.is_empty(),
            "Happy-path fixture must not produce Error events. Got: {errors:?}"
        );
    }

    #[test]
    fn v3_successful_album_finished_summary() {
        // `parse_gamdl_error_count` reads the "Finished with N error(s)"
        // line — confirm it survives the structlog prefix (the regex is
        // a substring match, so it should).
        assert_eq!(
            parse_gamdl_error_count(FIXTURE_V3_SUCCESSFUL_ALBUM),
            Some(0)
        );
    }

    #[test]
    fn v3_codec_skips_are_detected_as_codec_skip_events() {
        // The two "Skipping ... Requested format is not available" lines
        // are WARNING level from GAMDL's perspective. After #698 they
        // classify as `CodecSkip`, not `Error` — the queue's terminal
        // classifier inspects these via `is_codec_skip_message` to
        // distinguish "Apple doesn't offer this format" from a genuine
        // download failure. The downstream gap-fill / `is_codec_error`
        // signal still fires because those helpers are called against
        // the message string content, not against the variant tag (see
        // `v3_codec_skips_trigger_codec_error_classification` below).
        let events = classify_lines(FIXTURE_V3_CODEC_SKIPS);
        let codec_skips: Vec<String> = events
            .iter()
            .filter_map(|e| match e {
                GamdlOutputEvent::CodecSkip { message } => Some(message.clone()),
                _ => None,
            })
            .collect();
        assert!(
            codec_skips
                .iter()
                .any(|m| m.to_lowercase().contains("format is not available")),
            "Expected at least one 'format is not available' CodecSkip event \
             after #698, got: {codec_skips:?}"
        );
    }

    #[test]
    fn v3_codec_skips_trigger_codec_error_classification() {
        // `is_codec_error` is the signal the fallback chain consumes —
        // it must return true for the skip warnings, otherwise we stay
        // on the failed codec instead of trying the next one.
        let any_codec = FIXTURE_V3_CODEC_SKIPS.lines().any(is_codec_error);
        assert!(
            any_codec,
            "v3.0 codec-skip fixture must contain at least one line that \
             `is_codec_error` recognises"
        );
    }

    #[test]
    fn v3_codec_skips_finished_summary_counts_errors() {
        assert_eq!(parse_gamdl_error_count(FIXTURE_V3_CODEC_SKIPS), Some(2));
    }

    #[test]
    fn v3_auth_error_classifies_as_error_with_url_and_reason() {
        // The `ERROR_PREFIX_REGEX` update in #517 should let this line
        // through without needing Priority-7 keyword matching. Verify
        // the URL and the reason both survive.
        let events = classify_lines(FIXTURE_V3_AUTH_ERROR);
        let error_messages: Vec<String> = events
            .iter()
            .filter_map(|e| match e {
                GamdlOutputEvent::Error { message } => Some(message.clone()),
                _ => None,
            })
            .collect();
        assert!(
            error_messages
                .iter()
                .any(|m| { m.contains("music.apple.com") && m.contains("404 Not Found") }),
            "Expected URL + reason to be preserved in the Error message, \
             got: {error_messages:?}"
        );
    }

    #[test]
    fn v3_auth_error_classifies_as_not_found() {
        // `classify_error` is what drives the UI category badge. The
        // "404 Not Found" string should land in `not_found`, not
        // `network` or `unknown`.
        let reason = "404 Not Found";
        assert_eq!(classify_error(reason), "not_found");
    }

    #[test]
    fn v3_network_traceback_stays_classified_as_network() {
        // Even with the traceback interleaved, the wrapping error line
        // "Error processing ...: Connection timed out" plus the
        // `httpx.ConnectTimeout` exception line both carry network
        // keywords. `classify_error` must see the whole message as
        // network-category so our retry logic fires.
        //
        // Walk every line of the fixture and confirm at least one of
        // them classifies as `network`. Using the fixture (not
        // hard-coded snippets) keeps this test honest when we update
        // the fixture later with real v3.0 output.
        let any_network = FIXTURE_V3_NETWORK_TRACEBACK
            .lines()
            .filter(|line| !line.trim().is_empty())
            .any(|line| classify_error(line) == "network");
        assert!(
            any_network,
            "Expected at least one line in the v3 network fixture to \
             classify as `network`; otherwise retry logic will not fire"
        );

        // Final Python exception line on its own should also classify
        // as network via the httpx keyword branch.
        let exc_line = "httpx.ConnectTimeout: Connection timed out";
        assert_eq!(classify_error(exc_line), "network");
    }

    #[test]
    fn v3_network_traceback_frame_is_not_misclassified_as_error() {
        // `map_httpcore_exceptions` contains the substring "exception",
        // which WOULD be picked up by Priority-7 keyword matching — but
        // `File "..."` traceback frames short-circuit that branch.
        // Confirm we still skip the frame line.
        let frame =
            r#"  File "httpx/_transports/default.py", line 118, in map_httpcore_exceptions"#;
        if let GamdlOutputEvent::Error { .. } = parse_gamdl_output(frame) {
            panic!("Traceback frame must not be captured as an Error");
        }
    }

    #[test]
    fn v3_network_traceback_exception_line_is_captured() {
        // The real exception line (`httpx.ConnectTimeout: ...`) MUST be
        // captured as an Error, so the activity log at least shows the
        // final cause even when frames are hidden.
        let exc = "httpx.ConnectTimeout: Connection timed out";
        match parse_gamdl_output(exc) {
            GamdlOutputEvent::Error { message } => {
                assert!(message.contains("ConnectTimeout"));
            }
            other => panic!("Expected Error, got {other:?}"),
        }
    }

    // ===================================================================
    // Real v3.0 capture regression tests (#521)
    // ===================================================================
    //
    // These tests encode invariants derived directly from the 2026-04-23
    // capture data. They're separate from the fixture-based tests above
    // so a future fixture refactor cannot accidentally relax them.

    #[test]
    fn v3_real_bracketed_track_error_is_captured_as_error() {
        // Regression for #521: the real v3.0 per-track error line carries
        // a `[Track   N/M ]` infix between the structlog banner and the
        // `Error downloading` keyword. Before the regex fix this fell
        // through to `Unknown` because neither `ERROR_PREFIX_REGEX` nor
        // Priority-7 keyword matching ("error" alone is not a keyword)
        // would pick it up. After the fix the infix is allowed.
        let line = r#"[ERROR    23:02:03] [Track   1/14 ] Error downloading "Lavender Haze""#;
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { message } => {
                assert!(
                    message.contains("Lavender Haze"),
                    "Track title must survive in Error message, got: {message}"
                );
            }
            other => panic!(
                "Real v3.0 bracketed Track-error line must classify as Error, \
                 not {other:?}"
            ),
        }
    }

    #[test]
    fn v3_real_bracketed_url_error_is_captured_as_error() {
        // Sibling regression: GAMDL v3.0 also emits URL-level errors with
        // the `[URL   1/1  ]` infix.
        let line = r#"[ERROR    23:02:03] [URL   1/1  ] Error processing "https://music.apple.com/gb/album/example/1649434004""#;
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { message } => {
                assert!(message.contains("music.apple.com"));
            }
            other => panic!("Expected Error, got {other:?}"),
        }
    }

    #[test]
    fn v3_real_nested_exception_marker_captured_by_keyword_match() {
        // `During handling of the above exception, another exception
        // occurred:` is Python's marker for a re-raised exception chain.
        // Priority-7 keyword matching picks up the "exception" substring
        // and surfaces it as an Error event — which is the right
        // behaviour (it signals "another error is coming" in the log).
        let line = "During handling of the above exception, another exception occurred:";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { .. } => {}
            other => panic!(
                "Nested-exception marker must be captured as Error so the \
                 activity log preserves the chain, got: {other:?}"
            ),
        }
    }

    #[test]
    fn v3_real_gamdl_api_response_error_captured_by_python_regex() {
        // `gamdl.api.exceptions.GamdlApiResponseError` has a three-dot
        // module path. The Python-exception regex uses `[a-zA-Z0-9_.]*`
        // in the optional module-path prefix, so multi-dot paths must
        // work. This is the exception class GAMDL v3.0 raises for
        // every AMP API failure (404s, 403s, etc.).
        let line = r#"gamdl.api.exceptions.GamdlApiResponseError: Error fetching from AMP API (Status code: 404): {"errors":[{"title":"Resource Not Found"}]}"#;
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { message } => {
                assert!(message.contains("GamdlApiResponseError"));
                assert!(message.contains("404"));
            }
            other => panic!(
                "GamdlApiResponseError line must be captured by PYTHON_EXCEPTION_REGEX, \
                 got: {other:?}"
            ),
        }
    }

    #[test]
    fn v3_real_auth_fixture_produces_full_error_chain() {
        // End-to-end: the real double-traceback fixture should yield an
        // Error-event chain that contains BOTH the bracketed track error
        // AND the final GamdlApiResponseError. These are the two pieces
        // the activity log surfaces to the user.
        let events = classify_lines(FIXTURE_V3_AUTH_ERROR);
        let messages: Vec<String> = events
            .iter()
            .filter_map(|e| match e {
                GamdlOutputEvent::Error { message } => Some(message.clone()),
                _ => None,
            })
            .collect();

        // `ERROR_PREFIX_REGEX` consumes the `Error ` prefix word itself
        // so the captured message starts at `downloading "Title"` — check
        // for the tail, not the prefix.
        assert!(
            messages
                .iter()
                .any(|m| m.contains("downloading") && m.contains("Unknown Title")),
            "Expected bracketed Track-error line in Error chain, got: {messages:?}"
        );
        assert!(
            messages.iter().any(|m| m.contains("GamdlApiResponseError")),
            "Expected GamdlApiResponseError in Error chain, got: {messages:?}"
        );
    }

    #[test]
    fn v3_real_finished_summary_survives_nested_traceback() {
        // After a double-traceback, the `Finished with N error(s)` line
        // must still be discoverable — `parse_gamdl_error_count` scans
        // for the "Finished with N error(s)" substring anywhere in the
        // output, so interleaved tracebacks before it shouldn't block it.
        assert_eq!(parse_gamdl_error_count(FIXTURE_V3_AUTH_ERROR), Some(1));
    }

    #[test]
    fn v3_real_experimental_codec_warning_is_not_misclassified_as_error() {
        // Every v3.0 cookie-auth download emits this WARNING on startup
        // when the codec priority includes experimental codecs. It must
        // NOT be classified as an Error, otherwise every successful
        // ALAC+Atmos+... run would have a spurious error in the log.
        let line = "[WARNING  23:02:02] You have chosen an experimental song codec without enabling wrapper. They're not guaranteed to work due to API limitations.";
        if let GamdlOutputEvent::Error { .. } = parse_gamdl_output(line) {
            panic!("Experimental-codec warning must not be captured as Error");
        }
    }

    // ================================================================
    // GAMDL v3.1 regression tests (#608)
    // ================================================================
    //
    // What changed upstream between v3.0 and v3.1:
    //   * Track progress format is still `action=f"Track {index:>3}/{total:<3}"`,
    //     but a new fallback `media_total or "-"` means the emitted line
    //     reads `Track   1/-  ` when `total == 0`. Every call site in
    //     v3.1 passes an explicit non-zero total, so `-` shouldn't
    //     occur in practice — but the parser must degrade gracefully
    //     if it ever does.
    //   * URL parse errors upgraded from `url_log.warning` to
    //     `url_log.error` (commit `fd3b621`). The line now arrives as
    //     `[ERROR    HH:MM:SS] [URL   1/1  ] …`, which must trigger
    //     `ERROR_PREFIX_REGEX` and flow into `classify_error()`.
    //   * `AppleMusicMedia.index/total` are now populated for every
    //     download type (single songs → `total=1`, artist buckets →
    //     `total=len(selected_items)`, playlist/album → `trackCount`),
    //     so the `[Track   1/1  ]` line appears for single-song URLs
    //     where v3.0 stayed silent.

    #[test]
    fn v31_track_regex_matches_padded_format() {
        // `action=f"Track {index:>3}/{total:<3}"` produces
        // `Track   1/15 ` (right-padded index, left-padded total).
        let line = "[INFO     12:00:02] [Track   1/15 ] Downloading \"F1\"";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::TrackInfo {
                title,
                track_number,
                track_total,
                ..
            } => {
                assert_eq!(title, "F1");
                assert_eq!(track_number, Some(1));
                assert_eq!(track_total, Some(15));
            }
            other => panic!("Expected TrackInfo, got {other:?}"),
        }
    }

    #[test]
    fn v31_track_regex_matches_single_song_1_of_1() {
        // v3.1 emits `Track   1/1  ` for single-song URLs because
        // `_get_song_media` is now called with `total=1` (previously
        // no track line appeared for songs).
        let line = "[INFO     12:00:02] [Track   1/1  ] Downloading \"Flowers\"";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::TrackInfo {
                track_number,
                track_total,
                ..
            } => {
                assert_eq!(track_number, Some(1));
                assert_eq!(track_total, Some(1));
            }
            other => panic!("Expected TrackInfo, got {other:?}"),
        }
    }

    #[test]
    fn v31_track_regex_handles_dash_total_fallback() {
        // GAMDL v3.7.1 (commit `1d00e74`+) renders
        // `media_total or "-"` so a single-track URL produces
        // `[Track 1/-]` instead of `[Track 1/12]`. Pre-v3.7.1
        // MeedyaDL's TRACK_INFO_V2_REGEX required `\d+/\d+` and
        // silently rejected this line; commit `7b91c7a9` widened
        // the regex to accept `(\d+|-)` for the total slot, with
        // the downstream `parse::<u32>().ok()` consumer mapping
        // `-` to `None`. This test pins the new contract: line
        // parses as TrackInfo, `track_total` is `None`.
        let line = "[INFO     12:00:02] [Track   1/-  ] Downloading \"Flowers\"";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::TrackInfo {
                track_number,
                track_total,
                title,
                ..
            } => {
                assert_eq!(track_number, Some(1));
                assert_eq!(track_total, None, "`-` total must parse to None");
                assert_eq!(title, "Flowers");
            }
            other => panic!(
                "Track N/- should parse as TrackInfo on v3.7.1+, got {:?}",
                other
            ),
        }
    }

    #[test]
    fn v31_url_parse_error_is_captured_as_error_not_warning() {
        // Upstream `fd3b621` upgraded URL parse errors to ERROR level.
        // The line must trigger `ERROR_PREFIX_REGEX` and produce an
        // `Error` event so `classify_error()` can route it. On v3.0
        // this line would have been WARNING and fallen through to
        // `Unknown`.
        let line = "[ERROR    12:00:01] [URL   1/1  ] Failed to parse URL: invalid scheme";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { message } => {
                assert!(
                    message.contains("Failed to parse URL"),
                    "message should carry the URL parse reason, got {message:?}"
                );
            }
            other => panic!("Expected Error, got {other:?}"),
        }
    }

    #[test]
    fn v31_padded_url_bracket_does_not_break_error_capture() {
        // The `[URL   1/1  ]` infix between the log level and the
        // message must not prevent the `ERROR_PREFIX_REGEX` capture.
        // This is the same guard as v3.0's #599 fix but on the
        // URL-context variant.
        let line = "[ERROR    17:09:24] [URL   1/1  ] Error processing \"https://example.com/bad\"";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { .. } => {}
            other => panic!("Expected Error for v3.1 [URL...] error line, got {other:?}"),
        }
    }

    #[test]
    fn v31_padded_track_bracket_error_still_captured() {
        // Exact shape per the upstream formatter. Kept separate from
        // the v3.0 test above because v3.1 is where we first exercise
        // single-track downloads with a `[Track   1/1  ]` prefix.
        let line = "[ERROR    17:09:23] [Track   1/1  ] Error downloading \"Flowers\"";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Error { message } => {
                assert!(
                    message.contains("Error downloading") || message.contains("Flowers"),
                    "message should carry the track error, got {message:?}"
                );
            }
            other => panic!("Expected Error, got {other:?}"),
        }
    }

    #[test]
    fn v31_url_parse_error_classifies_as_not_found() {
        // Full pipeline check: the URL parse error message (once
        // stripped of the level prefix by `ERROR_PREFIX_REGEX`) must
        // land in a sensible bucket. "Failed to parse URL" contains
        // no "auth" / "network" / "codec" keywords but we accept
        // either `not_found` or `unknown` here — the exact mapping
        // is less important than "doesn't falsely match network".
        // Regression guard: #521's "httpx/httpcore" network rule
        // should NOT fire.
        let cat = classify_error("Failed to parse URL: invalid scheme");
        assert_ne!(
            cat, "network",
            "URL parse error must not be classified as network"
        );
        assert_ne!(
            cat, "auth",
            "URL parse error must not be classified as auth"
        );
    }

    // ========================================================================
    // GAMDL v3.2 regression tests (#615)
    //
    // v3.2 made two parser-adjacent changes:
    //
    //   1. `track_log.info(f'Downloading "{media_title}"')` in `cli.py` is now
    //      conditional on `download_item.media.partial` AND
    //      `media_type in {None, songs, library-songs, music-videos,
    //      library-music-videos, uploaded-videos}`. Wrapper media types
    //      (albums, playlists, artists) no longer emit the line.
    //   2. The exception class `GamdlDownloaderFlatFilterExcludedError` was
    //      renamed to `GamdlInterfaceFlatFilterExcludedError`.
    //
    // MeedyaDL matches neither by class name — the regex path targets the
    // bracketed `[Track N/M]` shape and the classifier targets substring
    // heuristics — so both changes should be transparent. These tests lock
    // that invariant in.
    //
    // Fixtures live in `.github/audits/fixtures/gamdl-3.2/`. Each `.log`
    // file captures a representative scenario with shape derived from the
    // v3.2 upstream source (`cli.py` + `cli/utils.py` — `custom_structlog_formatter`).
    // When real-sample captures from a live v3.2 run become available, they
    // should drop in as replacements for the synthesised fixtures without
    // any test rewrites; the assertions target structural properties
    // (counter values, event types), not exact whitespace.
    // ========================================================================

    /// Loads a fixture file from `.github/audits/fixtures/gamdl-3.2/` and
    /// returns its content as a `String`. Panics with a clear error if
    /// the fixture is missing — the tests that call this are specifically
    /// there to catch parser regressions, so a missing fixture is always
    /// a setup bug worth surfacing loudly.
    fn load_v32_fixture(name: &str) -> String {
        // `CARGO_MANIFEST_DIR` points at `src-tauri/`, so the repo root
        // is one level up. The fixtures directory is at
        // `<repo_root>/.github/audits/fixtures/gamdl-3.2/<name>`.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(".github")
            .join("audits")
            .join("fixtures")
            .join("gamdl-3.2")
            .join(name);
        std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed to load v3.2 fixture {name} at {path:?}: {e}"))
    }

    /// Iterates over lines in a fixture, parses each through
    /// `parse_gamdl_output`, and returns only the matching variant. Useful
    /// for extracting just the `TrackInfo` events from a long run-log.
    fn fixture_track_events(fixture: &str) -> Vec<(Option<u32>, Option<u32>, String)> {
        load_v32_fixture(fixture)
            .lines()
            .filter_map(|line| match parse_gamdl_output(line) {
                GamdlOutputEvent::TrackInfo {
                    track_number,
                    track_total,
                    title,
                    ..
                } => Some((track_number, track_total, title)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn v32_song_track_info_still_captured() {
        // Positive: a song-track `[Track N/M] Downloading "…"` line still
        // parses as TrackInfo. The media_type filter is applied upstream
        // of the log emission, so once MeedyaDL sees the line the parse is
        // identical to v3.1.
        let line = "[INFO     12:00:02] [Track   3/15 ] Downloading \"Song Three\"";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::TrackInfo {
                track_number,
                track_total,
                title,
                ..
            } => {
                assert_eq!(track_number, Some(3));
                assert_eq!(track_total, Some(15));
                assert_eq!(title, "Song Three");
            }
            other => panic!("Expected TrackInfo for v3.2 song line, got {other:?}"),
        }
    }

    #[test]
    fn v32_music_video_track_info_still_captured() {
        // Positive: music-video media-type is in the `partial` allowlist —
        // the line still fires and our regex still matches.
        let line = "[INFO     12:00:02] [Track   1/1  ] Downloading \"Vevo Live Cut\"";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::TrackInfo { title, .. } => {
                assert_eq!(title, "Vevo Live Cut");
            }
            other => panic!("Expected TrackInfo for v3.2 MV line, got {other:?}"),
        }
    }

    #[test]
    fn v32_album_wrapper_line_not_misclassified_as_track() {
        // Negative: a plain album-name banner line (no `[Track N/M]`) must
        // NOT match TRACK_INFO_V2_REGEX. v3.2 no longer emits this for
        // wrapper entities, but defensive testing ensures that if
        // something similar ever does land in stdout it doesn't silently
        // populate a bogus track counter.
        let line = "[INFO     12:00:01] Processing album \"Midnights (3am Edition)\"";
        if let GamdlOutputEvent::TrackInfo { .. } = parse_gamdl_output(line) {
            panic!("Album-wrapper line must not parse as TrackInfo");
        }
    }

    #[test]
    fn v32_playlist_wrapper_line_not_misclassified_as_track() {
        // Same guard as the album case, for playlists. The `[URL N/M]`
        // prefix is for URL-level progress, not per-track.
        let line =
            "[INFO     12:00:01] [URL   1/1  ] Processing \"https://music.apple.com/.../pl.abc\"";
        if let GamdlOutputEvent::TrackInfo { .. } = parse_gamdl_output(line) {
            panic!("URL-wrapper line must not parse as TrackInfo");
        }
    }

    #[test]
    fn v32_flat_filter_excluded_rename_invisible_to_classifier() {
        // v3.2 renamed the class. Neither the old nor the new name is
        // mentioned anywhere in the classifier, so both should fall
        // through to `unknown`. Locking this in here means a future
        // parser change that accidentally keys on the old name will fail
        // loudly instead of silently regressing.
        let old_name = "GamdlDownloaderFlatFilterExcludedError: 123456 already in DB";
        let new_name = "GamdlInterfaceFlatFilterExcludedError: 123456 already in DB";
        // Both should classify identically — whatever that is today.
        let cat_old = classify_error(old_name);
        let cat_new = classify_error(new_name);
        assert_eq!(
            cat_old, cat_new,
            "rename must not change classification bucket (old={cat_old}, new={cat_new})",
        );
        // And it must not be misclassified as a real error class.
        assert_ne!(cat_new, "auth", "flat-filter excluded is not an auth error");
        assert_ne!(
            cat_new, "network",
            "flat-filter excluded is not a network error"
        );
        assert_ne!(cat_new, "io", "flat-filter excluded is not an I/O error");
    }

    #[test]
    fn v32_multi_track_album_counter_populates_for_every_track() {
        // End-to-end: synthesised v3.2 album output with a 3-track
        // album. Each `[Track N/M] Downloading "…"` line must produce a
        // TrackInfo with the correct counter.
        let lines = [
            "[INFO     12:00:02] [Track   1/3  ] Downloading \"Track One\"",
            "[INFO     12:00:03] [Track   2/3  ] Downloading \"Track Two\"",
            "[INFO     12:00:04] [Track   3/3  ] Downloading \"Track Three\"",
        ];
        let mut observed = Vec::new();
        for line in lines {
            if let GamdlOutputEvent::TrackInfo {
                track_number,
                track_total,
                title,
                ..
            } = parse_gamdl_output(line)
            {
                observed.push((track_number, track_total, title));
            }
        }
        assert_eq!(
            observed,
            vec![
                (Some(1), Some(3), "Track One".to_string()),
                (Some(2), Some(3), "Track Two".to_string()),
                (Some(3), Some(3), "Track Three".to_string()),
            ],
            "all three v3.2 album tracks must emit correctly-numbered TrackInfo events",
        );
    }

    // ----------------------------------------------------------------
    // Fixture-driven v3.2 tests (#615)
    //
    // The above inline-string tests pin the exact whitespace. The
    // fixture-driven tests below assert structural properties over
    // realistic multi-line captures, so they continue passing even if a
    // future real-sample capture tweaks alignment details.
    // ----------------------------------------------------------------

    #[test]
    fn v32_fixture_album_multi_track_counter_correct() {
        let events = fixture_track_events("album-multi-track-stderr.log");
        assert_eq!(
            events,
            vec![
                (Some(1), Some(3), "Opening Track".to_string()),
                (Some(2), Some(3), "Second Song".to_string()),
                (Some(3), Some(3), "Closing Track".to_string()),
            ],
            "3-track album fixture must produce exactly 3 TrackInfo events in order"
        );
    }

    #[test]
    fn v32_fixture_single_song_emits_one_track_event() {
        let events = fixture_track_events("single-song-stderr.log");
        assert_eq!(
            events.len(),
            1,
            "single-song fixture must emit exactly one TrackInfo event"
        );
        let (num, total, title) = &events[0];
        assert_eq!(*num, Some(1));
        assert_eq!(*total, Some(1));
        assert_eq!(title, "Standalone Single");
    }

    #[test]
    fn v32_fixture_music_video_emits_one_track_event() {
        let events = fixture_track_events("music-video-stderr.log");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, Some(1));
        assert_eq!(events[0].1, Some(1));
        assert!(events[0].2.contains("Live From London"));
    }

    #[test]
    fn v32_fixture_playlist_emits_four_track_events() {
        let events = fixture_track_events("playlist-stderr.log");
        assert_eq!(
            events.len(),
            4,
            "4-track playlist fixture must emit exactly 4 TrackInfo events"
        );
        for (i, (num, total, _)) in events.iter().enumerate() {
            assert_eq!(
                *num,
                Some((i + 1) as u32),
                "track {} number mismatch",
                i + 1
            );
            assert_eq!(*total, Some(4), "track {} total mismatch", i + 1);
        }
    }

    #[test]
    fn v32_fixture_flat_filter_excluded_does_not_break_track_counter() {
        // The `GamdlInterfaceFlatFilterExcludedError` warning line uses
        // the same `[Track N/M]` bracket shape as the Downloading line
        // (both pass through `custom_structlog_formatter`). The Track
        // event must not fire for the warning line (it lacks the
        // `Downloading "..."` suffix the regex requires).
        let events = fixture_track_events("flat-filter-excluded-stderr.log");
        assert!(
            events.is_empty(),
            "flat-filter fixture contains no `Downloading \"...\"` lines; no TrackInfo should fire — got {events:?}"
        );
    }

    // ==========================================================
    // Codec-skip classification (#698)
    // ==========================================================

    /// The canonical GAMDL "Skipping ... format is not available" line
    /// must classify as `CodecSkip`, not `Error`. Before #698 this hit
    /// Priority 7's `"skipping"` keyword and surfaced as a red error in
    /// the queue item's error field plus an "Error" entry in the activity
    /// log — the user-visible "format-not-available misclassification"
    /// symptom from the bug report.
    #[test]
    fn codec_skip_classifies_as_codec_skip_not_error() {
        let line = "[WARNING 22:32:23] [Track 23/24] Skipping \"Die Young (Deconstructed Mix)\": \
                    Requested format is not available (media ID: 592365442): \
                    [<SongCodec.ATMOS: 'atmos'>, <SongCodec.ALAC: 'alac'>, \
                    <SongCodec.AC3: 'ac3'>, <SongCodec.AAC: 'aac'>, \
                    <SongCodec.AAC_LEGACY: 'aac-legacy'>]";
        match parse_gamdl_output(line) {
            GamdlOutputEvent::CodecSkip { message } => {
                assert!(message.contains("Skipping"));
                assert!(message.contains("format is not available"));
            }
            other => panic!("expected CodecSkip, got {other:?}"),
        }
    }

    /// Older GAMDL phrasing variants must also classify as `CodecSkip`.
    #[test]
    fn codec_skip_recognises_lowercase_format_not_available() {
        let line = "Skipping track: format not available";
        assert!(matches!(
            parse_gamdl_output(line),
            GamdlOutputEvent::CodecSkip { .. }
        ));
    }

    /// `is_codec_skip_line` must require BOTH a skip verb AND a
    /// format-unavailable phrase. Lines that mention "skipping" alone
    /// (e.g. rate-limit retry skips, pre-existing-file skips) must NOT
    /// be misclassified.
    #[test]
    fn codec_skip_does_not_match_unrelated_skipping_lines() {
        // "Skipping" alone — no format keyword
        assert!(!is_codec_skip_line(
            "[INFO] Skipping cover art (already downloaded)"
        ));
        assert!(!is_codec_skip_line(
            "Skipping rate-limited request, retrying in 30s"
        ));
        // "Format" alone — no skip verb
        assert!(!is_codec_skip_line("Requested format: ATMOS"));
        assert!(!is_codec_skip_line(
            "Format is not available — falling back"
        ));
    }

    /// Non-codec-skip warnings that contain the `"skipping"` substring
    /// (e.g. genuine errors that mention skipping in their text) must
    /// still fall through to Priority 7's keyword match if they contain
    /// other error signal words. A line with only `"skipping"` and no
    /// other error keywords now classifies as `Unknown` — by design,
    /// since post-#698 we don't treat a bare `"skipping"` mention as
    /// inherently failure-shaped.
    #[test]
    fn bare_skipping_without_format_keyword_is_no_longer_error() {
        // This used to classify as Error via Priority 7's `"skipping"`.
        // Post-#698 it falls through to Unknown — the parser is no
        // longer the layer that decides whether a "Skipping" mention is
        // an error; the queue's terminal classifier does, by inspecting
        // the recorded warnings.
        let line = "Skipping cover art (already downloaded)";
        assert!(matches!(
            parse_gamdl_output(line),
            GamdlOutputEvent::Unknown { .. }
        ));
    }

    /// `is_codec_skip_message` is an alias for `is_codec_skip_line` used
    /// at the queue's terminal classifier. Both predicates must agree.
    #[test]
    fn is_codec_skip_message_agrees_with_is_codec_skip_line() {
        let canonical = "[WARNING] Skipping \"Track\": Requested format is not available";
        assert!(is_codec_skip_line(canonical));
        assert!(is_codec_skip_message(canonical));

        let unrelated = "[ERROR] Connection refused";
        assert!(!is_codec_skip_line(unrelated));
        assert!(!is_codec_skip_message(unrelated));
    }

    // ----------------------------------------------------------
    // humanise_codec_skip_line (Phase 3.5h)
    // ----------------------------------------------------------

    #[test]
    fn humanise_strips_media_id_and_codec_repr_single() {
        // Real captured line from the user's 2026-05-08 reproduction.
        let raw = "[WARNING  13:21:56] [Track   1/1  ] Skipping \"Pickle (3ballMTY Remix)\": Requested format is not available (media ID: 1578734917): [<SongCodec.AC3: 'ac3'>]";
        let humanised = humanise_codec_skip_line(raw);
        // Media ID stripped.
        assert!(
            !humanised.contains("media ID"),
            "should strip media ID: {humanised}"
        );
        assert!(
            !humanised.contains("1578734917"),
            "should strip the numeric ID"
        );
        // Codec repr replaced by friendly text.
        assert!(
            !humanised.contains("SongCodec"),
            "should strip Python repr: {humanised}"
        );
        // #832: lowercase enum identifier `ac3` is now upgraded to the
        // proper display label `AC3` to match what users see elsewhere
        // in the UI (codec dropdowns, companion filename suffixes).
        assert!(
            humanised.contains("AC3 not available"),
            "should mention AC3: {humanised}"
        );
        // Track title preserved.
        assert!(
            humanised.contains("\"Pickle (3ballMTY Remix)\""),
            "title preserved: {humanised}"
        );
    }

    #[test]
    fn humanise_strips_media_id_and_codec_repr_multiple_codecs() {
        let raw = "[WARNING  22:32:23] [Track  23/24  ] Skipping \"Die Young (Deconstructed Mix)\": Requested format is not available (media ID: 592365442): [<SongCodec.ATMOS: 'atmos'>, <SongCodec.ALAC: 'alac'>]";
        let humanised = humanise_codec_skip_line(raw);
        assert!(!humanised.contains("media ID"));
        assert!(!humanised.contains("SongCodec"));
        // #832: pretty labels instead of the raw lowercase enum identifiers.
        assert!(
            humanised.contains("Atmos, ALAC not available"),
            "should list both codecs with display labels: {humanised}"
        );
    }

    /// GAMDL 3.x multi-codec line shape — the `atmos, alac, ac3, aac,
    /// aac-legacy not available` summary, plus the verbose
    /// `(Unavailable requested format candidates: …)` parenthetical
    /// (#832).
    #[test]
    fn humanise_rewrites_gamdl3_lowercase_multi_codec_summary() {
        let raw = "[WARNING  21:14:34] [Track   1/19 ] Skipping \"My Love (Radio Edit)\": Requested format is not available: atmos, alac, ac3, aac, aac-legacy not available (Unavailable requested format candidates: Dolby Atmos (Experimental) [atmos] -> Lossless (ALAC) (Experimental) [alac] -> Dolby Digital (AC3) (Experimental) [ac3] -> AAC (256kbps at up to 48kHz) (Experimental) [aac] -> AAC Legacy (256kbps at up to 44.1kHz) [aac-legacy])";
        let humanised = humanise_codec_skip_line(raw);
        // Verbose "(Unavailable requested format candidates: …)"
        // parenthetical gone — it was just the same codec list a
        // second time, with the redundant "(Experimental)" tags.
        assert!(
            !humanised.contains("Unavailable requested format candidates"),
            "should strip verbose parenthetical: {humanised}"
        );
        assert!(
            !humanised.contains("(Experimental)"),
            "Experimental tags gone too: {humanised}"
        );
        // Lowercase codec list rewritten with pretty labels.
        assert!(
            humanised.contains("Atmos, ALAC, AC3, AAC, AAC Legacy not available"),
            "should rewrite lowercase list with pretty labels: {humanised}"
        );
        // Track title and identifier preserved.
        assert!(
            humanised.contains("\"My Love (Radio Edit)\""),
            "title preserved: {humanised}"
        );
    }

    /// Defensive: a comma-separated lowercase run that ISN'T all known
    /// codecs (e.g. accidental match on some other GAMDL warning) must
    /// pass through unchanged so we never garble unrelated content.
    #[test]
    fn humanise_does_not_rewrite_unknown_token_runs() {
        let raw = "[WARNING] Skipping \"X\": Requested format is not available: foo, bar, baz not available";
        let humanised = humanise_codec_skip_line(raw);
        // foo, bar, baz are NOT known codecs → must pass through.
        assert!(
            humanised.contains("foo, bar, baz not available"),
            "unknown tokens preserved: {humanised}"
        );
    }

    /// Lines that aren't codec-skip shape must pass through unchanged.
    #[test]
    fn humanise_passes_through_unrelated_lines() {
        let raw = "[INFO 12:00:00] [Track 1/1] Downloading \"Some Song\"";
        assert_eq!(humanise_codec_skip_line(raw), raw);

        let raw2 = "[ERROR] Connection refused";
        assert_eq!(humanise_codec_skip_line(raw2), raw2);
    }

    /// Idempotent: running on already-humanised output is a no-op.
    #[test]
    fn humanise_is_idempotent() {
        let raw = "[WARNING  13:21:56] [Track   1/1  ] Skipping \"X\": Requested format is not available (media ID: 1): [<SongCodec.AC3: 'ac3'>]";
        let once = humanise_codec_skip_line(raw);
        let twice = humanise_codec_skip_line(&once);
        assert_eq!(once, twice, "second pass changed: {once} → {twice}");
    }

    /// `is_codec_error` must continue to recognise the same vocabulary —
    /// the gap-fill / fallback-retry decisions in `download_queue` rely
    /// on it, and #698 only changes how the parser routes the line, not
    /// what classification means downstream. Existing keyword set must
    /// stay intact.
    #[test]
    fn is_codec_error_still_matches_codec_skip_messages() {
        let line = "Skipping \"Track\": Requested format is not available: [<SongCodec.ATMOS>]";
        assert!(
            is_codec_error(line),
            "is_codec_error must still match the codec-skip vocabulary so the \
             queue's existing has_codec_error gate keeps firing for these lines"
        );
    }

    #[test]
    fn v32_fixture_url_context_line_not_misclassified_as_track() {
        // Every fixture starts with `[URL   1/1  ] Processing "..."`.
        // Across all fixtures combined, none of these lines should
        // produce a TrackInfo — they are URL-level progress markers.
        for name in [
            "album-multi-track-stderr.log",
            "single-song-stderr.log",
            "music-video-stderr.log",
            "playlist-stderr.log",
            "flat-filter-excluded-stderr.log",
        ] {
            let content = load_v32_fixture(name);
            for line in content.lines() {
                if line.contains("[URL") && line.contains("Processing") {
                    if let GamdlOutputEvent::TrackInfo { .. } = parse_gamdl_output(line) {
                        panic!("URL-context line from {name} must not parse as TrackInfo: {line}");
                    }
                }
            }
        }
    }
    // ----------------------------------------------------------------
    // Keeping secrets out of logged command lines
    // ----------------------------------------------------------------

    #[test]
    fn a_logged_command_line_keeps_no_sign_in_token() {
        // Found by an independent review of the whole codebase. Two
        // places logged the arguments handed to the download engine; one
        // removed the token from a single option by name, the other
        // removed nothing. The address of the newer sign-in service had
        // been added since that name was written down, so its token went
        // into the log whole — and the log file is kept for a week and
        // has an "export" button next to it.
        let args = vec![
            "--wrapper-account-url".to_string(),
            "http://pi.local:30020/account?token=SECRET".to_string(),
            "--wrapper-url".to_string(),
            "https://user:hunter2@pi.local/?key=ALSOSECRET".to_string(),
            "--output-path".to_string(),
            "/Users/somebody/Music".to_string(),
        ];
        let redacted = redact_cli_args(&args);
        let joined = redacted.join(" ");

        assert!(
            !joined.contains("SECRET"),
            "a token must not survive: {joined}"
        );
        assert!(!joined.contains("ALSOSECRET"), "nor a second one: {joined}");
        assert!(
            !joined.contains("hunter2"),
            "nor a password in the address: {joined}"
        );

        // What is worth keeping, is kept: somebody debugging needs to
        // know which machine and which port, and the option names have
        // to stay or the line is unreadable.
        assert!(joined.contains("pi.local"), "the host is useful: {joined}");
        assert!(joined.contains("30020"), "the port is useful: {joined}");
        assert!(
            joined.contains("--wrapper-account-url"),
            "option names stay: {joined}"
        );
        // A file path is not a web address and is left alone.
        assert!(
            joined.contains("/Users/somebody/Music"),
            "paths are untouched: {joined}"
        );
    }

    #[test]
    fn capital_letters_in_an_address_do_not_smuggle_a_token_out() {
        // The first version of this compared exactly, so an address
        // typed in capitals kept its token. Worse than the check it
        // replaced, which did not care how the value was spelled.
        for scheme in ["HTTPS", "Https", "HTTP", "hTtP"] {
            let args = vec![
                "--wrapper-url".to_string(),
                format!("{scheme}://user:hunter2@pi.local/account?token=SECRET"),
            ];
            let joined = redact_cli_args(&args).join(" ");
            assert!(
                !joined.contains("SECRET"),
                "{scheme}: token survived: {joined}"
            );
            assert!(
                !joined.contains("hunter2"),
                "{scheme}: password survived: {joined}"
            );
            assert!(
                joined.contains("pi.local"),
                "{scheme}: host should remain: {joined}"
            );
        }
    }

    #[test]
    fn the_rule_is_about_the_shape_of_a_value_not_a_list_of_names() {
        // The reason the old approach failed: it knew one option name.
        // This one covers an option nobody has written yet, because it
        // looks at whether the value is a web address.
        let args = vec![
            "--some-option-invented-tomorrow".to_string(),
            "https://example.test/path?token=SECRET".to_string(),
        ];
        let joined = redact_cli_args(&args).join(" ");
        assert!(
            !joined.contains("SECRET"),
            "an unknown option is covered too: {joined}"
        );
        assert!(
            joined.contains("example.test"),
            "and still says where it points: {joined}"
        );
    }
}

#[cfg(test)]
mod gamdl_v4_output_tests {
    use super::{parse_gamdl_output, GamdlOutputEvent};

    // Line shapes copied from GAMDL 4.0's own output code
    // (`cli/progress.py::RipProgress.finish`, `cli/commands/runner.py`,
    // `cli/output.py`), first from the 4.0 branch and re-checked against
    // the released 4.0.0 (unchanged). If a later release changes them,
    // these are the lines to update.

    fn path_of(line: &str) -> String {
        match parse_gamdl_output(line) {
            GamdlOutputEvent::Complete { path } => path,
            other => panic!("expected Complete for {line:?}, got {other:?}"),
        }
    }

    #[test]
    fn each_item_result_gives_its_path() {
        assert_eq!(
            path_of("✓ Song Title: downloaded → /Music/A/B/01 Song Title.m4a"),
            "/Music/A/B/01 Song Title.m4a"
        );
        assert_eq!(path_of("✓ X: overwritten → /m/x.m4a"), "/m/x.m4a");
        assert_eq!(
            path_of("✓ X: media saved (finalization incomplete) → /m/x.m4a"),
            "/m/x.m4a"
        );
        assert_eq!(
            path_of("↷ X: skipped → /m/Album (Deluxe)/x.m4a"),
            "/m/Album (Deluxe)/x.m4a"
        );
        // A title that itself contains ": ".
        assert_eq!(
            path_of("✓ Interlude: Part 2: downloaded → C:\\Music\\x.m4a"),
            "C:\\Music\\x.m4a"
        );
    }

    #[test]
    fn errors_are_errors() {
        match parse_gamdl_output("  ✗ Some Song: Requested codec or stream unavailable") {
            GamdlOutputEvent::Error { message } => {
                assert_eq!(message, "Some Song: Requested codec or stream unavailable");
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            parse_gamdl_output("No supported media found at this URL."),
            GamdlOutputEvent::Error { .. }
        ));
        // The hint after a command-line error is not the error.
        assert!(matches!(
            parse_gamdl_output("✗ Run 'gamdl rip --help' to see available options."),
            GamdlOutputEvent::Unknown { .. }
        ));
        // A skip caused by an error: a reason, no path — information.
        assert!(matches!(
            parse_gamdl_output("↷ X: skipped (Media is not streamable)"),
            GamdlOutputEvent::Unknown { .. }
        ));
    }

    #[test]
    fn the_summary_is_not_mistaken_for_a_failure() {
        // Contains "failed" — the keyword match would call it an error.
        let line = "Finished: 12 downloaded, 0 overwritten, 0 skipped, 0 failed, 0 finalization failures (12 discovered)";
        assert!(matches!(
            parse_gamdl_output(line),
            GamdlOutputEvent::Unknown { .. }
        ));
        // Information lines must not be `ProcessingStep`: that event
        // switches the stall watchdog off for the rest of the run, and
        // `✓ Authenticated` is the first line every 4.x run prints.
        for info in [
            "✓ Authenticated",
            "! An active Apple Music subscription was not confirmed",
            "Errors (2):",
        ] {
            assert!(
                matches!(parse_gamdl_output(info), GamdlOutputEvent::Unknown { .. }),
                "{info}"
            );
        }
    }

    #[test]
    fn three_x_lines_are_untouched() {
        assert!(super::parse_gamdl_v4_line("Saved to: /path/song.m4a").is_none());
        assert!(super::parse_gamdl_v4_line("[Track 1/12] Downloading \"Song\"").is_none());
        assert!(super::parse_gamdl_v4_line("ERROR: something").is_none());
    }
}

#[cfg(test)]
mod gamdl_v4_outcome_tests {
    use super::{gamdl_v4_error_core, gamdl_v4_run_was_partial_success};

    fn run(lines: &[&str]) -> bool {
        gamdl_v4_run_was_partial_success(lines.iter().copied())
    }

    #[test]
    fn saved_items_with_only_format_gaps_is_a_partial_success() {
        assert!(run(&[
            "✓ A: downloaded → /m/01 A.m4a",
            "Finished: 11 downloaded, 0 overwritten, 0 skipped, 1 failed, 0 finalization failures (12 discovered)",
            "Errors (1):",
            "  ✗ Bonus: Requested codec or stream unavailable",
        ]));
    }

    #[test]
    fn anything_else_stays_a_failure() {
        // Nothing saved.
        assert!(!run(&[
            "Finished: 0 downloaded, 0 overwritten, 0 skipped, 2 failed, 0 finalization failures (2 discovered)",
            "  ✗ A: Requested codec or stream unavailable",
            "  ✗ B: Requested codec or stream unavailable",
        ]));
        // A failure of another kind.
        assert!(!run(&[
            "Finished: 5 downloaded, 0 overwritten, 0 skipped, 2 failed, 0 finalization failures (7 discovered)",
            "  ✗ A: Requested codec or stream unavailable",
            "  ✗ B: Network request failed",
        ]));
        // Something failed after it was saved.
        assert!(!run(&[
            "Finished: 5 downloaded, 0 overwritten, 0 skipped, 1 failed, 1 finalization failures (6 discovered)",
            "  ✗ A: Requested codec or stream unavailable",
        ]));
        // No summary at all (a crash, a command-line error).
        assert!(!run(&[
            "✗ No such option: --foo",
            "✗ Run 'gamdl rip --help' to see available options."
        ]));
        // A 3.x run.
        assert!(!run(&["Finished with 1 error(s)", "Saved to: /m/x.m4a"]));
    }

    #[test]
    fn the_title_is_not_read_as_the_error() {
        assert_eq!(
            gamdl_v4_error_core("Login: Network request failed"),
            "Network request failed"
        );
        assert_eq!(
            gamdl_v4_error_core("Song: Part 2: Requested codec or stream unavailable"),
            "Requested codec or stream unavailable"
        );
        // 4.x's catch-all wording: a title like "Connection" must not
        // make an Apple HTTP error look like a network problem.
        assert_eq!(
            gamdl_v4_error_core("Connection: ApiResponse failed"),
            "ApiResponse failed"
        );
        assert_ne!(
            super::classify_error(gamdl_v4_error_core("Connection: ApiResponse failed")),
            "network"
        );
        assert_eq!(gamdl_v4_error_core("Cookie Jar: Drm failed"), "Drm failed");
        // Released 4.0.0 names the type of an unexpected error in brackets.
        assert_eq!(
            gamdl_v4_error_core("Connection: ApiResponse failed (GamdlApiResponseError)"),
            "ApiResponse failed (GamdlApiResponseError)"
        );
        assert_ne!(
            super::classify_error(gamdl_v4_error_core(
                "Connection: ApiResponse failed (GamdlApiResponseError)"
            )),
            "network"
        );
        assert_eq!(
            gamdl_v4_error_core(
                "Login: Unable to acquire or process decryption key (DrmLicenseError)"
            ),
            "Unable to acquire or process decryption key (DrmLicenseError)"
        );
        assert_ne!(
            super::classify_error(gamdl_v4_error_core("Cookie Jar: Drm failed")),
            "auth"
        );
        // A broken unlocking set-up is recognised, so it is not retried
        // format by format.
        assert!(super::is_gamdl_v4_drm_setup_error(gamdl_v4_error_core(
            "Session: Required DRM backend or default device is not available"
        )));
        assert!(super::is_gamdl_v4_drm_setup_error(gamdl_v4_error_core(
            "Song: DRM backend configuration failed (DrmConfigurationError)"
        )));
        assert!(!super::is_gamdl_v4_drm_setup_error(gamdl_v4_error_core(
            "Song: Requested codec or stream unavailable"
        )));
        // One stream's unlocking data, not the set-up: another format may
        // work, so the format fallback must still run.
        assert!(!super::is_gamdl_v4_drm_setup_error(gamdl_v4_error_core(
            "Song: DRM initialization metadata invalid (DrmMetadataError)"
        )));
        // Not a 4.x shape: unchanged.
        assert_eq!(
            gamdl_v4_error_core("ERROR: cookie expired"),
            "ERROR: cookie expired"
        );
        assert_eq!(
            super::classify_error(gamdl_v4_error_core("Login: Network request failed")),
            "network"
        );
    }
}

/// Step 1.1 of the GAMDL 5 preparation plan: how GAMDL 4 output is read and
/// sorted, pinned before anything else changes. The lines are written out
/// here, not taken from the lists the code uses, so that adding to a list
/// cannot change the input.
#[cfg(test)]
mod golden_tests {
    use super::*;
    use crate::utils::golden::assert_golden;

    const LINES: &[&str] = &[
        "  ✗ Login: Interactive selection required",
        "  ✗ Session: Interactive selection required",
        "  ✗ Login: Media is not streamable",
        "  ✗ Session: Media is not streamable",
        "  ✗ Login: Media is unavailable in this storefront",
        "  ✗ Session: Media is unavailable in this storefront",
        "  ✗ Login: No music-video HLS stream available",
        "  ✗ Session: No music-video HLS stream available",
        "  ✗ Login: No music-video HLS rendition matches",
        "  ✗ Session: No music-video HLS rendition matches",
        "  ✗ Login: Video rendition has no separate audio HLS track",
        "  ✗ Session: Video rendition has no separate audio HLS track",
        "  ✗ Login: Library song has no playable catalog equivalent",
        "  ✗ Session: Library song has no playable catalog equivalent",
        "  ✗ Login: Requested codec or stream unavailable",
        "  ✗ Session: Requested codec or stream unavailable",
        "  ✗ Login: Unsupported or unavailable media",
        "  ✗ Session: Unsupported or unavailable media",
        "  ✗ Login: Authentication failed",
        "  ✗ Session: Authentication failed",
        "  ✗ Login: Apple Music rate limit reached",
        "  ✗ Session: Apple Music rate limit reached",
        "  ✗ Login: Unable to acquire decryption key",
        "  ✗ Session: Unable to acquire decryption key",
        "  ✗ Login: Unable to acquire or process decryption key",
        "  ✗ Session: Unable to acquire or process decryption key",
        "  ✗ Login: Supply either a CDM or a device path",
        "  ✗ Session: Supply either a CDM or a device path",
        "  ✗ Login: PlayReady requires a device path or CDM",
        "  ✗ Session: PlayReady requires a device path or CDM",
        "  ✗ Login: Required DRM backend or default device is not available",
        "  ✗ Session: Required DRM backend or default device is not available",
        "  ✗ Login: PlayReady backend not installed",
        "  ✗ Session: PlayReady backend not installed",
        "  ✗ Login: Widevine backend not installed",
        "  ✗ Session: Widevine backend not installed",
        "  ✗ Login: DRM backend configuration failed",
        "  ✗ Session: DRM backend configuration failed",
        "  ✗ Login: No usable DRM initialization data for selected backend",
        "  ✗ Session: No usable DRM initialization data for selected backend",
        "  ✗ Login: DRM initialization metadata invalid",
        "  ✗ Session: DRM initialization metadata invalid",
        "  ✗ Login: Apple Music or wrapper request failed",
        "  ✗ Session: Apple Music or wrapper request failed",
        "  ✗ Login: Unexpected Apple Music or wrapper API response",
        "  ✗ Session: Unexpected Apple Music or wrapper API response",
        "  ✗ Login: Only completed HLS media playlists are supported",
        "  ✗ Session: Only completed HLS media playlists are supported",
        "  ✗ Login: Selected HLS playlist contains no media segments",
        "  ✗ Session: Selected HLS playlist contains no media segments",
        "  ✗ Login: AES-128 HLS transport decryption is not supported",
        "  ✗ Session: AES-128 HLS transport decryption is not supported",
        "  ✗ Login: HLS discontinuities are not supported",
        "  ✗ Session: HLS discontinuities are not supported",
        "  ✗ Login: HLS gap segments are not supported",
        "  ✗ Session: HLS gap segments are not supported",
        "  ✗ Login: Invalid HLS manifest",
        "  ✗ Session: Invalid HLS manifest",
        "  ✗ Login: Media metadata could not be resolved",
        "  ✗ Session: Media metadata could not be resolved",
        "  ✗ Login: Network request failed",
        "  ✗ Session: Network request failed",
        "  ✗ Login: Media saved, but couldn't",
        "  ✗ Session: Media saved, but couldn't",
        "  ✗ Login: Output already exists",
        "  ✗ Session: Output already exists",
        "  ✗ Login: Unexpected download error",
        "  ✗ Session: Unexpected download error",
        "  ✗ Login: Unsupported Wrapper v2",
        "  ✗ Session: Unsupported Wrapper v2",
        "  ✗ Login: Unsupported wrapper API version",
        "  ✗ Session: Unsupported wrapper API version",
        "  ✗ Login: Invalid Wrapper v2 /info response",
        "  ✗ Session: Invalid Wrapper v2 /info response",
        "  ✗ Login: Wrapper v2 does not support",
        "  ✗ Session: Wrapper v2 does not support",
        "  ✗ Login: Wrapper requires a two-factor",
        "  ✗ Session: Wrapper requires a two-factor",
        "  ✗ Login: Wrapper two-factor authentication failed",
        "  ✗ Session: Wrapper two-factor authentication failed",
        "  ✗ Login: Wrapper login failed",
        "  ✗ Session: Wrapper login failed",
        "  ✗ Login: Wrapper returned an incompatible",
        "  ✗ Session: Wrapper returned an incompatible",
        "  ✗ Session: Authentication failed (check cookies or wrapper login)",
        "  ✗ Session: Apple Music or wrapper request failed (HTTP 404)",
        "  ✗ Session: Apple Music or wrapper request failed (HTTP 502)",
        "  ✗ Session: Unexpected Apple Music or wrapper API response (GamdlApiResponseError)",
        "  ✗ Session: Unsupported Wrapper v2 version: 0.0.2. Gamdl requires Wrapper v2 >=1.0.0,<2.0.0.",
        "  ✗ Session: Apple ID: requires an interactive terminal",
        "  ✗ Session: Password: requires an interactive terminal",
        "  ✗ Session: Two-factor authentication code: requires an interactive terminal",
        "  ✗ Session: Stream selection requires an interactive terminal",
        "  ✗ Cookie Jar: Drm failed",
        "  ✗ Connection: ApiResponse failed (GamdlApiResponseError)",
        "  ✗ Interlude: Part 2: Requested codec or stream unavailable",
        "✗ No such option: --foo",
        "✗ Run 'gamdl rip --help' to see available options.",
        "✓ Authenticated",
        "✓ Song Title: downloaded → /Music/A/B/01 Song Title.m4a",
        "✓ X: overwritten → /m/x.m4a",
        "✓ X: media saved (finalization incomplete) → /m/x.m4a",
        "✓ Interlude: Part 2: downloaded → C:\\Music\\x.m4a",
        "↷ X: skipped → /m/Album (Deluxe)/x.m4a",
        "↷ X: skipped (Media is not streamable)",
        "! An active Apple Music subscription was not confirmed",
        "Errors (2):",
        "Finished: 12 downloaded, 0 overwritten, 1 skipped, 0 failed, 0 finalization failures (13 discovered)",
        "No supported media found at this URL.",
        "Saved to: /path/song.m4a",
        "[Track 1/12] Downloading \"Song\"",
        "ERROR: cookie expired",
    ];

    #[test]
    fn golden_v4_line_corpus() {
        let mut out = String::new();
        for line in LINES {
            let trimmed = line.trim();
            let message = trimmed.strip_prefix('✗').map_or(trimmed, str::trim);
            let core = gamdl_v4_error_core(message);
            out.push_str(&format!("## {line:?}\n"));
            out.push_str(&format!("  read as: {:?}\n", parse_gamdl_v4_line(trimmed)));
            out.push_str(&format!("  error words: {core:?}\n"));
            out.push_str(&format!(
                "  sorted: {} (whole message: {})\n",
                classify_error(core),
                classify_error(message)
            ));
            out.push_str(&format!(
                "  unlocking set-up: {}, not offered: {}\n",
                is_gamdl_v4_drm_setup_error(core),
                is_format_not_offered_line(line)
            ));
            out.push_str(&format!(
                "  session, wrapper on: {:?}, wrapper off: {:?}\n",
                classify_gamdl_v4_session_failure(message, core, true),
                classify_gamdl_v4_session_failure(message, core, false)
            ));
        }
        assert_golden("utils/golden/v4_line_corpus.txt", &out);
    }
}

/// GAMDL 5 messages (preparation plan step 1.4), one case per source
/// string, with the GAMDL file it was read from. Every sentence below was
/// checked against the released GAMDL 5.0 (tag `v5.0`, 18 Dec 2026).
#[cfg(test)]
mod gamdl5_message_tests {
    use super::*;

    const SIGN_IN: &str = "apple_account_sign_in_needed";
    const BUSY: &str = "apple_account_busy";
    const FILE: &str = "apple_account_file_problem";
    const DEVICE_LIMIT: &str = "apple_account_device_limit";
    const NEEDS_ANSWER: &str = "gamdl_needs_an_answer";

    /// (GAMDL file, message as printed after the label, expected kind)
    const CASES: &[(&str, &str, Option<&str>)] = &[
        (
            "cli/errors.py",
            "Authentication failed (check your Apple Music sign-in)",
            Some(SIGN_IN),
        ),
        (
            "cli/errors.py",
            "Apple Music request failed (HTTP 404)",
            None,
        ),
        ("cli/errors.py", "Unexpected Apple Music API response", None),
        (
            "app/client.py",
            "Apple Account sign-in is required.",
            Some(SIGN_IN),
        ),
        (
            "app/client.py",
            "An Apple Account email and password are required.",
            Some(SIGN_IN),
        ),
        (
            "app/client.py",
            "Apple requested a verification code.",
            Some(SIGN_IN),
        ),
        (
            "app/client.py",
            "An Apple verification code is required.",
            Some(SIGN_IN),
        ),
        (
            "app/client.py",
            "Apple Store authentication was rejected.",
            Some(SIGN_IN),
        ),
        (
            "app/client.py",
            "The bundled Apple Account client is unavailable. Reinstall or rebuild Gamdl.",
            None,
        ),
        (
            "app/client.py",
            "An Android Music Store session is required.",
            None,
        ),
        (
            "app/client.py",
            "Could not read the saved Store session.",
            Some(FILE),
        ),
        (
            "app/client.py",
            "The saved Store session is missing its device information.",
            Some(FILE),
        ),
        ("app/client.py", "Store returned HTTP 500", None),
        ("app/client.py", "Store returned an invalid document.", None),
        (
            "app/client.py",
            "Store returned an unexpected document.",
            None,
        ),
        (
            "app/client.py",
            "Store reported a missing FairPlay token (HTTP 200, x).",
            None,
        ),
        (
            "app/client.py",
            "Store music token request declined (HTTP 200, m-allowed=false, failureType=3).",
            None,
        ),
        (
            "app/client.py",
            "Store music token request failed (HTTP 200, errorCode=-5, status=2).",
            None,
        ),
        (
            "app/client.py",
            "Store license request declined (HTTP 200, m-allowed=false, failureType=3).",
            None,
        ),
        (
            "app/client.py",
            "Store license request failed (HTTP 200, errorCode=-5, status=2).",
            None,
        ),
        (
            "app/client.py",
            "Store playback lease request declined (HTTP 200, m-allowed=false, failureType=3).",
            None,
        ),
        (
            "app/client.py",
            "Store playback lease request failed (HTTP 200, errorCode=-5, status=2).",
            None,
        ),
        (
            "app/client.py",
            "Store playback metadata request declined (HTTP 200, m-allowed=false, failureType=3).",
            None,
        ),
        (
            "app/client.py",
            "Store playback metadata request failed (HTTP 200, errorCode=-5, status=2).",
            None,
        ),
        (
            "app/client.py",
            "Store license request declined (HTTP 200, m-allowed=false). Apple reported an offline device limit. Check your authorizations in Apple Music.",
            Some(DEVICE_LIMIT),
        ),
        ("app/client.py", "Store did not issue a music token.", None),
        (
            "app/client.py",
            "Store returned an invalid music token.",
            None,
        ),
        (
            "app/client.py",
            "Apple Account device request failed (native status 3).",
            None,
        ),
        ("app/client.py", "The Apple Store client is closed.", None),
        (
            "app/client.py",
            "Store playback did not include the requested song.",
            None,
        ),
        (
            "app/client.py",
            "Store did not grant a valid playback lease duration.",
            None,
        ),
        (
            "app/playback.py",
            "The saved Store profile is missing.",
            None,
        ),
        (
            "app/playback.py",
            "Store identity does not match the saved login.",
            None,
        ),
        (
            "app/playback.py",
            "Invalid Store hardware binding.",
            None,
        ),
        (
            "app/playback.py",
            "Invalid Store account identifier.",
            None,
        ),
        (
            "app/playback.py",
            "Unexpected Store machine header.",
            None,
        ),
        (
            "app/playback.py",
            "Could not read the Store playback identity.",
            None,
        ),
        (
            "app/playback.py",
            "Could not create a Store playback proof.",
            None,
        ),
        (
            "app/playback.py",
            "Unexpected Store playback packet.",
            None,
        ),
        (
            "app/drm.py",
            "Could not retrieve the FairPlay certificate.",
            None,
        ),
        (
            "app/drm.py",
            "Invalid FairPlay certificate response.",
            None,
        ),
        (
            "app/drm.py",
            "Store did not return a valid FairPlay license.",
            None,
        ),
        (
            "app/drm.py",
            "Could not process the FairPlay license.",
            None,
        ),
        (
            "media/stream.py",
            "FairPlay key rotation is not supported",
            None,
        ),
        (
            "app/state.py",
            "Another process is using this Apple Account device.",
            Some(BUSY),
        ),
        (
            "app/state.py",
            "Could not access the Apple Account file.",
            Some(FILE),
        ),
        (
            "app/state.py",
            "Could not read the saved Apple Account state.",
            Some(FILE),
        ),
        (
            "app/state.py",
            "Invalid Apple Account file size.",
            Some(FILE),
        ),
        (
            "app/state.py",
            "The legacy Apple Account device is missing its identity.",
            Some(FILE),
        ),
        (
            "app/state.py",
            "Could not save the Apple Account file.",
            Some(FILE),
        ),
    ];

    #[test]
    fn each_source_message_is_split_from_its_title_and_sorted() {
        for (file, text, kind) in CASES {
            for label in ["Session", "Login: Part 2"] {
                let message = format!("{label}: {text}");
                let core = gamdl_v5_error_core(&message);
                assert_eq!(core, *text, "{file}: {message}");
                assert_eq!(
                    classify_gamdl_v5_session_failure(&message, core),
                    *kind,
                    "{file}: {message}"
                );
            }
        }
    }

    #[test]
    fn the_sign_in_prompts_mean_sign_in_is_needed() {
        // `cli/prompts.py` and `cli/session.py`.
        for prompt in GAMDL_V5_SIGN_IN_PROMPTS {
            let message = format!("Session: {prompt} requires an interactive terminal");
            let core = gamdl_v5_error_core(&message);
            assert_eq!(
                classify_gamdl_v5_session_failure(&message, core),
                Some(SIGN_IN),
                "{message}"
            );
        }
    }

    #[test]
    fn any_other_question_gamdl_cannot_be_answered_is_its_own_kind() {
        // `require_terminal` in `cli/prompts.py` at v5.0, called with
        // "Stream selection" (and other descriptions) as well as the three
        // sign-in prompts.
        let other = "Session: Stream selection requires an interactive terminal";
        assert_eq!(
            classify_gamdl_v5_session_failure(other, other),
            Some(NEEDS_ANSWER)
        );
    }

    #[test]
    fn lyrics_only_skips_are_not_offered_not_failures() {
        // `cli/commands/runner.py` at v5.0.
        assert!(is_gamdl_v5_lyrics_not_offered_line(
            "↷ Some Song · skipped · Requested lyrics unavailable"
        ));
        assert!(is_gamdl_v5_lyrics_not_offered_line(
            "↷ Some Video · skipped · Lyrics require a song"
        ));
        assert!(!is_gamdl_v5_lyrics_not_offered_line(
            "✓ Some Song · downloaded"
        ));
    }

    #[test]
    fn each_new_kind_has_its_own_plain_advice() {
        let general = error_guidance("unknown");
        for kind in [SIGN_IN, BUSY, FILE, DEVICE_LIMIT, NEEDS_ANSWER] {
            assert_ne!(error_guidance(kind), general, "{kind}");
        }
    }
}
