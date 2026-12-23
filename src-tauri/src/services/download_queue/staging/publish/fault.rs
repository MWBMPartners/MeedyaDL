// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Stopping a publish run part-way, for tests only.

use std::cell::RefCell;

use super::{Point, Stop};

type Hook = Box<dyn FnMut(Point<'_>) -> bool>;

thread_local!(static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) });

/// Calls `hook` at every point on this thread; `true` stops the run there.
pub(super) fn set(hook: impl FnMut(Point<'_>) -> bool + 'static) {
    HOOK.with(|h| *h.borrow_mut() = Some(Box::new(hook)));
}

pub(super) fn clear() {
    HOOK.with(|h| *h.borrow_mut() = None);
}

pub(super) fn at(point: Point<'_>) -> Result<(), Stop> {
    let stop = HOOK.with(|h| h.borrow_mut().as_mut().is_some_and(|hook| hook(point)));
    if stop {
        return Err(Stop::Failed("stopped by a test".into()));
    }
    Ok(())
}
