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
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use super::staging::plan::SavedVerdict;
use crate::services::download_check;
use crate::utils::tag_save::{file_facts, FileFacts};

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

/// Each file's facts, taken just before its check.
pub(crate) type Facts = HashMap<PathBuf, FileFacts>;

/// The files of `files` that look like older files under a new folder name:
/// one of the same name was there before the run and is gone now. MeedyaDL
/// cannot show it saved them in this download, so they are never repaired.
pub(crate) fn looks_moved(files: &[PathBuf], run: &RunFiles) -> HashSet<PathBuf> {
    let gone: HashSet<&std::ffi::OsStr> = run
        .music_before
        .iter()
        .flat_map(|before| before.iter())
        .chain(run.videos_before.iter().flatten())
        .filter(|p| !p.exists())
        .filter_map(|p| p.file_name())
        .collect();
    files
        .iter()
        .filter(|p| p.file_name().is_some_and(|n| gone.contains(n)))
        .cloned()
        .collect()
}

/// What checking a download found.
#[derive(Debug, Default)]
pub(crate) struct Checked {
    /// One report for each file checked.
    pub reports: Vec<CheckReport>,
    /// Each file's facts, taken just before its check.
    pub facts: Facts,
    /// Files MeedyaDL cannot show it saved in this download.
    pub not_ours: HashSet<PathBuf>,
    /// The download's files could not be listed, so none were checked.
    pub not_listed: bool,
    /// Lines about results that could not be saved.
    pub record_warnings: Vec<String>,
}

/// How often a long check writes a line, so it is not taken for stuck. Each
/// check has its own time limits, so this cannot hide one that never ends.
const STILL_CHECKING_EVERY: Duration = Duration::from_secs(60);

/// A flag that is set once `attempt` should stop (cancelled, retried,
/// removed, or MeedyaDL quitting). While it runs it writes a line now and
/// then, so long work is not taken for stuck: each step has its own time
/// limit. Stop the returned task when the work is done.
pub(crate) fn watch_attempt(
    app: &AppHandle,
    queue: &QueueHandle,
    attempt: &Attempt,
    shutdown: &ShutdownSignal,
) -> (Arc<AtomicBool>, tokio::task::JoinHandle<()>) {
    let cancel = Arc::new(AtomicBool::new(false));
    let (app, queue, attempt) = (app.clone(), queue.clone(), attempt.clone());
    let (shutdown, flag) = (shutdown.clone(), cancel.clone());
    let watcher = tokio::spawn(async move {
        let mut said = tokio::time::Instant::now();
        loop {
            if shutdown.is_triggered() || !queue.lock().await.should_keep_running(&attempt) {
                flag.store(true, Ordering::Relaxed);
                return;
            }
            if said.elapsed() >= STILL_CHECKING_EVERY {
                said = tokio::time::Instant::now();
                emit_verbose_download_log(&app, &attempt.id, "Still checking files…");
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    });
    (cancel, watcher)
}

/// Checks `files` for `attempt`, showing "Checking files (3 of 12)". FFmpeg
/// is installed first if it is missing. Also returns each file's facts,
/// taken just before its check.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn check_for_attempt(
    app: &AppHandle,
    queue: &QueueHandle,
    attempt: &Attempt,
    shutdown: &ShutdownSignal,
    files: Vec<PathBuf>,
    depths: CheckDepths,
    retries: RetrySettings,
    on_facts: impl FnOnce(&Facts) + Send + 'static,
) -> (Vec<CheckReport>, Facts) {
    let files: Vec<_> = files
        .into_iter()
        .filter_map(|path| download_check::expect_for(&path, None).map(|e| (path, e)))
        .collect();
    if files.is_empty() {
        return Default::default();
    }
    super::repair_app::ensure_ffmpeg(app, Some(&attempt.id)).await;
    let facts = {
        let paths: Vec<PathBuf> = files.iter().map(|f| f.0.clone()).collect();
        tokio::task::spawn_blocking(move || {
            let facts = paths
                .into_iter()
                .filter_map(|p| file_facts(&p).ok().map(|facts| (p, facts)))
                .collect::<Facts>();
            // Before any check starts.
            on_facts(&facts);
            facts
        })
        .await
        .unwrap_or_default()
    };
    let (cancel, watcher) = watch_attempt(app, queue, attempt, shutdown);
    let label = |done: usize, total: usize| {
        super::progress_stages::set_label_only_for(
            app,
            queue,
            attempt,
            &format!("Checking files ({done} of {total})"),
        );
    };
    label(0, files.len());
    let reports = download_check::check_files(app, files, depths, retries, cancel, label).await;
    watcher.abort();
    (reports, facts)
}

/// What is needed to remember a download's files before they are checked, so
/// that quitting, crashing or cancelling part-way loses none (#1520).
#[derive(Debug, Clone)]
pub(crate) struct NoteSource {
    pub data_dir: PathBuf,
    pub download: String,
    pub urls: Vec<String>,
    pub overrides: Option<GamdlOptions>,
    pub root: PathBuf,
    pub runs: u32,
}

impl NoteSource {
    fn source(&self) -> super::repair::Source<'_> {
        super::repair::Source {
            download: &self.download,
            urls: &self.urls,
            overrides: self.overrides.as_ref(),
            root: &self.root,
            runs: self.runs,
        }
    }

    /// Notes every listed file as still to check, except those MeedyaDL
    /// cannot show it saved: a later failed check would replace them.
    pub(crate) fn note(&self, facts: &Facts, not_ours: &HashSet<PathBuf>) {
        let files = facts
            .iter()
            .filter(|(path, _)| !not_ours.contains(*path))
            .map(|(path, facts)| (path.clone(), *facts))
            .collect();
        super::repair::note_checks(&self.data_dir, &self.source(), &[], files);
    }
}

