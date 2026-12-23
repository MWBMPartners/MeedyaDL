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
//   - the run record is saved before a file's first change and after its last,
//     and after a stop a file is recognised by its content, never by its name;
//   - a file is replaced only while it is still the one the plan was made for,
//     and replacing songs is not supported yet;
//   - one file that cannot be handled is left where it is, with the reason,
//     and the others carry on;
//   - the run counts as published only when nothing stayed behind.
//
// NOT CALLED by the live download path yet: the download route still writes
// straight into the library (`RunFolder::resolve` is always in place), see
// decision D-155. Tested on temporary folders.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use meedya_core::metadata::publish as pubs;
use meedya_core::metadata::SaveSettings;

use super::journal::{
    fingerprint, identity_or_unknown, is_safe_relative, Blocked, FileProgress, FileResult,
    RunJournal, RunLock, RunState, RUN_JOURNAL_VERSION,
};
use super::plan::{side_suffix, Kind, PublishPlan, SavedVerdict, StagedFile, Step};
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
    /// Whether a staged song and a library song are the same, from both files'
    /// tags read now: same ID, Clean/Explicit and format.
    pub same_song: &'a dyn Fn(&Path, &Path) -> bool,
    /// Checks a library file now.
    pub check_now: &'a dyn Fn(&Path) -> SavedVerdict,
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
                result: FileResult::Left {
                    why: "nothing was planned for it".into(),
                },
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
    journal.files = files;
    journal.plan = Some(plan);
    journal.state = RunState::ReadyToPublish;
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
        if plan
            .steps
            .iter()
            .any(|s| matches!(s, Step::ReplaceMedia { .. }))
        {
            return Err("Replacing songs that are already there is not supported yet.".into());
        }
        journal.state = RunState::Publishing;
        journal.save(self.journal_dir)?;
        let place = self.hold.as_core();
        let hold_place = move |_: &Path| Some(place.clone());
        for step in &plan.steps {
            let ids = step.files();
            if ids.iter().any(|&i| i >= journal.files.len()) {
                return Err("This download's record does not match its plan.".into());
            }
            if ids
                .iter()
                .any(|&i| journal.files[i].result == FileResult::Waiting)
            {
                if !journal.drives_present() {
                    return Ok(RunResult::Blocked(Blocked::DriveAway));
                }
                self.one_step(journal, step, &hold_place)?;
                journal.save(self.journal_dir)?;
            }
            // Only now, with the result saved, may a copied source go. Also
            // finishes this for a run stopped just after saving.
            for i in ids {
                remove_copied_source(journal, i);
            }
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

    /// Does one step and records what became of each of its files. Only a
    /// record that cannot be saved is an error.
    fn one_step(
        &self,
        journal: &mut RunJournal,
        step: &Step,
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) -> Result<(), String> {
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
                for &i in files {
                    set_left(journal, i, why);
                }
                Ok(())
            }
            // Refused before anything moved.
            Step::ReplaceMedia { .. } => Ok(()),
        }
    }

    /// Before the first change to any of `ids`: says so in the record, and
    /// settles those that are no longer there to be changed.
    fn start(&self, journal: &mut RunJournal, ids: &[usize]) -> Result<(), String> {
        for &i in ids {
            if journal.files[i].result != FileResult::Waiting {
                continue;
            }
            if is_plain_file(&journal.staging_dir.join(&journal.files[i].staged)) {
                journal.files[i].started = true;
            } else {
                set_left(
                    journal,
                    i,
                    "it is no longer in the working folder, and where it went is not known",
                );
            }
        }
        journal.save(self.journal_dir)
    }

    /// A song (or a lone file) and its side files.
    fn set(
        &self,
        journal: &mut RunJournal,
        media: usize,
        sides: &[usize],
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) -> Result<(), String> {
        let wanted = journal.files[media].wanted.clone();
        find_after_stop(journal, media, &wanted);
        // Side files follow whatever name the song really got.
        let moved_to = match &journal.files[media].result {
            FileResult::Moved { to } => Some(to.clone()),
            _ => None,
        };
        let song = journal.files[media].staged.clone();
        if let Some(to) = &moved_to {
            for &i in sides {
                let suffix = side_suffix(&journal.files[i].staged, &song).unwrap_or_default();
                find_after_stop(journal, i, &beside(to, &suffix));
            }
        }
        let ids: Vec<usize> = [&[media][..], sides].concat();
        self.start(journal, &ids)?;
        match (&journal.files[media].result, moved_to) {
            (FileResult::Waiting, _) => {
                self.publish_together(journal, media, sides, hold_place);
            }
            (FileResult::Moved { .. }, Some(to)) => {
                self.add_sides(journal, &song, sides, &to, hold_place);
            }
            _ => {
                for &i in sides {
                    if journal.files[i].result == FileResult::Waiting {
                        set_left(journal, i, "its song could not be moved in");
                    }
                }
            }
        }
        Ok(())
    }

    /// Publishes a song and the side files still waiting as one set, so that
    /// all their names are free or all take the same number.
    fn publish_together(
        &self,
        journal: &mut RunJournal,
        media: usize,
        sides: &[usize],
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) {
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
                set_left(journal, i, &why);
            }
            return;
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
            discard_same(journal, media, &src, &wanted);
            return;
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
        match pubs::publish_set(&set, &self.settings(hold_place, false)) {
            Ok(done) => {
                for i in ids {
                    let src = source(journal, i);
                    if let Some(p) = done.published.iter().find(|p| p.temp == src) {
                        journal.files[i].result = FileResult::Moved {
                            to: relative(&journal.library_root, &p.final_name),
                        };
                        continue;
                    }
                    let why = match done.skipped.iter().find(|s| s.temp == src).map(|s| &s.why) {
                        Some(pubs::SkipReason::Failed { .. }) => "it failed its check".to_string(),
                        Some(pubs::SkipReason::MediaFailed) => "its song failed its check".into(),
                        Some(pubs::SkipReason::NotPublished { why }) => why.clone(),
                        Some(other) => format!("{other:?}"),
                        None => "it was not published".into(),
                    };
                    set_left(journal, i, &why);
                }
            }
            Err(e) => {
                let why = e.to_string();
                for i in ids {
                    set_left(journal, i, &why);
                }
            }
        }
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
    ) {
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
            match existing_name(&journal.library_root, &to) {
                Some(there) if identical(&src, &journal.library_root.join(&there)) => {
                    discard_same(journal, i, &src, &there);
                }
                Some(there) => set_left(
                    journal,
                    i,
                    &format!(
                        "a different file is already at {}, so both were kept",
                        there.display()
                    ),
                ),
                None => {
                    journal.files[i].result = self.publish(journal, &src, &to, hold_place);
                }
            }
        }
    }

    /// The library has this one already, if it still holds up.
    fn duplicate(
        &self,
        journal: &mut RunJournal,
        file: usize,
        sides: &[usize],
        existing: &Path,
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) -> Result<(), String> {
        let ids: Vec<usize> = [&[file][..], sides].concat();
        let src = journal.staging_dir.join(&journal.files[file].staged);
        let old = journal.library_root.join(existing);
        if journal.files[file].result == FileResult::Waiting && is_plain_file(&src) {
            // A stop may have come after it was decided to publish it.
            let wanted = journal.files[file].wanted.clone();
            find_after_stop(journal, file, &wanted);
            if journal.files[file].result == FileResult::Waiting {
                self.start(journal, &[file])?;
                if self.still_the_same(journal, file, &src, existing) {
                    let new =
                        pubs::NewFile::new(&src, &old, core_verdict(journal.files[file].verdict));
                    match pubs::discard_duplicate(&new, &old, &pubs::Verdict::Passed) {
                        Ok(pubs::DuplicateOutcome::Discarded) => {
                            journal.files[file].result = FileResult::Discarded {
                                same_as: existing.to_path_buf(),
                            };
                        }
                        Ok(_) => {}
                        Err(e) => set_left(
                            journal,
                            file,
                            &format!("the unneeded copy could not be removed: {e}"),
                        ),
                    }
                }
            }
        }
        match journal.files[file].result.clone() {
            FileResult::Discarded { same_as } => {
                let song = journal.files[file].staged.clone();
                for &i in sides {
                    let suffix = side_suffix(&journal.files[i].staged, &song).unwrap_or_default();
                    find_after_stop(journal, i, &beside(&same_as, &suffix));
                }
                self.start(journal, sides)?;
                self.add_sides(journal, &song, sides, &same_as, hold_place);
                Ok(())
            }
            // Not a duplicate after all (or published before a stop): the new
            // one goes in under its own name, numbered if that is taken.
            FileResult::Waiting | FileResult::Moved { .. } => {
                self.set(journal, file, sides, hold_place)
            }
            _ => {
                for &i in &ids {
                    if journal.files[i].result == FileResult::Waiting {
                        set_left(journal, i, "its song could not be matched up");
                    }
                }
                Ok(())
            }
        }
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

    /// A bigger cover in place of the one that is there.
    fn cover(
        &self,
        journal: &mut RunJournal,
        i: usize,
        to: &Path,
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) -> Result<(), String> {
        find_after_stop(journal, i, to);
        self.start(journal, &[i])?;
        if journal.files[i].result != FileResult::Waiting {
            return Ok(());
        }
        let src = journal.staging_dir.join(&journal.files[i].staged);
        let target = journal.library_root.join(to);
        if target.symlink_metadata().is_err() {
            // Nothing to replace any more.
            journal.files[i].result = self.publish(journal, &src, to, hold_place);
            return Ok(());
        }
        if identical(&src, &target) {
            discard_same(journal, i, &src, to);
            return Ok(());
        }
        if journal.files[i].verdict != SavedVerdict::Passed {
            set_left(
                journal,
                i,
                "it was not fully checked, so it replaces nothing",
            );
            return Ok(());
        }
        if !journal.files[i]
            .replaces
            .as_ref()
            .is_some_and(|(len, sha)| matches_record(&target, *len, sha))
        {
            set_left(
                journal,
                i,
                "the file in your library is not the one it was meant to replace",
            );
            return Ok(());
        }
        if let Err(why) = self.hold.make() {
            set_left(journal, i, &why);
            return Ok(());
        }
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
            Err(e) => set_left(journal, i, &e.to_string()),
        }
        Ok(())
    }

    /// The album record: moved in where there is none. An existing one is
    /// never replaced or numbered, and the new one is never thrown away.
    fn record(
        &self,
        journal: &mut RunJournal,
        i: usize,
        to: &Path,
        hold_place: &pubs::HoldPlaceFn<'_>,
    ) -> Result<(), String> {
        find_after_stop(journal, i, to);
        self.start(journal, &[i])?;
        if journal.files[i].result != FileResult::Waiting {
            return Ok(());
        }
        if existing_name(&journal.library_root, to).is_some() {
            set_left(
                journal,
                i,
                "it still has to be merged with the album record in your library",
            );
        } else {
            let src = journal.staging_dir.join(&journal.files[i].staged);
            journal.files[i].result = self.publish(journal, &src, to, hold_place);
        }
        Ok(())
    }
}

