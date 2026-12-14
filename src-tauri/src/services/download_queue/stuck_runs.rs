// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

//! The one place that decides what happens to a download the stall check
//! marked failed (#1451, D-109 point 11, D-116).
//!
//! Every service follows the same rule. Services differ only in the facts
//! they report about how a run ended ([`RunEnd`]) and in their own extra
//! steps once an item is marked complete; they never decide anything.
//!
//! The rule: a run the stall check marked failed that later ends --
//!
//! * if it did not really finish, nothing happens (it stays failed);
//! * if it really finished and nothing is left to do, the item is marked
//!   complete;
//! * if finishing work is left, the item is queued again once; if it was
//!   already that automatic retry, it stays failed and the person is told
//!   to use Retry.
//!
//! The effects (counting, History, activity-log lines) are carried out by
//! [`finish_ended_outside`](super::finish_ended_outside).

use super::*;

/// How long an item's progress has to stay exactly the same before the stall
/// check writes a warning.
pub(crate) const STALL_WARN_SECS: u64 = 600; // 10 min

/// How long an item's progress has to stay exactly the same before the stall
/// check marks it failed.
pub(crate) const STALL_HARD_SECS: u64 = 1200; // 20 min

/// How long a run the stall check marked failed, but which is still going,
/// may hold back "Queue finished" and the after-queue action (#1432,
/// maintainer decision 17 Nov 2026): one hour from when it was marked stuck.
///
/// Long enough for a slow run that is really still working to end and
/// queue its one retry inside the same queue run; short enough that a run
/// that hangs for good cannot stop an overnight queue from ever finishing
/// (and so stop a chosen shut-down or restart from ever happening). After
/// the hour the queue finishes as normal, with one activity-log line
/// naming the download that was still running.
pub(crate) const STALLED_RUN_WAIT: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// The activity-log warning at [`STALL_WARN_SECS`] with no progress.
pub(crate) fn stall_warning_line(minutes: u64) -> String {
    format!(
        "No progress for {minutes} minutes. If nothing changes, this download will be marked as \
         failed after {} minutes.",
        STALL_HARD_SECS / 60
    )
}

/// What a download marked failed as stuck says: the activity-log line, the
/// item's error and its History entry.
pub(crate) const STALLED_MESSAGE: &str = "This download made no progress for 20 minutes, so it \
     was marked as failed to let the queue carry on. It may still finish by itself. Files already \
     saved are kept. You can retry it.";

/// A stuck download finished after all and nothing is left to do.
pub(crate) const LATE_DONE_LINE: &str = "This download had been marked as stuck, but it finished \
     after all. Its files are on disk and it is now marked as complete.";

/// A stuck download finished after all but its finishing work was not done,
/// so it has been queued again.
pub(crate) const LATE_AGAIN_LINE: &str = "This download had been marked as stuck, but it finished \
     after all. Its files are on disk, but they were not tidied up (tags, lyrics and file names), \
     so it has been queued again to finish the job. Files already there are kept unless \
     \"Overwrite Existing Files\" is on.";

/// The same news when the run that finished was already MeedyaDL's one
/// automatic retry (#1432 review): it is not queued again, so a download
/// that keeps getting stuck cannot go round for ever.
pub(crate) const LATE_NOT_AGAIN_LINE: &str = "This download had been marked as stuck, but it \
     finished after all. Its files are on disk, but they were not tidied up (tags, lyrics and file \
     names). It had already been queued again once after getting stuck, so it was not queued again \
     automatically. Use Retry if you want MeedyaDL to try once more.";

/// What a service reports about a run that ended after the item had already
/// ended from outside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunEnd {
    /// The run ended normally (not with an error, and not with every file
    /// failing its check).
    pub clean_exit: bool,
    /// The run saved at least one file.
    pub saved_files: bool,
    /// A time limit, or the attempt being replaced, cut the work short.
    pub cut_short: bool,
    /// Finishing work (tags, lyrics, names) was still to be done.
    pub work_left: bool,
    /// Lines to add to the item's warnings if it is marked complete.
    pub warnings: Vec<String>,
}

impl RunEnd {
    /// A run that did not finish: it failed, saved nothing, or was stopped.
    pub(crate) const fn not_finished() -> Self {
        Self {
            clean_exit: false,
            saved_files: false,
            cut_short: false,
            work_left: true,
            warnings: Vec::new(),
        }
    }

    /// A download that ran to a clean end with its tidying-up still to do.
    pub(crate) const fn downloaded(saved_files: bool) -> Self {
        Self {
            clean_exit: true,
            saved_files,
            cut_short: false,
            work_left: true,
            warnings: Vec::new(),
        }
    }
}

/// Did the run genuinely finish (#1432 review)? Anything less must not count
/// as "finishing after all", or an album that hangs in the same place every
/// time would be queued again and again.
#[must_use]
pub(crate) const fn really_finished(e: &RunEnd) -> bool {
    e.clean_exit && e.saved_files && !e.cut_short
}

/// Everything [`decide_late_finish`] needs, read under the queue lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LateFacts {
    /// This run ended as "marked failed by the stall check".
    pub stopped_as_stuck: bool,
    /// [`really_finished`].
    pub really_finished: bool,
    /// Finishing work was still to be done.
    pub work_left: bool,
    /// The item is still this run's, still failed by the stall check.
    pub still_this_runs_failure: bool,
    /// This run was already MeedyaDL's one automatic retry.
    pub already_auto_retried: bool,
    /// A "Queue finished" summary already counted the stall's failure.
    pub summarised: bool,
}

