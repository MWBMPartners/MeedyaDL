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
