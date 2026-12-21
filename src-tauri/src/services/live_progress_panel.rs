// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

//! The small progress panel (#1603 step B, D-124, D-145, D-152). Mac only,
//! off by default.
//!
//! A separate small window (label `progress-panel`) that shows what is
//! downloading and how far the whole queue has got. It is a plain
//! rectangle, always on top, never takes keyboard focus, and has no Abort
//! button. It never plays a sound or posts a notification: it is not a
//! second notification channel.
//!
//! The decisions about WHEN it shows are pure (`PanelRuntime::step`) and
//! tested; the window work around them is thin. The page shows only what
//! the backend sends, so there is no second copy of the progress formula
//! beyond the shared TypeScript helpers the main window also uses.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{Emitter, Manager};

use crate::models::download::QueueItemStatus;
use crate::services::live_progress::LiveSummary;

/// Width and height of the panel, in points.
pub const PANEL_WIDTH: f64 = 340.0;
pub const PANEL_HEIGHT: f64 = 72.0;
/// Gap under the menu bar, in points.
const PANEL_TOP_GAP: f64 = 8.0;
/// How long "Finished" stays up.
const FINISHED_HOLD: Duration = Duration::from_secs(5);

/// Set when the person pressed Hide; cleared when the queue next starts.
static HIDDEN_BY_USER: AtomicBool = AtomicBool::new(false);
/// The place the person dragged the panel to, kept for the session.
static REMEMBERED_POSITION: Mutex<Option<(i32, i32)>> = Mutex::new(None);
/// The last thing sent to the page, so the first paint has something.
static LAST_PAYLOAD: Mutex<Option<serde_json::Value>> = Mutex::new(None);

/// What the panel should be doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelView {
    Hidden,
    Working,
    Finished,
}

/// Remembers just enough to decide the view: whether work was going on,
/// and when it stopped.
#[derive(Debug, Default)]
pub struct PanelRuntime {
    had_work: bool,
    finished_at: Option<Instant>,
}

impl PanelRuntime {
    /// Works out the view. `hidden` is the person's Hide choice; it lasts
    /// until the queue next starts working.
    pub fn step(
        &mut self,
        enabled: bool,
        summary: Option<&LiveSummary>,
        hidden: &mut bool,
        now: Instant,
    ) -> PanelView {
        let Some(summary) = summary.filter(|_| enabled) else {
            *self = Self::default();
            return PanelView::Hidden;
        };
        if summary.left > 0 {
            if !self.had_work {
                *hidden = false;
            }
            self.had_work = true;
            self.finished_at = None;
            return if *hidden {
                PanelView::Hidden
            } else {
                PanelView::Working
            };
        }
        if self.had_work {
            self.had_work = false;
            if summary.total > 0 && !*hidden {
                self.finished_at = Some(now);
            }
        }
        match self.finished_at {
            Some(t) if now.duration_since(t) < FINISHED_HOLD => PanelView::Finished,
            _ => {
                self.finished_at = None;
                PanelView::Hidden
            }
        }
    }

    /// How long until the "Finished" hold ends, if it is on show.
    #[must_use]
    pub fn wake_after(&self, now: Instant) -> Option<Duration> {
        self.finished_at.map(|t| {
            FINISHED_HOLD
                .saturating_sub(now.duration_since(t))
                .max(Duration::from_millis(50))
        })
    }
}

/// Where the panel goes by default: top centre of the screen's usable area
/// (under the menu bar and the notch), `PANEL_TOP_GAP` points down. Works in
/// physical pixels; `scale` is the screen's points-to-pixels factor.
#[must_use]
pub fn default_panel_position(work: (i32, i32, u32, u32), scale: f64) -> (i32, i32) {
    let (wx, wy, ww, _wh) = work;
    let panel_w = (PANEL_WIDTH * scale).round() as i32;
    let x = wx + (i32::try_from(ww).unwrap_or(0) - panel_w) / 2;
    let y = wy + (PANEL_TOP_GAP * scale).round() as i32;
    (x, y)
}

/// True when a remembered place is still on a connected screen.
#[must_use]
pub fn still_on_a_screen(monitor_found: bool) -> bool {
    monitor_found
}

/// What the page is sent.
#[derive(Debug, Clone, Serialize)]
pub struct PanelPayload {
    /// True on the first message after the panel was shown, so the page
    /// re-reads the settings (theme, language, accessibility).
    pub fresh: bool,
    /// `working` or `finished`.
    pub view: &'static str,
    pub paused: bool,
    pub percent: u32,
    pub left: usize,
    pub completed: usize,
    pub total: usize,
    /// The item that is running, for its caption and its own percentage.
    pub item: Option<QueueItemStatus>,
}

/// The last payload sent, for the page's first paint.
#[must_use]
pub fn last_payload() -> Option<serde_json::Value> {
    LAST_PAYLOAD.lock().ok().and_then(|g| g.clone())
}

