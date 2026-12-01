// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Retry for files that did not pass their check (#1508).
//
// A download remembers each file that failed its check, or that could not be
// checked (`CheckTarget`). Retry looks at those files again first. A file
// that now passes is forgotten; one that still cannot be checked is kept and
// nothing is downloaded for it; only a file whose check ran and failed (or
// that has since been deleted) is asked for again, by its own link. With
// "Overwrite Existing Files" off, GAMDL keeps the file already there, and the
// person is told how to get a fresh copy.
//
// MeedyaDL itself deletes and moves nothing here.

use super::*;

use meedya_core::metadata::check::{CheckReport, Outcome};
use meedya_core::metadata::RetrySettings;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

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
    /// Retry asks for it again.
    #[serde(default)]
    pub ask: bool,
    /// The link that asks for just this song or video; `None` when no such
    /// link can be told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// The link that asks for just the song or video in `path`: from the numbers
/// in the file's tags, or the download's own link when that was for one song
/// or video. `None` when neither says (for instance an animated cover).
pub(crate) fn file_link(path: &Path, urls: &[String]) -> Option<String> {
    use crate::services::apple_music_api::parse_apple_music_url;
    let expect = download_check::expect_for(path, None)?;
    // An animated cover is not something a link can ask for.
    expect.has_sound?;
    let first = urls.first()?;
    let parsed = parse_apple_music_url(first)?;
    let video = expect.kind == Some(meedya_core::metadata::check::MediaKind::Video);
    if let Ok(tag) = mp4ameta::Tag::read_from_path(path) {
        if let Some(id) = super::metadata_tag_service::song_id_of(&tag) {
            if video {
                return Some(format!(
                    "https://music.apple.com/{}/music-video/_/{id}",
                    parsed.storefront
                ));
            }
            let album = mp4ameta::FreeformIdent::new_static(
                crate::models::tag_registry::MEEDYA_NAMESPACE,
                crate::models::tag_registry::APPLE_MUSIC_ALBUM_ID_TAG,
            );
            let album = tag
                .strings_of(&album)
                .next()
                .map(str::to_string)
                .or_else(|| (parsed.content_type == "album").then(|| parsed.album_id.clone()));
            if let Some(link) = album.and_then(|album| {
                crate::services::duplicate_detector::build_track_url(
                    &parsed.storefront,
                    &album,
                    &id,
                )
            }) {
                return Some(link);
            }
        }
    }
    let one_item = urls.len() == 1
        && (parsed.song_id.is_some()
            || parsed.content_type == "song"
            || parsed.content_type == "music-video");
    one_item.then(|| first.clone())
}

/// The files still to be dealt with after a run: what its own checks found,
/// and the earlier ones it did not write again. The second value is those
/// earlier files that had failed, which the run was meant to replace.
pub(crate) fn targets_after_run(
    previous: &[CheckTarget],
    reports: &[CheckReport],
    root: &Path,
    link: impl Fn(&Path) -> Option<String>,
    exists: impl Fn(&Path) -> bool,
) -> (Vec<CheckTarget>, Vec<PathBuf>) {
    let mut targets = Vec::new();
    for report in reports {
        let failed = match report.outcome {
            Outcome::Failed { .. } => true,
            Outcome::CouldNotRun { .. } => false,
            _ => continue,
        };
        targets.push(CheckTarget {
            path: report.path.clone(),
            root: root.to_path_buf(),
            failed,
            ask: failed,
            link: link(&report.path),
        });
    }
    let mut carried = Vec::new();
    for old in previous {
        // A check that was stopped says nothing, so it replaces nothing.
        if reports
            .iter()
            .any(|r| r.path == old.path && r.outcome != Outcome::Cancelled)
        {
            continue;
        }
        if old.failed {
            carried.push(old.path.clone());
            targets.push(old.clone());
        } else if exists(&old.path) {
            targets.push(old.clone());
        }
    }
    (targets, carried)
}

