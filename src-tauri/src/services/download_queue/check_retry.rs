// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// "Check Again" for files that did not pass their check (#1508).
//
// A download remembers each file that failed its check, or that could not be
// checked (`CheckTarget`). Retry on such a download looks at those files
// again and brings the item and the records up to date. It never downloads
// them: a new copy cannot yet be put in the right place safely, because
// MeedyaDL renames files and folders after a download, so a re-download
// could overwrite a healthy file or land beside the damaged one (D-102,
// #1437). The person is told how to replace a damaged file by hand.
//
// Nothing here changes, moves or deletes a media file.

use super::*;

use meedya_core::metadata::check::{
    not_checked, CannotRun, CheckDepths, CheckReport, MediaChecker, Outcome, Part,
};
use meedya_core::metadata::RetrySettings;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::services::download_check;

/// One file of a download that is still to be dealt with.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CheckTarget {
    /// The file.
    pub path: PathBuf,
    /// The download folder it was saved in, where records stop.
    pub root: PathBuf,
    /// A check of it ran and failed, and no later check has passed it.
    #[serde(default)]
    pub failed: bool,
}

/// Adds the "how to replace a damaged file" line, once, when a file is still
/// marked as failed.
pub(crate) fn add_replace_advice(lines: &mut Vec<String>, targets: &[CheckTarget]) {
    let advice = download_check::REPLACE_ADVICE;
    if targets.iter().any(|t| t.failed) && !lines.iter().any(|l| l == advice) {
        lines.push(advice.to_string());
    }
}

/// The files still to be dealt with after a run: what its own checks found,
/// and the earlier ones it did not check again.
pub(crate) fn targets_after_run(
    previous: &[CheckTarget],
    reports: &[CheckReport],
    root: &Path,
    exists: impl Fn(&Path) -> bool,
) -> Vec<CheckTarget> {
    let mut targets: Vec<CheckTarget> = reports
        .iter()
        .filter_map(|report| {
            let failed = match report.outcome {
                Outcome::Failed { .. } => true,
                Outcome::CouldNotRun { .. } => false,
                _ => return None,
            };
            Some(CheckTarget {
                path: report.path.clone(),
                root: root.to_path_buf(),
                failed,
            })
        })
        .collect();
    for old in previous {
        // A check that was stopped says nothing, so it replaces nothing.
        let replaced = reports
            .iter()
            .any(|r| r.path == old.path && r.outcome != Outcome::Cancelled);
        if !replaced && (old.failed || exists(&old.path)) {
            targets.push(old.clone());
        }
    }
    targets
}

/// [`targets_after_run`] for an attempt, off the async threads.
pub(crate) async fn after_run(
    queue: &QueueHandle,
    attempt: &Attempt,
    reports: &[CheckReport],
    root: PathBuf,
) -> Vec<CheckTarget> {
    let previous = queue.lock().await.check_targets_of(attempt);
    let reports = reports.to_vec();
    let kept_before = previous.clone();
    tokio::task::spawn_blocking(move || {
        targets_after_run(&previous, &reports, &root, |p| p.is_file())
    })
    .await
    // Losing the earlier files would lose their record here, so keep them.
    .unwrap_or(kept_before)
}