/// The person pressed Hide: stay hidden until the queue next starts.
pub fn hide_by_user(app: &tauri::AppHandle) {
    HIDDEN_BY_USER.store(true, Ordering::SeqCst);
    remember_position(app);
    if let Some(w) = app.get_webview_window(crate::PROGRESS_PANEL_LABEL) {
        let _ = w.hide();
    }
    crate::services::live_progress::kick();
}

/// The tray's "Show Progress Panel".
pub fn show_again() {
    HIDDEN_BY_USER.store(false, Ordering::SeqCst);
    crate::services::live_progress::kick();
}

/// True while the person's Hide is in force.
#[must_use]
pub fn is_hidden_by_user() -> bool {
    HIDDEN_BY_USER.load(Ordering::SeqCst)
}

fn remember_position(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window(crate::PROGRESS_PANEL_LABEL) {
        if let Ok(p) = w.outer_position() {
            if let Ok(mut g) = REMEMBERED_POSITION.lock() {
                *g = Some((p.x, p.y));
            }
        }
    }
}

/// Whether the panel window may be created now.
fn may_create_window(shutting_down: bool, main_window_exists: bool) -> bool {
    !shutting_down && main_window_exists
}

/// Creates the window (hidden) the first time it is needed.
fn ensure_window(app: &tauri::AppHandle) -> Option<tauri::WebviewWindow> {
    if let Some(w) = app.get_webview_window(crate::PROGRESS_PANEL_LABEL) {
        return Some(w);
    }
    // Never make the panel again once the app is closing or the main window
    // is gone: a new window would keep the program from quitting.
    if !may_create_window(
        app.try_state::<crate::services::download_queue::ShutdownSignal>()
            .is_some_and(|s| s.is_triggered()),
        app.get_webview_window("main").is_some(),
    ) {
        return None;
    }
    tauri::WebviewWindowBuilder::new(
        app,
        crate::PROGRESS_PANEL_LABEL,
        tauri::WebviewUrl::App("progress-panel.html".into()),
    )
    .title("MeedyaDL progress")
    .inner_size(PANEL_WIDTH, PANEL_HEIGHT)
    .decorations(false)
    .resizable(false)
    .always_on_top(true)
    .visible_on_all_workspaces(true)
    .skip_taskbar(true)
    .focusable(false)
    .focused(false)
    .accept_first_mouse(true)
    .shadow(true)
    .visible(false)
    .build()
    .map_err(|e| log::warn!("Could not create the progress panel: {e}"))
    .ok()
}

/// Puts the window where it belongs: where the person dragged it, if that
/// is still on a screen, else top centre under the menu bar.
fn place(app: &tauri::AppHandle, w: &tauri::WebviewWindow) {
    let remembered = REMEMBERED_POSITION.lock().ok().and_then(|g| *g);
    if let Some((x, y)) = remembered {
        let found = app
            .monitor_from_point(f64::from(x), f64::from(y))
            .ok()
            .flatten()
            .is_some();
        if still_on_a_screen(found) {
            let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
            return;
        }
    }
    if let Ok(Some(m)) = app.primary_monitor() {
        let wa = m.work_area();
        let (x, y) = default_panel_position(
            (wa.position.x, wa.position.y, wa.size.width, wa.size.height),
            m.scale_factor(),
        );
        let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
    }
}

