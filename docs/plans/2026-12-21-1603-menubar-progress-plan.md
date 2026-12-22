# Plan: #1603 phase 1, live progress outside the window on the Mac (D-124)
Planner: Opus, High effort, read-only. Builders: Sonnet (judgement) or Haiku (mechanical), Medium. Review: Opus plus Codex.
Scope (D-124): step A, a figure beside MeedyaDL's menu-bar icon; step B, a small separate Tauri window. Both OFF by default, Mac only. Out of scope: native Swift, Live Activities, the dock icon, the iPhone.

## 0. Found while reading. Check this first: it blocks step A
- `tauri.conf.json` has `app.trayIcon` (`icons/icon.png`, template). Tauri 2.13 (`app.rs`, "initialize default tray icon") builds that icon itself, with the id
  `main` and NO menu. `setup_system_tray()` in `lib.rs` then builds a SECOND icon with `TrayIconBuilder::new()`. That one has a menu but no `.icon(..)`.
  `TrayState.id` points at the second one, so the tooltip and the "Downloads:" line (#1291) are set on an icon with no picture. On a Mac that icon may be invisible.
  This comes from reading the source only; nobody has seen it on a machine. If it is true, a figure set on `TrayState.id` would appear as a separate bare item.
- Fix (Sonnet, every platform): in `setup_system_tray`, use `app.tray_by_id("main")` when it exists: `set_menu`, the instance `on_menu_event` and
  `on_tray_icon_event`, and store id `main` in `TrayState`. Build a new icon, giving it `default_window_icon()`, only when there is none.
  Real-machine check on all three systems: exactly ONE MeedyaDL icon, and its menu shows the live "Downloads:" line.

## 1. Exact behaviour
**Step A, menu-bar figure** (macOS only; `TrayIcon::set_title`. Windows has no tray title; on Linux it would need extra work).
- Off (default): no text, as today.
- "Percentage": `42%` = the whole queue's progress, worked out exactly as the lower bar of the in-app progress strip (`GlobalProgressBar.tsx`):
  finished, failed and cancelled items count as 1; an item in its tidying-up stage counts its stage weight (0.5 if none); others count 0. Rounded to a whole number.
- "Percentage and items left": `42% · 3 left`, where "left" = items downloading + tidying up + waiting.
- Paused with nothing running: `Paused`. Nothing to do, or the queue finished: no text (finishing is already announced by notifications, #1431).
- One English word ("left", "Paused") goes through the language files like any other text. Digits never animate.
- Throttling: the text is rebuilt at most once a second and set only when it differs from the last value. When the queue is idle no timer runs at all (see §3).
**Step B, the progress panel** (a separate window with label `progress-panel`; macOS only)
- Content (about 340 × 72 points): the service icon, the current item's caption (the same wording as the in-app strip, cut short with "…", the full text as a tooltip),
  the item's percentage, a thin bar showing the whole queue, and "3 of 7". Three icon buttons: Pause/Resume, Show MeedyaDL, Hide.
  No Abort (see Q2). No toasts, no notifications and no sound: it is never a second notification channel.
- Appears when the queue starts working, if the setting is on. After the queue finishes it shows "Finished" for 5 s, then hides.
  "Hide" hides it until the next time the queue starts. A tray menu item "Show Progress Panel" (Mac only; enabled only while it is hidden and work is running) brings it back.
- The window: `decorations(false)`, `resizable(false)`, `always_on_top(true)` (D-124), `visible_on_all_workspaces(true)`, `skip_taskbar(true)`,
  `focusable(false)`, `focused(false)`, `accept_first_mouse(true)` (one click works without bringing MeedyaDL to the front), `shadow(true)`, opaque (see Q3).
  It is created the first time it is needed, then hidden and shown. It is closed when the setting is switched off or the main window closes.
- Position: top centre of the main screen (in macOS terms, the screen that has the menu bar in display settings), 8 points below its menu bar
  (`Monitor::work_area`), so it sits under the notch. It can be dragged (`data-tauri-drag-region`), and the place is kept for the rest of the session.
  If that place is on no connected screen any more (`monitor_from_point` is None), it goes back to the default.
- Accessibility: the root is `role="region"` with the label "Download progress". The progress bar has `aria-valuenow` and the value text "42 percent, 3 items left".
  There is NO live region: the main window already announces changes, and a chattering always-on-top window would be worse.
  With Reduce Motion on, the bar does not slide and the "unknown" bar does not animate. The high-contrast, colour-blind, theme and language settings apply.
  Buttons are at least 24 × 24 px. Every action is also in the main window and the tray, because the panel cannot take keyboard focus.
- **Disagreeing openly:** the issue says the display must "never cover other apps' controls", but an always-on-top window under the notch covers the top of whatever
  app is in front (browser tabs, toolbars). How the plan limits that: it is small, can be dragged, hides itself when the queue is idle, has a Hide button,
  and (to be checked) does not show over full-screen apps. The decision itself is not re-asked (D-124).

## 2. Settings (schema v18 → v19; take the next free number if another branch has already used 19)
- `menu_bar_progress: MenuBarProgress`, a closed list `off | percent | percent_and_count`, default `off`, using `#[serde(default)]` and the `snake_case` serde form.
  The label reads "Download progress in the menu bar"; the choices read "Off", "Percentage (42%)", "Percentage and items left (42% · 3 left)".
- `progress_panel: bool`, default `false`. It reads "Show a small progress panel while downloading". Its help text: "A small panel at the top of the screen shows
  what is downloading and how far it has got. It stays above other windows and hides itself when the downloads finish. Drag it to move it."
- Both go in a new section, "Progress Outside the Window", in Settings > General, drawn only on macOS (`usePlatform`), using the shared `Select` and `Toggle`.
  On Windows and Linux the fields still load and save (so a settings file can move between computers), but nothing is drawn and the backend ignores them.
- Migration (`config_service::migrate_settings`): a `v18 -> v19` step that only raises the number. serde fills in the defaults. Raise `CURRENT_SETTINGS_VERSION`.
- Import: both are a closed list or a switch, so they need no clean-up and `every_text_setting_is_handled_on_import` passes unchanged (a step for builders: run it).
  They are not machine-only settings: importing a Mac's choice on Linux does nothing.
- TypeScript: `src/types/index.ts` (the type plus `MenuBarProgress`) and any frontend copy of the defaults.

## 3. How it works
- `services/live_progress.rs` (new): a pure `summarise(&[QueueItemStatus], paused) -> LiveSummary` (percent, left, done/total, active caption,
  item percent ported from `computeItemProgress`, platform, has_work, paused) and a pure `menu_bar_text(&LiveSummary, MenuBarProgress) -> Option<String>`.
- A wake-up signal: a static `tokio::sync::Notify` and `pub fn kick()`. It takes no lock and never waits, so it is safe to call while the queue lock is held.
  Call it from `update_tray_status` (every queue save), `DownloadQueue::update_item_progress`, `set_processing_progress`, `pause_queue`/`resume_queue`
  and the settings save paths.
- One worker task, started in `setup` after the tray: wait for a kick, then read the settings cache (`peek`).
  If off, or not on macOS: clear the title once and wait again. Otherwise lock the queue briefly and `get_status()` + `is_paused()`, release, summarise,
  `set_title` if the text changed, show or hide the panel and `emit_to("progress-panel", "live-progress", summary)` if the summary changed, then sleep 1 s.
  Kicks that arrive during the sleep are merged into one run (Notify keeps a single permit). The 5 s "Finished" hold uses a timed wait in the same loop.
- The panel page: a second Vite entry, `progress-panel.html` plus `src/progress-panel/main.tsx` and `ProgressPanel.tsx`. It sets up i18n, the theme and the
  accessibility classes (reading the settings once with `get_settings`, and again on a `live-progress-reload` event sent after Settings saves).
  It shows only what the backend sends, so there is no second copy of the progress formula.
- New commands (`commands/live_progress.rs`): `show_main_window`, `hide_progress_panel` and `get_live_progress` (the first paint). Register them in `generate_handler!`.
  Existing commands: `pause_queue` and `resume_queue`.
- `capabilities/progress-panel.json`: windows `["progress-panel"]`, `core:event:default`, `core:window:allow-start-dragging`. Nothing else, and `default.json` is NOT widened.
  Limit: Tauri lets any window call the app's own commands unless an app manifest is used. The panel loads only our own page, so this is accepted; say so in its description.
- **Must fix in the same change:** `on_window_event` in `lib.rs` treats ANY window's `Destroyed` as "app quitting" (it sends the shutdown signal and runs the exit backup).
  Check `window.label() == "main"` (pure helper `is_main_window`). When the main window is destroyed, also close the panel, or the app stays alive with shutdown already sent.
  `notification_service::probe_attention` reads only `main`, which is correct: the panel never counts as "the person is looking".

## 4. Tests (B2)
- Rust: `summarise` and `menu_bar_text` over a shared case file, `tests/fixtures/live-progress-cases.json`. Cases: idle, one item, mixed finished, tidying up with and
  without a weight, paused, "1 left" versus "3 left", 0 % and 100 %. Also the placement helpers (`default_panel_position`, `still_on_a_screen`), `is_main_window`,
  a source check that the `Destroyed` handler checks the label, `kick()` with the queue lock held (does not block), and v18→v19 migration (defaults off/false, unknown value refused).
- TS: move the queue fraction out of `GlobalProgressBar.tsx` into `progress-percent.ts::computeQueueProgress` and test it against the SAME case file.
  That stops the in-app strip and the menu bar from drifting apart. `ProgressPanel.test.tsx`: caption, values, no `aria-live`, Pause calls `pause_queue`,
  Hide calls `hide_progress_panel`, Reduce Motion. `GeneralTab.test.tsx`: the section appears only on macOS, defaults off, wording.
- Checks: `cargo fmt`, `clippy -D warnings`, `cargo test`, `npm run test`, `type-check`, `format:check`, and the audit checks
  `check_polish`, `check_i18n`, `check_ipc_commands`, `check_help_topics`.

## 5. Files
`src-tauri/src/lib.rs`, `services/live_progress.rs` (new), `services/mod.rs`, `commands/live_progress.rs` (new), `commands/mod.rs`, `download_queue/{mod,persistence}.rs`,
`commands/gamdl.rs` (kick), `commands/settings.rs` (kick), `models/settings.rs`, `services/config_service.rs`, `capabilities/progress-panel.json` (new), `vite.config.ts`,
`progress-panel.html` (new), `src/progress-panel/*` (new), `src/lib/progress-percent.ts`, `GlobalProgressBar.tsx`, `src/types/index.ts`,
`GeneralTab.tsx` (or a new `ProgressOutsideSection.tsx`), `public/locales/en/translation.json`, `tests/fixtures/live-progress-cases.json`,
`help/settings.md` (end-user wording only; nothing about how it is built), `.claude/CLAUDE.md` (one bullet), `.github/HANDOFF.md`, and comments on #1603.

## 6. Build steps (in order; one commit each, pushed to the working branch, each message saying whether it has been reviewed)
1. Sonnet: the tray fix (§0) and the `is_main_window` guard, with their tests.
2. Sonnet: `live_progress.rs` (pure parts), the case file, and the TS `computeQueueProgress` refactor with its tests.
3. Haiku: the settings fields, enum, migration, TS types and migration test.
4. Sonnet: `kick()` calls, the worker and `set_title` (step A), the Settings section, i18n and help. Then the Opus + Codex review round. **Step A can ship here.**
5. Sonnet: the panel (window builder, commands, capability, Vite entry, React page, tray "Show Progress Panel"), with its tests. Then review round 2.
6. Haiku: documentation sweep, handoff, issue comment with commit IDs, progress table.
Retry limit: 2 attempts per step, then stop and report.

## 7. Real-machine checks (NOT RUN until done on real hardware)
Mac with a notch and Mac without one; two screens; a screen unplugged while the panel is showing. Check: one tray icon; the figure does not make the icon jump
(if it does, pad with figure spaces); the panel never takes keyboard focus from the app in front, including when it first appears; one click on Pause works;
it does not appear over full-screen apps or videos; it appears on every desktop; VoiceOver reads it; Reduce Motion; Activity Monitor shows no extra CPU while idle and
under 1 % while downloading; closing the main window quits cleanly with the panel open. Windows and Linux: nothing changes except the single tray icon (§0).

## 8. Questions for the owner (each stands alone)
**Q1. What does the percentage count?** The in-app progress strip counts every item still listed in the queue, including ones finished earlier that have not been cleared.
So adding one new album to a queue holding 9 finished ones starts at "90%". (a) Do the same in the menu bar and panel, so every place shows the same number;
change all of them together later if wanted. (b) Count only the current run, so the menu bar differs from the in-app strip. **Recommend (a)**, and open a separate issue to
look at "current run only" for all three places at once.
**Q2. Should the panel have an Abort button?** Abort stops and cancels every download in the queue. In the main window it asks first. In a tiny always-on-top panel,
one slip of the mouse could do it. (a) No Abort in the panel: Pause stops new work at once, and Abort stays in the main window and tray. (b) An Abort button that
opens the main window's usual "Are you sure?" question. **Recommend (a).**
**Q3. Square or rounded panel?** Rounded corners with see-through edges need a Tauri setting that uses Apple's unpublished window features ("private API").
It works for apps shipped outside the Mac App Store, but would block a future App Store version. (a) Use the plain setting: a neat rectangle with a shadow.
(b) Turn on the private feature for a rounded pill. **Recommend (a)**: the native Swift version (D-124) will do the real pill later.
**Q4. Linux too?** On some Linux desktops a short figure can sit beside the tray icon. It does not work on stock GNOME, and D-124 and #1603 say Windows and Linux stay as they are.
(a) Mac only, as decided. (b) Also offer the menu-bar figure on Linux, labelled "may not show on every desktop". **Recommend (a).**
