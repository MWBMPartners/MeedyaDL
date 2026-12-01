// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! The one thread that does all reading, saving, removing and moving of keys.
//!
//! The secure store can stop to ask the person to unlock it, and wait for as
//! long as nobody answers. Doing every key operation on one thread means that
//! at most that thread is held. Callers wait their turn, each for no longer
//! than its own time limit; nobody is turned away early, so something that
//! needs a key while another job is running still gets it once that job ends.
//! The held thread itself cannot be interrupted; it carries on when the
//! request to unlock is answered or dismissed.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// One piece of work. Past its deadline it is dropped without running.
struct Job {
    deadline: Option<Instant>,
    run: Box<dyn FnOnce() + Send>,
}

/// The job could not be done within its limit, whether it was still waiting
/// its turn or was running. (A job that had already started still runs to its
/// end.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busy;

/// A handle to the worker thread.
pub struct Worker {
    jobs: Sender<Job>,
    /// The number of the job now running, or 0 when none is.
    running: Arc<AtomicU64>,
}

impl Worker {
    /// Starts the thread, with `first` already at the head of its queue.
    pub fn start(first: impl FnOnce() + Send + 'static) -> Self {
        let (jobs, queue) = channel::<Job>();
        let running = Arc::new(AtomicU64::new(0));
        let mark = running.clone();
        // Cannot fail to send: `queue` is still in this function.
        let _ = jobs.send(Job {
            deadline: None,
            run: Box::new(first),
        });
        let started = std::thread::Builder::new()
            .name("meedyadl-keys".to_string())
            .spawn(move || {
                let mut number = 0;
                for job in queue {
                    if job.deadline.is_some_and(|d| Instant::now() >= d) {
                        // Dropping the job closes its reply channel.
                        continue;
                    }
                    number += 1;
                    mark.store(number, Ordering::Release);
                    // A job that panics must not take the thread, and every
                    // later key operation, with it.
                    if catch_unwind(AssertUnwindSafe(job.run)).is_err() {
                        log::error!("A saved-key operation stopped unexpectedly.");
                    }
                    mark.store(0, Ordering::Release);
                }
            });
        if let Err(e) = started {
            // The queue is dropped with the thread, so every call reports
            // `Busy`.
            log::error!("Could not start the saved-key thread: {e}");
        }
        Self { jobs, running }
    }

    /// Which job is running now, if any. Each job has its own number, so a
    /// caller that gave up can tell when the job that held it up has ended.
    pub fn running_job(&self) -> Option<u64> {
        Some(self.running.load(Ordering::Acquire)).filter(|n| *n != 0)
    }

    /// Runs `work` on the thread and waits up to `wait` for its result,
    /// including the wait for its turn. Blocks the calling thread, so async
    /// code calls it through a blocking task.
    ///
    /// # Errors
    ///
    /// [`Busy`] after `wait` if no result arrived.
    pub fn call<T: Send + 'static>(
        &self,
        wait: Duration,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, Busy> {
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
    use std::sync::atomic::AtomicBool;

    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn the_first_job_finishes_before_any_other() {
        let done = Arc::new(AtomicBool::new(false));
        let set = done.clone();
        let worker = Worker::start(move || {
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
        let worker = Worker::start(move || {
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

        release.send(()).unwrap();
        // The thread picks the queue up again.
        assert_eq!(worker.call(LONG, || 2), Ok(2));
        assert!(!ran.load(Ordering::SeqCst), "an expired job must not run");
    }

    /// However long the running job has been going, a later caller waits for
    /// its turn and is answered; it is not told "busy" at once.
    #[test]
    fn callers_wait_their_turn_behind_a_long_job() {
        let (release, held) = channel::<()>();
        let worker = Arc::new(Worker::start(move || {
            let _ = held.recv();
        }));
        std::thread::sleep(Duration::from_millis(80));
        let waiting: Vec<_> = (0..4)
            .map(|n| {
                let worker = worker.clone();
                std::thread::spawn(move || worker.call(LONG, move || n))
            })
            .collect();
        std::thread::sleep(Duration::from_millis(80));
        assert!(waiting.iter().all(|caller| !caller.is_finished()));
        release.send(()).unwrap();
        for (n, caller) in waiting.into_iter().enumerate() {
            assert_eq!(caller.join().unwrap(), Ok(n));
        }
    }

    #[test]
    fn a_job_that_panics_does_not_stop_the_thread() {
        let worker = Worker::start(|| {});
        let failed: Result<(), Busy> = worker.call(LONG, || panic!("on purpose"));
        assert_eq!(failed, Err(Busy));
        assert_eq!(worker.call(LONG, || 3), Ok(3));
    }
}
