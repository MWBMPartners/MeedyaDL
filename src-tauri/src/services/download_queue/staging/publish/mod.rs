// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Carrying out a publish plan (#1448 S4d).
// ========================================
//
// Takes the plan the pure planner made (`plan.rs`) and moves the finished
// files from the run folder into the library through the shared library's own
// publishing code: a song and its side files as one set (`publish_set`, never
// overwriting, numbered alike when a name is taken), a true duplicate through
// `discard_duplicate`, a bigger cover through `replace_and_hold`. The final
// names always come from the result.
//
// The rules that keep files safe:
//   - nothing is done while the run folder or the library is away, and the
//     library folder is never created;
//   - the run record is saved (and flushed) before a file's first change,
//     before a removal and after every change, and after a stop a file is
//     recognised by its content, never by its name;
//   - a failure that may pass is tried again by a later run;
//   - a file is replaced only while it is still the one the plan was made for,
//     and replacing songs is not supported yet;
//   - a song that failed its check is handed, with its side files, to the
//     kept-songs list (`failed_keep`) when the caller gives one, else left;
//   - one file that cannot be handled is left where it is, with the reason,
//     and the others carry on;
//   - the run counts as published only when nothing stayed behind.
//
// Called through `live` and `recover`. No download takes this route yet: they
// still write straight into the library, see decision D-155.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use meedya_core::metadata::publish as pubs;
use meedya_core::metadata::SaveSettings;
use sha2::{Digest, Sha256};

use super::failed_keep;
use super::journal::{
    fingerprint, identity_or_unknown, is_safe_relative, Blocked, FileProgress, FileResult,
    RunJournal, RunLock, RunState, RUN_JOURNAL_VERSION,
};
use super::plan::{
    is_never_published, side_suffix, Kind, PublishPlan, SavedVerdict, StagedFile, Step,
};
use crate::services::held_files::{HoldWhere, WriteStore};
use crate::utils::tag_save::file_facts;
use crate::utils::working_folders::marker_files;

mod locate;
use locate::{
    composed, identical, is_gone, is_plain_file, locate, matches_record, same_content, stat,
    Cannot, Located,
};

#[cfg(test)]
mod fault;

/// Lets tests outside this module stop a run before its first file change.
#[cfg(test)]
pub(super) fn stop_before_changes(on: bool) {
    if on {
        fault::set(|point| matches!(point, Point::Change { after: false, .. }));
    } else {
        fault::clear();
    }
}

/// Stops a run before its first file change, calling `then` first.
#[cfg(test)]
pub(super) fn stop_before_a_change(mut then: impl FnMut() + 'static) {
    fault::set(move |point| {
        let here = matches!(point, Point::Change { after: false, .. });
        if here {
            then();
        }
        here
    });
}

/// Where a test can stop the run, as a crash would. Nothing in the app.
#[cfg(not(test))]
mod fault {
    use super::Point;
    pub(super) fn at(_: Point<'_>) -> Result<(), super::Stop> {
        Ok(())
    }
}

/// A place a stop can happen: around every record save and file change.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(test), allow(dead_code))]
enum Point<'a> {
    Save {
        after: bool,
        last: bool,
    },
    /// A change to the files of these places in the record.
    Change {
        after: bool,
        files: &'a [usize],
        removes: bool,
    },
    /// A step's files are done and copied sources are about to be tidied.
    Tidy {
        files: &'a [usize],
    },
}

/// Why a run stopped before its end.
#[derive(Debug)]
enum Stop {
    DriveAway,
    Cancelled,
    Failed(String),
}

impl From<String> for Stop {
    fn from(why: String) -> Self {
        Self::Failed(why)
    }
}

/// Bytes kept free beyond a file's size when it has to be copied.
const SPACE_MARGIN: u64 = 64 << 20;

/// What a finished run did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Staged path → the name the file really got (numbered names included),
    /// including names given before an earlier stop.
    pub renamed: Vec<(PathBuf, PathBuf)>,
    /// Plain-English lines for things left where they were.
    pub left: Vec<String>,
    /// Plain-English lines for songs that failed their check and are kept.
    pub kept: Vec<String>,
    /// Album records still to be merged, kept apart so they never hide a real
    /// file left behind.
    pub to_merge: Vec<PathBuf>,
}

/// How a call to [`Publisher::run`] ended.
#[derive(Debug, PartialEq, Eq)]
pub enum RunResult {
    Done(Outcome),
    Blocked(Blocked),
}

/// What the executor needs.
pub struct Publisher<'a> {
    pub store: &'a WriteStore,
    pub hold: &'a HoldWhere,
    /// Where the run records live.
    pub journal_dir: &'a Path,
    /// This computer's name; another computer's run is never carried out.
    pub machine_id: &'a str,
    /// How to save over a file that has several names.
    pub save: &'a SaveSettings<'a>,
    /// Looked at before each song: once set, no other is begun. What has moved
    /// stays, and the rest waits for the next time.
    pub cancel: Option<&'a AtomicBool>,
    /// Whether a staged song and a library song are the same, from both files'
    /// tags read now: same ID, Clean/Explicit and format.
    pub same_song: &'a dyn Fn(&Path, &Path) -> bool,
    /// Checks a library file now.
    pub check_now: &'a dyn Fn(&Path) -> SavedVerdict,
    /// The app data folder, where songs that failed their check are listed
    /// when they are kept aside; `None` leaves them in the run folder.
    pub keep_failed: Option<&'a Path>,
}

/// `wanted`'s name with `suffix` in place of its extension, in its folder.
fn beside(wanted: &Path, suffix: &str) -> PathBuf {
    let mut name = wanted.file_stem().unwrap_or_default().to_owned();
    name.push(suffix);
    wanted.with_file_name(name)
}