/// Lists this run's files, checks them and remembers the ones that did not
/// pass. `None` when the item was cancelled or replaced, or MeedyaDL is
/// quitting, before anything was looked at.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn check_download(
    app: &AppHandle,
    queue: &QueueHandle,
    attempt: &Attempt,
    shutdown: &ShutdownSignal,
    run: RunFiles,
    depths: CheckDepths,
    retries: RetrySettings,
    note: Option<NoteSource>,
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
    let not_ours = looks_moved(&files, &run);
    let skip = not_ours.clone();
    let (reports, facts) = check_for_attempt(
        app,
        queue,
        attempt,
        shutdown,
        files,
        depths,
        retries,
        move |facts| {
            if let Some(note) = note {
                note.note(facts, &skip);
            }
        },
    )
    .await;
    let record_warnings = match run.folder {
        Some(folder) => remember(app, reports.clone(), PathBuf::from(folder)).await,
        None => Vec::new(),
    };
    Some(Checked {
        reports,
        facts,
        not_ours,
        not_listed: false,
        record_warnings,
    })
}

/// What checking, and repairing, a download means for its queue item.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ItemOutcome {
    /// Every checked file is still damaged: the item fails with this.
    pub failure: Option<String>,
    /// Lines the item keeps as warnings (none when it fails).
    pub warnings: Vec<String>,
    /// How each file came out, after any repair. Only a staged download reads
    /// it (#1448); a file not named here was not fully checked.
    pub verdicts: HashMap<PathBuf, SavedVerdict>,
}

/// What a check says about moving the file into the library.
pub(crate) fn verdict_of(report: &CheckReport) -> SavedVerdict {
    match report.outcome {
        meedya_core::metadata::check::Outcome::Passed => SavedVerdict::Passed,
        meedya_core::metadata::check::Outcome::Failed { .. } => SavedVerdict::Failed,
        _ => SavedVerdict::NotFullyChecked,
    }
}

