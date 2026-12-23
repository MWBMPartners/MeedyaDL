// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Keeping a song that could not be repaired (#1448 S4f, D-146).
// =============================================================
//
// A song that failed its check and could not be put right is NOT published
// and NOT thrown away. It is moved, with its side files, into
// `<staging folder>/kept/<entry>/` (hidden, laid out as in the library), and
// listed in the app data folder. The next three starts check (and repair) it
// again; one that passes is moved in through the publisher, like any download.
// One that still fails is kept 30 days and then goes to the Trash.
//
// Keeping the person's file is always the fallback:
//   - nothing is overwritten, and nothing is deleted here (expiry is the
//     Trash; a drive with none keeps the file and says so);
//   - a drive that is away, a folder that cannot be read or a check that
//     could not run changes nothing and uses up no attempt;
//   - a list that cannot be read is never written over.
//
// The list is changed only under its own lock and written whole. Each entry is
// also locked while it is worked on.
//
// NOT CALLED by the live download path (the download route is not staged, see
// D-155). The check-and-repair step and the real Trash are supplied by the
// caller, which does not exist yet.

use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime};

use meedya_core::metadata::publish as pubs;
use serde::{Deserialize, Serialize};

use super::facts;
use super::journal::{
    fingerprint, identity_or_unknown, is_safe_relative, FileResult, RunJournal, RunLock, RunState,
    RUN_JOURNAL_VERSION,
};
use super::plan::{plan_publish, PlanInput, SavedVerdict};
use super::publish::{set_plan, Publisher, RunResult};
use crate::services::library_check::read::AlbumSearch;
use crate::utils::atomic_write::atomic_write_private_io;
use crate::utils::working_folders::write_markers;

/// How many later starts a kept song is checked again.
pub const RETRIES: u32 = 3;
/// How long it is kept, in days, before it goes to the Trash.
pub const KEEP_DAYS: i64 = 30;
/// The folder inside the staging folder that holds kept songs. Run folders
/// have eight-character names, so this is never one of them.
pub const KEPT_DIR_NAME: &str = "kept";

const LIST_FILE: &str = "failed-songs.json";
const LOCK_FILE: &str = "failed-songs.lock";
const LIST_VERSION: u32 = 1;

/// One file of a kept song.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptFile {
    /// Relative to the entry folder, and so also the name it would get
    /// relative to the library.
    pub rel: PathBuf,
    pub len: u64,
    /// Empty when the file could not be read.
    pub sha256: String,
}

/// One kept song and its side files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptSong {
    pub id: String,
    /// The entry's own folder.
    pub folder: PathBuf,
    pub library_root: PathBuf,
    /// Which of `files` is the song itself.
    pub media: PathBuf,
    pub files: Vec<KeptFile>,
    /// The link it was downloaded from.
    #[serde(default)]
    pub link: String,
    #[serde(default)]
    pub song_id: Option<String>,
    /// Starts that still check it again.
    pub runs_left: u32,
    /// Seconds since 1 January 1970.
    pub kept_at: i64,
    /// The song itself has gone into the library; only side files that could
    /// not follow it are left here.
    #[serde(default)]
    pub published: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct List {
    version: u32,
    songs: Vec<KeptSong>,
}

/// Holds the list's lock for as long as it lives.
struct ListLock(File);

impl Drop for ListLock {
    fn drop(&mut self) {
        // Closing the file releases it if this fails.
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

fn lock_list(data_dir: &Path) -> Result<ListLock, String> {
    let fail = |e: io::Error| format!("Could not lock the kept-songs list: {e}");
    std::fs::create_dir_all(data_dir).map_err(fail)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data_dir.join(LOCK_FILE))
        .map_err(fail)?;
    fs2::FileExt::lock_exclusive(&file).map_err(fail)?;
    Ok(ListLock(file))
}

fn read_list(data_dir: &Path) -> Result<Vec<KeptSong>, String> {
    let fail = |e: String| format!("The kept-songs list could not be read: {e}");
    let text = match std::fs::read_to_string(data_dir.join(LIST_FILE)) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(fail(e.to_string())),
    };
    let list: List = serde_json::from_str(&text).map_err(|e| fail(e.to_string()))?;
    if list.version != LIST_VERSION {
        return Err(fail("a different version of MeedyaDL wrote it".into()));
    }
    // Files are moved to the Trash by these names, so a name that could reach
    // outside an entry's own folder is not acted on.
    let sound = |s: &KeptSong| {
        s.folder.parent().and_then(Path::file_name) == Some(KEPT_DIR_NAME.as_ref())
            && s.files.iter().all(|f| is_safe_relative(&f.rel))
    };
    if !list.songs.iter().all(sound) {
        return Err(fail("it names something outside the kept folders".into()));
    }
    Ok(list.songs)
}

