// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Carrying out a publish plan (#1448 S4d).
// ========================================
//
// Takes the plan the pure planner made (`plan.rs`) and moves the finished
// files from the run folder into the library, one at a time, through the
// shared library's own publishing code (`publish_one`, `replace_and_hold`).
//
// The rules that keep files safe:
//   - nothing is done while the run folder or the library is away, and the
//     library folder is never created;
//   - the run record is saved before a file's first change and after its last,
//     and after a stop a file is recognised by its content, never by its name;
//   - a file is replaced only while it is still the one the plan was made for;
//   - one file that cannot be handled is left where it is, with the reason,
//     and the others carry on;
//   - the run counts as published only when nothing stayed behind.
//
// NOT CALLED by the live download path yet: the download route still writes
// straight into the library (`RunFolder::resolve` is always in place), see
// decision D-155. Tested on temporary folders.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use meedya_core::metadata::publish as pubs;
use meedya_core::metadata::SaveSettings;

use super::journal::{
    fingerprint, identity_or_unknown, is_safe_relative, Blocked, FileProgress, FileResult,
    RunJournal, RunLock, RunState, RUN_JOURNAL_VERSION,
};
use super::plan::{DiscardWhy, PublishPlan, SavedVerdict, Step};
use crate::services::held_files::{HoldWhere, WriteStore};

mod locate;
use locate::{identical, is_plain_file, locate, matches_record, Located};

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
    /// Looked at before the first file only: once one has moved, the run is
    /// finished.
    pub cancel: Option<&'a AtomicBool>,
}

fn step_source(step: &Step) -> &Path {
    match step {
        Step::Publish { from, .. }
        | Step::PublishBeside { from, .. }
        | Step::ReplaceAndHold { from, .. }
        | Step::Discard { from, .. } => from,
    }
}

fn step_target(step: &Step) -> Option<&Path> {
    match step {
        Step::Publish { to, .. }
        | Step::PublishBeside { to, .. }
        | Step::ReplaceAndHold { to, .. } => Some(to),
        Step::Discard { existing, .. } => existing.as_deref(),
    }
}

