// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Checking the files a download has just written (#1508).
// =======================================================
//
// The checking itself is the shared library's (`meedya_core::metadata::check`,
// MeedyaSuite-core #125): it runs the FFmpeg that MeedyaDL already installs,
// as a separate program, and only ever reads the file. This file decides
// which files are asked about, runs them two at a time, and turns the answers
// into what the person is told.
//
// Rules that hold everywhere:
//   * a check never changes, moves or deletes a file;
//   * a file is never described as checked when it was not;
//   * "could not check" is never "damaged".
//
// This is the ONLY place that builds an `FfmpegChecker` (a test below reads
// the source and fails otherwise), so every check goes through these rules.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use meedya_core::metadata::check::{
    check_with_retries, not_checked, CannotRun, CheckDepths, CheckReport, CheckRequest, Depth,
    Expect, FfmpegChecker, MediaChecker, MediaKind, Outcome, Part,
};
use meedya_core::metadata::RetrySettings;
use tauri::AppHandle;

use crate::services::metadata_tag_service;

/// How many files are checked at the same time.
pub(crate) const CHECKS_AT_ONCE: usize = 2;

/// The most file names one message lists before "and N more".
const MOST_NAMES: usize = 5;

/// The start of the message of a download that failed because every file
/// failed its check.
pub(crate) const ALL_FAILED_PREFIX: &str = "All files failed their check: ";

/// The warning for a download whose new files could not be listed.
pub(crate) const NOT_LISTED_LINE: &str =
    "MeedyaDL could not list the files this download wrote, so they are not checked. They \
     were kept as they are.";

/// How to replace a damaged file by hand, said once for an item that still
/// has one (D-102).
pub(crate) const REPLACE_ADVICE: &str = "MeedyaDL keeps damaged files as they are and does not \
     download them again by itself yet. To replace one: delete it, then download that song \
     again. If the album's folder or file names carry a label such as [Explicit] or [Dolby \
     Atmos], the new copy may be saved in a separate folder or under the plain name; move or \
     rename it yourself. Then choose Check Again.";

/// The line when a check was stopped before it looked at anything.
pub(crate) const STOPPED_LINE: &str = "Checking was stopped; nothing was recorded.";

/// A reason from the checker without FFmpeg's memory addresses
/// (`[mov @ 0x7712808140]` becomes `[mov]`), which mean nothing to anyone.
pub(crate) fn tidy_reason(reason: &str) -> String {
    static ADDRESS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r" @ (?:0x)?[0-9a-fA-F]{6,}").expect("a fixed pattern")
    });
    ADDRESS.replace_all(reason, "").into_owned()
}

/// The line for a download from a service whose files are not checked yet.
pub(crate) fn not_checked_service_line(service: &str) -> String {
    format!("Files from {service} downloads are not checked yet. They were kept as they are.")
}

/// The animated pictures MeedyaDL saves as video files. They have no sound.
/// `PortraitCover` and `ArtistCover` are the names older versions used.
const SILENT_VIDEO_NAMES: [&str; 5] = [
    "frontcover",
    "frontcoverportrait",
    "portraitcover",
    "artistspotlightcover",
    "artistcover",
];

/// What a file should be, from its name. `None`: not a file that is checked
/// (lyrics, pictures, subtitles and everything else).
pub(crate) fn expect_for(path: &Path, apple_length_ms: Option<u64>) -> Option<Expect> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let (kind, has_sound) = match extension.as_str() {
        "m4a" | "flac" | "mp3" | "ogg" | "opus" | "wav" | "aif" | "aiff" => {
            (MediaKind::Audio, Some(true))
        }
        "mp4" | "m4v" | "mov" | "mkv" | "webm" => {
            // A leading dot is how an animated cover is hidden on Linux.
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.trim_start_matches('.').to_ascii_lowercase())
                .unwrap_or_default();
            let silent = SILENT_VIDEO_NAMES.contains(&stem.as_str());
            (MediaKind::Video, (!silent).then_some(true))
        }
        _ => return None,
    };
    Some(Expect {
        kind: Some(kind),
        has_sound,
        length_ms: apple_length_ms,
    })
}

/// A checker that runs MeedyaDL's own FFmpeg, or `None` when `ffmpeg` or
/// `ffprobe` is not there.
pub(crate) fn ffmpeg_checker(app: &AppHandle) -> Option<Arc<dyn MediaChecker>> {
    let ffmpeg = metadata_tag_service::get_ffmpeg_path(app).ok()?;
    let ffprobe = metadata_tag_service::get_ffprobe_path(app).ok()?;
    Some(Arc::new(FfmpegChecker::new(ffmpeg, ffprobe)))
}