/// Puts `plan` into the record with the facts of every file of `staged` (the
/// list the plan was made from), ready to be carried out. Refused once any
/// file has been touched.
///
/// # Errors
///
/// A plain message when the plan is unsafe or cannot replace the earlier one.
pub fn set_plan(
    journal: &mut RunJournal,
    plan: PublishPlan,
    staged: &[StagedFile],
) -> Result<(), String> {
    if !journal.nothing_moved() {
        return Err("Files of this download have already moved, so its plan stays.".into());
    }
    let mut files: Vec<FileProgress> = staged
        .iter()
        .map(|s| {
            let path = journal.staging_dir.join(&s.rel);
            FileProgress {
                staged: s.rel.clone(),
                len: path.metadata().map_or(0, |m| m.len()),
                identity: identity_or_unknown(&path),
                facts: if is_plain_file(&path) {
                    file_facts(&path).ok()
                } else {
                    None
                },
                sha256: if is_plain_file(&path) {
                    fingerprint(&path).unwrap_or_default()
                } else {
                    String::new()
                },
                verdict: s.verdict,
                kind: s.kind.clone(),
                wanted: s.rel.clone(),
                replaces: None,
                started: false,
                // Until a step claims it.
                discarding: None,
                result: unplanned(&s.rel),
            }
        })
        .collect();
    for step in &plan.steps {
        let ids = step.files();
        for &i in &ids {
            let Some(file) = files.get_mut(i) else {
                return Err("The plan names a file that is not in the list.".into());
            };
            if file.result == FileResult::Waiting {
                return Err("The plan names one file twice.".into());
            }
            file.result = FileResult::Waiting;
        }
        match step {
            Step::Set {
                media,
                sides,
                wanted_media,
            } => want_set(&mut files, *media, sides, wanted_media, wanted_media)?,
            Step::Duplicate {
                file,
                sides,
                existing,
                wanted_media,
            } => want_set(&mut files, *file, sides, wanted_media, existing)?,
            Step::ReplaceMedia { file, sides, to } => {
                want_set(&mut files, *file, sides, to, to)?;
            }
            Step::ReplaceCover { file, to } => {
                files[*file].wanted.clone_from(to);
                let old = journal.library_root.join(to);
                // A cloud-only file is not opened, so it is never replaced.
                if is_safe_relative(to)
                    && is_plain_file(&old)
                    && !pubs::is_cloud_only(&old).unwrap_or(true)
                {
                    files[*file].replaces = old
                        .metadata()
                        .ok()
                        .zip(fingerprint(&old).ok())
                        .map(|(m, f)| (m.len(), f));
                }
            }
            Step::MergeRecord { file, to } => files[*file].wanted.clone_from(to),
            Step::KeepAside { .. } => {}
        }
    }
    if files
        .iter()
        .any(|f| !is_safe_relative(&f.staged) || !is_safe_relative(&f.wanted))
    {
        return Err("The plan names something outside its folders.".into());
    }
    journal.same_drive = journal.library_identity != (0, 0)
        && identity_or_unknown(&journal.staging_dir).0 == journal.library_identity.0;
    journal.files = files;
    journal.plan = Some(plan);
    journal.state = RunState::ReadyToPublish;
    Ok(())
}

/// Puts `new` in place of steps of a plan that has been carried out, whose
/// files all stayed behind, and makes those files wait again. `gone` are the
/// places of the steps in the plan.
///
/// # Errors
///
/// A plain message when a step names files it cannot.
pub(super) fn plan_left_files_again(
    journal: &mut RunJournal,
    gone: &[usize],
    new: Vec<Step>,
) -> Result<(), String> {
    let mut files = journal.files.clone();
    for step in &new {
        for i in step.files() {
            let file = files
                .get_mut(i)
                .ok_or("The plan names a file that is not in the list.")?;
            file.result = FileResult::Waiting;
            file.started = false;
            file.discarding = None;
        }
        match step {
            Step::Set {
                media,
                sides,
                wanted_media,
            } => want_set(&mut files, *media, sides, wanted_media, wanted_media)?,
            Step::Duplicate {
                file,
                sides,
                existing,
                wanted_media,
            } => want_set(&mut files, *file, sides, wanted_media, existing)?,
            Step::KeepAside { .. } => {}
            _ => return Err("Only a song can be planned again by itself.".into()),
        }
    }
    if files.iter().any(|f| !is_safe_relative(&f.wanted)) {
        return Err("The plan names something outside its folders.".into());
    }
    let plan = journal
        .plan
        .as_mut()
        .ok_or("This download's record has no plan.")?;
    let mut at = 0;
    plan.steps.retain(|_| {
        at += 1;
        !gone.contains(&(at - 1))
    });
    plan.steps.extend(new);
    journal.files = files;
    journal.state = RunState::Publishing;
    Ok(())
}

/// Records where a song and its side files are wanted: the song at `wanted`,
/// the side files named after `sides_follow`.
fn want_set(
    files: &mut [FileProgress],
    media: usize,
    sides: &[usize],
    wanted: &Path,
    sides_follow: &Path,
) -> Result<(), String> {
    let song = files[media].staged.clone();
    files[media].wanted = wanted.to_path_buf();
    for &i in sides {
        let suffix = side_suffix(&files[i].staged, &song)
            .ok_or_else(|| "A side file is not named after its song.".to_string())?;
        files[i].wanted = beside(sides_follow, &suffix);
    }
    Ok(())
}

/// Makes the folders of `rel_dir` under `root`, one at a time, so that a
/// library folder that has gone away is never made again.
fn ensure_folder(root: &Path, rel_dir: &Path) -> Result<(), String> {
    if !root.is_dir() {
        return Err("the library folder is not there".into());
    }
    let mut here = root.to_path_buf();
    for part in rel_dir.components() {
        here.push(part);
        match std::fs::create_dir(&here) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && here.is_dir() => {}
            Err(e) => return Err(format!("could not make a folder in the library: {e}")),
        }
    }
    Ok(())
}

/// Every file (of any sort, shortcuts included) left under `dir`, relative to
/// `root`. A folder that cannot be read counts as a file left.
pub(super) fn files_left(root: &Path, dir: &Path, found: &mut Vec<PathBuf>) {
    match std::fs::read_dir(dir) {
        Ok(entries) => {
            for entry in entries {
                let Ok(entry) = entry else {
                    found.push(relative(root, dir));
                    continue;
                };
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    files_left(root, &entry.path(), found);
                } else {
                    found.push(relative(root, &entry.path()));
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => found.push(relative(root, dir)),
    }
}

/// Removes `dir` and the empty folders inside it, never a file and never
/// through a shortcut.
pub(super) fn remove_empty_tree(dir: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            remove_empty_tree(&entry.path())?;
        }
    }
    std::fs::remove_dir(dir)
}