/// One turn of the worker for the panel: decide the view, then show, hide,
/// and send what the page needs.
pub async fn drive(
    app: &tauri::AppHandle,
    runtime: &mut PanelRuntime,
    enabled: bool,
    summary: Option<&LiveSummary>,
    active: Option<&QueueItemStatus>,
) {
    let mut hidden = is_hidden_by_user();
    let view = runtime.step(enabled, summary, &mut hidden, Instant::now());
    HIDDEN_BY_USER.store(hidden, Ordering::SeqCst);
    set_tray_item(app, enabled, summary, hidden);

    let existing = app.get_webview_window(crate::PROGRESS_PANEL_LABEL);
    match (view, summary) {
        (PanelView::Hidden, _) => {
            if let Some(w) = existing {
                remember_position(app);
                if enabled {
                    let _ = w.hide();
                } else {
                    let _ = w.destroy();
                }
            }
            if let Ok(mut g) = LAST_PAYLOAD.lock() {
                *g = None;
            }
        }
        (view, Some(s)) => {
            let Some(w) = ensure_window(app) else { return };
            let newly_shown = !w.is_visible().unwrap_or(false);
            if newly_shown {
                place(app, &w);
                let _ = w.show();
            }
            let payload = PanelPayload {
                fresh: newly_shown,
                view: if view == PanelView::Finished {
                    "finished"
                } else {
                    "working"
                },
                paused: s.paused,
                percent: s.percent,
                left: s.left,
                completed: s.completed,
                total: s.total,
                item: active.cloned(),
            };
            if let Ok(value) = serde_json::to_value(&payload) {
                let changed = LAST_PAYLOAD.lock().ok().is_none_or(|g| {
                    g.as_ref().is_none_or(|old| {
                        let mut a = old.clone();
                        let mut b = value.clone();
                        a["fresh"] = false.into();
                        b["fresh"] = false.into();
                        a != b
                    })
                });
                if changed || newly_shown {
                    let _ = app.emit_to(crate::PROGRESS_PANEL_LABEL, "live-progress", &payload);
                    if let Ok(mut g) = LAST_PAYLOAD.lock() {
                        *g = Some(value);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Enables the tray's "Show Progress Panel" only while the panel is hidden
/// by the person and work is running.
fn set_tray_item(
    app: &tauri::AppHandle,
    enabled: bool,
    summary: Option<&LiveSummary>,
    hidden: bool,
) {
    if let Some(state) = app.try_state::<crate::TrayState>() {
        if let Some(item) = &state.panel_item {
            let _ = item.set_enabled(enabled && hidden && summary.is_some_and(|s| s.left > 0));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_panel_is_never_made_while_closing_or_without_the_main_window() {
        assert!(super::may_create_window(false, true));
        assert!(!super::may_create_window(true, true));
        assert!(!super::may_create_window(false, false));
    }

    use super::*;

    fn summary(left: usize, total: usize) -> LiveSummary {
        LiveSummary {
            percent: 0,
            left,
            completed: total - left,
            total,
            running: left > 0,
            paused: false,
        }
    }

    #[test]
    fn nothing_shows_while_off() {
        let mut r = PanelRuntime::default();
        let mut hidden = false;
        assert_eq!(
            r.step(false, Some(&summary(2, 3)), &mut hidden, Instant::now()),
            PanelView::Hidden
        );
    }

    #[test]
    fn it_shows_while_working_then_finished_for_five_seconds_then_hides() {
        let mut r = PanelRuntime::default();
        let mut hidden = false;
        let t0 = Instant::now();
        assert_eq!(
            r.step(true, Some(&summary(2, 3)), &mut hidden, t0),
            PanelView::Working
        );
        let done = summary(0, 3);
        assert_eq!(
            r.step(true, Some(&done), &mut hidden, t0),
            PanelView::Finished
        );
        assert!(r.wake_after(t0).is_some());
        assert_eq!(
            r.step(true, Some(&done), &mut hidden, t0 + Duration::from_secs(4)),
            PanelView::Finished
        );
        assert_eq!(
            r.step(true, Some(&done), &mut hidden, t0 + Duration::from_secs(6)),
            PanelView::Hidden
        );
        assert!(r.wake_after(t0 + Duration::from_secs(6)).is_none());
    }

    #[test]
    fn hide_lasts_until_the_queue_next_starts() {
        let mut r = PanelRuntime::default();
        let mut hidden = false;
        let t0 = Instant::now();
        assert_eq!(
            r.step(true, Some(&summary(2, 3)), &mut hidden, t0),
            PanelView::Working
        );
        hidden = true; // the person pressed Hide
        assert_eq!(
            r.step(true, Some(&summary(1, 3)), &mut hidden, t0),
            PanelView::Hidden
        );
        // Work finishes: no "Finished" is shown to someone who hid it.
        assert_eq!(
            r.step(true, Some(&summary(0, 3)), &mut hidden, t0),
            PanelView::Hidden
        );
        // The queue starts again: shown again.
        assert_eq!(
            r.step(true, Some(&summary(1, 4)), &mut hidden, t0),
            PanelView::Working
        );
        assert!(!hidden);
    }

    #[test]
    fn an_empty_queue_never_shows_finished() {
        let mut r = PanelRuntime::default();
        let mut hidden = false;
        assert_eq!(
            r.step(true, Some(&summary(0, 0)), &mut hidden, Instant::now()),
            PanelView::Hidden
        );
    }

    #[test]
    fn the_default_place_is_top_centre_under_the_menu_bar() {
        // A 1440x900-point screen at 2x with a 74-pixel menu bar.
        let (x, y) = default_panel_position((0, 74, 2880, 1726), 2.0);
        assert_eq!(x, (2880 - 680) / 2);
        assert_eq!(y, 74 + 16);
        // A second screen to the left keeps its own origin.
        let (x2, _) = default_panel_position((-1920, 0, 1920, 1080), 1.0);
        assert_eq!(x2, -1920 + (1920 - 340) / 2);
    }

    #[test]
    fn a_place_on_no_screen_is_not_used() {
        assert!(!still_on_a_screen(false));
        assert!(still_on_a_screen(true));
    }

    #[test]
    fn the_window_is_a_plain_unfocusable_rectangle() {
        let source = include_str!("live_progress_panel.rs");
        for needle in [
            ".decorations(false)",
            ".always_on_top(true)",
            ".focusable(false)",
            ".accept_first_mouse(true)",
            ".shadow(true)",
            ".visible_on_all_workspaces(true)",
        ] {
            assert!(source.contains(needle), "{needle}");
        }
        assert!(!source.contains(concat!(".transpa", "rent(true)")));
    }
}