/// Judges a download once its repairs are done.
pub(crate) fn outcome_of(
    handled: &super::repair::Handled,
    record_warnings: Vec<String>,
) -> ItemOutcome {
    let judged = download_check::judge_item(&handled.reports);
    let mut lines = handled.warnings.clone();
    lines.extend(judged.warnings);
    let verdicts = handled
        .reports
        .iter()
        .map(|r| (r.path.clone(), verdict_of(r)))
        .collect();
    if judged.all_failed {
        ItemOutcome {
            failure: Some(format!(
                "{}{}",
                download_check::ALL_FAILED_PREFIX,
                lines.join(" ")
            )),
            warnings: record_warnings,
            verdicts,
        }
    } else {
        lines.extend(record_warnings);
        ItemOutcome {
            failure: None,
            warnings: lines,
            verdicts,
        }
    }
}

/// Checks the files this run wrote, repairs any that fail, and says what that
/// means for the item.
pub(crate) async fn check_and_repair(
    app: &AppHandle,
    queue: &QueueHandle,
    attempt: &Attempt,
    shutdown: &ShutdownSignal,
    run: RunFiles,
) -> ItemOutcome {
    let settings = load_settings_for_queue(app);
    let root = run.folder.clone().map(PathBuf::from);
    let (urls, overrides) = queue.lock().await.request_of(&attempt.id);
    let note = root.clone().map(|root| NoteSource {
        data_dir: crate::utils::platform::get_app_data_dir(app),
        download: attempt.id.clone(),
        urls: urls.clone(),
        overrides: overrides.clone(),
        root,
        runs: settings.save_retries_later_runs.min(10),
    });
    let checked = check_download(
        app,
        queue,
        attempt,
        shutdown,
        run,
        settings.download_check_depths,
        RetrySettings {
            immediate: settings.save_retries_immediate.min(5),
            later_runs: settings.save_retries_later_runs.min(10),
        },
        note,
    )
    .await;
    // `None`: the item ended, or MeedyaDL is quitting.
    let Some(checked) = checked else {
        return ItemOutcome::default();
    };
    let Some(root) = root.filter(|_| !checked.not_listed) else {
        return ItemOutcome {
            failure: None,
            warnings: vec![download_check::NOT_LISTED_LINE.to_string()],
            verdicts: HashMap::new(),
        };
    };
    emit_download_log(
        app,
        &attempt.id,
        &download_check::judge_item(&checked.reports).log_line,
    );
    let (cancel, watcher) = watch_attempt(app, queue, attempt, shutdown);
    let handled = match super::repair_app::app_env(app, cancel) {
        Some(env) => {
            let download = super::repair::CheckedDownload {
                source: super::repair::Source {
                    download: &attempt.id,
                    urls: &urls,
                    overrides: overrides.as_ref(),
                    root: &root,
                    runs: settings.save_retries_later_runs.min(10),
                },
                facts: &checked.facts,
                not_ours: &checked.not_ours,
                repair: settings.repair_damaged_downloads,
            };
            env.handle_check(&download, checked.reports, |left| {
                super::progress_stages::set_label_only_for(
                    app,
                    queue,
                    attempt,
                    &format!("Repairing {left} damaged file(s)…"),
                );
            })
            .await
        }
        // No FFmpeg at all: nothing was checked, and MeedyaDL will check it
        // by itself later.
        None => super::repair::remember_unchecked(
            &crate::utils::platform::get_app_data_dir(app),
            &super::repair::Source {
                download: &attempt.id,
                urls: &urls,
                overrides: overrides.as_ref(),
                root: &root,
                runs: settings.save_retries_later_runs.min(10),
            },
            &checked.facts,
            &checked.not_ours,
            checked.reports,
        ),
    };
    watcher.abort();
    for line in &handled.log {
        emit_download_log(app, &attempt.id, line);
    }
    let outcome = outcome_of(&handled, checked.record_warnings);
    if let (Some(_), true, Some(url)) = (
        outcome.failure.as_ref(),
        handled.all_failures_pending,
        urls.first(),
    ) {
        // Repaired at a later start, this download is no longer a failure.
        super::repair::note_failed(
            &crate::utils::platform::get_app_data_dir(app),
            super::repair::FailedItem {
                download: attempt.id.clone(),
                url: url.clone(),
            },
        );
    }
    outcome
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