/// The wanted name split where a number would go.
fn name_parts(wanted: &Path) -> (String, String) {
    let text = |p: Option<&std::ffi::OsStr>| p.map(|s| s.to_string_lossy().into_owned());
    let stem = text(wanted.file_stem()).unwrap_or_default();
    let suffix = text(wanted.extension()).map_or_else(String::new, |e| format!(".{e}"));
    (stem, suffix)
}

impl Publisher<'_> {
    fn settings<'a>(
        &'a self,
        hold_place: &'a pubs::HoldPlaceFn<'a>,
        overwrite: bool,
    ) -> pubs::PublishSettings<'a> {
        let mut s = pubs::PublishSettings::default();
        s.journal = Some(self.store);
        s.overwrite = overwrite;
        s.hold_place = Some(hold_place);
        s.space_margin = SPACE_MARGIN;
        s.save = Some(self.save);
        s
    }

    /// Carries out the plan in `journal`, or carries on where a stop left it.
    /// `lock` shows that nobody else is acting on this run. A run that ended
    /// with files left behind may be given again: copied sources are tidied
    /// and files are looked for, and nothing final is redone.
    ///
    /// # Errors
    ///
    /// A plain message when the record cannot be saved or names something
    /// unsafe. The record keeps its place.
    pub fn run(&self, journal: &mut RunJournal, lock: &RunLock) -> Result<RunResult, String> {
        match self.carry_out(journal, lock) {
            Ok(result) => Ok(result),
            Err(Stop::DriveAway) => Ok(RunResult::Blocked(Blocked::DriveAway)),
            Err(Stop::Cancelled) => Ok(RunResult::Blocked(Blocked::Cancelled)),
            Err(Stop::Failed(why)) => Err(why),
        }
    }

    fn carry_out(&self, journal: &mut RunJournal, lock: &RunLock) -> Result<RunResult, Stop> {
        if lock.run_id() != journal.run_id {
            return Err(Stop::Failed(
                "The lock held is for another download.".into(),
            ));
        }
        if journal.version != RUN_JOURNAL_VERSION || journal.machine_id != self.machine_id {
            return Ok(RunResult::Blocked(Blocked::NotOurs));
        }
        // A stop may have come between the last save and removing the folder.
        // Only empty folders go.
        if journal.state == RunState::Published && journal.staging_dir.is_dir() {
            let _ = remove_empty_tree(&journal.staging_dir);
        }
        if !matches!(
            journal.state,
            RunState::ReadyToPublish | RunState::Publishing | RunState::PublishedWithLeft
        ) {
            return Ok(RunResult::Done(outcome(journal)));
        }
        let Some(plan) = journal.plan.clone() else {
            return Err(Stop::Failed("This download's record has no plan.".into()));
        };
        let unsafe_name = journal.files.iter().any(|f| {
            !is_safe_relative(&f.staged)
                || !is_safe_relative(&f.wanted)
                || f.discarding.as_ref().is_some_and(|d| !is_safe_relative(d))
                || matches!(&f.result, FileResult::Moved { to } if !is_safe_relative(to))
        });
        let outside = plan
            .steps
            .iter()
            .any(|s| s.files().iter().any(|&i| i >= journal.files.len()));
        if unsafe_name || outside {
            return Err(Stop::Failed(
                "This download's record does not fit its folders or its plan.".into(),
            ));
        }
        if !journal.can_look() {
            return Ok(RunResult::Blocked(Blocked::DriveAway));
        }
        let before = journal.clone();
        look_again(journal, &plan);
        if self.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            // Looked for first: a file may have moved just before a stop. A
            // library that could not be looked at counts as "may have".
            find_all(journal, &plan);
            let untouched = !journal.files.iter().any(|f| {
                matches!(
                    f.result,
                    FileResult::Moved { .. }
                        | FileResult::Discarded { .. }
                        | FileResult::KeptAside { .. }
                        | FileResult::Retry { .. }
                )
            });
            if untouched {
                *journal = before;
                return Ok(RunResult::Blocked(Blocked::Cancelled));
            }
        }
        journal.state = RunState::Publishing;
        journal.records_updated = false;
        let place = self.hold.as_core();
        let hold_place = move |_: &Path| Some(place.clone());
        for step in &plan.steps {
            let ids = step.files();
            if ids
                .iter()
                .any(|&i| journal.files[i].result == FileResult::Waiting)
            {
                if !journal.can_look() {
                    return Err(Stop::DriveAway);
                }
                self.may_go_on(journal)?;
                self.one_step(journal, step, &hold_place)?;
            }
            // Only now, with each result saved, may a copied source go. Also
            // finishes this for a run stopped just after saving.
            fault::at(Point::Tidy { files: &ids })?;
            if journal.drives_present() {
                for i in ids {
                    self.remove_copied_source(journal, i)?;
                }
            }
        }
        for file in &mut journal.files {
            if file.result == FileResult::Waiting {
                file.result = FileResult::Left {
                    why: "nothing was planned for it".into(),
                };
            }
        }
        if !journal.can_look() {
            return Err(Stop::DriveAway);
        }
        if journal.drives_present() {
            tidy_system_files(&journal.staging_dir);
        }
        let mut remaining = Vec::new();
        files_left(&journal.staging_dir, &journal.staging_dir, &mut remaining);
        journal.state = settled_state(journal, &remaining);
        self.save_record(journal, true)?;
        let mut out = outcome(journal);
        out.left.extend(still_there(journal, &remaining));
        if journal.state == RunState::Published {
            let _ = remove_empty_tree(&journal.staging_dir);
        }
        Ok(RunResult::Done(out))
    }

    /// Ends the run here when it was asked to stop. Asked again right before a
    /// song goes in: a drive may have hung since, and another download may
    /// have been started meanwhile.
    fn may_go_on(&self, journal: &RunJournal) -> Result<(), Stop> {
        if !self.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Ok(());
        }
        if !journal.nothing_moved() {
            self.save_record(journal, false)?;
        }
        Err(Stop::Cancelled)
    }

    fn save_record(&self, journal: &RunJournal, last: bool) -> Result<(), Stop> {
        fault::at(Point::Save { after: false, last })?;
        journal.save(self.journal_dir)?;
        fault::at(Point::Save { after: true, last })
    }

    /// Saves what a change to files did. With a drive gone nothing that was
    /// seen can be believed, so nothing is written.
    fn changed(&self, journal: &RunJournal, ids: &[usize], removes: bool) -> Result<(), Stop> {
        fault::at(Point::Change {
            after: true,
            files: ids,
            removes,
        })?;
        if !journal.can_look() {
            return Err(Stop::DriveAway);
        }
        self.save_record(journal, false)
    }

    /// Does one step and records what became of each of its files.
    fn one_step(
        &self,
        journal: &mut RunJournal,
        step: &Step,
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) -> Result<(), Stop> {
        match step {
            Step::Set { media, sides, .. } => self.set(journal, *media, sides, hold_place),
            Step::Duplicate {
                file,
                sides,
                existing,
                ..
            } => self.duplicate(journal, *file, sides, existing, hold_place),
            Step::ReplaceCover { file, to } => self.cover(journal, *file, to, hold_place),
            Step::MergeRecord { file, to } => self.record(journal, *file, to, hold_place),
            Step::KeepAside { files, why } => {
                let failed_song = files.first().is_some_and(|&i| {
                    let file = &journal.files[i];
                    file.verdict == SavedVerdict::Failed && matches!(file.kind, Kind::Media { .. })
                });
                if let (Some(data_dir), true) = (self.keep_failed, failed_song) {
                    return self.keep_aside(journal, data_dir, files);
                }
                for &i in files {
                    if journal.files[i].result == FileResult::Waiting {
                        set_left(journal, i, why);
                    }
                }
                Ok(())
            }
            // Only this song and its side files stay behind.
            Step::ReplaceMedia { file, sides, .. } => {
                for &i in [&[*file][..], sides].concat().iter() {
                    set_left(
                        journal,
                        i,
                        "replacing a song already in your library is not supported yet",
                    );
                }
                Ok(())
            }
        }
    }

    /// Hands a song that failed its check, and its side files, to the
    /// kept-songs list. After a stop part-way the same call carries on. What
    /// cannot be moved stays in the run folder.
    fn keep_aside(
        &self,
        journal: &mut RunJournal,
        data_dir: &Path,
        ids: &[usize],
    ) -> Result<(), Stop> {
        let Some(staging_root) = journal.staging_dir.parent().map(Path::to_path_buf) else {
            for &i in ids {
                set_left(journal, i, "it failed its check");
            }
            return Ok(());
        };
        let mut any = false;
        for &i in ids {
            let file = &journal.files[i];
            if file.result == FileResult::Waiting
                && is_plain_file(&journal.staging_dir.join(&file.staged))
            {
                any |= !file.started;
                journal.files[i].started = true;
            }
        }
        if any {
            self.save_record(journal, false)?;
        }
        let song = &journal.files[ids[0]];
        // From the song's place in the run, never its content: two failed
        // files can hold the same bytes.
        let mark: String = Sha256::digest(song.staged.to_string_lossy().as_bytes())
            .iter()
            .take(4)
            .map(|b| format!("{b:02x}"))
            .collect();
        let request = failed_keep::Keep {
            data_dir,
            locks_dir: self.journal_dir,
            staging_root: &staging_root,
            records: self.store,
            id: format!("{}-{mark}", journal.run_id),
            run_id: journal.run_id.clone(),
            library_root: &journal.library_root,
            link: journal.links.first().cloned().unwrap_or_default(),
            single_song: journal.single_song,
            song_id: match &song.kind {
                Kind::Media { id, .. } => id.clone(),
                _ => None,
            },
            now: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX)),
            files: ids
                .iter()
                .map(|&i| {
                    let file = &journal.files[i];
                    failed_keep::Source {
                        path: journal.staging_dir.join(&file.staged),
                        rel: file.staged.clone(),
                        len: file.len,
                        sha256: file.sha256.clone(),
                    }
                })
                .collect(),
        };
        fault::at(Point::Change {
            after: false,
            files: ids,
            removes: false,
        })?;
        let answers = failed_keep::keep(&request);
        if !journal.can_look() {
            return Err(Stop::DriveAway);
        }
        match answers {
            Ok(answers) => {
                for (&i, answer) in ids.iter().zip(answers) {
                    if journal.files[i].result != FileResult::Waiting {
                        continue;
                    }
                    match answer {
                        Ok(at) => journal.files[i].result = FileResult::KeptAside { at },
                        Err(_) if is_gone(&journal.staging_dir.join(&journal.files[i].staged)) => {
                            set_left(
                                journal,
                                i,
                                "it is no longer in the working folder, and where it went is not known",
                            );
                        }
                        Err(no) if no.lasting => set_left(journal, i, &no.why),
                        Err(no) => set_retry(journal, i, &no.why),
                    }
                }
            }
            Err(why) => {
                for &i in ids {
                    if journal.files[i].result == FileResult::Waiting {
                        set_retry(journal, i, &why);
                    }
                }
            }
        }
        self.changed(journal, ids, false)
    }

    /// Before the first change to any of `ids`: says so in the record, and
    /// settles those that are no longer there to be changed.
    fn start(&self, journal: &mut RunJournal, ids: &[usize]) -> Result<(), Stop> {
        let mut any = false;
        for &i in ids {
            if journal.files[i].result != FileResult::Waiting {
                continue;
            }
            let path = journal.staging_dir.join(&journal.files[i].staged);
            match stat(&path) {
                Ok(found) if found.is_file() => {
                    any |= !journal.files[i].started;
                    journal.files[i].started = true;
                }
                Ok(_) => set_left(journal, i, "it is no longer an ordinary file"),
                Err(_) if !journal.can_look() => return Err(Stop::DriveAway),
                Err(_) if is_gone(&path) => set_left(
                    journal,
                    i,
                    "it is no longer in the working folder, and where it went is not known",
                ),
                Err(e) => set_retry(
                    journal,
                    i,
                    &format!("it could not be read in the working folder: {e}"),
                ),
            }
        }
        if any {
            self.save_record(journal, false)?;
        }
        Ok(())
    }

    /// Takes back the "about to be removed" mark of files that are to be moved
    /// in after all, so a later stop does not take them for removed.
    fn unmark(&self, journal: &mut RunJournal, ids: &[usize]) -> Result<(), Stop> {
        let mut any = false;
        for &i in ids {
            any |= journal.files[i].discarding.take().is_some();
        }
        if any {
            self.save_record(journal, false)?;
        }
        Ok(())
    }

    /// A song (or a lone file) and its side files.
    fn set(
        &self,
        journal: &mut RunJournal,
        media: usize,
        sides: &[usize],
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) -> Result<(), Stop> {
        let wanted = journal.files[media].wanted.clone();
        find_after_stop(journal, media, &wanted);
        // Side files follow whatever name the song really got.
        let moved_to = match &journal.files[media].result {
            FileResult::Moved { to } => Some(to.clone()),
            _ => None,
        };
        let song = journal.files[media].staged.clone();
        if let Some(to) = &moved_to {
            find_sides(journal, &song, sides, to);
        }
        let ids: Vec<usize> = [&[media][..], sides].concat();
        self.start(journal, &ids)?;
        match (journal.files[media].result.clone(), moved_to) {
            (FileResult::Waiting, _) => self.publish_together(journal, media, sides, hold_place),
            (FileResult::Moved { .. }, Some(to)) => {
                self.add_sides(journal, &song, sides, &to, hold_place)
            }
            (result, _) => {
                stay_with_song(journal, sides, &result, "its song could not be moved in");
                Ok(())
            }
        }
    }

    /// Publishes a song and the side files still waiting as one set, so that
    /// all their names are free or all take the same number.
    fn publish_together(
        &self,
        journal: &mut RunJournal,
        media: usize,
        sides: &[usize],
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) -> Result<(), Stop> {
        let ids: Vec<usize> = [&[media][..], sides]
            .concat()
            .into_iter()
            .filter(|&i| journal.files[i].result == FileResult::Waiting)
            .collect();
        let wanted = journal.files[media].wanted.clone();
        let target = journal.library_root.join(&wanted);
        let parent = wanted.parent().unwrap_or(Path::new(""));
        if let Err(why) = ensure_folder(&journal.library_root, parent) {
            for i in ids {
                set_retry(journal, i, &why);
            }
            return Ok(());
        }
        let source =
            |journal: &RunJournal, i: usize| journal.staging_dir.join(&journal.files[i].staged);
        // A lone file that is not a song and is already there byte for byte
        // is not copied again.
        if ids == [media]
            && !matches!(journal.files[media].kind, Kind::Media { .. })
            && identical(&source(journal, media), &target)
        {
            let src = source(journal, media);
            return self.discard_same(journal, media, &src, &wanted);
        }
        let new_file = |journal: &RunJournal, i: usize, to: PathBuf| {
            pubs::NewFile::new(
                source(journal, i),
                to,
                core_verdict(journal.files[i].verdict),
            )
        };
        let mut set = pubs::FileSet::with_media(new_file(journal, media, target.clone()));
        let song = journal.files[media].staged.clone();
        for &i in ids.iter().filter(|&&i| i != media) {
            let suffix = side_suffix(&journal.files[i].staged, &song).unwrap_or_default();
            set = set.side(new_file(journal, i, beside(&target, &suffix)));
        }
        self.unmark(journal, &ids)?;
        self.may_go_on(journal)?;
        fault::at(Point::Change {
            after: false,
            files: &ids,
            removes: false,
        })?;
        match pubs::publish_set(&set, &self.settings(hold_place, false)) {
            Ok(done) => {
                for &i in &ids {
                    let src = source(journal, i);
                    if let Some(p) = done.published.iter().find(|p| p.temp == src) {
                        journal.files[i].result = FileResult::Moved {
                            to: relative(&journal.library_root, &p.final_name),
                        };
                        continue;
                    }
                    match done.skipped.iter().find(|s| s.temp == src).map(|s| &s.why) {
                        Some(pubs::SkipReason::Failed { .. }) => {
                            set_left(journal, i, "it failed its check");
                        }
                        Some(pubs::SkipReason::MediaFailed) => {
                            set_left(journal, i, "its song failed its check");
                        }
                        Some(pubs::SkipReason::NotPublished { why }) => {
                            let why = why.clone();
                            failed(journal, i, &beside_or(&wanted, journal, media, i), &why);
                        }
                        other => {
                            let why = format!("{other:?}");
                            failed(journal, i, &beside_or(&wanted, journal, media, i), &why);
                        }
                    }
                }
            }
            // Part of the set may be in the library all the same.
            Err(e) => {
                let why = e.to_string();
                for &i in &ids {
                    let at = beside_or(&wanted, journal, media, i);
                    failed(journal, i, &at, &why);
                }
            }
        }
        self.changed(journal, &ids, false)
    }

    /// Side files for a song already in the library at `song_to`. Never
    /// numbered on their own: a number would name them after another song.
    fn add_sides(
        &self,
        journal: &mut RunJournal,
        staged_song: &Path,
        sides: &[usize],
        song_to: &Path,
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) -> Result<(), Stop> {
        for &i in sides {
            if journal.files[i].result != FileResult::Waiting {
                continue;
            }
            if journal.files[i].verdict == SavedVerdict::Failed {
                set_left(journal, i, "it failed its check");
                continue;
            }
            let suffix = side_suffix(&journal.files[i].staged, staged_song).unwrap_or_default();
            let to = beside(song_to, &suffix);
            let src = journal.staging_dir.join(&journal.files[i].staged);
            let Some(there) = existing_name(&journal.library_root, &to) else {
                self.publish(journal, i, &to, hold_place)?;
                continue;
            };
            match same_content(&src, &journal.library_root.join(&there)) {
                Ok(true) => self.discard_same(journal, i, &src, &there)?,
                Ok(false) => set_left(
                    journal,
                    i,
                    &format!(
                        "a different file is already at {}, so both were kept",
                        there.display()
                    ),
                ),
                Err(Cannot::CloudOnly) => set_left(
                    journal,
                    i,
                    &format!(
                        "{} is only in the cloud, so both were kept",
                        there.display()
                    ),
                ),
                Err(Cannot::Read(e)) => set_retry(
                    journal,
                    i,
                    &format!("{} could not be compared with it: {e}", there.display()),
                ),
            }
        }
        Ok(())
    }

    /// The library has this one already, if it still holds up.
    fn duplicate(
        &self,
        journal: &mut RunJournal,
        file: usize,
        sides: &[usize],
        existing: &Path,
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) -> Result<(), Stop> {
        // A stop may have come after it was removed, or after it was decided
        // to publish it instead.
        let wanted = journal.files[file].wanted.clone();
        find_after_stop(journal, file, &wanted);
        let src = journal.staging_dir.join(&journal.files[file].staged);
        let old = journal.library_root.join(existing);
        if journal.files[file].result == FileResult::Waiting && is_plain_file(&src) {
            self.start(journal, &[file])?;
            if self.still_the_same(journal, file, &src, existing) {
                let new = pubs::NewFile::new(&src, &old, core_verdict(journal.files[file].verdict));
                self.discard(journal, file, &new, &old, existing)?;
            }
        }
        match journal.files[file].result.clone() {
            FileResult::Discarded { same_as } => {
                let song = journal.files[file].staged.clone();
                find_sides(journal, &song, sides, &same_as);
                self.start(journal, sides)?;
                self.add_sides(journal, &song, sides, &same_as, hold_place)
            }
            // Not a duplicate after all (or published before a stop): the new
            // one goes in under its own name, numbered if that is taken.
            FileResult::Waiting | FileResult::Moved { .. } => {
                self.set(journal, file, sides, hold_place)
            }
            result => {
                stay_with_song(journal, sides, &result, "its song could not be matched up");
                Ok(())
            }
        }
    }

    /// Removes a staged file the library has at `same`. The record says so
    /// first, so that a stop in between is not taken for a lost file.
    fn discard(
        &self,
        journal: &mut RunJournal,
        i: usize,
        new: &pubs::NewFile,
        old: &Path,
        same: &Path,
    ) -> Result<(), Stop> {
        journal.files[i].discarding = Some(same.to_path_buf());
        self.save_record(journal, false)?;
        fault::at(Point::Change {
            after: false,
            files: &[i],
            removes: true,
        })?;
        match pubs::discard_duplicate(new, old, &pubs::Verdict::Passed) {
            Ok(pubs::DuplicateOutcome::Discarded) => {
                journal.files[i].result = FileResult::Discarded {
                    same_as: same.to_path_buf(),
                };
            }
            Ok(_) => {
                journal.files[i].discarding = None;
                set_retry(
                    journal,
                    i,
                    "the copy it matched is not there, so it was kept",
                );
            }
            Err(e) => {
                journal.files[i].discarding = None;
                set_retry(
                    journal,
                    i,
                    &format!("the unneeded copy could not be removed: {e}"),
                );
            }
        }
        self.changed(journal, &[i], true)
    }

    /// Removes a staged file that is byte for byte what the library has.
    fn discard_same(
        &self,
        journal: &mut RunJournal,
        i: usize,
        src: &Path,
        same: &Path,
    ) -> Result<(), Stop> {
        let old = journal.library_root.join(same);
        // Identical bytes: the library's copy is as good as this one.
        let new = pubs::NewFile::new(src, &old, pubs::Verdict::Passed);
        self.discard(journal, i, &new, &old, same)
    }

    /// Whether the library file makes the staged one unneeded, looking now.
    fn still_the_same(
        &self,
        journal: &RunJournal,
        file: usize,
        src: &Path,
        existing: &Path,
    ) -> bool {
        let old = journal.library_root.join(existing);
        // A second name of the staged file itself is not another copy.
        let another_file = is_plain_file(&old)
            && matches!((src.canonicalize(), old.canonicalize()), (Ok(a), Ok(b)) if a != b)
            && !matches!(
                (pubs::identity_at(src), pubs::identity_at(&old)),
                (Ok(a), Ok(b)) if a == b
            );
        if !another_file
            || !is_safe_relative(existing)
            || pubs::is_cloud_only(&old).unwrap_or(true)
            || old.metadata().map_or(true, |m| m.len() == 0)
        {
            return false;
        }
        match journal.files[file].kind {
            Kind::Media { .. } => {
                (self.same_song)(src, &old) && (self.check_now)(&old) == SavedVerdict::Passed
            }
            // A cover or artist file that is there stays.
            _ => true,
        }
    }

    /// Moves one file in under `to` (numbered never: it is refused instead).
    fn publish(
        &self,
        journal: &mut RunJournal,
        i: usize,
        to: &Path,
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) -> Result<(), Stop> {
        let parent = to.parent().unwrap_or(Path::new(""));
        if let Err(why) = ensure_folder(&journal.library_root, parent) {
            set_retry(journal, i, &why);
            return Ok(());
        }
        let target = journal.library_root.join(to);
        let src = journal.staging_dir.join(&journal.files[i].staged);
        self.unmark(journal, &[i])?;
        fault::at(Point::Change {
            after: false,
            files: &[i],
            removes: false,
        })?;
        match pubs::publish_one(&src, &target, &self.settings(hold_place, false)) {
            Ok(done) => {
                journal.files[i].result = FileResult::Moved {
                    to: relative(&journal.library_root, &done.final_name),
                };
            }
            Err(e) => failed(journal, i, to, &e.to_string()),
        }
        self.changed(journal, &[i], false)
    }

    /// A bigger cover in place of the one that is there.
    fn cover(
        &self,
        journal: &mut RunJournal,
        i: usize,
        to: &Path,
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) -> Result<(), Stop> {
        find_after_stop(journal, i, to);
        self.start(journal, &[i])?;
        if journal.files[i].result != FileResult::Waiting {
            return Ok(());
        }
        let src = journal.staging_dir.join(&journal.files[i].staged);
        let target = journal.library_root.join(to);
        if target.symlink_metadata().is_err() {
            // Nothing to replace any more.
            return self.publish(journal, i, to, hold_place);
        }
        if identical(&src, &target) {
            return self.discard_same(journal, i, &src, to);
        }
        if journal.files[i].verdict != SavedVerdict::Passed {
            set_left(
                journal,
                i,
                "it was not fully checked, so it replaces nothing",
            );
            return Ok(());
        }
        let meant = journal.files[i].replaces.clone();
        match meant.map_or(Ok(false), |(len, sha)| matches_record(&target, len, &sha)) {
            Ok(true) => {}
            Ok(false) => {
                set_left(
                    journal,
                    i,
                    "the file in your library is not the one it was meant to replace",
                );
                return Ok(());
            }
            Err(Cannot::CloudOnly) => {
                set_left(
                    journal,
                    i,
                    "the file in your library is only in the cloud, so it was kept",
                );
                return Ok(());
            }
            Err(Cannot::Read(_)) => {
                set_retry(journal, i, "the file in your library could not be read");
                return Ok(());
            }
        }
        if let Err(why) = self.hold.make() {
            set_retry(journal, i, &why);
            return Ok(());
        }
        self.unmark(journal, &[i])?;
        fault::at(Point::Change {
            after: false,
            files: &[i],
            removes: false,
        })?;
        match pubs::replace_and_hold(
            &src,
            &target,
            &pubs::Verdict::Passed,
            self.save,
            &self.settings(hold_place, true),
        ) {
            Ok(done) => {
                journal.files[i].result = FileResult::Moved {
                    to: relative(&journal.library_root, &done.final_name),
                };
            }
            Err(e) => failed(journal, i, to, &e.to_string()),
        }
        self.changed(journal, &[i], false)
    }

    /// The album record: moved in where there is none. An existing one is
    /// never replaced or numbered, and the new one is never thrown away.
    fn record(
        &self,
        journal: &mut RunJournal,
        i: usize,
        to: &Path,
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) -> Result<(), Stop> {
        find_after_stop(journal, i, to);
        self.start(journal, &[i])?;
        if journal.files[i].result != FileResult::Waiting {
            return Ok(());
        }
        if existing_name(&journal.library_root, to).is_some() {
            journal.files[i].result = FileResult::ToMerge;
            Ok(())
        } else {
            self.publish(journal, i, to, hold_place)
        }
    }

    /// Removes the staged copy of a file already in the library, only when the
    /// two still hold the same bytes (a copy made across drives, or a stop
    /// between moving and tidying).
    fn remove_copied_source(&self, journal: &RunJournal, i: usize) -> Result<(), Stop> {
        let file = &journal.files[i];
        let FileResult::Moved { to } = &file.result else {
            return Ok(());
        };
        let src = journal.staging_dir.join(&file.staged);
        if !identical(&src, &journal.library_root.join(to)) {
            return Ok(());
        }
        fault::at(Point::Change {
            after: false,
            files: &[i],
            removes: false,
        })?;
        if let Err(e) = std::fs::remove_file(&src) {
            log::warn!("could not remove {}: {e}", src.display());
        }
        fault::at(Point::Change {
            after: true,
            files: &[i],
            removes: false,
        })
    }
}