/// What to do about a run the stall check marked failed that has now ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LateAction {
    /// Nothing changes and nothing is said.
    Nothing,
    /// It finished and nothing is left: the item is Complete.
    MarkComplete {
        /// The stall's failure is already in a summary, so counts are left
        /// alone.
        summarised: bool,
        /// There are warnings to show on the item (set by
        /// [`DownloadQueue::on_late_finish`], which has the run's warnings).
        with_warnings: bool,
    },
    /// It finished but its finishing work is left: queued again once.
    QueueAgain {
        /// As above.
        summarised: bool,
    },
    /// It finished but was already the one automatic retry: stays failed.
    LeaveFailed,
}

/// The one rule (see the module notes). Pure, so every case is tested.
#[must_use]
pub(crate) const fn decide_late_finish(f: &LateFacts) -> LateAction {
    if !f.stopped_as_stuck || !f.really_finished || !f.still_this_runs_failure {
        return LateAction::Nothing;
    }
    if !f.work_left {
        return LateAction::MarkComplete {
            summarised: f.summarised,
            with_warnings: false,
        };
    }
    if f.already_auto_retried {
        return LateAction::LeaveFailed;
    }
    LateAction::QueueAgain {
        summarised: f.summarised,
    }
}

impl DownloadQueue {
    /// What happens now that the run of `attempt` has ended, after the item
    /// had already ended from outside it (`ended`) (#1432, #1451). One lock
    /// step, so nothing can find the queue idle in between: the run comes off
    /// the "stalled but still running" list, the facts are read, the rule
    /// ([`decide_late_finish`]) is applied.
    pub(crate) fn on_late_finish(
        &mut self,
        attempt: &Attempt,
        ended: EndedOutside,
        run: &RunEnd,
        settings: &AppSettings,
    ) -> LateAction {
        let summarised = self
            .take_live_stalled_run(attempt.number)
            .is_some_and(|r| r.summarised);
        let item = self.items.iter().find(|i| {
            i.status.id == attempt.id
                && i.attempt == attempt.number
                && i.stalled_attempt == Some(attempt.number)
                && i.status.state == DownloadState::Error
        });
        let facts = LateFacts {
            stopped_as_stuck: ended == EndedOutside::StoppedAsStuck,
            really_finished: really_finished(run),
            work_left: run.work_left,
            still_this_runs_failure: item.is_some(),
            already_auto_retried: item.is_some_and(|i| i.auto_retried_after_stall),
            summarised,
        };
        match decide_late_finish(&facts) {
            LateAction::MarkComplete { summarised, .. } => {
                self.complete_stalled_item(attempt, &run.warnings);
                LateAction::MarkComplete {
                    summarised,
                    with_warnings: !run.warnings.is_empty(),
                }
            }
            LateAction::QueueAgain { summarised } => {
                if !self.retry_after_late_finish(attempt, settings) {
                    return LateAction::Nothing;
                }
                if summarised {
                    // A "Queue finished" summary already counted the stall's
                    // failure; the retry belongs to the next queue run, so its
                    // result must not take back a failure from that run.
                    if let Some(item) = self.items.iter_mut().find(|i| i.status.id == attempt.id) {
                        item.stall_failure_to_withdraw = false;
                    }
                }
                LateAction::QueueAgain { summarised }
            }
            other => other,
        }
    }

    /// Makes the stalled item Complete. Frees no slot: the stall check
    /// already gave this run's slot back.
    fn complete_stalled_item(&mut self, attempt: &Attempt, warnings: &[String]) {
        let Some(item) = self.items.iter_mut().find(|i| {
            i.status.id == attempt.id
                && i.attempt == attempt.number
                && i.stalled_attempt == Some(attempt.number)
        }) else {
            return;
        };
        item.status.state = DownloadState::Complete;
        item.status.error = None;
        item.status.progress = 100.0;
        item.status.processing_label = None;
        item.status.speed = None;
        item.status.eta = None;
        item.status.warnings.extend(warnings.iter().cloned());
        // No longer "stopped as stuck": it finished.
        item.stalled_attempt = None;
        item.attempt_saved_files = false;
        item.stall_failure_to_withdraw = false;
    }
}

/// The History "success" row for a download that finished after being marked
/// stuck (#1432), or that was already in the library. The stall check wrote a
/// "failed" row for the link; this replaces it. `None` if the item is gone.
pub(crate) fn finished_history_entry(
    q: &DownloadQueue,
    attempt: &Attempt,
) -> Option<history_service::HistoryEntry> {
    let status = q.get_status().into_iter().find(|s| s.id == attempt.id)?;
    Some(history_service::HistoryEntry {
        id: uuid::Uuid::new_v4().to_string(),
        url: status.urls.first().cloned().unwrap_or_default(),
        title: None,
        artist: status.artist_name.clone(),
        album: status.album_name.clone(),
        codec: None,
        file_path: status.output_path.clone(),
        started_at: status.created_at.clone(),
        completed_at: crate::utils::time_compat::now_rfc3339(),
        status: "success".to_string(),
        error_message: None,
    })
}
