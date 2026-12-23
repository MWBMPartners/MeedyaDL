// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Is anything still writing this download's files? (#1448)
// ========================================================
//
// A staged run's files may only be moved into the library once nothing is
// writing them. Most writing is awaited by the task that finishes a download.
// Three kinds are not, or not always:
//
//   - the extra lyrics-format downloads, which nothing waits for;
//   - a blocking job that carries on after its time limit passed;
//   - jobs left behind by a part of the tidying-up that was stopped.
//
// The first two hold a [`Writing`] for as long as they run. The tracked
// blocking jobs of the tidying-up are covered by `InFlightWrites`. Anything
// else a stopped task may have left (a helper program it started, say) cannot
// be followed, so a run whose tidying-up was cut short is never called
// finished: its folder is left for later. A part that stopped with a fault
// (a panic) counts as cut short too ([`note_a_fault`]), and so does MeedyaDL
// closing: nothing is moved while the app is on its way out.
//
// Only a staged run waits here. The counting itself changes nothing.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use super::super::lyrics_steps::InFlightWrites;
use super::super::{Attempt, QueueHandle, ShutdownSignal};

/// How long a finished download waits for its late writers.
pub(crate) const WRITERS_WAIT: Duration = Duration::from_secs(15 * 60);

/// How often the wait looks again.
const LOOK_AGAIN: Duration = Duration::from_millis(200);

/// How many writers each attempt has. An attempt with none has no entry.
static RUNNING: LazyLock<Mutex<HashMap<(String, u64), usize>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn running() -> MutexGuard<'static, HashMap<(String, u64), usize>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

fn key(attempt: &Attempt) -> (String, u64) {
    (attempt.id.clone(), attempt.number)
}

/// Counts one writer of an attempt until it is dropped.
pub(crate) struct Writing((String, u64));

impl Drop for Writing {
    fn drop(&mut self) {
        let mut running = running();
        if let Some(count) = running.get_mut(&self.0) {
            *count -= 1;
            if *count == 0 {
                running.remove(&self.0);
            }
        }
    }
}

/// Notes that something is writing for `attempt`. Move the result into the
/// job, so it lasts exactly as long as the job does.
pub(crate) fn begin(attempt: &Attempt) -> Writing {
    let key = key(attempt);
    *running().entry(key.clone()).or_insert(0) += 1;
    Writing(key)
}

/// How many writers `attempt` has now.
pub(crate) fn writers_of(attempt: &Attempt) -> usize {
    running().get(&key(attempt)).copied().unwrap_or(0)
}

/// The attempts part of whose tidying-up stopped with a fault. Read only for a
/// staged run; for any other download the note changes nothing.
static FAULTS: LazyLock<Mutex<HashSet<(String, u64)>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

fn faults() -> MutexGuard<'static, HashSet<(String, u64)>> {
    FAULTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Notes a fault when it is dropped by one (see [`note_a_fault`]).
pub(crate) struct FaultNote((String, u64));

impl Drop for FaultNote {
    fn drop(&mut self) {
        if std::thread::panicking() {
            faults().insert(self.0.clone());
        }
    }
}

/// Keep the result for as long as a background task of `attempt` runs. If the
/// task stops with a fault, the attempt is remembered as cut short. Waiting on
/// such a task says only that it ended, not how.
pub(crate) fn note_a_fault(attempt: &Attempt) -> FaultNote {
    FaultNote(key(attempt))
}

/// Whether a background task of `attempt` stopped with a fault.
fn had_a_fault(attempt: &Attempt) -> bool {
    faults().contains(&key(attempt))
}

/// `tokio::spawn`, counted as a writer of `attempt` from before the task
/// starts until it ends, however it ends.
pub(crate) fn spawn_tracked<F>(attempt: &Attempt, task: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let writing = begin(attempt);
    tokio::spawn(async move {
        let _writing = writing;
        task.await
    })
}

/// Whether an attempt's files may be moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Writers {
    /// Nothing is writing.
    Finished,
    /// Something is, or may be. Leave the working folder for later.
    LeaveForLater,
}

