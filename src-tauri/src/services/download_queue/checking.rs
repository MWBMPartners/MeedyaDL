// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Checking one download's new files (#1508).
//
// Runs near the end of an item, after the extra-format copies, the tagging
// and the renames: it lists the music and video files this run wrote, has
// them checked (`services::download_check`) and remembers the ones that did
// not pass (`record_checks`). It never changes or deletes a media file.

use super::*;

use meedya_core::metadata::check::{CheckDepths, CheckReport};
use meedya_core::metadata::RetrySettings;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use crate::services::download_check;

/// What tells this run's files from the ones that were there before: the
/// same facts the rest of the run uses.
#[derive(Debug, Clone)]
pub(crate) struct RunFiles {
    /// The folder the run saved into; `None` when it is not known.
    pub folder: Option<String>,
    /// The music files there when the run started.
    pub music_before: Option<Arc<HashSet<PathBuf>>>,
    /// The videos there when the run started.
    pub videos_before: Option<HashSet<PathBuf>>,
    /// When the run started.
    pub since: Option<SystemTime>,
    /// Whether the run had Overwrite on.
    pub overwrite: bool,
}

/// The music and video files this run wrote, or `None` when they cannot be
/// listed (no known folder, a folder that cannot be read, or stopped).
pub(crate) fn new_files(run: &RunFiles, stop: &dyn Fn() -> bool) -> Option<Vec<PathBuf>> {
    let folder = Path::new(run.folder.as_deref().filter(|f| !f.is_empty())?);
    std::fs::read_dir(folder).ok()?;
    let mut files = super::lyrics_pass::fresh_m4a_under(
        folder,
        run.music_before.as_deref(),
        run.since,
        run.overwrite,
        stop,
    )?;
    let videos: Vec<PathBuf> = super::lyrics_pass::video_files_to_depth(folder, 10)
        .into_iter()
        .filter(|p| !crate::utils::working_folders::is_working_folder_path(p))
        .collect();
    files.extend(super::lyrics_pass::this_downloads_videos(
        &videos,
        run.videos_before.as_ref(),
        run.since,
    ));
    files.sort();
    files.dedup();
    (!stop()).then_some(files)
}

/// What checking a download found.
#[derive(Debug, Default)]
pub(crate) struct Checked {
    /// One report for each file checked.
    pub reports: Vec<CheckReport>,
    /// The download's files could not be listed, so none were checked.
    pub not_listed: bool,
    /// Lines about results that could not be saved.
    pub record_warnings: Vec<String>,
}

/// How often a long check writes a line, so it is not taken for stuck. Each
/// check has its own time limits, so this cannot hide one that never ends.
const STILL_CHECKING_EVERY: Duration = Duration::from_secs(60);

/// Checks `files` for `attempt`, showing "Checking files (3 of 12)", and
/// stopping when the item is cancelled, retried or removed, or MeedyaDL is
/// quitting.
pub(crate) async fn check_for_attempt(
    app: &AppHandle,
    queue: &QueueHandle,
    attempt: &Attempt,
    shutdown: &ShutdownSignal,
    files: Vec<PathBuf>,
    depths: CheckDepths,
    retries: RetrySettings,
) -> Vec<CheckReport> {
    let files: Vec<_> = files
        .into_iter()
        .filter_map(|path| download_check::expect_for(&path, None).map(|e| (path, e)))
        .collect();
    if files.is_empty() {
        return Vec::new();
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let watcher = {
        let (app, queue, attempt) = (app.clone(), queue.clone(), attempt.clone());
        let (shutdown, cancel) = (shutdown.clone(), cancel.clone());
        tokio::spawn(async move {
            let mut said = tokio::time::Instant::now();
            loop {
                if shutdown.is_triggered() || !queue.lock().await.should_keep_running(&attempt) {
                    cancel.store(true, Ordering::Relaxed);
                    return;
                }
                if said.elapsed() >= STILL_CHECKING_EVERY {
                    said = tokio::time::Instant::now();
                    emit_verbose_download_log(&app, &attempt.id, "Still checking files…");
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
    };
    let label = |done: usize, total: usize| {
        super::progress_stages::set_label_only_for(
            app,
            queue,
            attempt,
            &format!("Checking files ({done} of {total})"),
        );
    };
    label(0, files.len());
    let reports =
        download_check::check_files(app, files, depths, retries, cancel.clone(), label).await;
    watcher.abort();
    reports
}

/// Lists this run's files, checks them and remembers the ones that did not
/// pass. `None` when the item was cancelled or replaced, or MeedyaDL is
/// quitting, before anything was looked at.
pub(crate) async fn check_download(
    app: &AppHandle,
    queue: &QueueHandle,
    attempt: &Attempt,
    shutdown: &ShutdownSignal,
    run: RunFiles,
    depths: CheckDepths,
    retries: RetrySettings,
) -> Option<Checked> {
    if shutdown.is_triggered() || !queue.lock().await.should_keep_running(attempt) {
        return None;
    }
    let listing = {
        let run = run.clone();
        let (queue, attempt, shutdown) = (queue.clone(), attempt.clone(), shutdown.clone());
        tokio::task::spawn_blocking(move || {
            let stop = || {
                shutdown.is_triggered()
                    || queue
                        .try_lock()
                        .is_ok_and(|q| !q.should_keep_running(&attempt))
            };
            new_files(&run, &stop)
        })
        .await
        .ok()
        .flatten()
    };
    let Some(files) = listing else {
        let stopped = shutdown.is_triggered() || !queue.lock().await.should_keep_running(attempt);
        return (!stopped).then(|| Checked {
            not_listed: true,
            ..Checked::default()
        });
    };
    let reports = check_for_attempt(app, queue, attempt, shutdown, files, depths, retries).await;
    let record_warnings = match run.folder {
        Some(folder) => remember(app, reports.clone(), PathBuf::from(folder)).await,
        None => Vec::new(),
    };
    Some(Checked {
        reports,
        not_listed: false,
        record_warnings,
    })
}

/// Says in the activity log that this item's service is not checked yet.
pub(crate) async fn log_not_checked(app: &AppHandle, queue: &QueueHandle, attempt: &Attempt) {
    let url = {
        let q = queue.lock().await;
        q.get_status()
            .into_iter()
            .find(|s| s.id == attempt.id)
            .and_then(|s| s.urls.into_iter().next())
    };
    let service = url
        .as_deref()
        .and_then(crate::models::media_service::MediaServiceId::from_url)
        .map_or("these", |s| s.display_name());
    emit_download_log(
        app,
        &attempt.id,
        &download_check::not_checked_service_line(service),
    );
}

/// [`record_checks`] off the async threads.
pub(crate) async fn remember(
    app: &AppHandle,
    reports: Vec<CheckReport>,
    library_root: PathBuf,
) -> Vec<String> {
    let data_dir = crate::utils::platform::get_app_data_dir(app);
    tokio::task::spawn_blocking(move || record_checks(&reports, &library_root, &data_dir))
        .await
        .unwrap_or_else(|e| {
            log::warn!("The check results could not be saved: {e}");
            vec![
                "The check results could not be saved, so they will not be remembered.".to_string(),
            ]
        })
}

#[cfg(test)]
#[path = "checking_tests.rs"]
mod tests;