fn write_list(data_dir: &Path, songs: Vec<KeptSong>) -> Result<(), String> {
    let list = List {
        version: LIST_VERSION,
        songs,
    };
    let fail = |e: String| format!("Could not save the kept-songs list: {e}");
    let text = serde_json::to_vec_pretty(&list).map_err(|e| fail(e.to_string()))?;
    atomic_write_private_io(&data_dir.join(LIST_FILE), &text, "kept-songs list")
        .map_err(|e| fail(e.to_string()))
}

/// Changes the list under its lock: read, `change`, write.
fn change_list<T>(
    data_dir: &Path,
    change: impl FnOnce(&mut Vec<KeptSong>) -> T,
) -> Result<T, String> {
    let _lock = lock_list(data_dir)?;
    let mut songs = read_list(data_dir)?;
    let out = change(&mut songs);
    write_list(data_dir, songs)?;
    Ok(out)
}

/// Puts `song` in place of the entry with its id, or takes that entry out when
/// it has no files left.
fn store(data_dir: &Path, song: &KeptSong) -> Result<(), String> {
    change_list(data_dir, |songs| {
        if song.files.is_empty() {
            songs.retain(|s| s.id != song.id);
        } else if let Some(old) = songs.iter_mut().find(|s| s.id == song.id) {
            old.clone_from(song);
        }
    })
}

/// Every kept song, for showing to the person.
///
/// # Errors
///
/// A plain message when the list cannot be read.
pub fn list(data_dir: &Path) -> Result<Vec<KeptSong>, String> {
    let _lock = lock_list(data_dir)?;
    read_list(data_dir)
}

/// A file to be kept: where it is now, and what it holds.
#[derive(Debug, Clone)]
pub struct Source {
    pub path: PathBuf,
    pub rel: PathBuf,
    pub len: u64,
    pub sha256: String,
}

/// What [`keep`] is given.
#[derive(Debug)]
pub struct Keep<'a> {
    pub data_dir: &'a Path,
    /// Where the run records and locks live.
    pub locks_dir: &'a Path,
    /// The staging folder the download was put together in.
    pub staging_root: &'a Path,
    /// The same for the same song of the same run, so that keeping can be
    /// carried on after a stop.
    pub id: String,
    pub library_root: &'a Path,
    pub link: String,
    pub song_id: Option<String>,
    /// Seconds since 1 January 1970.
    pub now: i64,
    /// The song first, then its side files.
    pub files: Vec<Source>,
}

/// Moves a song and its side files into their own hidden folder and lists
/// them. The list is written FIRST, so a stop part-way never leaves a file
/// there that nothing lists. Nothing that is already there is overwritten.
/// Calling again after a stop carries on.
///
/// Answers one entry per file, in order: where it is kept now, or why it was
/// not moved (it is then where it was). Side files stay when the song does.
///
/// # Errors
///
/// A plain message when nothing at all could be done; every file is then
/// where it was.
pub fn keep(req: &Keep<'_>) -> Result<Vec<Result<PathBuf, String>>, String> {
    let Some(media) = req.files.first() else {
        return Ok(Vec::new());
    };
    if req.files.iter().any(|f| !is_safe_relative(&f.rel)) {
        return Err("A file to be kept has an unsafe name.".into());
    }
    let Some(_entry_lock) = RunLock::try_take(req.locks_dir, &req.id)? else {
        return Err("The kept copy of this song is in use.".into());
    };
    let root = req.staging_root.join(KEPT_DIR_NAME);
    write_markers(&root)?;
    let mut folder = root.join(&req.id);
    // Made before it is listed: an entry whose folder is there but whose
    // files never arrived is taken off the list at the next start.
    std::fs::create_dir_all(&folder)
        .map_err(|e| format!("Could not make the folder for kept songs: {e}"))?;
    change_list(req.data_dir, |songs| {
        let listed = |f: &Source| KeptFile {
            rel: f.rel.clone(),
            len: f.len,
            sha256: f.sha256.clone(),
        };
        if let Some(old) = songs.iter_mut().find(|s| s.id == req.id) {
            folder.clone_from(&old.folder);
            for f in &req.files {
                if !old.files.iter().any(|k| k.rel == f.rel) {
                    old.files.push(listed(f));
                }
            }
        } else {
            songs.push(KeptSong {
                id: req.id.clone(),
                folder: folder.clone(),
                library_root: req.library_root.to_path_buf(),
                media: media.rel.clone(),
                files: req.files.iter().map(listed).collect(),
                link: req.link.clone(),
                song_id: req.song_id.clone(),
                runs_left: RETRIES,
                kept_at: req.now,
                published: false,
            });
        }
    })?;
    let mut done: Vec<Result<PathBuf, String>> = Vec::new();
    for file in &req.files {
        let song_stayed = done.first().is_some_and(Result::is_err);
        done.push(if song_stayed {
            Err("its song could not be kept aside".into())
        } else {
            move_one(file, &folder.join(&file.rel))
        });
    }
    // What did not move is not listed. A file that is at its kept name, even
    // beside the original, stays listed.
    change_list(req.data_dir, |songs| {
        if let Some(song) = songs.iter_mut().find(|s| s.id == req.id) {
            song.files.retain(|k| {
                let failed = req
                    .files
                    .iter()
                    .zip(&done)
                    .any(|(f, d)| f.rel == k.rel && d.is_err());
                !failed || holds(&folder.join(&k.rel), k.len, &k.sha256)
            });
        }
        songs.retain(|s| !s.files.is_empty());
    })?;
    Ok(done)
}