/// [`targets_after_run`] for an attempt, reading tags off the async
/// threads, with the lines about files that were not downloaded again.
pub(crate) async fn after_run(
    queue: &QueueHandle,
    attempt: &Attempt,
    reports: &[CheckReport],
    root: PathBuf,
    overwrite: bool,
) -> (Vec<CheckTarget>, Vec<String>) {
    let (previous, skipped, urls) = {
        let mut q = queue.lock().await;
        let urls = q
            .get_status()
            .into_iter()
            .find(|s| s.id == attempt.id)
            .map(|s| s.urls)
            .unwrap_or_default();
        (
            q.check_targets_of(attempt),
            q.already_there_of(attempt),
            urls,
        )
    };
    let reports = reports.to_vec();
    let kept_before = previous.clone();
    tokio::task::spawn_blocking(move || {
        let exists = |p: &Path| p.is_file();
        let (targets, carried) = targets_after_run(
            &previous,
            &reports,
            &root,
            |path| file_link(path, &urls),
            exists,
        );
        let lines = not_downloaded_lines(&carried, &skipped, overwrite, exists);
        (targets, lines)
    })
    .await
    // Losing the earlier files would lose their Retry, so keep them.
    .unwrap_or((kept_before, Vec::new()))
}

/// The line for a failed file GAMDL left alone because it is still there and
/// Overwrite is off.
fn kept_line(name: &str) -> String {
    format!(
        "\"{name}\" was not downloaded again: the copy that failed its check is still there \
         and Overwrite Existing Files is off. Delete that file, or turn on Overwrite Existing \
         Files, then choose Retry."
    )
}

/// What to say about failed files a retry did not write again. `skipped` is
/// the files GAMDL said were already there.
pub(crate) fn not_downloaded_lines(
    carried: &[PathBuf],
    skipped: &[PathBuf],
    overwrite: bool,
    exists: impl Fn(&Path) -> bool,
) -> Vec<String> {
    let resolve = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let skipped: HashSet<PathBuf> = skipped.iter().map(|p| resolve(p)).collect();
    carried
        .iter()
        .map(|path| {
            let name = download_check::file_label(path);
            if !exists(path) {
                format!(
                    "\"{name}\" was not downloaded again, and the copy that failed its check \
                     is no longer there. Choose Retry to try again."
                )
            } else if !overwrite && skipped.contains(&resolve(path)) {
                kept_line(&name)
            } else {
                // Turning Overwrite on would not be sure to help: extra-format
                // copies never overwrite.
                format!(
                    "\"{name}\" was not downloaded again: the copy that failed its check is \
                     still there. Delete that file, then choose Retry."
                )
            }
        })
        .collect()
}

/// The lines for failed files that GAMDL's own output says it skipped because
/// they are already there (Overwrite off). `None` when there is none.
pub(crate) fn skipped_failed_message(
    targets: &[CheckTarget],
    skipped: &[PathBuf],
    overwrite: bool,
) -> Option<String> {
    if overwrite {
        return None;
    }
    let resolve = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let skipped: HashSet<PathBuf> = skipped.iter().map(|p| resolve(p)).collect();
    let lines: Vec<String> = targets
        .iter()
        .filter(|t| t.ask && skipped.contains(&resolve(&t.path)))
        .map(|t| kept_line(&download_check::file_label(&t.path)))
        .collect();
    (!lines.is_empty()).then(|| lines.join(" "))
}