/// The state a run is in once its steps have been gone through, with
/// `remaining` the files still in the run folder.
pub(super) fn settled_state(journal: &RunJournal, remaining: &[PathBuf]) -> RunState {
    let merging = |path: &PathBuf| {
        journal
            .files
            .iter()
            .any(|f| f.result == FileResult::ToMerge && &f.staged == path)
    };
    let has = |want: fn(&FileResult) -> bool| journal.files.iter().any(|f| want(&f.result));
    if has(|r| matches!(r, FileResult::Retry { .. })) {
        RunState::Publishing
    } else if has(|r| matches!(r, FileResult::Left { .. } | FileResult::WithSong { .. }))
        || remaining.iter().any(|p| !merging(p))
    {
        RunState::PublishedWithLeft
    } else if has(|r| matches!(r, FileResult::ToMerge)) {
        RunState::Updating
    } else {
        RunState::Published
    }
}

/// A line for everything really still in the run folder that the record's own
/// lines do not cover, planned or not.
pub(super) fn still_there(journal: &RunJournal, remaining: &[PathBuf]) -> Vec<String> {
    let mut lines = Vec::new();
    for path in remaining {
        match journal.files.iter().find(|f| &f.staged == path) {
            None => lines.push(format!(
                "{} is still in the working folder.",
                path.display()
            )),
            Some(f)
                if matches!(
                    f.result,
                    FileResult::Moved { .. } | FileResult::Discarded { .. } | FileResult::Ignored
                ) =>
            {
                lines.push(format!(
                    "A copy of {} is still in the working folder.",
                    path.display()
                ));
            }
            Some(_) => {}
        }
    }
    lines
}

