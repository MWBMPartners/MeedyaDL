// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Keeping a song that could not be repaired (#1448 S4f, D-146).
// =============================================================
//
// A song that failed its check and could not be put right is NOT published
// and NOT thrown away. It is moved into the holding folder, where it stays
// hidden, and is looked at again at the next three starts (a later check or
// repair may now pass). If it passes it is handed on to be published under
// its intended name. After 30 days it goes to the Trash.
//
// This file holds only the list and its rules; the caller supplies the check,
// the publishing and the Trash, so each can be tested alone. NOT called by the
// live path yet (the download route is not staged, see D-155).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::utils::atomic_write::atomic_write_json;

/// How many later starts a kept song is looked at again.
pub const RETRIES: u32 = 3;
/// How long it is kept, in days, before it goes to the Trash.
pub const KEEP_DAYS: i64 = 30;
const FILE: &str = "failed-songs.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedSong {
    /// Where it is now, inside the holding folder.
    pub held: PathBuf,
    /// The library name it would get if it passes.
    pub intended: PathBuf,
    pub runs_left: u32,
    /// Seconds since 1 January 1970.
    pub kept_at: i64,
}

fn read_list(dir: &Path) -> Result<Vec<FailedSong>, String> {
    match std::fs::read_to_string(dir.join(FILE)) {
        Ok(t) => serde_json::from_str(&t)
            .map_err(|e| format!("The kept-songs list could not be read: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("The kept-songs list could not be read: {e}")),
    }
}

fn write_list(dir: &Path, list: &[FailedSong]) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not make the data folder: {e}"))?;
    atomic_write_json(&dir.join(FILE), &list, "kept-songs list")
}

/// Moves `file` into `hold_dir` and records it. A name taken in the holding
/// folder gets a number; nothing there is overwritten.
///
/// # Errors
///
/// A plain message when the file cannot be moved or the list written; the
/// file is then still where it was.
pub fn keep(
    data_dir: &Path,
    hold_dir: &Path,
    file: &Path,
    intended: &Path,
    now: i64,
) -> Result<PathBuf, String> {
    let mut list = read_list(data_dir)?;
    std::fs::create_dir_all(hold_dir)
        .map_err(|e| format!("Could not make the holding folder: {e}"))?;
    let name = file
        .file_name()
        .map_or_else(|| "song".into(), |n| n.to_string_lossy().into_owned());
    let mut target = hold_dir.join(&name);
    let mut n = 1;
    while target.exists() {
        n += 1;
        target = hold_dir.join(format!("{n}-{name}"));
    }
    // The list is written FIRST, so a stop part-way never leaves a song in
    // the holding folder that nothing lists. (A listed song that is not there
    // yet is taken off the list at the next start, with a line.)
    let before = list.clone();
    list.push(FailedSong {
        held: target.clone(),
        intended: intended.to_path_buf(),
        runs_left: RETRIES,
        kept_at: now,
    });
    write_list(data_dir, &list)?;
    if let Err(e) = move_file(file, &target) {
        let _ = write_list(data_dir, &before);
        return Err(e);
    }
    Ok(target)
}

/// Moves `file` to `target`: a rename on one drive; across drives a copy that
/// is written under a temporary name, read back and compared, synced and only
/// then renamed into place, after which the original is removed. The original
/// is never removed unless the copy is complete.
fn move_file(file: &Path, target: &Path) -> Result<(), String> {
    if std::fs::rename(file, target).is_ok() {
        return Ok(());
    }
    let temp = target.with_file_name(format!(
        ".{}.copying",
        target
            .file_name()
            .map_or_else(|| "song".into(), |n| n.to_string_lossy().into_owned())
    ));
    let copied = (|| -> std::io::Result<()> {
        std::fs::copy(file, &temp)?;
        std::fs::File::open(&temp)?.sync_all()?;
        if std::fs::read(file)? != std::fs::read(&temp)? {
            return Err(std::io::Error::other("the copy did not match"));
        }
        std::fs::rename(&temp, target)
    })();
    if let Err(e) = copied {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("Could not keep the song: {e}"));
    }
    if let Err(e) = std::fs::remove_file(file) {
        // The original is still there, so take the finished copy away again:
        // `keep` removes the list entry on an error, and a copy nothing lists
        // would stay in the holding folder for good (#1626 item 8).
        let _ = std::fs::remove_file(target);
        return Err(format!("Could not remove the working copy: {e}"));
    }
    Ok(())
}

/// What one start did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct StartReport {
    /// Songs that now pass and were handed on.
    pub published: Vec<PathBuf>,
    /// Songs sent to the Trash because their time ran out.
    pub trashed: Vec<PathBuf>,
    /// Plain lines for the activity log.
    pub lines: Vec<String>,
}

/// Looks at every kept song once. `passes` re-checks a file; `publish` moves a
/// passing one to its intended name; `to_trash` puts an expired one in the
/// Trash. A song is dropped from the list only after its follow-up step
/// worked, so a failure leaves it for the next start.
///
/// # Errors
///
/// A plain message when the list cannot be read or written.
pub fn at_start(
    data_dir: &Path,
    now: i64,
    passes: impl Fn(&Path) -> bool,
    publish: impl Fn(&FailedSong) -> Result<(), String>,
    to_trash: impl Fn(&Path) -> std::io::Result<()>,
) -> Result<StartReport, String> {
    let mut report = StartReport::default();
    let mut keep_list = Vec::new();
    for mut song in read_list(data_dir)? {
        if !song.held.is_file() {
            report.lines.push(format!(
                "A kept song is no longer there and was taken off the list: {}",
                song.held.display()
            ));
            continue;
        }
        // Only the next three starts look again (D-146); after that the song
        // just waits for its days to run out.
        if song.runs_left > 0 {
            if passes(&song.held) {
                match publish(&song) {
                    Ok(()) => {
                        report.published.push(song.intended.clone());
                        continue;
                    }
                    Err(e) => report.lines.push(format!(
                        "A kept song now passes but could not be moved in yet: {e}"
                    )),
                }
            }
            song.runs_left -= 1;
        }
        if now - song.kept_at >= KEEP_DAYS * 86_400 {
            match to_trash(&song.held) {
                Ok(()) => {
                    report.trashed.push(song.held.clone());
                    continue;
                }
                Err(e) => report.lines.push(format!(
                    "A song kept for {KEEP_DAYS} days could not be moved to the Trash: {e}"
                )),
            }
        }
        keep_list.push(song);
    }
    write_list(data_dir, &keep_list)?;
    Ok(report)
}

/// Whether a kept song still gets looked at again at start-up.
#[must_use]
pub fn is_retried(song: &FailedSong) -> bool {
    song.runs_left > 0
}

#[cfg(test)]
mod tests;
