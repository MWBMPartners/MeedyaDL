// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Telling slow disk work from work that stands still.
// ===================================================
//
// Reading a large download on a slow network drive can take longer than
// anybody would wait for a drive that hangs. The code that reads files and
// folders calls `sign` as it goes. Only a job started through `counting` is
// watched; everywhere else `sign` does nothing.

use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

thread_local! {
    static COUNTER: RefCell<Option<Arc<AtomicUsize>>> = const { RefCell::new(None) };
}

/// Another piece of work on this thread is done.
pub(crate) fn sign() {
    COUNTER.with(|c| {
        if let Some(counter) = c.borrow().as_ref() {
            counter.fetch_add(1, Ordering::Relaxed);
        }
    });
}

/// Runs `job`, counting its signs in `counter`. Threads are used again, so
/// the counter is taken away however `job` ends.
pub(crate) fn counting<T>(counter: &Arc<AtomicUsize>, job: impl FnOnce() -> T) -> T {
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            COUNTER.with(|c| c.borrow_mut().take());
        }
    }
    COUNTER.with(|c| *c.borrow_mut() = Some(counter.clone()));
    let _clear = Clear;
    job()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_watched_job_is_counted() {
        let counter = Arc::new(AtomicUsize::new(0));
        sign();
        counting(&counter, sign);
        sign();
        assert_eq!(counter.load(Ordering::Relaxed), 1);
        let broke = std::panic::catch_unwind(|| counting(&counter, || panic!("on purpose")));
        assert!(broke.is_err());
        sign();
        assert_eq!(counter.load(Ordering::Relaxed), 1);
    }
}