/// What the earlier targets become after looking at their files again.
/// `reports` holds one report for each file that was there; `root_there`
/// says whether a download folder can be seen at all.
pub(crate) fn targets_after_recheck(
    old: &[CheckTarget],
    reports: &[CheckReport],
    root_there: impl Fn(&Path) -> bool,
) -> Vec<CheckTarget> {
    old.iter()
        .filter_map(|target| {
            let mut next = target.clone();
            match reports.iter().find(|r| r.path == target.path) {
                // Not looked at: the file is gone. A failed one is asked for
                // again, unless its whole folder (a drive) is missing. An
                // unchecked one that is gone is forgotten.
                None => {
                    let there = root_there(&target.root);
                    if !target.failed && there {
                        return None;
                    }
                    next.ask = target.failed && there;
                }
                Some(report) => match report.outcome {
                    Outcome::Passed => return None,
                    Outcome::Failed { .. } => {
                        next.failed = true;
                        next.ask = true;
                    }
                    // A lowered check shows nothing about a failure found
                    // before; an unchecked file stays only in the record.
                    Outcome::BelowStandard => {
                        if !target.failed {
                            return None;
                        }
                        next.ask = false;
                    }
                    Outcome::Cancelled => {}
                    // "Could not check": kept, and nothing is downloaded.
                    _ => next.ask = false,
                },
            }
            Some(next)
        })
        .collect()
}

/// What [`recheck_before_retry`] decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recheck {
    /// Carry on with the retry.
    Continue,
    /// Nothing is to be downloaded; the item has been brought up to date.
    NothingToDownload,
}

/// Looks again at the files a download still has to deal with, before a
/// Retry. A download without any carries straight on.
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
    use std::sync::atomic::{AtomicBool, Ordering};

    let settings = load_settings_for_queue(app);
    let depths = settings.download_check_depths;
    let files: Vec<_> = {
        let targets = snapshot.targets.clone();
        tokio::task::spawn_blocking(move || {
            targets
                .into_iter()
                // Only a file that is really gone is left out; one that
                // cannot be looked at is checked, and reported as unreadable.
                .filter(|t| {
                    !matches!(std::fs::metadata(&t.path),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound)
                })
                .filter_map(|t| download_check::expect_for(&t.path, None).map(|e| (t.path, e)))
                .collect()
        })
        .await
        .unwrap_or_default()
    };
    emit_download_log(
        app,
        download_id,
        &format!("Checking {} file(s) again before the retry…", files.len()),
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
    let reports = download_check::check_files(
        app,
        files,
        depths,
        RetrySettings {
            immediate: settings.save_retries_immediate.min(5),
            later_runs: settings.save_retries_later_runs.min(10),
        },
        cancel.clone(),
        |_, _| {},
    )
    .await;
    let stopped = cancel.load(Ordering::Relaxed);
    watcher.abort();
    if stopped {
        // The item moved on while we looked: leave everything as it is.
        return Recheck::NothingToDownload;
    }

    // Remember the results, folder by folder.
    let mut lines = download_check::describe(&reports, &depths);
    let mut roots: Vec<PathBuf> = snapshot.targets.iter().map(|t| t.root.clone()).collect();
    roots.sort();
    roots.dedup();
    for root in roots {
        let of_root: Vec<CheckReport> = reports
            .iter()
            .filter(|r| {
                snapshot
                    .targets
                    .iter()
                    .any(|t| t.path == r.path && t.root == root)
            })
            .cloned()
            .collect();
        lines.extend(super::checking::remember(app, of_root, root).await);
    }
    if !reports.is_empty() {
        emit_download_log(
            app,
            download_id,
            &download_check::judge_item(&reports, &depths).log_line,
        );
    }
    let targets = targets_after_recheck(&snapshot.targets, &reports, |root| root.is_dir());
    for old in &snapshot.targets {
        if reports.iter().any(|r| r.path == old.path) {
            continue;
        }
        let name = download_check::file_label(&old.path);
        match targets.iter().find(|t| t.path == old.path) {
            None => lines.push(format!(
                "\"{name}\" is no longer there, so it is not checked."
            )),
            Some(t) if !t.ask => lines.push(format!(
                "\"{name}\" was not downloaded again, because its download folder cannot \
                 be found."
            )),
            Some(_) => {}
        }
    }
    for target in targets.iter().filter(|t| t.ask && t.link.is_none()) {
        lines.push(format!(
            "\"{}\" cannot be asked for on its own.",
            download_check::file_label(&target.path)
        ));
    }
    for line in &lines {
        emit_download_log(app, download_id, line);
    }
    queue
        .lock()
        .await
        .apply_recheck(download_id, snapshot, targets, lines)
}
