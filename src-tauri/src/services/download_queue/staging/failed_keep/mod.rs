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
// One that still fails is kept 30 days from the last of those tries and then
// goes to the Trash. A move into the library that did not move the song is
// forgotten, so it never goes in without being checked again.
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
// [`at_start`] is called by `recover`, after unfinished downloads have been
// dealt with and only when there is a list. Nothing adds to the list while the
// download route is not staged (D-155). `recover` checks a kept song again; it
// does not repair it yet.

use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use meedya_core::metadata::publish as pubs;
use serde::{Deserialize, Serialize};

use super::facts;
use super::journal::{
    fingerprint, identity_or_unknown, is_safe_relative, Blocked, FileResult, RunJournal, RunLock,
    RunState, RUN_JOURNAL_VERSION,
};
use super::plan::{plan_publish, Kind, PlanInput, SavedVerdict};
use super::publish::{may_be_in_library, set_plan, Publisher, RunResult};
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

pub(super) const LIST_FILE: &str = "failed-songs.json";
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
    /// The download run it came from; empty when not known.
    #[serde(default)]
    pub run_id: String,
    /// The entry's own folder.
    pub folder: PathBuf,
    pub library_root: PathBuf,
    /// Which of `files` is the song itself.
    pub media: PathBuf,
    pub files: Vec<KeptFile>,
    /// The link it was downloaded from.
    #[serde(default)]
    pub link: String,
    /// Its download was a link to one song (D-139, D-156).
    #[serde(default)]
    pub single_song: bool,
    #[serde(default)]
    pub song_id: Option<String>,
    /// Starts that still check it again.
    pub runs_left: u32,
    /// Seconds since 1 January 1970.
    pub kept_at: i64,
    /// When there was nothing left to try: the 30 days count from here.
    #[serde(default)]
    pub tries_over_at: Option<i64>,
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

/// Why [`keep`] did not move a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub why: String,
    /// Trying again would not change it.
    pub lasting: bool,
}

fn passing(why: String) -> Refused {
    Refused {
        why,
        lasting: false,
    }
}

fn lasting(why: &str) -> Refused {
    Refused {
        why: why.into(),
        lasting: true,
    }
}

/// What [`keep`] is given.
pub struct Keep<'a> {
    pub data_dir: &'a Path,
    /// Where the run records and locks live.
    pub locks_dir: &'a Path,
    /// The staging folder the download was put together in.
    pub staging_root: &'a Path,
    /// Records moves in progress; needed on a drive that can give a name
    /// without overwriting only by reserving it first.
    pub records: &'a dyn pubs::WriteJournal,
    /// The same for the same song of the same run, so that keeping can be
    /// carried on after a stop.
    pub id: String,
    pub run_id: String,
    pub library_root: &'a Path,
    pub link: String,
    pub single_song: bool,
    pub song_id: Option<String>,
    /// Seconds since 1 January 1970.
    pub now: i64,
    /// The song first, then its side files.
    pub files: Vec<Source>,
}

