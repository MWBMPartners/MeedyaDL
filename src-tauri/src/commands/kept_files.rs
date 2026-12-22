// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// The list of files MeedyaDL kept after replacing them (#1448).
//
// @see services::held_files -- where the old copies are kept and the records

use crate::services::held_files::{self, KeptFile};

/// The files MeedyaDL kept after replacing them, newest first.
///
/// IPC name: `list_kept_files`
/// Frontend wrapper: `listKeptFiles()` in `tauri-commands.ts`
#[tauri::command]
pub fn list_kept_files(app: tauri::AppHandle) -> Result<Vec<KeptFile>, String> {
    held_files::list(&app)
}

/// Puts a kept file back where it was; returns where it went.
///
/// IPC name: `put_back_kept_file`
/// Frontend wrapper: `putBackKeptFile()` in `tauri-commands.ts`
#[tauri::command]
pub fn put_back_kept_file(app: tauri::AppHandle, id: String) -> Result<String, String> {
    held_files::put_back(&app, &id)
}

/// Deletes a kept file now.
///
/// IPC name: `delete_kept_file_now`
/// Frontend wrapper: `deleteKeptFileNow()` in `tauri-commands.ts`
#[tauri::command]
pub fn delete_kept_file_now(app: tauri::AppHandle, id: String) -> Result<(), String> {
    held_files::delete_now(&app, &id)
}