/// Leaves the side files still waiting where their song stayed.
fn stay_with_song(journal: &mut RunJournal, sides: &[usize], song: &FileResult, why: &str) {
    for &i in sides {
        if journal.files[i].result != FileResult::Waiting {
            continue;
        }
        let why = why.to_string();
        journal.files[i].result = if matches!(song, FileResult::Retry { .. }) {
            FileResult::Retry { why }
        } else {
            FileResult::WithSong { why }
        };
    }
}

/// Makes waiting again what may have passed, and any file no longer in the
/// run folder (it may turn out to be in the library), with the side files that
/// were left only because of their song.
fn look_again(journal: &mut RunJournal, plan: &PublishPlan) {
    for file in &mut journal.files {
        let again = match file.result {
            FileResult::Retry { .. } => true,
            FileResult::Left { .. } => is_gone(&journal.staging_dir.join(&file.staged)),
            _ => false,
        };
        if again {
            file.result = FileResult::Waiting;
        }
    }
    for step in &plan.steps {
        let ids = step.files();
        if ids
            .first()
            .is_some_and(|&i| journal.files[i].result == FileResult::Waiting)
        {
            for &i in &ids[1..] {
                if matches!(journal.files[i].result, FileResult::WithSong { .. }) {
                    journal.files[i].result = FileResult::Waiting;
                }
            }
        }
    }
}