/// Moves a song and its side files into their own hidden folder and lists
/// them. The list is written FIRST, so a stop part-way never leaves a file
/// there that nothing lists. Nothing that is already there is overwritten.
/// Calling again after a stop carries on; a file listed by an earlier call
/// is never taken off the list here.
///
/// Answers one entry per file, in order: where it is kept now, or why it was
/// not moved (it is then where it was). Side files stay when the song stays in
/// the run folder; when the song has already left it, they are still kept.
///
/// # Errors
///
/// A plain message when nothing at all could be done; every file is then
/// where it was.
pub fn keep(req: &Keep<'_>) -> Result<Vec<Result<PathBuf, Refused>>, String> {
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
    // The files an earlier call listed.
    let before = change_list(req.data_dir, |songs| {
        let listed = |f: &Source| KeptFile {
            rel: f.rel.clone(),
            len: f.len,
            sha256: f.sha256.clone(),
        };
        if let Some(old) = songs.iter_mut().find(|s| s.id == req.id) {
            // Never two songs in one entry: only its own song is checked.
            if old.media != media.rel || old.library_root != req.library_root {
                return Err("The kept folder for this song holds another one.".to_string());
            }
            folder.clone_from(&old.folder);
            let before: Vec<PathBuf> = old.files.iter().map(|k| k.rel.clone()).collect();
            for f in &req.files {
                if !before.contains(&f.rel) {
                    old.files.push(listed(f));
                }
            }
            Ok(before)
        } else {
            songs.push(KeptSong {
                id: req.id.clone(),
                run_id: req.run_id.clone(),
                folder: folder.clone(),
                library_root: req.library_root.to_path_buf(),
                media: media.rel.clone(),
                files: req.files.iter().map(listed).collect(),
                link: req.link.clone(),
                single_song: req.single_song,
                song_id: req.song_id.clone(),
                runs_left: RETRIES,
                kept_at: req.now,
                tries_over_at: None,
                published: false,
            });
            Ok(Vec::new())
        }
    })??;
    let mut done: Vec<Result<PathBuf, Refused>> = Vec::new();
    for file in &req.files {
        // Side files follow their song unless it is staying where it was.
        let song_stayed = match done.first() {
            Some(Err(song)) if !gone(&media.path) => Some(song.lasting),
            _ => None,
        };
        done.push(match song_stayed {
            Some(lasting) => Err(Refused {
                why: "its song could not be kept aside".into(),
                lasting,
            }),
            None => move_one(
                file,
                &folder.join(&file.rel),
                before.contains(&file.rel),
                req.records,
            ),
        });
    }
    // Only what this call listed and did not move is taken off again, and only
    // when nothing is at the kept name, or another file is while ours is still
    // in the run folder. Anything unsure stays listed.
    change_list(req.data_dir, |songs| {
        if let Some(song) = songs.iter_mut().find(|s| s.id == req.id) {
            song.files.retain(|k| {
                let failed = req
                    .files
                    .iter()
                    .zip(&done)
                    .find(|(f, d)| f.rel == k.rel && d.is_err());
                let Some((file, _)) = failed else {
                    return true;
                };
                let kept = folder.join(&k.rel);
                before.contains(&k.rel)
                    || !((gone(&kept) && readable(&folder)) || another_file(&file.path, &kept))
            });
        }
        songs.retain(|s| !s.files.is_empty());
    })?;
    Ok(done)
}

