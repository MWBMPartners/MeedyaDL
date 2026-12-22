// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Live progress outside the window: IPC commands (#1603).
//
// @see services::live_progress -- the sums, the worker and the figure
// @see src/lib/liveProgressWords.ts -- sends the two words on a language change

use crate::services::live_progress;

/// Hands over the two words used in the menu-bar figure ("left" and
/// "Paused") in the language the person chose, so the figure reads in
/// their language. Empty or long values are ignored.
///
/// IPC name: `set_live_progress_words`
/// Frontend wrapper: `setLiveProgressWords()` in `tauri-commands.ts`
#[tauri::command]
pub fn set_live_progress_words(left: String, paused: String) {
    live_progress::set_words(&left, &paused);
}

/// Hides the progress panel until the queue next starts (#1603 step B).
///
/// IPC name: `hide_progress_panel`
/// Frontend wrapper: `hideProgressPanel()` in `tauri-commands.ts`
#[tauri::command]
pub fn hide_progress_panel(app: tauri::AppHandle) {
    crate::services::live_progress_panel::hide_by_user(&app);
}

/// Brings the main window to the front (the panel's "Show MeedyaDL").
///
/// IPC name: `show_main_window`
/// Frontend wrapper: `showMainWindow()` in `tauri-commands.ts`
#[tauri::command]
pub fn show_main_window(app: tauri::AppHandle) {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// The last thing the panel was sent, for its first paint.
///
/// IPC name: `get_live_progress`
/// Frontend wrapper: `getLiveProgress()` in `tauri-commands.ts`
#[tauri::command]
pub fn get_live_progress() -> Option<serde_json::Value> {
    crate::services::live_progress_panel::last_payload()
}
