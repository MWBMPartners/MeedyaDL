// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! The one thread that does all reading, saving, removing and moving of keys.
//!
//! The secure store can stop to ask the person to unlock it, and wait for as
//! long as nobody answers. Doing every key operation on one thread means that
//! at most that thread is held: each caller gives up after its own time limit,
//! and while a job has been running for more than a few seconds, new callers
//! are turned away at once. The held thread itself cannot be interrupted; it
//! carries on when the request to unlock is answered or dismissed.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// One piece of work. Past its deadline it is dropped without running.
struct Job {
    deadline: Option<Instant>,
    run: Box<dyn FnOnce() + Send>,
}

/// The job could not be done in time: another one is waiting on the secure
/// store, or this one did not finish within its limit. (A job that had already
/// started still runs to its end.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busy;

/// A handle to the worker thread.
pub struct Worker {
    jobs: Sender<Job>,
    /// When the job now running started.
    busy_since: Arc<Mutex<Option<Instant>>>,
    /// How long a job may run before new callers are turned away.
    stuck_after: Duration,
}

impl Worker {
    /// Starts the thread, with `first` already at the head of its queue.
    pub fn start(stuck_after: Duration, first: impl FnOnce() + Send + 'static) -> Self {
        let (jobs, queue) = channel::<Job>();
        let busy_since = Arc::new(Mutex::new(None));
        let busy = busy_since.clone();
        // Cannot fail to send: `queue` is still in this function.
        let _ = jobs.send(Job {
            deadline: None,
            run: Box::new(first),
        });
        let started = std::thread::Builder::new()
            .name("meedyadl-keys".to_string())
            .spawn(move || {
                let mark = |value: Option<Instant>| {
                    *busy.lock().unwrap_or_else(PoisonError::into_inner) = value;
                };
                for job in queue {
                    if job.deadline.is_some_and(|d| Instant::now() >= d) {
                        // Dropping the job closes its reply channel.
                        continue;
                    }
                    mark(Some(Instant::now()));
                    // A job that panics must not take the thread, and every
                    // later key operation, with it.
                    if catch_unwind(AssertUnwindSafe(job.run)).is_err() {
                        log::error!("A saved-key operation stopped unexpectedly.");
                    }
                    mark(None);
                }
            });
        if let Err(e) = started {
            // The queue is dropped with the thread, so every call reports
            // `Busy`.
            log::error!("Could not start the saved-key thread: {e}");
        }
        Self {
            jobs,
            busy_since,
            stuck_after,
        }
    }

    /// Runs `work` on the thread and waits up to `wait` for its result.
    ///
    /// # Errors
    ///
    /// [`Busy`] at once if the running job has been going longer than the
    /// worker's limit, or after `wait` if no result arrived.
    pub fn call<T: Send + 'static>(
        &self,
        wait: Duration,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, Busy> {
        let stuck = self
            .busy_since
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some_and(|since| since.elapsed() > self.stuck_after);
        if stuck {
            return Err(Busy);
        }
        let (reply, result) = channel();
        self.jobs
            .send(Job {
                deadline: Some(Instant::now() + wait),
                run: Box::new(move || {
                    // The caller may have given up already.
                    let _ = reply.send(work());
                }),
            })
            .map_err(|_| Busy)?;
        result.recv_timeout(wait).map_err(|_| Busy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn the_first_job_finishes_before_any_other() {
        let done = Arc::new(AtomicBool::new(false));
        let set = done.clone();
        let worker = Worker::start(LONG, move || {
            std::thread::sleep(Duration::from_millis(100));
            set.store(true, Ordering::SeqCst);
        });
        let seen = done.clone();
        assert_eq!(
            worker.call(LONG, move || seen.load(Ordering::SeqCst)),
            Ok(true)
        );
    }

    #[test]
    fn a_held_job_gives_busy_and_later_jobs_still_run() {
        let (release, held) = channel::<()>();
        let worker = Worker::start(Duration::from_millis(50), move || {
            let _ = held.recv();
        });

        // Queued behind the held job: gives up when its own limit passes, and
        // is then never run.
        let ran = Arc::new(AtomicBool::new(false));
        let mark = ran.clone();
        assert_eq!(
            worker.call(Duration::from_millis(10), move || mark
                .store(true, Ordering::SeqCst)),
            Err(Busy)
        );

        // Now the held job is over the limit: turned away without waiting.
        std::thread::sleep(Duration::from_millis(80));
        let before = Instant::now();
        assert_eq!(worker.call(LONG, || 1), Err(Busy));
        assert!(before.elapsed() < Duration::from_secs(5));

        release.send(()).unwrap();
        // The thread picks the queue up again.
        let mut answer = Err(Busy);
        for _ in 0..200 {
            answer = worker.call(LONG, || 2);
            if answer.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(answer, Ok(2));
        assert!(!ran.load(Ordering::SeqCst), "an expired job must not run");
    }

    #[test]
    fn a_job_that_panics_does_not_stop_the_thread() {
        let worker = Worker::start(LONG, || {});
        let failed: Result<(), Busy> = worker.call(LONG, || panic!("on purpose"));
        assert_eq!(failed, Err(Busy));
        assert_eq!(worker.call(LONG, || 3), Ok(3));
    }
}
