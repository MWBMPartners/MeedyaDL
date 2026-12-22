// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

//! Live progress outside the window (#1603, D-124, D-145).
//!
//! Step A: on a Mac, a short figure beside MeedyaDL's menu-bar icon showing
//! how far the whole queue has got. The sums here are pure so they can be
//! tested against the same case file as the in-app progress strip
//! (`tests/fixtures/live-progress-cases.json`, read by
//! `src/lib/progress-percent.test.ts` too), so the two never drift apart.
//!
//! The worker is woken by [`kick`], which takes no lock and never waits, so
//! it is safe to call while the queue lock is held. It rebuilds the text at
//! most once a second and sets it only when it changed. While the feature is
//! off (or off a Mac) nothing runs but one wait for the next kick.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, RwLock};

use tauri::Manager;
use tokio::sync::Notify;

use crate::services::live_progress_panel as panel;

use crate::models::download::{DownloadState, QueueItemStatus};
use crate::models::settings::MenuBarProgress;

/// What the whole queue looks like, in numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSummary {
    /// The whole queue's progress, 0 to 100, worked out exactly like the
    /// lower bar of the in-app strip.
    pub percent: u32,
    /// Items downloading, being tidied up, or waiting.
    pub left: usize,
    /// Items finished, failed, cancelled or being tidied up (the "3 of 7").
    pub completed: usize,
    /// Items still listed in the queue.
    pub total: usize,
    /// Whether any item is downloading or being tidied up.
    pub running: bool,
    /// Whether the person paused the queue.
    pub paused: bool,
}

/// The words that appear in the figure. They come from the language files
/// (the page sends them whenever the language changes); until then, English.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Words {
    pub left: String,
    pub paused: String,
}

impl Default for Words {
    fn default() -> Self {
        Self {
            left: "left".to_string(),
            paused: "Paused".to_string(),
        }
    }
}

static WORDS: LazyLock<RwLock<Words>> = LazyLock::new(|| RwLock::new(Words::default()));
pub(crate) static WAKE: LazyLock<Notify> = LazyLock::new(Notify::new);

/// Replaces the two words used in the figure. Empty or very long values are
/// ignored so the menu bar can never be filled with something odd.
pub fn set_words(left: &str, paused: &str) {
    let ok = |s: &str| !s.trim().is_empty() && s.chars().count() <= 24 && !s.contains('\n');
    if !ok(left) || !ok(paused) {
        return;
    }
    if let Ok(mut w) = WORDS.write() {
        *w = Words {
            left: left.trim().to_string(),
            paused: paused.trim().to_string(),
        };
    }
    kick();
}

/// Wakes the worker. Takes no lock and never waits, so it can be called
/// from anywhere, including while the queue lock is held.
pub fn kick() {
    WAKE.notify_one();
}

/// True while at least one of the two features (menu-bar figure, progress
/// panel) is switched on. Starts true so the first look happens; the worker
/// keeps it right after every look.
static ACTIVE: AtomicBool = AtomicBool::new(true);

/// A wake for a change in the QUEUE (an item moved, progress ticked, paused).
/// Does nothing while both features are off, so a busy queue does not wake the
/// worker for nothing. A change of settings uses [`kick`], which always wakes.
pub fn kick_for_queue() {
    if wakes_for_queue(ACTIVE.load(Ordering::Relaxed)) {
        kick();
    }
}

const fn wakes_for_queue(active: bool) -> bool {
    active
}

/// Sums up the queue. Same rule as the lower bar of `GlobalProgressBar.tsx`:
/// finished, failed and cancelled items count as 1; an item being tidied up
/// counts its stage weight (0.5 if it has none); others count 0.
#[must_use]
pub fn summarise(items: &[QueueItemStatus], paused: bool) -> LiveSummary {
    let total = items.len();
    let mut done = 0.0_f64;
    let mut left = 0;
    let mut completed = 0;
    let mut running = false;
    for item in items {
        match item.state {
            DownloadState::Complete | DownloadState::Error | DownloadState::Cancelled => {
                done += 1.0;
                completed += 1;
            }
            DownloadState::Processing => {
                let p = f64::from(item.processing_progress.unwrap_or(0.5));
                done += p.clamp(0.0, 1.0);
                left += 1;
                completed += 1;
                running = true;
            }
            DownloadState::Downloading => {
                left += 1;
                running = true;
            }
            DownloadState::Queued => left += 1,
        }
    }
    let percent = if total > 0 {
        ((done / total as f64) * 100.0).round() as u32
    } else {
        0
    };
    LiveSummary {
        percent,
        left,
        completed,
        total,
        running,
        paused,
    }
}

/// The text beside the icon, or `None` for no text.
#[must_use]
pub fn menu_bar_text(
    summary: &LiveSummary,
    mode: MenuBarProgress,
    words: &Words,
) -> Option<String> {
    if mode == MenuBarProgress::Off || summary.left == 0 {
        return None;
    }
    if summary.paused && !summary.running {
        return Some(words.paused.clone());
    }
    Some(match mode {
        MenuBarProgress::Percent => format!("{}%", summary.percent),
        MenuBarProgress::PercentAndCount => {
            format!("{}% · {} {}", summary.percent, summary.left, words.left)
        }
        MenuBarProgress::Off => return None,
    })
}

/// True where the figure exists at all: a Mac. Windows has no tray title and
/// Linux would need extra work (D-145).
#[must_use]
pub const fn supported_here() -> bool {
    cfg!(target_os = "macos")
}

