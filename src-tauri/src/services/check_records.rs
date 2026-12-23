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

/// Points the records of moved files at their new places. A record already at
/// the new place is combined with the one that moved (`put_check`: a failure
/// of the same file stays). Fields this build does not know are kept. Safe to
/// repeat. The caller holds `lock_manifest_writes`.
///
/// # Errors
///
/// The file cannot be read or written; it is then left as it is.
pub(crate) fn relocate(data_dir: &Path, moves: &[(PathBuf, PathBuf)]) -> Result<(), String> {
    let fail = |e: String| format!("Could not update the saved check results: {e}");
    let path = data_dir.join(FILE_NAME);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(fail(e.to_string())),
    };
    let mut known: Vec<AppCheckRecord> =
        serde_json::from_slice(&bytes).map_err(|e| fail(e.to_string()))?;
    let mut values: Vec<serde_json::Value> =
        serde_json::from_slice(&bytes).map_err(|e| fail(e.to_string()))?;
    let mut any = false;
    for (from, to) in moves {
        let Some(at) = known.iter().position(|r| &r.path == from) else {
            continue;
        };
        let mut record = known.remove(at);
        let mut value = values.remove(at);
        record.path.clone_from(to);
        if let Some(name) = to.file_name() {
            record.check.file = name.to_string_lossy().into_owned();
        }
        value["path"] = serde_json::to_value(to).map_err(|e| fail(e.to_string()))?;
        value["check"]["file"] = record.check.file.clone().into();
        if let Some(old) = known.iter().position(|r| &r.path == to) {
            let mut one = vec![known[old].check.clone()];
            crate::models::manifest::put_check(&mut one, record.check.clone());
            if one[0] != record.check {
                value = values[old].clone();
                record = known[old].clone();
            }
            known.remove(old);
            values.remove(old);
        }
        known.push(record);
        values.push(value);
        any = true;
    }
    if !any {
        return Ok(());
    }
    crate::utils::atomic_write::atomic_write_json(&path, &values, "check results")
}
