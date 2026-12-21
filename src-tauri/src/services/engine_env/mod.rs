// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! Each Python engine other than GAMDL in a Python environment of its own
//! (#1584, decision D-128, `docs/decisions/D-128-*`).
//!
//! GAMDL's packages are checked against a list (D-117). Before this, votify
//! (the Spotify engine) was installed into the same Python, with none of that
//! checking, so it could replace a package GAMDL's list pins. Now every other
//! engine lives in `{app data}/engines/<engine>/env-<stamp>/`, a standard
//! Python environment that cannot see GAMDL's packages, and GAMDL stays where
//! it was.
//!
//! * `installed.json` names the environment in use; it is switched last, in
//!   one atomic write, after the new environment has passed its checks.
//! * `install.rs` builds a new environment beside the old one.
//! * `lock.rs` holds the checked lists compiled into the app.
//! * `migrate.rs` moves an engine out of the shared Python for people who
//!   already have one there, and rebuilds an environment that was lost.

pub(crate) mod install;
pub(crate) mod lock;
pub(crate) mod migrate;
pub(crate) mod service;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::utils::platform;

/// The Spotify engine's id: the folder name under `engines/`.
pub(crate) const VOTIFY: &str = "votify";

/// The folder name for the engine whose pip package is `package`, or `None`
/// for GAMDL, which stays in MeedyaDL's own Python.
pub(crate) fn engine_for_package(package: &str) -> Option<String> {
    let id: String = package
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    (id != "gamdl" && !id.is_empty()).then_some(id)
}

/// Which Python an environment was made from, to notice when it was replaced.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Base {
    pub python_version: String,
    pub base_executable: String,
}

/// What is installed for one engine, and whether it was checked.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Record {
    pub version: String,
    pub checked: bool,
    pub lock_sha256: Option<String>,
    /// Folder name (`env-<stamp>`) of the environment in use.
    pub env: String,
    pub base: Base,
    pub at: String,
    /// The Python was replaced, so the environment is rebuilt at start-up.
    #[serde(default)]
    pub rebuild: bool,
}

/// Why there is no environment to run an engine from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EngineEnvError {
    NotInstalled,
    Broken(String),
}

impl std::fmt::Display for EngineEnvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotInstalled => f.write_str("This engine is not installed."),
            Self::Broken(why) => write!(f, "This engine's own Python could not be found: {why}"),
        }
    }
}

fn safe_part(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// `{data}/engines/<engine>`. `engine` comes from code, never from a person,
/// but is checked anyway: it is a folder name that gets deleted from.
pub(crate) fn engine_dir(data_dir: &Path, engine: &str) -> PathBuf {
    assert!(safe_part(engine), "unsafe engine id {engine:?}");
    data_dir.join("engines").join(engine)
}

fn record_path(data_dir: &Path, engine: &str) -> PathBuf {
    engine_dir(data_dir, engine).join("installed.json")
}

pub(crate) fn read_record(data_dir: &Path, engine: &str) -> Option<Record> {
    let text = std::fs::read_to_string(record_path(data_dir, engine)).ok()?;
    serde_json::from_str(&text).ok()
}

/// The one write that switches the engine to a new environment.
pub(crate) fn write_record(data_dir: &Path, engine: &str, record: &Record) -> Result<(), String> {
    crate::utils::atomic_write::atomic_write_json(
        &record_path(data_dir, engine),
        record,
        "engine record",
    )
    .map_err(|e| format!("Could not record the new environment: {e}"))
}

/// The Python of the environment `installed.json` names, if it is there.
pub(crate) fn python_for_dir(data_dir: &Path, engine: &str) -> Result<PathBuf, EngineEnvError> {
    let record = read_record(data_dir, engine).ok_or(EngineEnvError::NotInstalled)?;
    // The record is a file on disk: never follow a name that leaves the folder.
    if !record.env.starts_with("env-") || !safe_part(&record.env) {
        return Err(EngineEnvError::Broken("the record is damaged".into()));
    }
    let env = engine_dir(data_dir, engine).join(&record.env);
    let python = platform::resolve_managed_python_binary(&env);
    if python.exists() {
        Ok(python)
    } else {
        Err(EngineEnvError::Broken(format!(
            "{} is missing",
            python.display()
        )))
    }
}

pub(crate) fn python_for(app: &AppHandle, engine: &str) -> Result<PathBuf, EngineEnvError> {
    python_for_dir(&platform::get_app_data_dir(app), engine)
}

/// Deletes every `env-*` and `stage-*` folder of the engine that the record
/// does not name: what an install that stopped part-way, or an update that
/// has just finished, leaves. These folders are made by MeedyaDL and can be
/// rebuilt, and the record only ever names a finished one.
pub(crate) fn remove_leftovers(data_dir: &Path, engine: &str) {
    let keep = read_record(data_dir, engine).map(|r| r.env);
    // A record that is there but cannot be read (damaged, or on a drive that
    // answered badly) does not say which environment is in use: keep them all.
    if keep.is_none() && record_path(data_dir, engine).exists() {
        log::warn!("The record for {engine} could not be read, so no environment was removed");
        return;
    }
    let Ok(entries) = std::fs::read_dir(engine_dir(data_dir, engine)) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours = name.starts_with("env-") || name.starts_with("stage-");
        if ours && keep.as_deref() != Some(name.as_str()) && entry.path().is_dir() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Removes an engine and its environment. Nothing in the app asks for this
/// yet; it exists so an uninstall has one place to go.
pub(crate) fn remove_engine(data_dir: &Path, engine: &str) -> std::io::Result<()> {
    match std::fs::remove_dir_all(engine_dir(data_dir, engine)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// MeedyaDL's Python was replaced: an environment made from the old one may
/// no longer start, so each is marked to be rebuilt at the next start-up.
/// Nothing is deleted.
pub(crate) fn python_replaced(data_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(data_dir.join("engines")) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(engine) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !safe_part(&engine) {
            continue;
        }
        if let Some(mut record) = read_record(data_dir, &engine) {
            record.rebuild = true;
            if let Err(e) = write_record(data_dir, &engine, &record) {
                log::warn!("Could not mark {engine} for rebuilding: {e}");
            }
        }
    }
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