/// Whether a file is really gone (not merely impossible to look at).
fn is_gone(path: &Path) -> bool {
    matches!(std::fs::metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// Whether the folder a file sits in can be seen.
fn folder_there(path: &Path) -> bool {
    path.parent().is_some_and(Path::is_dir)
}

/// What the earlier targets become after looking at their files again, with
/// a line for each one whose mark changes (or stays because of a lowered
/// check). `reports` holds one report for each file that was there;
/// `gone` are the files that are no longer there although their folder is;
/// `forgotten` says whether a file's saved record could be removed.
pub(crate) fn targets_after_recheck(
    old: &[CheckTarget],
    reports: &[CheckReport],
    gone: &HashSet<PathBuf>,
    forgotten: impl Fn(&Path) -> bool,
) -> (Vec<CheckTarget>, Vec<String>) {
    let mut lines = Vec::new();
    let targets = old
        .iter()
        .filter_map(|target| {
            let mut next = target.clone();
            let name = download_check::file_label(&target.path);
            match reports.iter().find(|r| r.path == target.path) {
                // Gone, with its folder there: nothing is left to mark. With
                // the folder (or a drive) missing, it is kept as it was.
                None => {
                    if gone.contains(&target.path) && forgotten(&target.path) {
                        lines.push(format!(
                            "\"{name}\" is no longer there, so it is no longer marked."
                        ));
                        return None;
                    }
                }
                Some(report) => match report.outcome {
                    Outcome::Passed => {
                        if forgotten(&target.path) {
                            lines.push(format!(
                                "\"{name}\" passed its check this time and is no longer \
                                 marked."
                            ));
                            return None;
                        }
                    }
                    Outcome::Failed { .. } => next.failed = true,
                    // A lowered check shows nothing about a failure found
                    // before; an unchecked file stays only in the record.
                    Outcome::BelowStandard => {
                        if !target.failed {
                            return None;
                        }
                        lines.push(format!(
                            "\"{name}\" was checked below the recommended level, so it is \
                             still marked as failed. Set checking back to the recommended \
                             level (Settings > Advanced > Checking Downloaded Files) and \
                             choose Check Again."
                        ));
                    }
                    // "Could not check" (or stopped): kept as it was.
                    _ => {}
                },
            }
            Some(next)
        })
        .collect();
    (targets, lines)
}

/// What looking at a download's files again found.
#[derive(Debug)]
pub(crate) struct LookedAgain {
    /// The files still to be dealt with.
    pub targets: Vec<CheckTarget>,
    /// The lines for the person.
    pub lines: Vec<String>,
    /// What actually ran, when anything was there to check.
    pub log_line: Option<String>,
}

/// Checks the files of `targets` again and brings their saved records up to
/// date. `None` when it was stopped: nothing is then recorded or changed.
/// Only reads the media files.
pub(crate) async fn look_again(
    checker: Option<Arc<dyn MediaChecker>>,
    targets: Vec<CheckTarget>,
    depths: CheckDepths,
    retries: RetrySettings,
    cancel: Arc<AtomicBool>,
    data_dir: PathBuf,
) -> Option<LookedAgain> {
    let listing = targets.clone();
    let (files, gone, unseen) = tokio::task::spawn_blocking(move || {
        let mut files = Vec::new();
        let mut gone = HashSet::new();
        let mut unseen = Vec::new();
        for target in listing {
            if is_gone(&target.path) {
                if folder_there(&target.path) {
                    gone.insert(target.path);
                } else {
                    unseen.push(target.path);
                }
            } else if let Some(expect) = download_check::expect_for(&target.path, None) {
                files.push((target.path, expect));
            }
        }
        (files, gone, unseen)
    })
    .await
    .ok()?;
    let reports = download_check::check_files_with(
        checker,
        files,
        depths,
        retries,
        cancel.clone(),
        |_, _| {},
    )
    .await;
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    tokio::task::spawn_blocking(move || {
        let mut lines = Vec::new();
        let mut unforgotten = HashSet::new();
        let mut roots: Vec<PathBuf> = targets.iter().map(|t| t.root.clone()).collect();
        roots.sort();
        roots.dedup();
        for root in roots {
            let here = |path: &Path| targets.iter().any(|t| t.path == path && t.root == root);
            // What did not pass is recorded; what passed, or is gone, is
            // taken out of the records.
            let problems: Vec<CheckReport> = reports
                .iter()
                .filter(|r| r.outcome != Outcome::Passed && here(&r.path))
                .cloned()
                .collect();
            lines.extend(record_checks(&problems, &root, &data_dir));
            let settled: Vec<PathBuf> = reports
                .iter()
                .filter(|r| r.outcome == Outcome::Passed)
                .map(|r| r.path.clone())
                .chain(gone.iter().cloned())
                .filter(|p| here(p))
                .collect();
            unforgotten.extend(forget_checks(&settled, &root, &data_dir));
        }
        if !unforgotten.is_empty() {
            let mut names: Vec<String> = unforgotten
                .iter()
                .map(|p| download_check::file_label(p))
                .collect();
            names.sort();
            lines.push(format!(
                "The check result of {} file(s) could not be saved, so they are still \
                 marked: {}.",
                names.len(),
                download_check::name_list(&names)
            ));
        }
        // A file whose folder cannot be seen is reported as unreadable, and
        // its record is left exactly as it is.
        let mut described = reports.clone();
        described.extend(unseen.iter().map(|path| {
            not_checked(
                path,
                Part::Structure,
                CannotRun::Unreadable {
                    detail: "its folder cannot be found".to_string(),
                },
            )
        }));
        let mut all = download_check::describe(&described, &depths);
        all.extend(lines);
        let (next, changes) = targets_after_recheck(&targets, &reports, &gone, |path| {
            !unforgotten.contains(path)
        });
        all.extend(changes);
        add_replace_advice(&mut all, &next);
        LookedAgain {
            targets: next,
            lines: all,
            log_line: (!reports.is_empty())
                .then(|| download_check::judge_item(&reports, &depths).log_line),
        }
    })
    .await
    .ok()
}

/// What [`recheck_before_retry`] decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recheck {
    /// Carry on with an ordinary retry (a download that failed or was
    /// cancelled for another reason, or one with nothing to check).
    Continue,
    /// Nothing is to be downloaded.
    NothingToDownload,
}

/// Looks again at the files a download still has to deal with, when Retry
/// ("Check Again") is chosen. A download without any carries straight on.
///
/// # Errors
///
/// This download's files are already being looked at.
pub(crate) async fn recheck_before_retry(
    app: &AppHandle,
    queue: &QueueHandle,
    download_id: &str,
) -> Result<Recheck, String> {
    let Some(snapshot) = queue.lock().await.begin_recheck(download_id)? else {
        return Ok(Recheck::Continue);
    };
    let outcome = recheck(app, queue, download_id, &snapshot).await;
    queue.lock().await.end_recheck(download_id);
    Ok(outcome)
}

async fn recheck(
    app: &AppHandle,
    queue: &QueueHandle,
    download_id: &str,
    snapshot: &RecheckSnapshot,
) -> Recheck {
    let settings = load_settings_for_queue(app);
    emit_download_log(
        app,
        download_id,
        &format!("Checking {} file(s) again…", snapshot.targets.len()),
    );
    // Stops if the item is changed or removed meanwhile, or on quitting.
    let cancel = Arc::new(AtomicBool::new(false));
    let watcher = {
        let (app, queue, cancel) = (app.clone(), queue.clone(), cancel.clone());
        let (id, number) = (download_id.to_string(), snapshot.attempt);
        tokio::spawn(async move {
            let shutdown = tauri::Manager::state::<ShutdownSignal>(&app)
                .inner()
                .clone();
            while !shutdown.is_triggered() && queue.lock().await.attempt_number(&id) == Some(number)
            {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
            cancel.store(true, Ordering::Relaxed);
        })
    };
    let looked = look_again(
        download_check::ffmpeg_checker(app),
        snapshot.targets.clone(),
        settings.download_check_depths,
        RetrySettings {
            immediate: settings.save_retries_immediate.min(5),
            later_runs: settings.save_retries_later_runs.min(10),
        },
        cancel,
        crate::utils::platform::get_app_data_dir(app),
    )
    .await;
    watcher.abort();
    let Some(looked) = looked else {
        // Stopped: leave everything as it is.
        emit_download_log(app, download_id, download_check::STOPPED_LINE);
        return Recheck::NothingToDownload;
    };
    for line in looked.log_line.iter().chain(&looked.lines) {
        emit_download_log(app, download_id, line);
    }
    queue
        .lock()
        .await
        .apply_recheck(download_id, snapshot, looked.targets, looked.lines)
}