/// Waits (at most `limit`) until nothing is writing for `attempt`.
///
/// `cut_short` says part of the tidying-up was stopped before it ended: what
/// it left running cannot all be followed, so the answer is to leave the run
/// without waiting. So is the answer when part of it stopped with a fault,
/// when MeedyaDL is closing, and when the item is cancelled, retried or removed
/// meanwhile.
pub(crate) async fn wait_for_writers(
    queue: &QueueHandle,
    attempt: &Attempt,
    in_flight: &InFlightWrites,
    cut_short: bool,
    shutdown: &ShutdownSignal,
    limit: Duration,
) -> Writers {
    if cut_short {
        return Writers::LeaveForLater;
    }
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        if shutdown.is_triggered()
            || had_a_fault(attempt)
            || !queue.lock().await.should_keep_running(attempt)
        {
            return Writers::LeaveForLater;
        }
        // The exclusive hold is had only when no tracked job holds a shared
        // one; it is given straight back.
        if writers_of(attempt) == 0 && in_flight.try_write().is_ok() {
            return Writers::Finished;
        }
        if tokio::time::Instant::now() >= deadline {
            return Writers::LeaveForLater;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::download::DownloadRequest;
    use crate::models::settings::AppSettings;
    use crate::services::download_queue::lyrics_steps::new_in_flight_writes;
    use crate::services::download_queue::new_queue_handle;

    const SHORT: Duration = Duration::from_millis(300);
    const LONG: Duration = Duration::from_secs(30);

    /// The app is not closing.
    fn open() -> ShutdownSignal {
        ShutdownSignal::new()
    }

    async fn started() -> (QueueHandle, Attempt) {
        let queue = new_queue_handle();
        let attempt = {
            let mut q = queue.lock().await;
            q.enqueue(
                DownloadRequest {
                    urls: vec!["https://music.apple.com/us/album/x/1".to_string()],
                    ..Default::default()
                },
                &AppSettings::default(),
            );
            q.next_pending().expect("started").attempt
        };
        (queue, attempt)
    }

    #[tokio::test]
    async fn with_no_writers_the_files_may_move_at_once() {
        let (queue, attempt) = started().await;
        assert_eq!(writers_of(&attempt), 0);
        let answer = wait_for_writers(
            &queue,
            &attempt,
            &new_in_flight_writes(),
            false,
            &open(),
            SHORT,
        )
        .await;
        assert_eq!(answer, Writers::Finished);
    }

    #[tokio::test]
    async fn a_held_open_writer_prevents_it_and_a_timed_out_one_leaves_the_run() {
        let (queue, attempt) = started().await;
        let in_flight = new_in_flight_writes();
        let (end, ended) = tokio::sync::oneshot::channel::<()>();
        let writer = spawn_tracked(&attempt, async move {
            let _ = ended.await;
        });
        // Counted before the task has had a chance to run.
        assert_eq!(writers_of(&attempt), 1);
        let answer = wait_for_writers(&queue, &attempt, &in_flight, false, &open(), SHORT).await;
        assert_eq!(answer, Writers::LeaveForLater);

        let open = open();
        let waiting = wait_for_writers(&queue, &attempt, &in_flight, false, &open, LONG);
        let finish = async {
            tokio::time::sleep(SHORT).await;
            end.send(()).unwrap();
        };
        let (answer, ()) = tokio::join!(waiting, finish);
        assert_eq!(answer, Writers::Finished);
        writer.await.unwrap();
        assert_eq!(writers_of(&attempt), 0);
    }

    #[tokio::test]
    async fn a_tracked_blocking_job_counts_too() {
        let (queue, attempt) = started().await;
        let in_flight = new_in_flight_writes();
        let held = in_flight.clone().read_owned().await;
        let answer = wait_for_writers(&queue, &attempt, &in_flight, false, &open(), SHORT).await;
        assert_eq!(answer, Writers::LeaveForLater);
        drop(held);
        let answer = wait_for_writers(&queue, &attempt, &in_flight, false, &open(), SHORT).await;
        assert_eq!(answer, Writers::Finished);
    }

    #[tokio::test]
    async fn a_cut_short_or_cancelled_run_is_left() {
        let (queue, attempt) = started().await;
        let in_flight = new_in_flight_writes();
        let answer = wait_for_writers(&queue, &attempt, &in_flight, true, &open(), LONG).await;
        assert_eq!(answer, Writers::LeaveForLater);

        let _writing = begin(&attempt);
        let open = open();
        let waiting = wait_for_writers(&queue, &attempt, &in_flight, false, &open, LONG);
        let cancel = async {
            tokio::time::sleep(SHORT).await;
            queue.lock().await.cancel(&attempt.id);
        };
        let (answer, ()) = tokio::join!(waiting, cancel);
        assert_eq!(answer, Writers::LeaveForLater);
    }

    #[tokio::test]
    async fn nothing_may_move_while_the_app_is_closing() {
        let (queue, attempt) = started().await;
        let in_flight = new_in_flight_writes();
        // Even with nothing writing.
        let closing = ShutdownSignal::new();
        closing.trigger();
        let answer = wait_for_writers(&queue, &attempt, &in_flight, false, &closing, LONG).await;
        assert_eq!(answer, Writers::LeaveForLater);

        // And when it starts closing during the wait.
        let closing = ShutdownSignal::new();
        let _writing = begin(&attempt);
        let began = std::time::Instant::now();
        let waiting = wait_for_writers(&queue, &attempt, &in_flight, false, &closing, LONG);
        let close = async {
            tokio::time::sleep(SHORT).await;
            closing.trigger();
        };
        let (answer, ()) = tokio::join!(waiting, close);
        assert_eq!(answer, Writers::LeaveForLater);
        assert!(began.elapsed() < LONG / 2);
    }

    #[tokio::test]
    async fn a_task_that_stops_with_a_fault_counts_as_cut_short() {
        let (queue, attempt) = started().await;
        let in_flight = new_in_flight_writes();
        // One that ends normally changes nothing, even across a wait.
        let note = note_a_fault(&attempt);
        tokio::spawn(async move {
            let _note = note;
            tokio::time::sleep(Duration::from_millis(5)).await;
        })
        .await
        .unwrap();
        let answer = wait_for_writers(&queue, &attempt, &in_flight, false, &open(), SHORT).await;
        assert_eq!(answer, Writers::Finished);

        let note = note_a_fault(&attempt);
        let task = tokio::spawn(async move {
            let _note = note;
            tokio::time::sleep(Duration::from_millis(5)).await;
            panic!("a fault in the tidying-up");
        });
        assert!(task.await.is_err());
        let answer = wait_for_writers(&queue, &attempt, &in_flight, false, &open(), SHORT).await;
        assert_eq!(answer, Writers::LeaveForLater);
    }

    /// Both background tasks of a download carry the note.
    #[test]
    fn the_tidying_up_and_the_extra_copies_note_a_fault() {
        for (name, source, start) in [
            (
                "tidying-up",
                include_str!("../enrichment/mod.rs"),
                "pub(super) async fn run(ctx: EnrichCtx) {",
            ),
            (
                "extra copies",
                include_str!("../companions.rs"),
                "let fault = super::staging::writers::note_a_fault(attempt);",
            ),
        ] {
            let from = source.find(start).unwrap_or_else(|| panic!("{name}"));
            let body: String = source[from..].lines().take(60).collect();
            assert!(body.contains("note_a_fault("), "{name}");
            assert!(body.contains("let _fault = "), "{name}");
        }
    }

    #[test]
    fn each_attempt_is_counted_on_its_own_and_a_panic_still_counts_down() {
        let one = Attempt {
            id: "writers-test".to_string(),
            number: 1,
        };
        let two = Attempt {
            number: 2,
            ..one.clone()
        };
        let a = begin(&one);
        let b = begin(&one);
        assert_eq!((writers_of(&one), writers_of(&two)), (2, 0));
        drop(a);
        assert_eq!(writers_of(&one), 1);
        let result = std::thread::spawn(move || {
            let _b = b;
            panic!("a writer that fails");
        })
        .join();
        assert!(result.is_err());
        assert_eq!(writers_of(&one), 0);
    }
}