/// Whether the ordinary file at `path` has this size and fingerprint.
fn holds(path: &Path, len: u64, sha256: &str) -> bool {
    !sha256.is_empty()
        && path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() == len)
        && fingerprint(path).is_ok_and(|found| found == sha256)
}

/// Moves one file to `target` without ever overwriting. Across drives the
/// original is removed only once the copy is shown to be the same.
fn move_one(file: &Source, target: &Path) -> Result<PathBuf, String> {
    let fail = |e: io::Error| format!("it could not be kept aside: {e}");
    let there = target.symlink_metadata().is_ok();
    match file.path.symlink_metadata() {
        Ok(m) if m.is_file() => {}
        Ok(_) => return Err("it is not an ordinary file".into()),
        // Moved by an earlier call that was stopped.
        Err(e) if e.kind() == io::ErrorKind::NotFound && there => {
            return if holds(target, file.len, &file.sha256) {
                Ok(target.to_path_buf())
            } else {
                Err("another file is where it would have been kept".into())
            };
        }
        Err(e) => return Err(fail(e)),
    }
    let copied = if there {
        // A stop after a copy to another drive: both are there.
        true
    } else {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(fail)?;
        }
        let mut settings = pubs::PublishSettings::default();
        settings.space_margin = 64 << 20;
        pubs::publish_one(&file.path, target, &settings)
            .map_err(|e| format!("it could not be kept aside: {e}"))?
            .copied_across_drives
    };
    if copied {
        // Never through a shortcut: it could lead back to the original.
        let same = target.symlink_metadata().is_ok_and(|m| m.is_file())
            && fingerprint(&file.path)
                .and_then(|a| Ok(a == fingerprint(target)?))
                .map_err(fail)?;
        if !same {
            return Err("another file is where it would have been kept".into());
        }
        std::fs::remove_file(&file.path).map_err(fail)?;
    }
    Ok(target.to_path_buf())
}

/// What checking (and repairing) a kept song again found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    Passed,
    Failed,
    /// It could not be checked just now; no attempt is used up.
    Unavailable(String),
}

/// What a start needs.
pub struct AtStart<'a> {
    /// Moves a passing song into the library. Its `keep_failed` must be `None`.
    pub publisher: &'a Publisher<'a>,
    pub search: &'a AlbumSearch,
    pub stop: &'a AtomicBool,
    /// Checks the kept song again, repairing it first where that can be done.
    pub check: &'a dyn Fn(&KeptSong, &Path) -> Check,
    /// The download check on a file already in the library.
    pub library_passes: &'a dyn Fn(&Path) -> bool,
    pub trash_kind: &'a dyn Fn(&Path) -> pubs::TrashKind,
    pub to_trash: &'a dyn Fn(&Path) -> io::Result<()>,
}

