// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Check results for files that have no download record beside them (#1508).
//
// A failed or incomplete check is normally written into the album's
// `manifest.meedyadl`. A file with no manifest in its folder or the two above
// it is remembered here instead, in `check-records.json` in the app's data
// folder. Only problems are stored; a later full pass removes the entry.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::models::manifest::ManifestCheck;

/// The file's name inside the app's data folder.
pub(crate) const FILE_NAME: &str = "check-records.json";

/// One file's record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AppCheckRecord {
    /// The file's full path.
    pub path: PathBuf,
    /// What is known about it.
    pub check: ManifestCheck,
}

/// The records saved in `data_dir`; none when nothing was ever saved.
///
/// # Errors
///
/// The file is there but cannot be read. It is then left exactly as it is:
/// it may hold the only record of a damaged file.
pub(crate) fn load(data_dir: &Path) -> Result<Vec<AppCheckRecord>, String> {
    let text = match std::fs::read_to_string(data_dir.join(FILE_NAME)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("Could not read the saved check results: {e}")),
    };
    serde_json::from_str(&text).map_err(|e| format!("Could not read the saved check results: {e}"))
}

/// Saves all the records.
///
/// # Errors
///
/// The folder or file cannot be written.
pub(crate) fn save(data_dir: &Path, records: &[AppCheckRecord]) -> Result<(), String> {
    std::fs::create_dir_all(data_dir)
        .map_err(|e| format!("Could not save the check results: {e}"))?;
    crate::utils::atomic_write::atomic_write_json(
        &data_dir.join(FILE_NAME),
        records,
        "check results",
    )
}