/// Puts `plan` into the record with the facts of every file it names, ready to
/// be carried out. Refused once any file has been touched.
///
/// # Errors
///
/// A plain message when the plan is unsafe or cannot replace the earlier one.
pub fn set_plan(
    journal: &mut RunJournal,
    plan: PublishPlan,
    verdicts: &HashMap<PathBuf, SavedVerdict>,
) -> Result<(), String> {
    if !journal.nothing_moved() {
        return Err("Files of this download have already moved, so its plan stays.".into());
    }
    let mut files = Vec::with_capacity(plan.steps.len());
    for step in &plan.steps {
        let from = step_source(step);
        let target = step_target(step);
        if !is_safe_relative(from) || target.is_some_and(|t| !is_safe_relative(t)) {
            return Err(format!("{} is not a safe file name.", from.display()));
        }
        let path = journal.staging_dir.join(from);
        let readable = is_plain_file(&path);
        let replaces = match step {
            Step::ReplaceAndHold { to, .. } => {
                let old = journal.library_root.join(to);
                // A cloud-only file is not opened, so it is never replaced.
                if is_plain_file(&old) && !pubs::is_cloud_only(&old).unwrap_or(true) {
                    old.metadata()
                        .ok()
                        .zip(fingerprint(&old).ok())
                        .map(|(m, f)| (m.len(), f))
                } else {
                    None
                }
            }
            _ => None,
        };
        files.push(FileProgress {
            staged: from.to_path_buf(),
            len: path.metadata().map_or(0, |m| m.len()),
            identity: identity_or_unknown(&path),
            sha256: if readable {
                fingerprint(&path).unwrap_or_default()
            } else {
                String::new()
            },
            verdict: verdicts.get(from).copied().unwrap_or_default(),
            kind: Default::default(),
            wanted: target.unwrap_or(from).to_path_buf(),
            replaces,
            started: false,
            result: FileResult::Waiting,
        });
    }
    journal.files = files;
    journal.plan = Some(plan);
    journal.state = RunState::ReadyToPublish;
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

/// Whether any file (of any sort, shortcuts included) is left under `dir`.
/// An unreadable folder counts as holding one.
fn holds_a_file(dir: &Path) -> bool {
    match std::fs::read_dir(dir) {
        Ok(entries) => entries.into_iter().any(|e| {
            e.map_or(true, |e| {
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    holds_a_file(&e.path())
                } else {
                    true
                }
            })
        }),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

/// Removes `dir` and the empty folders inside it, never a file and never
/// through a shortcut.
fn remove_empty_tree(dir: &Path) -> std::io::Result<()> {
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
    /// `lock` shows that nobody else is acting on this run.
    ///
    /// # Errors
    ///
    /// A plain message when the record cannot be saved or names something
    /// unsafe. The record keeps its place.
    pub fn run(&self, journal: &mut RunJournal, lock: &RunLock) -> Result<RunResult, String> {
        if lock.run_id() != journal.run_id {
            return Err("The lock held is for another download.".into());
        }
        if journal.version != RUN_JOURNAL_VERSION || journal.machine_id != self.machine_id {
            return Ok(RunResult::Blocked(Blocked::NotOurs));
        }
        if !matches!(
            journal.state,
            RunState::ReadyToPublish | RunState::Publishing
        ) {
            return Ok(RunResult::Done(outcome(journal)));
        }
        let Some(plan) = journal.plan.clone() else {
            return Err("This download's record has no plan.".into());
        };
        let unsafe_name = journal.files.iter().any(|f| {
            !is_safe_relative(&f.staged)
                || !is_safe_relative(&f.wanted)
                || matches!(&f.result, FileResult::Moved { to } if !is_safe_relative(to))
        });
        if unsafe_name {
            return Err("This download's record names something outside its folders.".into());
        }
        // With every file settled there is nothing to look for, so a run
        // folder that is already gone does not matter.
        if journal
            .files
            .iter()
            .any(|f| f.result == FileResult::Waiting)
        {
            if !journal.drives_present() {
                return Ok(RunResult::Blocked(Blocked::DriveAway));
            }
            if journal.nothing_moved() && self.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Ok(RunResult::Blocked(Blocked::Cancelled));
            }
        }
        journal.state = RunState::Publishing;
        journal.save(self.journal_dir)?;
        let place = self.hold.as_core();
        let hold_place = move |_: &Path| Some(place.clone());
        for step in &plan.steps {
            let from = step_source(step);
            let Some(i) = journal.files.iter().position(|f| f.staged == from) else {
                return Err(format!("{} is missing from the record.", from.display()));
            };
            if journal.files[i].result == FileResult::Waiting {
                if !journal.drives_present() {
                    return Ok(RunResult::Blocked(Blocked::DriveAway));
                }
                self.one_file(journal, i, step, &hold_place)?;
                journal.save(self.journal_dir)?;
            }
            // Only now, with the result saved, may a copied source go. Also
            // finishes this for a run stopped just after saving.
            remove_copied_source(journal, i);
        }
        journal.state = if holds_a_file(&journal.staging_dir)
            || journal.files.iter().any(|f| {
                !matches!(
                    f.result,
                    FileResult::Moved { .. } | FileResult::Discarded { .. }
                )
            }) {
            RunState::PublishedWithLeft
        } else {
            RunState::Published
        };
        journal.save(self.journal_dir)?;
        if journal.state == RunState::Published {
            let _ = remove_empty_tree(&journal.staging_dir);
        }
        Ok(RunResult::Done(outcome(journal)))
    }

    /// Does one file and records what became of it. Only a record that cannot
    /// be saved is an error.
    fn one_file(
        &self,
        journal: &mut RunJournal,
        i: usize,
        step: &Step,
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) -> Result<(), String> {
        let file = journal.files[i].clone();
        let src = journal.staging_dir.join(&file.staged);
        if file.started {
            // A stop part-way: see how far it got before doing anything.
            if !matches!(step, Step::Discard { .. }) {
                let target = journal.library_root.join(&file.wanted);
                let dir = target.parent().unwrap_or(&journal.library_root);
                let (stem, suffix) = name_parts(&file.wanted);
                match locate(&file, &src, dir, &stem, &suffix) {
                    Located::At(found) | Located::Both(found) => {
                        journal.files[i].result = FileResult::Moved {
                            to: relative(&journal.library_root, &found),
                        };
                        return Ok(());
                    }
                    Located::Staged | Located::Lost => {}
                }
            }
        }
        if !is_plain_file(&src) {
            journal.files[i].result = FileResult::Left {
                why: "it is no longer in the working folder, and where it went is not known".into(),
            };
            return Ok(());
        }
        if !file.started {
            journal.files[i].started = true;
            journal.save(self.journal_dir)?;
        }
        journal.files[i].result = match step {
            Step::Publish { to, .. } | Step::PublishBeside { to, .. } => {
                self.publish(journal, &src, to, hold_place)
            }
            Step::ReplaceAndHold { to, .. } => self.replace(journal, &file, &src, to, hold_place),
            Step::Discard { existing, why, .. } => {
                discard(journal, &src, existing.as_deref(), *why)
            }
        };
        Ok(())
    }

    fn publish(
        &self,
        journal: &RunJournal,
        src: &Path,
        to: &Path,
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) -> FileResult {
        let parent = to.parent().unwrap_or(Path::new(""));
        if let Err(why) = ensure_folder(&journal.library_root, parent) {
            return FileResult::Left { why };
        }
        let target = journal.library_root.join(to);
        match pubs::publish_one(src, &target, &self.settings(hold_place, false)) {
            Ok(done) => FileResult::Moved {
                to: relative(&journal.library_root, &done.final_name),
            },
            Err(e) => FileResult::Left { why: e.to_string() },
        }
    }

    fn replace(
        &self,
        journal: &RunJournal,
        file: &FileProgress,
        src: &Path,
        to: &Path,
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) -> FileResult {
        let target = journal.library_root.join(to);
        if target.symlink_metadata().is_err() {
            // Nothing to replace any more.
            return self.publish(journal, src, to, hold_place);
        }
        let left = |why: &str| FileResult::Left { why: why.into() };
        if file.verdict != SavedVerdict::Passed {
            return left("it was not fully checked, so it replaces nothing");
        }
        if !file
            .replaces
            .as_ref()
            .is_some_and(|(len, sha)| matches_record(&target, *len, sha))
        {
            return left("the file in your library is not the one it was meant to replace");
        }
        if let Err(why) = self.hold.make() {
            return FileResult::Left { why };
        }
        match pubs::replace_and_hold(
            src,
            &target,
            &pubs::Verdict::Passed,
            self.save,
            &self.settings(hold_place, true),
        ) {
            Ok(done) => FileResult::Moved {
                to: relative(&journal.library_root, &done.final_name),
            },
            Err(e) => FileResult::Left { why: e.to_string() },
        }
    }
}

/// Throws away a staged file the library does not need, looking at the
/// library's copy again just now.
fn discard(
    journal: &RunJournal,
    src: &Path,
    existing: Option<&Path>,
    why: DiscardWhy,
) -> FileResult {
    let there = existing.is_some_and(|e| {
        let lib_file = journal.library_root.join(e);
        match why {
            DiscardWhy::TrueDuplicate => identical(src, &lib_file),
            DiscardWhy::AlreadyThere => {
                is_plain_file(&lib_file) && lib_file.metadata().is_ok_and(|m| m.len() > 0)
            }
        }
    });
    let Some(existing) = existing.filter(|_| there) else {
        return FileResult::Left {
            why: "the copy it matched is not in your library, so it was kept".into(),
        };
    };
    match std::fs::remove_file(src) {
        Ok(()) => FileResult::Discarded {
            same_as: existing.to_path_buf(),
        },
        Err(e) => FileResult::Left {
            why: format!("the unneeded copy could not be removed: {e}"),
        },
    }
}

/// Removes the staged copy of a file already in the library, only when the two
/// still hold the same bytes (a copy made across drives, or a stop between
/// moving and tidying).
fn remove_copied_source(journal: &RunJournal, i: usize) {
    let file = &journal.files[i];
    if let FileResult::Moved { to } = &file.result {
        let src = journal.staging_dir.join(&file.staged);
        if identical(&src, &journal.library_root.join(to)) {
            if let Err(e) = std::fs::remove_file(&src) {
                log::warn!("could not remove {}: {e}", src.display());
            }
        }
    }
}

fn relative(root: &Path, path: &Path) -> PathBuf {
    path.strip_prefix(root)
        .map_or_else(|_| path.to_path_buf(), Path::to_path_buf)
}

/// What the record says happened.
fn outcome(journal: &RunJournal) -> Outcome {
    let mut out = Outcome::default();
    for file in &journal.files {
        match &file.result {
            FileResult::Moved { to } => out.renamed.push((file.staged.clone(), to.clone())),
            FileResult::Left { why } => out.left.push(format!(
                "{} was left in the working folder: {why}.",
                file.staged.display()
            )),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests;