/// Settles whatever a stopped run had already done, changing nothing on disk.
fn find_all(journal: &mut RunJournal, plan: &PublishPlan) {
    for step in &plan.steps {
        let ids = step.files();
        let Some(&first) = ids.first() else {
            continue;
        };
        let wanted = journal.files[first].wanted.clone();
        find_after_stop(journal, first, &wanted);
        let song_at = match &journal.files[first].result {
            FileResult::Moved { to } => to.clone(),
            FileResult::Discarded { same_as } => same_as.clone(),
            _ => wanted,
        };
        let song = journal.files[first].staged.clone();
        if matches!(step, Step::KeepAside { .. }) {
            continue;
        }
        find_sides(journal, &song, &ids[1..], &song_at);
    }
}

/// What a file no step names starts as.
fn unplanned(rel: &Path) -> FileResult {
    if is_never_published(rel) {
        FileResult::Ignored
    } else {
        FileResult::Left {
            why: "nothing was planned for it".into(),
        }
    }
}

/// Removes, from the run folder only, the few files the system and MeedyaDL
/// are known to drop into folders, matched by exact name (our own markers by
/// their exact content too). Anything else stays and is reported.
fn tidy_system_files(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            tidy_system_files(&path);
            continue;
        }
        let name = entry.file_name();
        let ours = marker_files().iter().any(|(marker, content)| {
            name == *marker && std::fs::read(&path).is_ok_and(|b| b == content.as_bytes())
        });
        let system = [".DS_Store", "Thumbs.db", "desktop.ini"]
            .iter()
            .any(|n| name == *n);
        if kind.is_file() && (ours || system) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn set_left(journal: &mut RunJournal, i: usize, why: &str) {
    journal.files[i].result = FileResult::Left { why: why.into() };
}