/// Whether nothing at all stands at `path`.
fn gone(path: &Path) -> bool {
    matches!(stat(path), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

/// Whether something else stands at `kept` while our file is still at
/// `source`. Not being able to read either is not a difference.
fn another_file(source: &Path, kept: &Path) -> bool {
    let plain = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_file());
    plain(source)
        && kept.symlink_metadata().is_ok()
        && (!plain(kept)
            || matches!(
                (fingerprint(source), fingerprint(kept)),
                (Ok(a), Ok(b)) if a != b
            ))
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
/// original is removed only once the copy is shown to be the same. `ours`:
/// an earlier call listed this file, so what stands at its kept name once it
/// has left the run folder is it (a repair may have changed it since).
fn move_one(
    file: &Source,
    target: &Path,
    ours: bool,
    records: &dyn pubs::WriteJournal,
) -> Result<PathBuf, Refused> {
    let fail = |e: io::Error| passing(format!("it could not be kept aside: {e}"));
    let taken = || lasting("another file is where it would have been kept");
    let there = target.symlink_metadata().is_ok();
    match file.path.symlink_metadata() {
        Ok(m) if m.is_file() => {}
        Ok(_) => return Err(lasting("it is not an ordinary file")),
        // Moved by an earlier call that was stopped.
        Err(e) if e.kind() == io::ErrorKind::NotFound && there => {
            let is_file = target.symlink_metadata().is_ok_and(|m| m.is_file());
            return if (ours && is_file) || holds(target, file.len, &file.sha256) {
                Ok(target.to_path_buf())
            } else {
                Err(taken())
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
        settings.journal = Some(records);
        pubs::publish_one(&file.path, target, &settings)
            .map_err(|e| Refused {
                lasting: matches!(
                    e,
                    pubs::PublishError::NameTaken { .. } | pubs::PublishError::Refused { .. }
                ),
                why: format!("it could not be kept aside: {e}"),
            })?
            .copied_across_drives
    };
    if copied {
        // Never through a shortcut: it could lead back to the original.
        let same = target.symlink_metadata().is_ok_and(|m| m.is_file())
            && fingerprint(&file.path)
                .and_then(|a| Ok(a == fingerprint(target)?))
                .map_err(fail)?;
        if !same {
            return Err(taken());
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
    /// Songs not to be looked at at all this time: their drive does not
    /// answer.
    pub skip: &'a dyn Fn(&KeptSong) -> bool,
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
        if (deps.skip)(&listed) || deps.stop.load(Ordering::Relaxed) {
            continue;
        }
        let Some(lock) = RunLock::try_take(deps.publisher.journal_dir, &listed.id)? else {
            continue;
        };
        // Read again now that nothing else can be working on it.
        let Some(mut song) = list(data_dir)?.into_iter().find(|s| s.id == listed.id) else {
            continue;
        };
        // A download still handing these files over goes first.
        if unfinished(deps.publisher, &song) {
            report.lines.push(format!(
                "{} is kept until its download has been finished off.",
                song.media.display()
            ));
            continue;
        }
        look_at(&mut song, &lock, now, deps, &mut report);
        store(data_dir, &song)?;
        if song.files.is_empty() {
            remove_empty_folders(&song.folder);
        }
    }
    Ok(report)
}

/// Whether the song's download may still be moving one of this entry's files.
/// A record that cannot be read, or is another machine's, is not waited for:
/// it would never change, and side files handed over late are still taken.
fn unfinished(publisher: &Publisher<'_>, song: &KeptSong) -> bool {
    if song.run_id.is_empty() {
        return false;
    }
    let Ok(Some(run)) = RunJournal::load(publisher.journal_dir, &song.run_id) else {
        return false;
    };
    run.machine_id == publisher.machine_id
        && matches!(run.state, RunState::ReadyToPublish | RunState::Publishing)
        && run.files.iter().any(|f| {
            matches!(f.result, FileResult::Waiting | FileResult::Retry { .. })
                && song.files.iter().any(|k| k.rel == f.staged)
        })
}

/// Forgets a move into the library that has not moved the song, so that no
/// later start carries it out without checking the song again. Only the
/// record of the move is removed.
fn retire(journal_dir: &Path, id: &str) -> io::Result<()> {
    match std::fs::remove_file(RunJournal::path_in(journal_dir, id)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Whether a record shows the song itself already in the library.
fn song_moved(record: &RunJournal, media: &Path) -> bool {
    record.files.iter().any(|f| {
        f.staged == media
            && matches!(
                f.result,
                FileResult::Moved { .. } | FileResult::Discarded { .. }
            )
    })
}

/// Deals with a move record that cannot be read. `false` while the library
/// cannot be looked at: the song may be in it, so nothing is done yet. A song
/// found there counts as published and is not checked or moved again; one
/// shown not to be there loses the old record. No file is touched.
fn set_aside(song: &mut KeptSong, deps: &AtStart<'_>, report: &mut StartReport) -> bool {
    // Nothing left that could be moved in.
    if song.published || !song.files.iter().any(|f| f.rel == song.media) {
        return true;
    }
    let name = song.media.display().to_string();
    match in_library(song, deps) {
        None => false,
        Some(true) => {
            song.published = true;
            song.runs_left = 0;
            if gone(&song.folder.join(&song.media)) && readable(&song.folder) {
                let media = song.media.clone();
                song.files.retain(|f| f.rel != media);
            }
            report
                .lines
                .push(format!("{name} is already in your library."));
            true
        }
        Some(false) => match retire(deps.publisher.journal_dir, &song.id) {
            Ok(()) => true,
            Err(e) => {
                report
                    .lines
                    .push(format!("The old record of {name} stays: {e}"));
                false
            }
        },
    }
}

/// Whether a music file holding the kept song's bytes is in the album folder a
/// move would have put it in, under any name. A temporary copy, or a file of
/// another kind, is not the song. A file only in the cloud is not opened and
/// not counted (at worst the song goes in a second time). `None` when the
/// folder cannot be told.
fn in_library(song: &KeptSong, deps: &AtStart<'_>) -> Option<bool> {
    let listed = song.files.iter().find(|f| f.rel == song.media)?;
    let kept = song.folder.join(&song.media);
    let (len, sha256) = if listed.sha256.is_empty() {
        // Gone and never fingerprinted: nothing to look for, now or later.
        if gone(&kept) && readable(&song.folder) {
            return Some(false);
        }
        (kept.metadata().ok()?.len(), fingerprint(&kept).ok()?)
    } else {
        (listed.len, listed.sha256.clone())
    };
    if !song.library_root.is_dir() {
        return None;
    }
    let album = song.media.parent().unwrap_or(Path::new("")).to_path_buf();
    let mut folders = vec![album.clone()];
    // An album folder the library already had under another name.
    if stat(&kept).is_ok() {
        let verdicts = HashMap::from([(song.media.clone(), SavedVerdict::Passed)]);
        let mut staged = facts::staged_files(&song.folder, &verdicts, deps.stop).ok()?;
        staged.retain(|s| s.rel == song.media);
        let found = facts::library_files(
            &song.library_root,
            &song.folder,
            &staged,
            deps.search,
            deps.stop,
            deps.library_passes,
        )
        .ok()?;
        folders.extend(found.existing_folders.get(&album).cloned());
    }
    for folder in folders {
        let entries = match std::fs::read_dir(song.library_root.join(&folder)) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        for entry in entries {
            let path = entry.ok()?.path();
            if !could_be_the_song(&path, &song.media) {
                continue;
            }
            let found = path.symlink_metadata().ok()?;
            if found.is_file() && found.len() == len {
                // Never opened while it is only in the cloud.
                if only_in_the_cloud(&path).ok()? {
                    continue;
                }
                if fingerprint(&path).ok()? == sha256 {
                    return Some(true);
                }
            }
        }
    }
    Some(false)
}

/// Whether the name is a finished file of the same kind as the song.
fn could_be_the_song(path: &Path, media: &Path) -> bool {
    let kind = |p: &Path| p.extension().map(|e| e.to_string_lossy().to_lowercase());
    !facts::not_a_file_of_ours(path) && kind(path) == kind(media)
}

/// [`pubs::is_cloud_only`]; a test can name files that are.
fn only_in_the_cloud(path: &Path) -> io::Result<bool> {
    #[cfg(test)]
    if CLOUD_ONLY.with(|c| c.borrow().iter().any(|p| p == path)) {
        return Ok(true);
    }
    pubs::is_cloud_only(path)
}

#[cfg(test)]
thread_local!(static CLOUD_ONLY: std::cell::RefCell<Vec<PathBuf>> =
    const { std::cell::RefCell::new(Vec::new()) });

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
        // Damaged, or from another version: it will never be carried out.
        Err(why) => {
            if !set_aside(song, deps, report) {
                report.lines.push(format!("{name} is still kept. {why}"));
                return;
            }
            None
        }
    };
    if let Some(mut record) = record {
        // The kept list is this computer's own, so the record of one of its
        // songs is too, whatever name the computer had when it was written.
        record.machine_id = deps.publisher.machine_id.to_string();
        // Carried on only when the song may already have moved. While it is
        // still here and shown not to be in the library, the old plan is
        // dropped and the song checked again.
        let song_here = stat(&song.folder.join(&song.media)).is_ok();
        if song_moved(&record, &song.media) || !song_here || may_be_in_library(&record, &song.media)
        {
            let ran = deps.publisher.run(&mut record, lock);
            settle(song, &record, report);
            let unsettled =
                !song_moved(&record, &song.media) && stat(&song.folder.join(&song.media)).is_ok();
            if unsettled || !matches!(ran, Ok(RunResult::Done(_))) {
                report
                    .lines
                    .push(format!("{name} could not be moved into your library yet."));
                return;
            }
        } else {
            // Side files it did move are taken off the list first.
            settle(song, &record, report);
            if let Err(e) = retire(deps.publisher.journal_dir, &song.id) {
                report
                    .lines
                    .push(format!("{name} is still kept. Its old record stays: {e}"));
                return;
            }
        }
        if song.files.is_empty() {
            return;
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
        let found = (deps.check)(song, &song.folder.join(&song.media));
        // A repair may have changed the file: what is listed is what is there.
        refresh(song);
        match found {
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

    if song.runs_left == 0 || song.published || !has_song {
        let since = *song.tries_over_at.get_or_insert(now);
        if now - since >= KEEP_DAYS * 86_400 {
            expire(song, deps, report);
        }
    }
}

/// Takes the size and fingerprint of what is there now; a file that cannot be
/// read keeps what was recorded.
fn refresh(song: &mut KeptSong) {
    for file in &mut song.files {
        let path = song.folder.join(&file.rel);
        if let (Ok(found), Ok(sha256)) = (path.symlink_metadata(), fingerprint(&path)) {
            file.len = found.len();
            file.sha256 = sha256;
        }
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
    // Only the song that was checked goes in as a song.
    if staged
        .iter()
        .any(|s| matches!(s.kind, Kind::Media { .. }) && s.rel != song.media)
    {
        return Err("its folder holds another song, which was not checked".into());
    }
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
        check_tries: 0,
        loudness_covered: 0,
        single_song: song.single_song,
        loudness_not_wanted: false,
    };
    set_plan(&mut record, plan, &staged)?;
    record.save(deps.publisher.journal_dir)?;
    let ran = deps.publisher.run(&mut record, lock);
    settle(song, &record, report);
    if !song_moved(&record, &song.media)
        && stat(&song.folder.join(&song.media)).is_ok()
        && !may_be_in_library(&record, &song.media)
    {
        retire(deps.publisher.journal_dir, &song.id)
            .map_err(|e| format!("the record of the move could not be removed: {e}"))?;
    }
    match ran? {
        RunResult::Done(out) => {
            report.lines.extend(out.left);
            Ok(())
        }
        RunResult::Blocked(Blocked::Cancelled) => Err("it was stopped".into()),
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