/// What one start did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct StartReport {
    /// Songs that now pass and went into the library (their names there).
    pub published: Vec<PathBuf>,
    /// Files sent to the Trash because their time ran out.
    pub trashed: Vec<PathBuf>,
    /// Plain lines for the activity log.
    pub lines: Vec<String>,
}

/// Looks at every kept song once.
///
/// # Errors
///
/// A plain message when the list cannot be read or written.
pub fn at_start(data_dir: &Path, now: i64, deps: &AtStart<'_>) -> Result<StartReport, String> {
    let mut report = StartReport::default();
    for listed in list(data_dir)? {
        let Some(lock) = RunLock::try_take(deps.publisher.journal_dir, &listed.id)? else {
            continue;
        };
        // Read again now that nothing else can be working on it.
        let Some(mut song) = list(data_dir)?.into_iter().find(|s| s.id == listed.id) else {
            continue;
        };
        look_at(&mut song, &lock, now, deps, &mut report);
        store(data_dir, &song)?;
        if song.files.is_empty() {
            remove_empty_folders(&song.folder);
        }
    }
    Ok(report)
}

fn look_at(
    song: &mut KeptSong,
    lock: &RunLock,
    now: i64,
    deps: &AtStart<'_>,
    report: &mut StartReport,
) {
    let name = song.media.display().to_string();
    // A move into the library that a stop interrupted comes first: the file
    // may be gone from here because it is there.
    let record = match RunJournal::load(deps.publisher.journal_dir, &song.id) {
        Ok(record) => record,
        Err(why) => {
            report.lines.push(format!("{name} is still kept. {why}"));
            return;
        }
    };
    if let Some(mut record) = record {
        let moved = record.files.iter().any(|f| {
            matches!(
                f.result,
                FileResult::Moved { .. } | FileResult::Discarded { .. }
            )
        });
        if moved
            || matches!(
                record.state,
                RunState::ReadyToPublish | RunState::Publishing
            )
        {
            let ran = deps.publisher.run(&mut record, lock);
            settle(song, &record, report);
            if !matches!(ran, Ok(RunResult::Done(_))) {
                report
                    .lines
                    .push(format!("{name} could not be moved into your library yet."));
                return;
            }
            if song.files.is_empty() {
                return;
            }
        }
    }

    // What is really there. "Gone" is said only when the entry's folder can
    // be listed: a drive that is away shows no folder at all.
    let listable = readable(&song.folder);
    let mut present = Vec::new();
    for file in &song.files {
        match stat(&song.folder.join(&file.rel)) {
            Ok(_) => present.push(file.clone()),
            Err(e) if e.kind() == io::ErrorKind::NotFound && listable => {
                report.lines.push(format!(
                    "A kept file is no longer there and was taken off the list: {}",
                    file.rel.display()
                ));
            }
            Err(_) => {
                report.lines.push(format!(
                    "{name} is kept on a drive or in a folder that cannot be looked at just now."
                ));
                return;
            }
        }
    }
    song.files = present;
    if song.files.is_empty() {
        return;
    }
    let has_song = song.files.iter().any(|f| f.rel == song.media);

    if has_song && !song.published && song.runs_left > 0 {
        if !song.library_root.is_dir() {
            return;
        }
        match (deps.check)(song, &song.folder.join(&song.media)) {
            Check::Passed => {
                if let Err(why) = publish_kept(song, lock, deps, report) {
                    report.lines.push(format!(
                        "{name} now passes but could not be moved in yet: {why}"
                    ));
                }
                return;
            }
            Check::Failed => song.runs_left -= 1,
            Check::Unavailable(why) => {
                report
                    .lines
                    .push(format!("{name} could not be checked again: {why}"));
                return;
            }
        }
    }

    let tries_over = song.runs_left == 0 || song.published || !has_song;
    if tries_over && now - song.kept_at >= KEEP_DAYS * 86_400 {
        expire(song, deps, report);
    }
}

/// Sends an expired entry's files to the Trash; a file with no Trash to go to
/// is kept.
fn expire(song: &mut KeptSong, deps: &AtStart<'_>, report: &mut StartReport) {
    let folder = song.folder.clone();
    song.files.retain(|file| {
        let path = folder.join(&file.rel);
        let why = match (deps.trash_kind)(&path) {
            pubs::TrashKind::Available => match (deps.to_trash)(&path) {
                Ok(()) => {
                    report.trashed.push(path);
                    return false;
                }
                Err(e) => format!("it could not be moved to the Trash ({e})"),
            },
            pubs::TrashKind::None => "its drive has no Trash".into(),
            _ => "it cannot be told whether its drive has a Trash".into(),
        };
        report.lines.push(format!(
            "A file kept for {KEEP_DAYS} days is still kept, because {why}: {}",
            path.display()
        ));
        true
    });
}