/// Starts the worker. Call once from `setup`, after the tray exists.
pub fn start(app: &tauri::AppHandle) {
    if !supported_here() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut last_text: Option<String> = None;
        let mut panel = panel::PanelRuntime::default();
        loop {
            // Normally wait for a kick; while the panel's "Finished" is on
            // show, also wake when its five seconds are up.
            match panel.wake_after(std::time::Instant::now()) {
                Some(wait) => {
                    let _ = tokio::time::timeout(wait, WAKE.notified()).await;
                }
                None => WAKE.notified().await,
            }
            if app
                .try_state::<crate::services::download_queue::ShutdownSignal>()
                .is_some_and(|s| s.is_triggered())
            {
                break;
            }
            let snapshot = take_snapshot(&app).await;
            ACTIVE.store(
                snapshot.as_ref().is_none_or(|s| {
                    s.settings.menu_bar_progress != MenuBarProgress::Off
                        || s.settings.progress_panel
                }),
                Ordering::Relaxed,
            );
            let text = snapshot.as_ref().and_then(|s| {
                menu_bar_text(&s.summary, s.settings.menu_bar_progress, &current_words())
            });
            if text != last_text {
                apply_title(&app, text.as_deref());
                last_text = text;
            }
            let enabled = snapshot.as_ref().is_some_and(|s| s.settings.progress_panel);
            let summary = snapshot.as_ref().map(|s| s.summary.clone());
            panel::drive(
                &app,
                &mut panel,
                enabled,
                summary.as_ref(),
                snapshot.as_ref().and_then(|s| s.active.as_ref()),
            )
            .await;
            // At most one rebuild a second; kicks during the sleep merge
            // into the single waiting permit.
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    });
}

/// What the worker reads each time it wakes.
struct Snapshot {
    settings: crate::models::settings::AppSettings,
    summary: LiveSummary,
    active: Option<QueueItemStatus>,
}

fn current_words() -> Words {
    WORDS.read().map(|w| w.clone()).unwrap_or_default()
}

/// Reads the saved settings and, only if one of the two features is on, the
/// queue. `None` when the settings are not loaded yet.
async fn take_snapshot(app: &tauri::AppHandle) -> Option<Snapshot> {
    let settings = app
        .try_state::<crate::services::settings_cache::SettingsCache>()
        .and_then(|c| c.peek())?;
    let wanted = settings.menu_bar_progress != MenuBarProgress::Off || settings.progress_panel;
    let queue = app.try_state::<crate::services::download_queue::QueueHandle>()?;
    let (items, paused) = if wanted {
        let q = queue.lock().await;
        (q.get_status(), q.is_paused())
    } else {
        (Vec::new(), false)
    };
    let summary = summarise(&items, paused);
    let active = items.into_iter().find(|i| {
        matches!(
            i.state,
            DownloadState::Downloading | DownloadState::Processing
        )
    });
    Some(Snapshot {
        settings,
        summary,
        active,
    })
}

/// Puts the text on the tray icon (`None` clears it).
fn apply_title(app: &tauri::AppHandle, text: Option<&str>) {
    let Some(state) = app.try_state::<crate::TrayState>() else {
        return;
    };
    if let Some(tray) = app.tray_by_id(&state.id) {
        let _ = tray.set_title(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Case {
        name: String,
        paused: bool,
        items: Vec<CaseItem>,
        percent: u32,
        left: usize,
        completed: usize,
        total: usize,
        text_percent: Option<String>,
        text_both: Option<String>,
    }
    #[derive(Deserialize)]
    struct CaseItem {
        state: DownloadState,
        processing_progress: Option<f32>,
    }
    #[derive(Deserialize)]
    struct CaseFile {
        cases: Vec<Case>,
    }

    fn item(c: &CaseItem) -> QueueItemStatus {
        let mut v = serde_json::json!({
            "id": "x", "urls": [], "state": "queued", "progress": 0.0,
            "fallback_occurred": false, "created_at": "2026-01-01T00:00:00Z"
        });
        v["state"] = serde_json::to_value(&c.state).unwrap();
        v["processing_progress"] = serde_json::to_value(c.processing_progress).unwrap();
        serde_json::from_value(v).expect("a queue item")
    }

    #[test]
    fn the_shared_cases_hold() {
        let file: CaseFile = serde_json::from_str(include_str!(
            "../../../tests/fixtures/live-progress-cases.json"
        ))
        .unwrap();
        assert!(file.cases.len() >= 10);
        let words = Words::default();
        for case in &file.cases {
            let items: Vec<_> = case.items.iter().map(item).collect();
            let s = summarise(&items, case.paused);
            assert_eq!(s.percent, case.percent, "{}", case.name);
            assert_eq!(s.left, case.left, "{}", case.name);
            assert_eq!(s.completed, case.completed, "{}", case.name);
            assert_eq!(s.total, case.total, "{}", case.name);
            assert_eq!(
                menu_bar_text(&s, MenuBarProgress::Percent, &words),
                case.text_percent,
                "{}",
                case.name
            );
            assert_eq!(
                menu_bar_text(&s, MenuBarProgress::PercentAndCount, &words),
                case.text_both,
                "{}",
                case.name
            );
            assert_eq!(
                menu_bar_text(&s, MenuBarProgress::Off, &words),
                None,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn set_words_refuses_empty_or_long_words() {
        set_words("", "Paused");
        set_words("left", &"x".repeat(40));
        assert_eq!(*WORDS.read().unwrap(), Words::default());
    }

    #[test]
    fn queue_wakes_are_skipped_while_both_features_are_off() {
        assert!(wakes_for_queue(true));
        assert!(!wakes_for_queue(false));
    }

    #[test]
    fn kick_never_waits() {
        // Called while holding a lock the worker would also need.
        let m = std::sync::Mutex::new(());
        let _g = m.lock().unwrap();
        kick();
        kick();
    }

    #[test]
    fn only_a_mac_shows_the_figure() {
        assert_eq!(supported_here(), cfg!(target_os = "macos"));
    }
}