fn set_retry(journal: &mut RunJournal, i: usize, why: &str) {
    journal.files[i].result = FileResult::Retry { why: why.into() };
}

/// After an error: the file may be in the library all the same, so it is
/// looked for before it is called not moved.
fn failed(journal: &mut RunJournal, i: usize, wanted: &Path, why: &str) {
    find_after_stop(journal, i, wanted);
    if journal.files[i].result == FileResult::Waiting {
        set_retry(journal, i, why);
    }
}

/// Where to look for file `i` of the set whose song is `media`: the song at
/// `wanted`, a side file beside wherever the song really is.
fn beside_or(wanted: &Path, journal: &RunJournal, media: usize, i: usize) -> PathBuf {
    if i == media {
        return wanted.to_path_buf();
    }
    let song_at = match &journal.files[media].result {
        FileResult::Moved { to } => to.as_path(),
        _ => wanted,
    };
    let suffix = side_suffix(&journal.files[i].staged, &journal.files[media].staged);
    beside(song_at, &suffix.unwrap_or_default())
}

fn find_sides(journal: &mut RunJournal, song: &Path, sides: &[usize], song_at: &Path) {
    for &i in sides {
        let suffix = side_suffix(&journal.files[i].staged, song).unwrap_or_default();
        find_after_stop(journal, i, &beside(song_at, &suffix));
    }
}