fn set_left(journal: &mut RunJournal, i: usize, why: &str) {
    journal.files[i].result = FileResult::Left { why: why.into() };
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

/// For a file a stopped run had started on: whether it is already in the
/// library under `wanted` or a numbered form of it.
fn find_after_stop(journal: &mut RunJournal, i: usize, wanted: &Path) {
    let file = &journal.files[i];
    if !file.started || file.result != FileResult::Waiting {
        return;
    }
    let target = journal.library_root.join(wanted);
    let dir = target.parent().unwrap_or(&journal.library_root);
    let (stem, suffix) = name_parts(wanted);
    let src = journal.staging_dir.join(&file.staged);
    if let Located::At(found) | Located::Both(found) = locate(file, &src, dir, &stem, &suffix) {
        journal.files[i].result = FileResult::Moved {
            to: relative(&journal.library_root, &found),
        };
    }
}

/// The name standing where `rel` would go, letter case ignored.
fn existing_name(library: &Path, rel: &Path) -> Option<PathBuf> {
    if library.join(rel).symlink_metadata().is_ok() {
        return Some(rel.to_path_buf());
    }
    let wanted = rel.file_name()?.to_string_lossy().to_lowercase();
    let parent = rel.parent().unwrap_or(Path::new(""));
    std::fs::read_dir(library.join(parent))
        .ok()?
        .flatten()
        .find(|e| e.file_name().to_string_lossy().to_lowercase() == wanted)
        .map(|e| parent.join(e.file_name()))
}

/// Removes a staged file that is byte for byte what the library has at `same`.
fn discard_same(journal: &mut RunJournal, i: usize, src: &Path, same: &Path) {
    let old = journal.library_root.join(same);
    let new = pubs::NewFile::new(src, &old, pubs::Verdict::Passed);
    // Identical bytes: the library's copy is as good as this one.
    match pubs::discard_duplicate(&new, &old, &pubs::Verdict::Passed) {
        Ok(pubs::DuplicateOutcome::Discarded) => {
            journal.files[i].result = FileResult::Discarded {
                same_as: same.to_path_buf(),
            };
        }
        Ok(_) => set_left(journal, i, "both copies were kept"),
        Err(e) => set_left(
            journal,
            i,
            &format!("the unneeded copy could not be removed: {e}"),
        ),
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