/// Checks each file, [`CHECKS_AT_ONCE`] at a time, and returns one report for
/// each, in the order given. `progress` is told how many are finished.
///
/// With no FFmpeg, every file is reported as not checked and no program is
/// started. A check stopped by `cancel` is reported as cancelled.
pub(crate) async fn check_files(
    app: &AppHandle,
    files: Vec<(PathBuf, Expect)>,
    depths: CheckDepths,
    retries: RetrySettings,
    cancel: Arc<AtomicBool>,
    progress: impl Fn(usize, usize) + Send + Sync,
) -> Vec<CheckReport> {
    check_files_with(
        ffmpeg_checker(app),
        files,
        depths,
        retries,
        cancel,
        progress,
    )
    .await
}

/// [`check_files`] with the checker passed in (`None`: there is no tool).
pub(crate) async fn check_files_with(
    checker: Option<Arc<dyn MediaChecker>>,
    files: Vec<(PathBuf, Expect)>,
    depths: CheckDepths,
    retries: RetrySettings,
    cancel: Arc<AtomicBool>,
    progress: impl Fn(usize, usize) + Send + Sync,
) -> Vec<CheckReport> {
    let total = files.len();
    let Some(checker) = checker else {
        return files
            .iter()
            .map(|(path, _)| {
                not_checked(
                    path,
                    Part::Structure,
                    CannotRun::ToolMissing {
                        tool: "FFmpeg".to_string(),
                    },
                )
            })
            .collect();
    };

    let mut reports: Vec<Option<CheckReport>> = files.iter().map(|_| None).collect();
    let mut waiting = files.iter().cloned().enumerate();
    let mut running = tokio::task::JoinSet::new();
    // Which file each running task has, so a task that stops unexpectedly
    // is still reported against its file.
    let mut ids = std::collections::HashMap::new();
    let mut finished = 0;
    loop {
        while running.len() < CHECKS_AT_ONCE {
            let Some((index, (path, expect))) = waiting.next() else {
                break;
            };
            if cancel.load(Ordering::Relaxed) {
                let mut report = not_checked(
                    &path,
                    Part::Structure,
                    CannotRun::ToolFailed {
                        detail: "stopped".to_string(),
                    },
                );
                report.outcome = Outcome::Cancelled;
                reports[index] = Some(report);
                continue;
            }
            let checker = checker.clone();
            let cancel = cancel.clone();
            let handle = running.spawn_blocking(move || {
                let request = CheckRequest {
                    path: &path,
                    expect,
                    depths,
                    cancel: Some(&cancel),
                };
                check_with_retries(checker.as_ref(), &request, &retries)
            });
            ids.insert(handle.id(), index);
        }
        let Some(done) = running.join_next_with_id().await else {
            break;
        };
        let (index, report) = match done {
            Ok((id, report)) => (ids[&id], report),
            Err(error) => {
                let index = ids[&error.id()];
                log::warn!("A file check stopped unexpectedly: {error}");
                let report = not_checked(
                    &files[index].0,
                    Part::Structure,
                    CannotRun::ToolFailed {
                        detail: "the check stopped unexpectedly".to_string(),
                    },
                );
                (index, report)
            }
        };
        let mut report = report;
        if let Outcome::Failed { reason, .. } = &mut report.outcome {
            *reason = tidy_reason(reason);
        }
        reports[index] = Some(report);
        finished += 1;
        progress(finished, total);
    }
    reports.into_iter().flatten().collect()
}