fn core_verdict(verdict: SavedVerdict) -> pubs::Verdict {
    match verdict {
        SavedVerdict::Passed => pubs::Verdict::Passed,
        SavedVerdict::NotFullyChecked => pubs::Verdict::NotFullyChecked {
            reason: "it was not fully checked".into(),
        },
        SavedVerdict::Failed => pubs::Verdict::Failed {
            reason: "it failed its check".into(),
        },
    }
}

/// Settles a waiting file that a stopped run had already dealt with: removed
/// as a duplicate, or in the library under `wanted` or a numbered form of it.
/// A file that is gone from the run folder is looked for even when the record
/// never said it was started.
fn find_after_stop(journal: &mut RunJournal, i: usize, wanted: &Path) {
    let file = &journal.files[i];
    if file.result != FileResult::Waiting {
        return;
    }
    let src = journal.staging_dir.join(&file.staged);
    let gone = is_gone(&src);
    if !gone && !file.started {
        return;
    }
    if let Some(same) = file.discarding.clone() {
        // Still there: the removal never happened, so it is decided afresh.
        if !gone {
            return;
        }
        if journal.library_root.join(&same).is_file() {
            journal.files[i].result = FileResult::Discarded { same_as: same };
            return;
        }
    }
    let target = journal.library_root.join(wanted);
    let dir = target.parent().unwrap_or(&journal.library_root);
    let (stem, suffix) = name_parts(wanted);
    match locate(file, &src, dir, &stem, &suffix) {
        Located::At(found) | Located::Both(found) => {
            journal.files[i].result = FileResult::Moved {
                to: relative(&journal.library_root, &found),
            };
        }
        // It may be there, so nothing is moved in until that can be told.
        Located::Unknown => set_retry(journal, i, "your library could not be looked at"),
        Located::CloudOnly => set_left(
            journal,
            i,
            "it may be the file in your library that is only in the cloud",
        ),
        Located::Staged | Located::Lost => {}
    }
}

/// Whether the run's file `staged` may be in the library although the record
/// does not say so: a stop or a failed save can leave it in both places. Only
/// looks; not being able to tell counts as yes.
pub(super) fn may_be_in_library(journal: &RunJournal, staged: &Path) -> bool {
    let Some(file) = journal.files.iter().find(|f| f.staged == staged) else {
        return false;
    };
    // Saved before the first change to a file: without it nothing was done.
    if !file.started {
        return false;
    }
    if !journal.can_look() {
        return true;
    }
    let target = journal.library_root.join(&file.wanted);
    let dir = target.parent().unwrap_or(&journal.library_root);
    let (stem, suffix) = name_parts(&file.wanted);
    !matches!(
        locate(file, &journal.staging_dir.join(staged), dir, &stem, &suffix),
        Located::Staged | Located::Lost
    )
}

/// The name standing where `rel` would go, letter case and Unicode form
/// ignored.
pub(super) fn existing_name(library: &Path, rel: &Path) -> Option<PathBuf> {
    if library.join(rel).symlink_metadata().is_ok() {
        return Some(rel.to_path_buf());
    }
    let form = |n: &std::ffi::OsStr| composed(&n.to_string_lossy()).to_lowercase();
    let wanted = form(rel.file_name()?);
    let parent = rel.parent().unwrap_or(Path::new(""));
    std::fs::read_dir(library.join(parent))
        .ok()?
        .flatten()
        .find(|e| form(&e.file_name()) == wanted)
        .map(|e| parent.join(e.file_name()))
}

fn relative(root: &Path, path: &Path) -> PathBuf {
    path.strip_prefix(root)
        .map_or_else(|_| path.to_path_buf(), Path::to_path_buf)
}

/// What the record says happened.
pub(super) fn outcome(journal: &RunJournal) -> Outcome {
    let mut out = Outcome::default();
    for file in &journal.files {
        match &file.result {
            FileResult::Moved { to } => out.renamed.push((file.staged.clone(), to.clone())),
            FileResult::Left { why } | FileResult::WithSong { why } => out.left.push(format!(
                "{} was left in the working folder: {why}.",
                file.staged.display()
            )),
            FileResult::Retry { why } => out.left.push(format!(
                "{} was not moved in yet and will be tried again: {why}.",
                file.staged.display()
            )),
            FileResult::ToMerge => out.to_merge.push(file.staged.clone()),
            FileResult::KeptAside { .. } => out.kept.push(format!(
                "{} failed its check and was kept, not put in your library.",
                file.staged.display()
            )),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests;