/// Moves a passing song into the library the way any download goes in: read
/// what the library holds, plan, publish. Nothing is ever replaced.
fn publish_kept(
    song: &mut KeptSong,
    lock: &RunLock,
    deps: &AtStart<'_>,
    report: &mut StartReport,
) -> Result<(), String> {
    let verdicts = HashMap::from([(song.media.clone(), SavedVerdict::Passed)]);
    let mut staged = facts::staged_files(&song.folder, &verdicts, deps.stop)
        .map_err(|e| format!("the kept folder could not be read: {e}"))?;
    staged.retain(|s| song.files.iter().any(|f| f.rel == s.rel));
    let library = facts::library_files(
        &song.library_root,
        &song.folder,
        &staged,
        deps.search,
        deps.stop,
        deps.library_passes,
    )?;
    let plan = plan_publish(&PlanInput {
        run_id: song.id.clone(),
        staged: staged.clone(),
        library: library.files,
        existing_folders: library.existing_folders,
        overwrite: false,
    });
    let mut record = RunJournal {
        version: RUN_JOURNAL_VERSION,
        run_id: song.id.clone(),
        machine_id: deps.publisher.machine_id.to_string(),
        download_id: String::new(),
        links: vec![song.link.clone()],
        history_id: None,
        first_started_at: SystemTime::UNIX_EPOCH
            + Duration::from_secs(u64::try_from(song.kept_at).unwrap_or(0)),
        staging_dir: song.folder.clone(),
        library_identity: identity_or_unknown(&song.library_root),
        same_drive: false,
        library_root: song.library_root.clone(),
        state: RunState::Processing,
        plan: None,
        files: Vec::new(),
        records_updated: false,
    };
    set_plan(&mut record, plan, &staged)?;
    record.save(deps.publisher.journal_dir)?;
    let ran = deps.publisher.run(&mut record, lock);
    settle(song, &record, report);
    match ran? {
        RunResult::Done(out) => {
            report.lines.extend(out.left);
            Ok(())
        }
        RunResult::Blocked(_) => Err("a drive is away".into()),
    }
}

/// Takes off the entry the files a publish record shows are in the library
/// and no longer here.
fn settle(song: &mut KeptSong, record: &RunJournal, report: &mut StartReport) {
    let folder = song.folder.clone();
    let media = song.media.clone();
    let mut published = false;
    song.files.retain(|file| {
        let at = record
            .files
            .iter()
            .find(|f| f.staged == file.rel)
            .and_then(|f| match &f.result {
                FileResult::Moved { to } => Some(to),
                FileResult::Discarded { same_as } => Some(same_as),
                _ => None,
            });
        let Some(at) = at else {
            return true;
        };
        if file.rel == media {
            published = true;
            report.published.push(at.clone());
        }
        // A copy still here (made across drives) stays listed.
        !matches!(
            stat(&folder.join(&file.rel)),
            Err(e) if e.kind() == io::ErrorKind::NotFound
        )
    });
    if published {
        song.published = true;
        song.runs_left = 0;
    }
}

/// Removes `dir` and the empty folders in it. Never a file.
fn remove_empty_folders(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            remove_empty_folders(&entry.path());
        }
    }
    // Refused by the system while anything is inside.
    let _ = std::fs::remove_dir(dir);
}

#[cfg(test)]
thread_local!(static UNREADABLE: std::cell::RefCell<Vec<PathBuf>> =
    const { std::cell::RefCell::new(Vec::new()) });

/// What stands at `path`. A test can make this fail, which no real disk does
/// the same way on every system.
fn stat(path: &Path) -> io::Result<std::fs::Metadata> {
    #[cfg(test)]
    if UNREADABLE.with(|u| u.borrow().iter().any(|p| path.starts_with(p))) {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    path.symlink_metadata()
}

/// Whether the folder can be listed.
fn readable(dir: &Path) -> bool {
    #[cfg(test)]
    if UNREADABLE.with(|u| u.borrow().iter().any(|p| dir.starts_with(p))) {
        return false;
    }
    std::fs::read_dir(dir).is_ok()
}

#[cfg(test)]
mod tests;