/// The name a message calls a file by.
pub(crate) fn file_label(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// At most [`MOST_NAMES`] names, then "and N more".
pub(crate) fn name_list(names: &[String]) -> String {
    let mut text = names
        .iter()
        .take(MOST_NAMES)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > MOST_NAMES {
        text.push_str(&format!(" and {} more", names.len() - MOST_NAMES));
    }
    text
}

/// What the person is told about the files that did not pass: one line for
/// each kind of result, never one for each file. Passed and cancelled files
/// are not mentioned.
pub(crate) fn describe(reports: &[CheckReport], _depths: &CheckDepths) -> Vec<String> {
    let mut failed = Vec::new();
    let mut no_tool = Vec::new();
    let mut unsupported = Vec::new();
    let mut unsupported_what: Vec<String> = Vec::new();
    let mut could_not = Vec::new();
    let mut below = Vec::new();
    for report in reports {
        let name = file_label(&report.path);
        match &report.outcome {
            Outcome::Passed | Outcome::Cancelled => {}
            Outcome::Failed { .. } => failed.push(name),
            Outcome::BelowStandard => below.push(name),
            Outcome::CouldNotRun { why, .. } => match why {
                CannotRun::ToolMissing { .. } => no_tool.push(name),
                CannotRun::Unsupported { what } => {
                    if !unsupported_what.contains(what) {
                        unsupported_what.push(what.clone());
                    }
                    unsupported.push(name);
                }
                _ => could_not.push(name),
            },
            // A result this version does not know is "not checked", never
            // "damaged".
            _ => could_not.push(name),
        }
    }
    let mut lines = Vec::new();
    if !failed.is_empty() {
        lines.push(format!(
            "{} file(s) failed their check and may be damaged: {}. They were kept as they \
             are. Choose Check Again to check them again.",
            failed.len(),
            name_list(&failed)
        ));
    }
    if !no_tool.is_empty() {
        lines.push(format!(
            "{} file(s) are not fully checked because FFmpeg could not be found: {}. They \
             were kept. Install FFmpeg in Settings > Tools, then choose Check Again.",
            no_tool.len(),
            name_list(&no_tool)
        ));
    }
    if !unsupported.is_empty() {
        lines.push(format!(
            "{} file(s) are not fully checked because this copy of FFmpeg cannot read {}: \
             {}. They were kept. Choose Check Again after changing FFmpeg in Settings > \
             Tools.",
            unsupported.len(),
            unsupported_what.join(", "),
            name_list(&unsupported)
        ));
    }
    if !could_not.is_empty() {
        lines.push(format!(
            "{} file(s) are not fully checked because the check took too long or the file \
             could not be read: {}. They were kept. Choose Check Again.",
            could_not.len(),
            name_list(&could_not)
        ));
    }
    if !below.is_empty() {
        lines.push(format!(
            "Checking is set below the recommended level (Settings > Advanced > Checking \
             Downloaded Files), so {} file(s) are marked not fully checked.",
            below.len()
        ));
    }
    lines
}

/// What a download's checks mean for the download as a whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ItemCheckResult {
    /// Every checked file ran its check and failed.
    pub all_failed: bool,
    /// The lines for the person ([`describe`]).
    pub warnings: Vec<String>,
    /// One line for the log saying what actually ran.
    pub log_line: String,
}

/// Judges a download's reports. Only files whose check ran and failed can
/// make a download fail: "could not check" never does.
pub(crate) fn judge_item(reports: &[CheckReport], depths: &CheckDepths) -> ItemCheckResult {
    let all_failed = !reports.is_empty()
        && reports
            .iter()
            .all(|r| matches!(r.outcome, Outcome::Failed { .. }));
    ItemCheckResult {
        all_failed,
        warnings: describe(reports, depths),
        log_line: log_line(reports),
    }
}

/// Whether `part` of this file's check ran at `depth` and did not fail.
fn ran_clean(report: &CheckReport, part: Part, depth: Depth) -> bool {
    if matches!(&report.outcome, Outcome::Failed { part: failed, .. } if *failed == part) {
        return false;
    }
    match part {
        Part::Sound => report.ran.sound == Some(depth),
        Part::Picture => report.ran.picture == Some(depth),
        _ => false,
    }
}

/// One line saying what actually ran. A part that did not run is never
/// counted as checked.
fn log_line(reports: &[CheckReport]) -> String {
    if reports.is_empty() {
        return "No new music or video files to check.".to_string();
    }
    let count = |test: &dyn Fn(&CheckReport) -> bool| reports.iter().filter(|r| test(r)).count();
    let total = reports.len();
    if reports.iter().all(|r| r.outcome == Outcome::Cancelled) {
        return STOPPED_LINE.to_string();
    }
    let looked_at = count(&|r| r.ran.structure != Depth::Off);
    let failed = count(&|r| matches!(r.outcome, Outcome::Failed { .. }));
    let passed = count(&|r| r.outcome == Outcome::Passed);
    let not_fully = total - passed - failed;

    let mut parts = Vec::new();
    for (number, text) in [
        (
            count(&|r| ran_clean(r, Part::Sound, Depth::Full)),
            "sound played through for",
        ),
        (
            count(&|r| ran_clean(r, Part::Sound, Depth::Quick)),
            "sound read but not played through for",
        ),
        (
            count(&|r| ran_clean(r, Part::Picture, Depth::Full)),
            "picture decoded for",
        ),
    ] {
        if number > 0 {
            parts.push(format!("{text} {number}"));
        }
    }
    let quick_pictures = count(&|r| ran_clean(r, Part::Picture, Depth::Quick));
    if quick_pictures > 0 {
        parts.push(format!("structure checked for {quick_pictures} video(s)"));
    }
    if failed > 0 {
        parts.push(format!("{failed} failed"));
    }
    if not_fully > 0 {
        parts.push(format!("{not_fully} not fully checked"));
    }
    let head = if passed == total {
        format!("Checked {total} file(s)")
    } else if looked_at == 0 && failed == 0 {
        format!("None of {total} file(s) could be checked")
    } else {
        format!("Check of {total} file(s)")
    };
    if parts.is_empty() {
        format!("{head}.")
    } else {
        format!("{head}: {}.", parts.join("; "))
    }
}

#[cfg(test)]
#[path = "download_check_tests.rs"]
mod tests;
