// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Output-path detection, format annotation, file counting, manifest writing, and cover-art helpers.
//
// Extracted verbatim from the former single-file `download_queue.rs`
// during the behaviour-preserving module split. `use super::*;` pulls in
// the shared imports and sibling items re-exported by the module root.

use super::*;

use meedya_core::metadata::check::{CheckReport, Depth, Outcome, Part};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Normalises a URL for duplicate detection by lowercasing the domain,
/// stripping trailing slashes, and removing query parameters except
/// essential ones like `?i=` (Apple Music track IDs within album URLs).
///
/// This produces a canonical form so that cosmetically different URLs
/// pointing to the same resource are recognised as duplicates:
///   - `https://Music.Apple.Com/us/album/...` == `https://music.apple.com/us/album/...`
///   - `https://music.apple.com/us/album/foo/123/` == `https://music.apple.com/us/album/foo/123`
///   - `https://music.apple.com/us/album/foo/123?ls=1` == `https://music.apple.com/us/album/foo/123`
///   - `https://music.apple.com/us/album/foo/123?i=456` is kept distinct (track-specific)
///
/// Extract album name and artist name from an Apple Music URL at enqueue time.
///
/// Apple Music URLs have the format:
///   `https://music.apple.com/{storefront}/album/{album-slug}/{id}`
///
/// The album slug is a hyphenated lowercase version of the album name.
/// Artist name is not available from the URL alone — it will be populated
/// later from the Apple Music API during enrichment (Step 1). For artist
/// URLs the artist slug is extracted instead.
///
/// Returns `(album_name, artist_name)` — artist is always `None` from URL parsing.
pub(crate) fn extract_album_info_from_url(url: &str) -> (Option<String>, Option<String>) {
    let Ok(parsed) = url::Url::parse(url) else {
        return (None, None);
    };
    let segments: Vec<&str> = parsed.path_segments().map_or(vec![], |s| s.collect());

    // Find album slug: /album/{slug}/{id}
    for (i, seg) in segments.iter().enumerate() {
        if *seg == "album" && i + 1 < segments.len() {
            let slug = segments[i + 1];
            // Convert hyphenated slug to title case: "the-platinum-collection" → "The Platinum Collection"
            let name = slug
                .split('-')
                .map(|word| {
                    let mut chars = word.chars();
                    match chars.next() {
                        Some(c) => c.to_uppercase().to_string() + chars.as_str(),
                        None => String::new(),
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            return (Some(name), None);
        }
        // Artist URLs: /artist/{slug}/{id}
        if *seg == "artist" && i + 1 < segments.len() {
            let slug = segments[i + 1];
            let name = slug
                .split('-')
                .map(|word| {
                    let mut chars = word.chars();
                    match chars.next() {
                        Some(c) => c.to_uppercase().to_string() + chars.as_str(),
                        None => String::new(),
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            return (None, Some(name));
        }
    }

    (None, None)
}

/// Format a human-readable label identifying the content of a queue item,
/// for use in user-visible activity-log messages where "this content" would
/// otherwise be ambiguous. Prefers the cached Apple Music API names
/// (`artist_name` — `album_name` — `current_track`) populated at enqueue
/// time, and falls back to the first URL when names are unavailable.
///
/// `pub(crate)` because the activity log emitter ([`crate::utils::activity_log::emit_download_log`])
/// auto-enriches every `[MeedyaDL]` line with this label so the on-disk
/// log and UI both identify which queued item a message refers to.
pub(crate) fn format_content_label(status: &QueueItemStatus) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(3);
    if let Some(artist) = status.artist_name.as_deref().filter(|s| !s.is_empty()) {
        parts.push(artist);
    }
    if let Some(album) = status.album_name.as_deref().filter(|s| !s.is_empty()) {
        parts.push(album);
    }
    if let Some(track) = status.current_track.as_deref().filter(|s| !s.is_empty()) {
        parts.push(track);
    }
    if !parts.is_empty() {
        return parts.join(" — ");
    }
    status
        .urls
        .first()
        .map(|u| redact_url_query(u))
        .unwrap_or_else(|| "unknown content".to_string())
}

/// The one check an attempt runs whenever it takes the queue lock again
/// after doing some work, before it changes the item (#1431, #1432): has
/// the item ended from outside this attempt?
///
/// `Some` means the caller must leave the item as it is: drop the lock,
/// call [`finish_ended_outside`] and return. It also gives back this
/// attempt's own slot -- and only that one, so it can never free the slot
/// of the item that started next (the stall check has usually given it
/// back already, in which case this does nothing).
///
/// The answer is by attempt number, not by state, so an Error this attempt
/// set itself is never mistaken for the stall check's.
pub(crate) fn stop_if_ended_outside(
    q: &mut DownloadQueue,
    attempt: &Attempt,
) -> Option<EndedOutside> {
    let ended = q.ended_outside(attempt)?;
    q.release_slot(attempt);
    Some(ended)
}

/// The rest of leaving an item that ended from outside this attempt, the
/// same for every service (#1451). Call after [`stop_if_ended_outside`]
/// returned `Some`, with the lock dropped, then return.
///
/// `run` says how the run ended ([`RunEnd`]); [`decide_late_finish`] says
/// what to do about it, and this carries that out:
///
/// * marked complete: the stall's counted failure is taken back and the item
///   counted as downloaded (unless a "Queue finished" summary already had
///   the failure), a History "success" row replaces the "failed" one, a line
///   is written, then `on_marked_complete` runs the service's own extra
///   steps -- before the queue moves on, so a daily download cap is counted
///   before the next download reads it;
/// * queued again, or left failed: one line saying so.
///
/// In every case this run comes off the "stalled but still running" list in
/// the same lock as the decision, so the queue can never look idle (and fire
/// the after-queue action) in between.
pub(crate) async fn finish_ended_outside(
    app: &AppHandle,
    queue: &QueueHandle,
    attempt: &Attempt,
    ended: EndedOutside,
    run: RunEnd,
    on_marked_complete: impl FnOnce() + Send,
) {
    use crate::services::notification_service::NotifyKind;
    let dl_id = attempt.id.as_str();
    log::info!(
        "Download {dl_id} (attempt {}) had already ended ({ended:?}) — leaving it as it is",
        attempt.number
    );
    let settings = load_settings_for_queue(app);
    let (action, history) = {
        let mut q = queue.lock().await;
        let action = q.on_late_finish(attempt, ended, &run, &settings);
        let mut history = None;
        if let LateAction::MarkComplete {
            summarised,
            with_warnings,
        } = action
        {
            if !summarised {
                crate::services::notification_service::withdraw_counted_failure();
                crate::services::notification_service::count_result(if with_warnings {
                    NotifyKind::DownloadWarnings
                } else {
                    NotifyKind::DownloadComplete
                });
            }
            history = finished_history_entry(&q, attempt);
        }
        (action, history)
    };
    match action {
        LateAction::MarkComplete { with_warnings, .. } => {
            if let Some(entry) = history {
                history_service::save_history_entry(app, entry);
            }
            emit_download_log(app, dl_id, LATE_DONE_LINE);
            on_marked_complete();
            let _ = app.emit("download-complete", dl_id);
            if with_warnings {
                notify_item_warnings(app, queue, dl_id).await;
            } else {
                notify_item_complete(app, queue, dl_id).await;
            }
        }
        LateAction::QueueAgain { .. } => {
            emit_download_log(app, dl_id, LATE_AGAIN_LINE);
            let _ = app.emit("download-queued", dl_id);
        }
        LateAction::LeaveFailed => {
            emit_download_log(app, dl_id, LATE_NOT_AGAIN_LINE);
        }
        LateAction::Nothing => {}
    }
    save_queue_to_disk(app, queue).await;
    process_queue(app.clone(), queue.clone()).await;
}

/// Counts one download result for the "Queue finished" summary, the way
/// every result of an attempt should be counted (#1431, #1432 review).
///
/// Call with the queue lock held (as `count_result` requires). If this
/// attempt is the automatic retry of an item the stall check had already
/// counted as failed, that earlier failure is taken back first, so the item
/// counts once in the summary: as downloaded if the retry worked, as one
/// failure if it did not.
pub(crate) fn count_attempt_result(
    q: &mut DownloadQueue,
    attempt: &Attempt,
    kind: crate::services::notification_service::NotifyKind,
) {
    if q.take_stall_failure_to_withdraw(attempt) {
        crate::services::notification_service::withdraw_counted_failure();
    }
    crate::services::notification_service::count_result(kind);
}

/// Puts what could not be saved into the item's warnings, as one plain line
/// for each kind of trouble. Returns whether there was anything.
pub(crate) fn add_save_warnings(
    q: &mut DownloadQueue,
    attempt: &Attempt,
    problems: &[crate::utils::tag_save::SaveProblem],
) -> bool {
    if problems.is_empty() {
        return false;
    }
    q.add_warnings(attempt, &crate::utils::tag_save::describe(problems));
    true
}

/// Puts what the file checks found into the item's warnings. Returns
/// whether there was anything.
pub(crate) fn add_check_warnings(
    q: &mut DownloadQueue,
    attempt: &Attempt,
    lines: &[String],
) -> bool {
    if lines.is_empty() {
        return false;
    }
    q.add_warnings(attempt, lines);
    true
}

/// Marks the attempt's item complete, or failed when every checked file
/// failed its check. Only a REAL change is counted and returned for announcing
/// (#1431); `None` when nothing changed. Call with the slot still held, so
/// the queue summary cannot miss the count.
pub(crate) fn finish_item(
    q: &mut DownloadQueue,
    attempt: &Attempt,
    check_failure: Option<&str>,
    finished_with_warnings: bool,
) -> Option<crate::services::notification_service::NotifyKind> {
    use crate::services::notification_service::NotifyKind;
    let kind = if let Some(message) = check_failure {
        q.set_error(attempt, message)
            .then_some(NotifyKind::DownloadFailed)
    } else {
        let done = if finished_with_warnings {
            NotifyKind::DownloadWarnings
        } else {
            NotifyKind::DownloadComplete
        };
        q.set_complete(attempt).then_some(done)
    }?;
    count_attempt_result(q, attempt, kind);
    Some(kind)
}

/// How often a long wait checks whether its attempt should still run
/// (#1432). Two seconds: quick enough that a cancelled or retried item does
/// not keep the queue waiting, cheap enough to ignore.
pub(crate) const ATTEMPT_CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

/// How a wait on an attempt's background work ended (#1432).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttemptWait {
    /// The work finished.
    Done,
    /// The time limit passed first.
    TimedOut,
    /// The item was cancelled, retried or removed while waiting, so this
    /// attempt should stop its work now.
    Replaced,
}

/// Waits for an attempt's background work (`work`) for at most `limit`,
/// looking every [`ATTEMPT_CHECK_INTERVAL`] at whether the attempt should
/// still run (#1432). Without this, a cancelled-then-retried item that was
/// tidying up kept its slot until the work reached its own next check,
/// which could be many minutes, and the retry waited behind it.
///
/// The work is not stopped here; on `TimedOut` or `Replaced` the caller
/// stops it the way it already does for its own deadline.
pub(crate) async fn wait_while_attempt_runs<F>(
    queue: &QueueHandle,
    attempt: &Attempt,
    limit: std::time::Duration,
    work: &mut F,
) -> AttemptWait
where
    F: Future + Unpin,
{
    wait_while(
        queue,
        attempt,
        limit,
        work,
        DownloadQueue::should_keep_running,
    )
    .await
}

/// [`wait_while_attempt_runs`] with the "carry on?" question passed in.
pub(crate) async fn wait_while<F>(
    queue: &QueueHandle,
    attempt: &Attempt,
    limit: std::time::Duration,
    work: &mut F,
    keep: fn(&DownloadQueue, &Attempt) -> bool,
) -> AttemptWait
where
    F: Future + Unpin,
{
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        tokio::select! {
            _ = &mut *work => return AttemptWait::Done,
            () = tokio::time::sleep_until(deadline) => return AttemptWait::TimedOut,
            () = tokio::time::sleep(ATTEMPT_CHECK_INTERVAL) => {
                if !keep(&*queue.lock().await, attempt) {
                    return AttemptWait::Replaced;
                }
            }
        }
    }
}

/// Waits for one of an attempt's background tasks like
/// [`wait_while_attempt_runs`], and stops the task unless it finished: the
/// time limit passed, or the item was cancelled, retried or removed.
///
/// Stopping the task drops whatever it was waiting on, so a program it
/// started with `kill_on_drop` (a music-video or lyrics download inside the
/// tidying-up) is ended too (#1238).
pub(crate) async fn wait_for_task_or_stop<T>(
    queue: &QueueHandle,
    attempt: &Attempt,
    limit: std::time::Duration,
    task: &mut tokio::task::JoinHandle<T>,
) -> AttemptWait {
    let waited = wait_while_attempt_runs(queue, attempt, limit, task).await;
    if waited != AttemptWait::Done {
        task.abort();
        let _ = task.await;
    }
    waited
}

/// The last step for an attempt that failed (#1432, maintainer decision 5).
///
/// A failed item may still start extra-format copies (the other format may
/// be on offer where the main one was not). They used to run with the slot
/// already given back, so the next item could start alongside them -- two
/// downloads at once, which the one-at-a-time queue exists to prevent. Now
/// the failed attempt keeps its slot until those copies have finished, run
/// out of time, or been stopped because the item was retried, cancelled or
/// removed; only then is the slot given back and the next item started.
///
/// With no copies to wait for, the slot is given back at once. The wait
/// runs in its own task so the caller is not held up; `guard` goes with it,
/// so even a panic there gives the slot back.
pub(crate) async fn finish_failed_attempt(
    app: AppHandle,
    queue: QueueHandle,
    attempt: Attempt,
    guard: Option<ActiveSlotGuard>,
    companions: Option<CompanionTaskHandle>,
) {
    let Some(mut handle) = companions else {
        queue.lock().await.release_slot(&attempt);
        if let Some(guard) = guard {
            guard.disarm();
        }
        process_queue(app, queue).await;
        return;
    };
    tokio::spawn(async move {
        hold_slot_for_copies(&queue, &attempt, &mut handle).await;
        if let Some(guard) = guard {
            guard.disarm();
        }
        save_queue_to_disk(&app, &queue).await;
        process_queue(app, queue).await;
    });
}

/// The waiting half of [`finish_failed_attempt`] (#1432): keeps the failed
/// attempt's slot while its extra-format copies run, stops them if they run
/// out of time or the item is retried, cancelled or removed, and only then
/// gives the slot back. Returns how the wait ended. Separate so it can be
/// tested without the app.
pub(crate) async fn hold_slot_for_copies(
    queue: &QueueHandle,
    attempt: &Attempt,
    handle: &mut CompanionTaskHandle,
) -> AttemptWait {
    let waited = wait_for_copies(queue, attempt, handle).await;
    queue.lock().await.release_slot(attempt);
    waited
}

/// [`hold_slot_for_copies`] without giving the slot back.
pub(crate) async fn wait_for_copies(
    queue: &QueueHandle,
    attempt: &Attempt,
    handle: &mut CompanionTaskHandle,
) -> AttemptWait {
    {
        // Same time budget the finished-download path gives its copies,
        // sized from the files already in the item's folder.
        let output = {
            let q = queue.lock().await;
            q.items
                .iter()
                .find(|i| i.status.id == attempt.id)
                .and_then(QueueItem::work_path)
        };
        let track_count = output
            .as_deref()
            .map(std::path::Path::new)
            .map(|p| {
                if p.is_dir() {
                    count_audio_files_in_directory(p)
                } else {
                    p.parent().map(count_audio_files_in_directory).unwrap_or(0)
                }
            })
            .unwrap_or(0);
        let limit = compute_total_timeout(track_count, handle.tier_count(), 0, false);
        let waited = wait_while_attempt_runs(queue, attempt, limit, &mut handle.handle).await;
        if waited != AttemptWait::Done {
            log::info!(
                "Extra-format copies of failed download {} stopped ({waited:?})",
                attempt.id
            );
            handle.abort();
            let _ = (&mut handle.handle).await;
        }
        waited
    }
}

/// Turns a URL into the identity used to answer "is this already queued,
/// or already downloaded?"
///
/// Two URLs for the same thing don't always look the same — one might be
/// uppercase where the other is lowercase, one might have a trailing
/// slash, one might carry extra query parameters a browser or share
/// sheet tacked on (`?ls=1&app=music`), one might have a `#section`
/// fragment. None of that changes what's being downloaded, so this
/// function strips all of it away to leave just the part that actually
/// identifies the content: the domain (lowercased, since domains are
/// case-insensitive) and the path.
///
/// The one query parameter this deliberately keeps is `i=`. On Apple
/// Music, a URL like `album/123?i=456` means "just track 456 inside
/// album 123", not the whole album — so if `i=` were thrown away like
/// every other query parameter, a link to one song and a link to its
/// entire album would normalise to the identical string and look like
/// duplicates of each other, even though downloading them does two very
/// different things.
///
/// This function is the shared definition of "the same URL" for both the
/// download queue (so it doesn't queue a URL twice) and the download
/// history (`history_service.rs`, so it can tell you "you already
/// downloaded this"). Both call this same function rather than each
/// writing their own comparison — if they disagreed on what counts as a
/// duplicate, the queue and the history could give the user two
/// different answers to the same question.
pub(crate) fn normalize_url_for_dedup(url: &str) -> String {
    // Split scheme + authority from path+query.
    // URL structure: scheme://authority/path?query#fragment
    let url = url.trim();

    // Find the end of "scheme://".
    let after_scheme = if let Some(pos) = url.find("://") {
        pos + 3
    } else {
        // Not a valid URL — return lowercased as-is for best-effort comparison.
        return url.to_lowercase();
    };

    // Split authority (domain[:port]) from the rest at the first `/` after `://`.
    let (before_path, path_and_rest) = match url[after_scheme..].find('/') {
        Some(slash_pos) => {
            let abs = after_scheme + slash_pos;
            (&url[..abs], &url[abs..])
        }
        None => {
            // No path — just the domain (e.g., `https://example.com`).
            return url.to_lowercase();
        }
    };

    // Lowercase the scheme + authority (domain is case-insensitive per RFC 3986).
    let lower_authority = before_path.to_lowercase();

    // Strip fragment (#...) first, then handle query.
    let without_fragment = path_and_rest.split('#').next().unwrap_or(path_and_rest);

    // Split path from query string.
    let (path, query) = match without_fragment.find('?') {
        Some(q) => (&without_fragment[..q], Some(&without_fragment[q + 1..])),
        None => (without_fragment, None),
    };

    // Strip trailing slashes from the path.
    let path = path.trim_end_matches('/');

    // Keep only the `i=` query parameter (Apple Music track ID within an album).
    let essential_query = query.and_then(|q| {
        q.split('&')
            .find(|param| param.starts_with("i="))
            .map(|param| format!("?{param}"))
    });

    format!(
        "{lower_authority}{path}{}",
        essential_query.unwrap_or_default()
    )
}

/// Whether an artist or album hint is a plain folder name: not empty, not
/// absolute, no path separator, no `:` (a Windows drive-relative name such as
/// `C:Music` would escape the folder), and not `.` or `..`.
pub(crate) fn is_plain_name_hint(hint: &str) -> bool {
    !hint.is_empty()
        && hint != "."
        && hint != ".."
        && !hint.contains('/')
        && !hint.contains('\\')
        && !hint.contains(':')
        && !std::path::Path::new(hint).is_absolute()
}

/// Finds the deepest (leaf) subdirectory containing audio files (.m4a/.m4v).
///
/// GAMDL creates an `Artist/Album/` directory structure under the base output
/// path. This function must return the **album** directory (where audio files
/// live), not the artist directory.
///
/// When `artist_hint` and/or `album_hint` are provided (from the early metadata
/// fetch), the search first attempts a targeted path match before falling back
/// to the generic timestamp-based scan. This prevents cross-contamination
/// between concurrent downloads (#452) where the generic scan might return
/// a different artist's most recently modified directory.
///
/// Fixed in #447/#452: previously only searched one level deep and used
/// recency-based selection that could pick the wrong artist's directory.
pub(crate) fn find_album_directory(
    base_dir: &std::path::Path,
    artist_hint: Option<&str>,
    album_hint: Option<&str>,
) -> Option<String> {
    // --- Targeted search: use artist/album names to find the exact directory ---
    // GAMDL's default template creates: base_dir/Artist/Album/
    // A hint that is a path (absolute, with a separator, or `..`) could walk
    // out of the download folder, so such a hint is refused and the search
    // carries on as if there were none (#1240).
    let artist_hint = artist_hint.filter(|h| is_plain_name_hint(h));
    let album_hint = album_hint.filter(|h| is_plain_name_hint(h));
    if let (Some(artist), Some(album)) = (artist_hint, album_hint) {
        let targeted = base_dir.join(artist).join(album);
        let in_working_folder = [artist, album]
            .iter()
            .any(|n| crate::utils::working_folders::is_working_folder(n.as_ref()));
        if !in_working_folder && targeted.is_dir() && has_direct_audio_files(&targeted) {
            log::info!(
                "find_album_directory: targeted match at {}",
                targeted.display()
            );
            return Some(targeted.to_string_lossy().to_string());
        }
        // Try case-insensitive match on the artist/album directory names
        if let Some(found) = find_directory_case_insensitive(base_dir, artist, album) {
            log::info!(
                "find_album_directory: case-insensitive match at {}",
                found.display()
            );
            return Some(found.to_string_lossy().to_string());
        }
    }

    // --- Fallback: generic deep scan (picks most recently modified leaf dir) ---
    // Depth-bounded to 10 levels (#844) — matches the convention used by
    // `scan_folder_for_manifests`. Without the cap,
    // pointing this at a 484-album library walked tens of thousands of dirs
    // and added 30-60 s of pure I/O before any actual enrichment work began.
    let mut best: Option<(std::time::SystemTime, std::path::PathBuf)> = None;

    find_deepest_audio_dir(base_dir, &mut best, 0);

    // If no subdirectory with audio files found, check if base itself has audio
    if best.is_none() && has_direct_audio_files(base_dir) {
        return Some(base_dir.to_string_lossy().to_string());
    }

    best.map(|(_, p)| p.to_string_lossy().to_string())
}

/// Case-insensitive directory matching for Artist/Album structure.
/// Handles slight differences in filesystem naming vs. API naming
/// (e.g., special characters stripped, Unicode normalisation).
pub(crate) fn find_directory_case_insensitive(
    base_dir: &std::path::Path,
    artist: &str,
    album: &str,
) -> Option<std::path::PathBuf> {
    let artist_lower = artist.to_lowercase();
    let album_lower = album.to_lowercase();

    // Scan base_dir for a matching artist subdirectory
    let Ok(entries) = std::fs::read_dir(base_dir) else {
        return None;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() || crate::utils::working_folders::is_working_folder_path(&path) {
            continue;
        }
        let dir_name = path.file_name()?.to_string_lossy().to_lowercase();
        if dir_name != artist_lower {
            continue;
        }
        // Found artist dir — now scan for album subdirectory
        let Ok(album_entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for album_entry in album_entries.flatten() {
            let album_path = album_entry.path();
            if !album_path.is_dir()
                || crate::utils::working_folders::is_working_folder_path(&album_path)
            {
                continue;
            }
            let album_dir_name = album_path.file_name()?.to_string_lossy().to_lowercase();
            if album_dir_name == album_lower && has_direct_audio_files(&album_path) {
                return Some(album_path);
            }
        }
    }
    None
}

/// Maximum recursion depth for [`find_deepest_audio_dir`] (#844).
///
/// User libraries typically fit within 3 levels (`Music/Artist/Album/`); 10
/// gives generous headroom for unusual layouts while keeping the cold-scan
/// cost bounded.
pub(crate) const FIND_DEEPEST_AUDIO_DIR_MAX_DEPTH: u32 = 10;

/// Walks the folders under `dir` and records in `best` the most recently
/// modified folder that directly holds audio files.
///
/// `best` is both input and output: a folder replaces the stored one only
/// when its modified time is newer. `depth` is how far down this call is
/// (pass 0 to start); the walk stops at
/// [`FIND_DEEPEST_AUDIO_DIR_MAX_DEPTH`]. It keeps going into sub-folders
/// even after finding a match, because albums can be nested. Folders that
/// cannot be read are skipped without an error.
pub(crate) fn find_deepest_audio_dir(
    dir: &std::path::Path,
    best: &mut Option<(std::time::SystemTime, std::path::PathBuf)>,
    depth: u32,
) {
    if depth >= FIND_DEEPEST_AUDIO_DIR_MAX_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        // MeedyaDL's working folders are often the most recently changed
        // folders there are, and are never an album (#1448).
        if path.is_dir() && !crate::utils::working_folders::is_working_folder_path(&path) {
            // If this directory directly contains audio files, it's a candidate
            if has_direct_audio_files(&path) {
                if let Ok(meta) = std::fs::metadata(&path) {
                    if let Ok(modified) = meta.modified() {
                        if best.as_ref().is_none_or(|(t, _)| modified > *t) {
                            *best = Some((modified, path.clone()));
                        }
                    }
                }
            }
            // Always recurse deeper — there may be nested album directories
            find_deepest_audio_dir(&path, best, depth + 1);
        }
    }
}

/// Checks if the given directory directly contains audio files (non-recursive).
/// Unlike `has_audio_files()`, this does NOT recurse into subdirectories.
///
/// Skips filesystem sidecars (macOS `._*` AppleDouble, `.DS_Store`,
/// Windows `Thumbs.db`, etc.) via `fs_safe::is_filesystem_sidecar`
/// so a directory containing only such sidecars reports `false` even
/// if some of those sidecars end in audio-file extensions like `._track.m4a`.
pub(crate) fn has_direct_audio_files(dir: &std::path::Path) -> bool {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && !crate::utils::fs_safe::is_filesystem_sidecar(&path) {
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    if ext.eq_ignore_ascii_case("m4a")
                        || ext.eq_ignore_ascii_case("m4v")
                        || ext.eq_ignore_ascii_case("mp4")
                        || ext.eq_ignore_ascii_case("flac")
                        || ext.eq_ignore_ascii_case("mp3")
                        || ext.eq_ignore_ascii_case("ogg")
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Count GAMDL warnings indicating tracks were skipped because the
/// requested codec format was unavailable. These appear as stderr lines
/// like "Requested format is not available for song ..." when GAMDL
/// skips tracks in the priority chain without wrapper auth.
pub(crate) fn count_codec_skip_warnings(warnings: &[String]) -> usize {
    warnings
        .iter()
        .filter(|w| {
            let lower = w.to_lowercase();
            lower.contains("format is not available")
                || lower.contains("format not available")
                || lower.contains("requested format")
        })
        .count()
}

/// The audio format names this download asked GAMDL for, as the text GAMDL
/// uses on its command line (for example `alac`).
///
/// The comma-separated priority list wins when it is set; otherwise the
/// single chosen format is used; otherwise the list is empty. Blank items
/// are dropped.
pub(crate) fn requested_format_cli_values(options: &GamdlOptions) -> Vec<String> {
    if let Some(priority) = options.song_codec_priority.as_deref() {
        return priority
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect();
    }

    options
        .song_codec
        .as_ref()
        .map(|codec| vec![codec.to_cli_string().to_string()])
        .unwrap_or_default()
}

/// Pulls format names out of a GAMDL warning line that prints Python-style
/// enum text such as `SongCodec.ALAC: 'alac'`.
///
/// Returns the quoted values (here `alac`), one per `SongCodec.` mention,
/// in order. A mention that does not have the `: '...'` shape is skipped.
pub(crate) fn extract_song_codec_values_from_line(line: &str) -> Vec<String> {
    line.split("SongCodec.")
        .skip(1)
        .filter_map(|part| {
            let value_start = part.find(": '")? + 3;
            let value_rest = &part[value_start..];
            let value_end = value_rest.find('\'')?;
            Some(value_rest[..value_end].to_string())
        })
        .collect()
}

/// Turns a GAMDL format name into text for people: `Display name [name]`.
/// A name MeedyaDL does not recognise is returned unchanged.
pub(crate) fn describe_song_codec_cli_value(value: &str) -> String {
    SongCodec::from_cli_string(value).map_or_else(
        || value.to_string(),
        |codec| format!("{} [{}]", codec.display_name(), codec.to_cli_string()),
    )
}

/// Adds a plain note to a GAMDL "format is not available" line, saying
/// which formats were asked for.
///
/// The formats come from the line itself when it names any (see
/// [`extract_song_codec_values_from_line`]), otherwise from
/// `requested_formats`. The line is returned unchanged when it is not an
/// unavailable-format line, when it already has the note, or when no
/// formats are known. One format reads "Unavailable requested format: X";
/// several read "Unavailable requested format candidates: X -> Y".
pub(crate) fn annotate_unavailable_format_line(line: &str, requested_formats: &[String]) -> String {
    let lower = line.to_lowercase();
    let is_unavailable_format = lower.contains("format is not available")
        || lower.contains("format not available")
        || lower.contains("requested format");
    if !is_unavailable_format || line.contains("Unavailable requested format") {
        return line.to_string();
    }

    let parsed_formats = extract_song_codec_values_from_line(line);
    let formats = if parsed_formats.is_empty() {
        requested_formats.to_vec()
    } else {
        parsed_formats
    };
    if formats.is_empty() {
        return line.to_string();
    }

    let labels: Vec<String> = formats
        .iter()
        .map(|value| describe_song_codec_cli_value(value))
        .collect();
    let detail = if labels.len() == 1 {
        format!("Unavailable requested format: {}", labels[0])
    } else {
        format!(
            "Unavailable requested format candidates: {}",
            labels.join(" -> ")
        )
    };

    format!("{line} ({detail})")
}

/// Build a gap-fill priority chain by removing wrapper-dependent codecs
/// from the original chain. These codecs don't reliably work without
/// wrapper authentication for per-track availability.
///
/// Version-aware (#963, #1002): below GAMDL 3.8 this strips Atmos and
/// AC3 and ALAC (before 3.8 GAMDL treats lossless like them). On a detected `>= 3.8` install (where GAMDL's
/// `/v1/play/assets` endpoint unlocks every non-web codec except ALAC
/// for wrapper-less downloads) only ALAC is stripped — see
/// `SongCodec::is_wrapper_dependent_runtime()`.
///
/// Returns `None` if no non-experimental codecs remain after filtering.
pub(crate) fn build_gapfill_priority_chain(original_chain: &str) -> Option<String> {
    let filtered: Vec<&str> = original_chain
        .split(',')
        .filter(|codec_str| {
            // Parse each codec string and check if it's wrapper-dependent
            if let Some(codec) = SongCodec::from_cli_string(codec_str.trim()) {
                !codec.is_wrapper_dependent_runtime()
            } else {
                // Unknown codec strings are kept (conservative)
                true
            }
        })
        .collect();

    if filtered.is_empty() {
        None
    } else {
        Some(filtered.join(","))
    }
}

/// Count audio files (.m4a, .m4v, .mp4) in the output directory to
/// detect partial download success. Searches recursively through
/// Artist/Album subdirectory structure.
///
/// Migrated to the shared [`crate::utils::fs_walk::walk_dir_depth`]
/// helper (#716 finding #1, v1.0.2 prep). Pre-migration this was an
/// open-coded recursive walker without an explicit depth limit;
/// Inject an advisory suffix (`[Explicit]` / `[Clean]`) into a GAMDL
/// folder template so a companion download lands in the same album
/// folder as the post-enrichment renamed primary (#528).
///
/// Pre-fix the primary's `apply_advisory_suffixes` would rename
/// `Album/` → `Album [Explicit]/` after the primary download
/// finished; the parallel companion GAMDL run, oblivious to that
/// rename, would write its files to a fresh `Album/` sibling. This
/// helper builds the folder template the companion needs to match
/// the post-rename path.
///
/// Substitution rule: replace **every** `{album}` placeholder with
/// `{album} <suffix>`. The placeholder is the natural anchor — the
/// suffix lives on the same path component as the album-name, and
/// existing user templates always position `{album}` as the last
/// path segment (the album folder itself).
///
/// Returns:
/// - `Some(new_template)` — the template was modified.
/// - `None` — the input was missing or didn't contain `{album}`
///   (custom user template that doesn't reference the placeholder;
///   we'd rather leave it alone than guess where to splice the
///   suffix and risk a worse outcome).
#[must_use]
pub(crate) fn inject_advisory_suffix_into_template(
    template: Option<&str>,
    suffix: &str,
) -> Option<String> {
    let template = template?;
    if !template.contains("{album}") {
        return None;
    }
    let new_template = template.replace("{album}", &format!("{{album}} {suffix}"));
    Some(new_template)
}

/// `walk_dir_depth` makes the bound mandatory and enforces the same
/// `read_dir → recurse → filter` shape as the other 4+ walkers in
/// the codebase. Depth 10 matches the convention used by
/// `scan_folder_for_manifests` (post-#712).
pub(crate) fn count_audio_files_in_directory(dir: &std::path::Path) -> usize {
    crate::utils::fs_walk::walk_dir_depth(dir, 10, |path| {
        if !path.is_file() || crate::utils::fs_safe::is_filesystem_sidecar(path) {
            return None;
        }
        let ext = path.extension().and_then(|e| e.to_str())?;
        if ext.eq_ignore_ascii_case("m4a")
            || ext.eq_ignore_ascii_case("m4v")
            || ext.eq_ignore_ascii_case("mp4")
        {
            Some(())
        } else {
            None
        }
    })
    .len()
}

/// Unified completion-task timeout (#776).
///
/// Single source of truth for "how long is this download legitimately
/// allowed to take?" Used both for the enrichment-alone wait (pass
/// `companion_tier_count = 0`) and for the wait that includes companion
/// tiers.
///
/// **Why a timeout exists in the first place** (#461): the completion
/// task awaits the enrichment + companion `JoinHandle`s. If any stage
/// deadlocks (e.g. an API client waiting on a response without its own
/// timeout, a `Mutex` held by a dead task), the queue would stall
/// forever. The timeout is a belt-and-braces safety net that force-
/// completes the item after the deadline so the queue keeps moving.
///
/// **Scaling formula**:
/// ```text
///   base
/// + tracks   × per_track_seconds   (drives RG/AcoustID/MB scaling)
/// + tiers    × per_tier_seconds    (each companion variant = a full
///                                   GAMDL re-download + remux)
/// + mvs      × per_mv_seconds      (each MV companion = a separate
///                                   GAMDL invocation)
/// capped at 4 h
/// ```
///
/// **Why the per-track slice was raised from 10 s → 30 s** (#776):
/// the previous 10 s/track allowance was tuned for the documented
/// ~1.5 s/track ReplayGain + AcoustID cost — but ReplayGain decodes
/// the entire audio file via FFmpeg `ebur128`, so live tracks (8-15
/// min each) take 5-10 s of FFmpeg time alone. A 19-track live album
/// brushed the old 13 min budget and timed out mid-stage with
/// "some files may be missing ReplayGain / AcoustID / MusicBrainz
/// tags". The new 30 s/track gives those albums genuine headroom even
/// after #776's parallelisation roughly halves the wall-clock cost.
///
/// **Why MV count is now an input** (#776): each music-video
/// companion is a separate GAMDL invocation (decrypt + remux + tag).
/// Without it counted, an album with many MV companions could blow
/// the budget for the same reason the box-set case originally did.
///
/// | Workload | Old budget | New budget |
/// |---|---|---|
/// | 19 tracks, 0 tiers, 0 MVs | 13 min | 19.5 min |
/// | 19 tracks, 1 tier, 5 MVs | 21 min | 32.5 min |
/// | 50 tracks, 4 tiers, 0 MVs | 18 min (enrich-only) / 50 min (companions) | 67 min |
/// | 200 tracks, 4 tiers, 0 MVs | 75 min | 150 min |
/// | extreme | capped at 4 h | capped at 4 h |
///
/// The companion supervisor's per-process idle watchdog
/// (`gamdl_idle_timeout_minutes`) still kills any individual GAMDL run
/// that genuinely stalls, so this completion-level deadline only needs
/// to cover the *legitimate* total wall-clock cost.
///
/// **`word_lyrics_pass`** (16 Nov 2026): when the GAMDL 4.0.2+ word-level
/// lyrics pass may run inside enrichment, its own deadline (one minute
/// plus six seconds a track, `lyrics_pass::word_lyrics_pass_deadline`) is
/// added, so a slow lyrics pass cannot eat the time the other stages need.
pub(crate) fn compute_total_timeout(
    track_count: usize,
    companion_tier_count: usize,
    mv_count: usize,
    word_lyrics_pass: bool,
) -> std::time::Duration {
    /// 10-minute base timeout (unchanged from #461's original design).
    const BASE_SECS: u64 = 600;
    /// Per-output-file slice. Raised from 10 s → 30 s in #776 to cover
    /// long-form audio (live albums) where ReplayGain's full-file
    /// FFmpeg decode dominates per-track cost.
    const PER_TRACK_SECS: u64 = 30;
    /// Per-tier overhead. 8 min covers a full GAMDL re-download +
    /// mp4decrypt + remux on a typical album over a normal connection.
    /// Generous on purpose: this is a "give up, something is wrong"
    /// threshold, not a target.
    const PER_TIER_SECS: u64 = 8 * 60;
    /// Per-MV-companion overhead. 1 min covers a typical music-video
    /// download (smaller than an album re-download but still a separate
    /// GAMDL invocation per video).
    const PER_MV_SECS: u64 = 60;
    /// Absolute cap — refuses to propose a timeout above 4 h regardless
    /// of how many files are in the directory. Protects against accidental
    /// recursion into a user's full music library if the output-path
    /// check ever mis-resolves.
    const MAX_SECS: u64 = 4 * 3600;

    let lyrics_pass_secs = if word_lyrics_pass {
        super::lyrics_pass::word_lyrics_pass_deadline(track_count).as_secs()
    } else {
        0
    };
    let scaled = BASE_SECS
        .saturating_add(PER_TRACK_SECS.saturating_mul(track_count as u64))
        .saturating_add(PER_TIER_SECS.saturating_mul(companion_tier_count as u64))
        .saturating_add(PER_MV_SECS.saturating_mul(mv_count as u64))
        .saturating_add(lyrics_pass_secs);
    let clamped = scaled.min(MAX_SECS);
    std::time::Duration::from_secs(clamped)
}

// ============================================================
// Enrichment stage progress weights (#576 → Phase 3.5b refactor)
// ============================================================
//
// The cumulative weights AND human labels for each per-item processing
// stage now live in the [`super::progress_stages::ProgressStage`] enum
// (one source of truth, label + weight + ordering enforced together,
// covered by unit tests for monotonicity, bound, ellipsis convention,
// and `ALL`-array completeness).
//
// Pre-refactor we had 8 scattered `PROGRESS_*_STAGE: f32` constants
// here plus 9 closure-local `set_label("...", PROGRESS_*)` calls
// inside the enrichment task. Adding a new stage required edits in
// 3+ places and a stale label was an easy bug to miss — exactly the
// pattern that produced the 30-minute "ReplayGain loudness analysis…"
// hang in #712. The enum is the registry; this comment is the
// breadcrumb pointing future readers to it.
// Phase 3.5d: `set_stage_with_label` is used by the enrichment task's
// `set_label` shim. The simpler `set_stage` (which uses the enum's
// canonical label, no override) will be picked up by the companion
// task in Phase 3.5g — re-exported here for that consumer.
#[allow(unused_imports)]
use super::progress_stages::{set_label_only, set_stage, set_stage_with_label, ProgressStage};

// ============================================================
// Manifest writer
// ============================================================

/// Held by everything that reads, changes and writes a `manifest.meedyadl`
/// or the app's own check records, so no writer drops another's change.
static MANIFEST_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Waits for the turn to change a manifest.
pub(crate) fn lock_manifest_writes() -> std::sync::MutexGuard<'static, ()> {
    // A writer that stopped part-way left a whole file behind (the write is
    // atomic), so the lock is still good to use.
    MANIFEST_WRITE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The folders whose manifest may record a check of `file`: its own, its
/// parent and its grandparent, never above `library_root`. Nearest first.
fn manifest_folders<'a>(file: &'a Path, library_root: &Path) -> Vec<&'a Path> {
    file.ancestors()
        .skip(1)
        .take(3)
        .filter(|folder| folder.starts_with(library_root))
        .collect()
}

/// `file` relative to `folder`, with `/` between the parts.
fn relative_name(file: &Path, folder: &Path) -> Option<String> {
    let relative = file.strip_prefix(folder).ok()?;
    Some(
        relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

/// The record of a report that did not pass, or `None` for one that needs no
/// record (passed, or cancelled).
fn check_record(
    report: &CheckReport,
    file: String,
) -> Option<crate::models::manifest::ManifestCheck> {
    use crate::models::manifest::{ManifestCheck, CHECK_FAILED, CHECK_NOT_FULLY};
    if !report.needs_record() {
        return None;
    }
    let word = |part: Part| match part {
        Part::Sound => "sound",
        Part::Picture => "picture",
        _ => "structure",
    };
    let depth = |depth: Depth| match depth {
        Depth::Off => "off",
        Depth::Quick => "quick",
        _ => "full",
    };
    let (result, part, reason) = match &report.outcome {
        Outcome::Failed { part, reason } => (CHECK_FAILED, word(*part), reason.clone()),
        Outcome::CouldNotRun { part, why } => (CHECK_NOT_FULLY, word(*part), why.to_string()),
        _ => (
            CHECK_NOT_FULLY,
            // The part that was checked least.
            if report.ran.sound.is_some_and(|d| d < Depth::Full) {
                "sound"
            } else if report.ran.picture.is_some_and(|d| d < Depth::Quick) {
                "picture"
            } else {
                "structure"
            },
            "checked below the recommended level".to_string(),
        ),
    };
    let ran = [
        ("sound", report.ran.sound),
        ("picture", report.ran.picture),
        ("structure", Some(report.ran.structure)),
    ]
    .into_iter()
    .filter_map(|(name, ran)| ran.map(|ran| format!("{name}: {}", depth(ran))))
    .collect::<Vec<_>>()
    .join("; ");
    Some(ManifestCheck {
        file,
        result: result.to_string(),
        part: part.to_string(),
        reason,
        ran,
        checked_at: crate::utils::time_compat::now_rfc3339(),
        tool: report.tool.clone(),
        size: std::fs::metadata(&report.path).map_or(0, |m| m.len()),
    })
}

/// A manifest read for adding check records, or `None` when there is none or
/// it cannot be read. One that cannot be read is never written over here.
fn read_manifest_for_checks(path: &Path) -> Option<crate::models::manifest::ManifestFile> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text)
        .map_err(|e| log::warn!("Not adding check results to {}: {e}", path.display()))
        .ok()
}

/// Removes the saved check results of `files` (they passed, or are gone),
/// from the manifests near them and from the app's list. Returns the files
/// whose result could not be removed. Touches no media file.
pub(crate) fn forget_checks(
    files: &[PathBuf],
    library_root: &Path,
    data_dir: &Path,
) -> Vec<PathBuf> {
    use crate::services::check_records;

    if files.is_empty() {
        return Vec::new();
    }
    let _manifest_write = lock_manifest_writes();
    let mut failed: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    for file in files {
        for folder in manifest_folders(file, library_root) {
            let path = folder.join("manifest.meedyadl");
            if !path.exists() {
                continue;
            }
            // One that cannot be read may still hold the record.
            let Some(mut manifest) = read_manifest_for_checks(&path) else {
                failed.insert(file.clone());
                continue;
            };
            let Some(name) = relative_name(file, folder) else {
                continue;
            };
            let before = manifest.checks.len();
            manifest.checks.retain(|c| c.file != name);
            if before == manifest.checks.len() {
                continue;
            }
            manifest.updated_at = crate::utils::time_compat::now_rfc3339();
            if let Err(e) =
                crate::utils::atomic_write::atomic_write_json(&path, &manifest, "manifest")
            {
                log::warn!("{e}");
                failed.insert(file.clone());
            }
        }
    }
    match check_records::load(data_dir) {
        Ok(mut records) => {
            let before = records.len();
            records.retain(|r| !files.contains(&r.path));
            if before != records.len() {
                if let Err(e) = check_records::save(data_dir, &records) {
                    log::warn!("{e}");
                    failed.extend(files.iter().cloned());
                }
            }
        }
        Err(e) => {
            log::warn!("{e}");
            failed.extend(files.iter().cloned());
        }
    }
    failed.into_iter().collect()
}

/// Remembers every file that did not pass its check, and forgets the ones
/// that now did. Returns the lines to show when a result could not be saved.
///
/// A record goes into the `manifest.meedyadl` in the file's folder, its
/// parent or its grandparent (never above `library_root`); with none of
/// those, into the app's own list in `data_dir`. A cancelled check changes
/// nothing. Nothing here touches the media files.
pub(crate) fn record_checks(
    reports: &[CheckReport],
    library_root: &Path,
    data_dir: &Path,
) -> Vec<String> {
    use crate::models::manifest::{put_check, ManifestFile};
    use crate::services::check_records::{self, AppCheckRecord};

    let _manifest_write = lock_manifest_writes();
    // Each manifest is read once and written once, if it changed.
    let mut manifests: BTreeMap<PathBuf, Option<(ManifestFile, bool)>> = BTreeMap::new();
    let app = check_records::load(data_dir);
    let (mut app_records, app_error) = match app {
        Ok(records) => (records, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let mut app_changed = false;
    // The files whose record is in a manifest not yet written.
    let mut waiting: BTreeMap<PathBuf, Vec<(PathBuf, crate::models::manifest::ManifestCheck)>> =
        BTreeMap::new();
    let mut unsaved: Vec<PathBuf> = Vec::new();
    let mut for_app: Vec<(PathBuf, crate::models::manifest::ManifestCheck)> = Vec::new();

    for report in reports {
        if report.outcome == Outcome::Cancelled {
            continue;
        }
        let passed = !report.needs_record();
        let mut placed = false;
        for folder in manifest_folders(&report.path, library_root) {
            let path = folder.join("manifest.meedyadl");
            let Some((manifest, changed)) = manifests
                .entry(path.clone())
                .or_insert_with(|| read_manifest_for_checks(&path).map(|m| (m, false)))
            else {
                continue;
            };
            let Some(name) = relative_name(&report.path, folder) else {
                continue;
            };
            if passed {
                let before = manifest.checks.len();
                manifest.checks.retain(|c| c.file != name);
                *changed |= before != manifest.checks.len();
            } else if !placed {
                if let Some(check) = check_record(report, name.clone()) {
                    // A failure remembered in the app's list moves here
                    // first, so a weaker result cannot take its place.
                    if let Some(old) = app_records.iter().find(|r| r.path == report.path) {
                        let mut old = old.check.clone();
                        old.file = name;
                        put_check(&mut manifest.checks, old);
                    }
                    put_check(&mut manifest.checks, check.clone());
                    *changed = true;
                    placed = true;
                    waiting
                        .entry(path)
                        .or_default()
                        .push((report.path.clone(), check));
                }
            }
        }
        if passed || placed {
            // The manifest (or the pass) takes the place of an older entry in
            // the app's list. A failure there still counts against this one.
            if passed {
                let before = app_records.len();
                app_records.retain(|r| r.path != report.path);
                app_changed |= before != app_records.len();
            }
        } else {
            let name = crate::services::download_check::file_label(&report.path);
            if let Some(check) = check_record(report, name) {
                for_app.push((report.path.clone(), check));
            }
        }
    }

    for (path, entry) in manifests {
        let Some((mut manifest, true)) = entry else {
            continue;
        };
        manifest.updated_at = crate::utils::time_compat::now_rfc3339();
        match crate::utils::atomic_write::atomic_write_json(&path, &manifest, "manifest") {
            Ok(()) => {
                for (file, _) in waiting.remove(&path).unwrap_or_default() {
                    let before = app_records.len();
                    app_records.retain(|r| r.path != file);
                    app_changed |= before != app_records.len();
                }
            }
            // Kept in the app's list instead.
            Err(e) => {
                log::warn!("{e}");
                for_app.extend(waiting.remove(&path).unwrap_or_default());
            }
        }
    }

    for (path, check) in for_app {
        if app_error.is_some() {
            unsaved.push(path);
            continue;
        }
        match app_records.iter_mut().find(|r| r.path == path) {
            Some(record) => {
                let mut one = vec![record.check.clone()];
                put_check(&mut one, check);
                record.check = one.remove(0);
            }
            None => app_records.push(AppCheckRecord { path, check }),
        }
        app_changed = true;
    }
    if app_changed && app_error.is_none() {
        if let Err(e) = check_records::save(data_dir, &app_records) {
            log::warn!("{e}");
            unsaved.extend(
                reports
                    .iter()
                    .filter(|r| app_records.iter().any(|a| a.path == r.path))
                    .map(|r| r.path.clone()),
            );
        }
    }
    if let Some(e) = &app_error {
        log::warn!("{e}");
    }
    if unsaved.is_empty() {
        return Vec::new();
    }
    let names: Vec<String> = unsaved
        .iter()
        .map(|p| crate::services::download_check::file_label(p))
        .collect();
    vec![format!(
        "The check result of {} file(s) could not be saved, so it will not be remembered: {}.",
        names.len(),
        crate::services::download_check::name_list(&names)
    )]
}

/// Write or update a `.meedyadl` manifest file in the album output directory.
///
/// If a manifest already exists, the new source is merged (append or
/// replace matching platform+URL). Uses atomic write-to-temp-then-rename.
///
/// `primary_codec_id` is the canonical codec-registry ID of the primary
/// download (e.g. `"eac3-atmos"`, `"alac"`). Populates `ManifestSource.codec`
/// and seeds the tier-0 entry of `companion_tiers` so the smart-retry
/// planner can diff codec-suffixed files against the planned variants
/// (#766, Phase 2 of #717/5b).
///
/// The parameter list grew from 6 → 8 across #766 (codec-tier diff) and
/// #596 (Lyricsfile manifest field, populated from disk scan rather than
/// a new param). Acceptable for an internal config-bag function; if it
/// grows further consider a `WriteManifestRequest` struct.
/// # This reads, changes and writes the file in three separate steps
///
/// Two of these running at once for the same folder would each read the same
/// "before" copy, and the second to finish would drop the first one's change,
/// silently. [`record_checks`] and the legacy folder merge write the same
/// file, so every writer holds [`lock_manifest_writes`] while it works.
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_manifest(
    album_dir: &str,
    urls: &[String],
    album_metadata: Option<&crate::services::apple_music_api::AlbumMetadata>,
    settings: &crate::models::settings::AppSettings,
    downloaded_at: &str,
    cross_platform_urls: Option<std::collections::BTreeMap<String, String>>,
    primary_codec_id: Option<&str>,
    companion_tiers: Option<Vec<Vec<String>>>,
) {
    use crate::models::manifest::{ManifestFile, ManifestSource, ManifestTrack};

    // Held over the whole read, change and write (see above).
    let _manifest_write = lock_manifest_writes();

    let dir = std::path::Path::new(album_dir);
    if !dir.exists() {
        log::warn!("Manifest: album dir does not exist: {album_dir}");
        return;
    }

    let manifest_path = dir.join("manifest.meedyadl");
    log::info!("Writing manifest to: {}", manifest_path.display());

    // Migration: rename legacy hidden dotfile to visible filename (#447)
    let legacy_path = dir.join(".meedyadl");
    if legacy_path.exists() && !manifest_path.exists() {
        if let Err(e) = std::fs::rename(&legacy_path, &manifest_path) {
            log::warn!("Failed to migrate legacy .meedyadl to manifest.meedyadl: {e}");
        } else {
            log::info!("Migrated legacy .meedyadl → manifest.meedyadl");
        }
    }
    let url = urls.first().cloned().unwrap_or_default();
    if url.is_empty() {
        return;
    }

    // Determine platform from the URL domain using the MediaServiceId enum
    let platform = crate::models::media_service::MediaServiceId::from_url(&url)
        .map_or_else(|| "unknown".to_string(), |svc| svc.to_string());

    // Album-level Lyricsfile presence: `true` when at least one
    // `.lyrics` sidecar was written into `album_dir` (#596). Each
    // ManifestTrack inherits this bool — per-track precision would
    // require knowing the exact GAMDL filename template the user
    // configured, which isn't worth solving in v1. The
    // library-scan smart-retry planner uses this as an album-level
    // "did Step 2g run successfully?" signal.
    let album_has_any_lyricsfile = std::fs::read_dir(dir)
        .map(|entries| {
            entries.flatten().any(|e| {
                e.path()
                    .extension()
                    .and_then(|x| x.to_str())
                    .map(|x| x.eq_ignore_ascii_case("lyrics"))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false);

    // Build per-track metadata from AlbumMetadata (if available).
    // codec is intentionally null — the manifest is a metafile for
    // re-downloading, not a prescription of quality/format settings.
    let tracks: Vec<ManifestTrack> = album_metadata
        .map(|meta| {
            meta.tracks
                .iter()
                .map(|t| {
                    // Build individual track URL if we have the album URL + song ID
                    let track_url = if !t.song_id.is_empty() && url.contains("/album/") {
                        // e.g., https://music.apple.com/gb/album/slug/123?i=456
                        Some(format!("{}?i={}", url, t.song_id))
                    } else {
                        None
                    };
                    // Record Apple Music song_id when non-empty so the
                    // duplicate-detection "History" scope (#510) can match
                    // previously-downloaded tracks.
                    let song_id = if t.song_id.is_empty() {
                        None
                    } else {
                        Some(t.song_id.clone())
                    };
                    ManifestTrack {
                        number: t.track_number,
                        disc: t.disc_number,
                        title: t.name.clone(),
                        url: track_url,
                        codec: None,
                        isrc: t.isrc.clone(),
                        song_id,
                        has_lyricsfile: album_has_any_lyricsfile,
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    // `settings.storefront` is an Apple Music-only concept (region/storefront
    // code injected into `music.apple.com` URLs — see `normalize_apple_music_url`).
    // Non-Apple-Music sources (Spotify, etc.) have no storefront concept of
    // their own; writing the user's globally-configured Apple Music
    // storefront into e.g. a Spotify `ManifestSource` would be misleading —
    // it documents "Platform-specific storefront/region" but the value
    // would have nothing to do with the platform it's attached to (A2 fix).
    let storefront = if platform
        == crate::models::media_service::MediaServiceId::AppleMusic.to_string()
        && !settings.storefront.is_empty()
    {
        Some(settings.storefront.clone())
    } else {
        None
    };

    let source = ManifestSource {
        platform: platform.to_string(),
        url: url.clone(),
        storefront,
        downloaded_at: downloaded_at.to_string(),
        codec: primary_codec_id.map(str::to_owned),
        last_modified_date: album_metadata.and_then(|m| m.last_modified_date.clone()),
        companion_tiers,
        tracks,
        // Phase 1 (#759): per-stage enrichment record. Initial
        // manifest write happens before enrichment runs, so all
        // stages are absent here; the post-stage hooks will add
        // records as each stage completes (Phase 2 wiring).
        enrichment: None,
        cross_platform_urls,
        // #871: flag personal-library downloads so the Library Scan UI
        // (#717), the duplicate detector (#510), and the future SQLite
        // index (#875) can distinguish library items from catalog items.
        // Library items typically have no catalog counterpart, so
        // metadata flows differently.
        is_library: super::apple_music_api::is_library_url(&url),
    };

    // Read existing manifest or create new
    let mut manifest = if manifest_path.exists() {
        match std::fs::read_to_string(&manifest_path) {
            Ok(contents) => match serde_json::from_str::<ManifestFile>(&contents) {
                Ok(existing) => existing,
                Err(e) => {
                    log::warn!("Failed to parse existing manifest: {e}");
                    ManifestFile::new(source.clone())
                }
            },
            Err(e) => {
                log::warn!("Failed to read existing manifest: {e}");
                ManifestFile::new(source.clone())
            }
        }
    } else {
        ManifestFile::new(source.clone())
    };

    // Merge the source (appends or replaces matching platform+url)
    if manifest_path.exists() {
        manifest.merge_source(source);
    }

    // Atomic write via the shared `utils::atomic_write::atomic_write_json`
    // helper (#716/8, v1.0.5 prep). The helper computes the temp path
    // as `{path}.{existing_ext}.tmp` — for `manifest.meedyadl` that's
    // `manifest.meedyadl.tmp`, exactly matching the pre-migration
    // sibling-temp pattern that #447 used to dodge the dotfile quirks
    // of `Path::with_extension`. No leftover-temp cleanup-on-rename-
    // fail (the helper trusts std::fs::rename), but the rename failure
    // path is rare in practice (same-fs operation) and any orphan
    // .tmp will be overwritten on the next manifest update.
    match crate::utils::atomic_write::atomic_write_json(&manifest_path, &manifest, "manifest") {
        Ok(()) => {
            log::info!("Wrote download manifest to {}", manifest_path.display());
        }
        Err(e) => {
            log::warn!("{e}");
        }
    }
}

/// Puts stage records into the source of `manifest` that matches the link and
/// format (#759). New records lie over the old ones key by key; a stage the
/// records say nothing about keeps what it had. Returns `false` when no such
/// source exists (nothing is changed then).
pub(crate) fn apply_stage_records(
    manifest: &mut crate::models::manifest::ManifestFile,
    platform: &str,
    url: &str,
    codec: Option<&str>,
    records: std::collections::BTreeMap<String, crate::models::manifest::EnrichmentRecord>,
) -> bool {
    let Some(source) = manifest
        .sources
        .iter_mut()
        .find(|s| s.platform == platform && s.url == url && s.codec.as_deref() == codec)
    else {
        return false;
    };
    let mut kept = source.enrichment.take().unwrap_or_default();
    kept.extend(records);
    source.enrichment = if kept.is_empty() { None } else { Some(kept) };
    manifest.updated_at = crate::utils::time_compat::now_rfc3339();
    true
}

/// Saves what the enrichment stages have done so far into the album's
/// `manifest.meedyadl` (#759 part A, D-140).
///
/// The manifest and its source must already exist (the early write at the
/// start of enrichment makes them); this only adds the records. Holds
/// [`lock_manifest_writes`] over the whole read, change and write. A manifest
/// that cannot be read or written is logged and left as it is: recording what
/// was done never fails a download.
pub(crate) fn record_stages(
    album_dir: &str,
    urls: &[String],
    primary_codec_id: Option<&str>,
    log: &crate::services::enrichment_record::StageLog,
) {
    use crate::models::manifest::ManifestFile;

    let Some(url) = urls.first() else {
        return;
    };
    let platform = crate::models::media_service::MediaServiceId::from_url(url)
        .map_or_else(|| "unknown".to_string(), |svc| svc.to_string());
    let dir = std::path::Path::new(album_dir);
    let records = log.to_records(dir, &crate::utils::time_compat::now_rfc3339());
    if records.is_empty() {
        return;
    }

    let _manifest_write = lock_manifest_writes();
    let manifest_path = dir.join("manifest.meedyadl");
    let Ok(contents) = std::fs::read_to_string(&manifest_path) else {
        log::debug!("Stage records: no manifest at {}", manifest_path.display());
        return;
    };
    let mut manifest = match serde_json::from_str::<ManifestFile>(&contents) {
        Ok(m) => m,
        Err(e) => {
            log::warn!("Stage records: manifest could not be read, left as it is: {e}");
            return;
        }
    };
    if !apply_stage_records(&mut manifest, &platform, url, primary_codec_id, records) {
        log::debug!("Stage records: the manifest has no source for {url}");
        return;
    }
    if let Err(e) =
        crate::utils::atomic_write::atomic_write_json(&manifest_path, &manifest, "manifest")
    {
        log::warn!("{e}");
    }
}

/// Rename GAMDL's `Cover.<ext>` to the user's configured cover art name (#448).
///
/// GAMDL hardcodes the static cover art filename as `Cover.jpg` / `Cover.png` /
/// `Cover.raw`. The `cover_art_name` setting controls what the file should be
/// renamed to (e.g., `FrontCover`, `Folder`, or kept as `Cover`).
///
/// ## Three branches (per source/target file presence)
///
/// 1. **`Cover.<ext>` exists, `<stem>.<ext>` absent** → rename source → target.
///    The standard happy path. Atomic via `fs::rename`.
/// 2. **`Cover.<ext>` exists AND `<stem>.<ext>` exists** → **delete source**
///    (#892). This happens when a companion download (or any second GAMDL
///    invocation against the same album folder) writes a fresh `Cover.<ext>`
///    AFTER the primary's rename already produced `<stem>.<ext>`. The two
///    files come from the same Apple Music album URL so the bytes are
///    identical; keeping both wastes disk space and confuses media players
///    that prefer specific cover stems. The user's explicit choice of
///    `cover_art_name` is the source of truth — the renamed file wins.
/// 3. **`Cover.<ext>` absent** → no-op (whether `<stem>.<ext>` exists or not).
pub(crate) fn rename_cover_art(album_dir: &str, target_stem: &str) {
    // If the user wants to keep the default "Cover" name, nothing to do
    if target_stem == "Cover" {
        return;
    }

    let dir = std::path::Path::new(album_dir);
    if !dir.exists() {
        return;
    }

    for ext in &["jpg", "png", "raw"] {
        let old_name = dir.join(format!("Cover.{ext}"));
        let new_name = dir.join(format!("{target_stem}.{ext}"));

        if !old_name.exists() {
            // Branch 3 — nothing to rename.
            continue;
        }

        if new_name.exists() {
            // Branch 2 (#892) — both files present. Companion downloads
            // produce a fresh Cover.<ext> after the primary's rename
            // already produced <stem>.<ext>. Delete the duplicate.
            match std::fs::remove_file(&old_name) {
                Ok(()) => {
                    log::info!(
                        "Cleaned up duplicate Cover.{ext} (kept user-configured {target_stem}.{ext}) in {} — #892",
                        dir.display()
                    );
                }
                Err(e) => {
                    log::warn!(
                        "Failed to clean up duplicate Cover.{ext} in {}: {e}",
                        dir.display()
                    );
                }
            }
            continue;
        }

        // Branch 1 — happy path rename.
        match std::fs::rename(&old_name, &new_name) {
            Ok(()) => {
                log::info!(
                    "Renamed Cover.{ext} → {target_stem}.{ext} in {}",
                    dir.display()
                );
            }
            Err(e) => {
                log::warn!("Failed to rename Cover.{ext} → {target_stem}.{ext}: {e}");
            }
        }
    }
}

/// Retroactive cleanup pass for the `Cover.<ext>` + `<stem>.<ext>`
/// duplication bug (#892) on **existing** libraries.
///
/// Conservative complement to `rename_cover_art`: where the rename
/// helper has three branches (rename / delete-duplicate / no-op),
/// this helper has only the delete-duplicate branch. A lone
/// `Cover.<ext>` is never touched — the user may have set up their
/// library intentionally with the default stem, and the library-scan
/// path should not silently rename their files.
///
/// Called from the library-scan path (`scan_folder_for_manifests`) so
/// users who downloaded under the pre-#892 code reclaim the wasted
/// disk space on their next scan.
///
/// # Returns
/// Count of duplicate `Cover.<ext>` files removed from `album_dir`.
pub(crate) fn cleanup_duplicate_cover_art(album_dir: &std::path::Path, target_stem: &str) -> usize {
    // No-op when user hasn't configured a non-default stem — under
    // the default `cover_art_name = Cover`, both files would have
    // the same path anyway, no duplication possible.
    if target_stem == "Cover" {
        return 0;
    }
    if !album_dir.is_dir() {
        return 0;
    }

    let mut cleaned = 0usize;
    for ext in &["jpg", "png", "raw"] {
        let cover = album_dir.join(format!("Cover.{ext}"));
        let target = album_dir.join(format!("{target_stem}.{ext}"));
        if cover.exists() && target.exists() {
            match std::fs::remove_file(&cover) {
                Ok(()) => {
                    cleaned += 1;
                    log::info!(
                        "Cleaned duplicate Cover.{ext} (kept {target_stem}.{ext}) in {} — #892",
                        album_dir.display()
                    );
                }
                Err(e) => {
                    log::warn!(
                        "Failed to clean duplicate Cover.{ext} in {}: {e}",
                        album_dir.display()
                    );
                }
            }
        }
    }
    cleaned
}

/// Whether these links point at music videos rather than songs or albums.
///
/// Used to say something true when a download produces nothing. A music video
/// that Apple Music does not offer in any allowed video format used to be told
/// "try alternative codecs in Settings > Quality > Music Codec" — advice about
/// audio, for a video, pointing at a setting that has no bearing on it. Someone
/// following it would change their music format and try again, and get the same
/// result (#1155).
///
/// Decided from the link rather than from the failure message, because the
/// download tool words the message identically for songs and videos — only the
/// list of formats inside it differs, which is far too fragile to read.
///
/// A mixed batch counts as audio: the audio advice is then right for at least
/// part of it, and the video advice would be wrong for the rest.
///
/// # Arguments
///
/// * `urls` -- The links for one queued item.
///
/// # Returns
///
/// `true` only when every link is a music video and there is at least one.
pub(crate) fn urls_are_all_music_videos(urls: &[String]) -> bool {
    !urls.is_empty()
        && urls.iter().all(|url| {
            let lower = url.to_lowercase();
            // The public shape and the personal-library shape.
            lower.contains("/music-video/") || lower.contains("/library/music-videos/")
        })
}

#[cfg(test)]
mod media_kind_tests {
    use super::urls_are_all_music_videos;

    #[test]
    fn recognises_a_music_video_link() {
        assert!(urls_are_all_music_videos(&[
            "https://music.apple.com/gb/music-video/some-video/1234567890".to_string()
        ]));
    }

    #[test]
    fn recognises_one_from_a_personal_library() {
        assert!(urls_are_all_music_videos(&[
            "https://music.apple.com/library/music-videos/l.AbCdEfG".to_string()
        ]));
    }

    #[test]
    fn an_album_or_song_is_not_a_music_video() {
        assert!(!urls_are_all_music_videos(&[
            "https://music.apple.com/gb/album/some-album/1234567890".to_string()
        ]));
        // A single song within an album, which is the shape used for
        // track-level downloads.
        assert!(!urls_are_all_music_videos(&[
            "https://music.apple.com/gb/album/some-album/123?i=456".to_string()
        ]));
    }

    #[test]
    fn a_mixed_batch_counts_as_audio() {
        // The audio advice is then right for at least part of it, whereas the
        // video advice would be wrong for the rest.
        assert!(!urls_are_all_music_videos(&[
            "https://music.apple.com/gb/music-video/v/1".to_string(),
            "https://music.apple.com/gb/album/a/2".to_string(),
        ]));
    }

    #[test]
    fn nothing_at_all_is_not_a_music_video() {
        assert!(!urls_are_all_music_videos(&[]));
    }

    #[test]
    fn capitalisation_in_the_link_does_not_matter() {
        assert!(urls_are_all_music_videos(&[
            "https://music.apple.com/GB/Music-Video/X/1".to_string()
        ]));
    }
}
