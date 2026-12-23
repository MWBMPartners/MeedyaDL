// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Bringing records up to date after files are published (#1448 S4e).
// ================================================================
//
// Everything written before publishing names a path in the run folder. Once
// the files are in the library, this points those records at them, in order:
//
//   1. the notes of tag changes still to be saved;
//   2. pending repairs, checks and subtitles;
//   3. the app's own check results;
//   4. the album record: merged into the library's, or, when it was moved in,
//      its file names brought up to the names the files really got;
//   5. the download history.
//
// The queue's own path is set by the caller ([`apply_to_queue`]).
//
// The rules:
//   - a record that cannot be read, or was written by a newer MeedyaDL, is
//     left exactly as it is, said, and tried again at the next start. Only an
//     album record in the library that is damaged for good is given another
//     name, unchanged, so that the new one can take its place;
//   - a stored file fact is refreshed only where the library file is shown to
//     hold what was published and the record described that file;
//   - every step can be done again after a stop;
//   - every write goes through the record's own lock and an atomic write;
//   - no media file is changed. The only file removed is a staged album
//     record, after its content is in the library's.
//
// Called through `live` and `recover`; no download takes this route yet (decision D-155).

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use meedya_core::metadata::publish as pubs;

use super::journal::{
    fingerprint, identity_or_unknown, is_safe_relative, Blocked, FileProgress, FileResult,
    RunJournal, RunLock, RunState, RUN_JOURNAL_VERSION,
};
use super::plan::{Kind, Step};
use super::publish::{
    existing_name, files_left, outcome, remove_empty_tree, settled_state, still_there,
};
use crate::models::manifest::{put_check, ManifestFile, ManifestSource};
use crate::services::check_records::{self, AppCheckRecord};
use crate::services::download_queue::{lock_manifest_writes, repair, DownloadQueue};
use crate::services::history_service;
use crate::utils::atomic_write::atomic_write_json;
use crate::utils::tag_save::{file_facts, Relocated, Store};

/// The album record's layout this version understands.
const MANIFEST_VERSION: u32 = 1;

/// What applying needs from the app.
pub(crate) struct Context<'a> {
    /// The app data folder (repairs, check results, history).
    pub data_dir: &'a Path,
    /// Where the run records live.
    pub journal_dir: &'a Path,
    /// This computer's name; another computer's run is never touched.
    pub machine_id: &'a str,
    /// The notes of saves to try again (`tag_save::notes_store`).
    pub notes: &'a Store,
}

/// What applying did.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Report {
    /// Set when nothing was done at all.
    pub blocked: Option<Blocked>,
    /// Steps that failed; the run is applied again at a later start.
    pub retry: Vec<String>,
    /// Things worth saying that trying again would not change.
    pub notes: Vec<String>,
    /// Files still in the run folder, said every time.
    pub left: Vec<String>,
    /// Where the download now is, and whether that is a folder.
    pub output: Option<(PathBuf, bool)>,
}

/// Brings the records of one run up to date. Call from a blocking thread. A
/// run still `Publishing` gets the records of what has moved; its album
/// record, its history and its queue path wait.
///
/// # Errors
///
/// Only when the run record itself cannot be saved, names something unsafe,
/// or the lock is another run's.
pub(crate) fn run(
    ctx: &Context<'_>,
    journal: &mut RunJournal,
    lock: &RunLock,
) -> Result<Report, String> {
    if lock.run_id() != journal.run_id {
        return Err("The lock held is for another download.".into());
    }
    let mut report = Report::default();
    if journal.version != RUN_JOURNAL_VERSION || journal.machine_id != ctx.machine_id {
        report.blocked = Some(Blocked::NotOurs);
        return Ok(report);
    }
    if !matches!(
        journal.state,
        RunState::Publishing
            | RunState::Updating
            | RunState::Published
            | RunState::PublishedWithLeft
    ) {
        return Ok(report);
    }
    let unsafe_name = journal.files.iter().any(|f| {
        !is_safe_relative(&f.staged)
            || !is_safe_relative(&f.wanted)
            || matches!(&f.result, FileResult::Moved { to } if !is_safe_relative(to))
    });
    if unsafe_name {
        return Err("This download's record names something outside its folders.".into());
    }
    if !can_apply(journal) {
        report.blocked = Some(Blocked::DriveAway);
        return Ok(report);
    }

    let moves = relocations(journal, &mut report);
    follow_notes(ctx, &moves, &mut report);
    follow_repairs(ctx, journal, &moves, &mut report);
    follow_checks(ctx, &moves, &mut report);
    // The album record and the download's own place wait until nothing more
    // is to move: half a download must not be written down as its place.
    if journal.state != RunState::Publishing {
        albums(ctx, journal, &mut report)?;
        report.output = published_place(journal);
        follow_history(ctx, journal, &mut report);
    }

    let mut remaining = Vec::new();
    files_left(&journal.staging_dir, &journal.staging_dir, &mut remaining);
    report.left = outcome(journal).left;
    report.left.extend(still_there(journal, &remaining));
    if journal.state != RunState::Publishing {
        if report.retry.is_empty() {
            journal.records_updated = true;
            journal.state = settled_state(journal, &remaining);
        } else {
            journal.records_updated = false;
            journal.state = RunState::Updating;
        }
        journal.save(ctx.journal_dir)?;
        if journal.state == RunState::Published && journal.staging_dir.is_dir() {
            // Only empty folders go.
            let _ = remove_empty_tree(&journal.staging_dir);
        }
    }
    Ok(report)
}

/// Sets the queue item's path from a finished [`run`].
pub(crate) fn apply_to_queue(queue: &mut DownloadQueue, journal: &RunJournal, report: &Report) {
    if let Some((place, is_directory)) = &report.output {
        queue.set_published_output(
            &journal.download_id,
            &journal.staging_dir,
            place,
            *is_directory,
        );
    }
}

/// Whether what is on disk can be believed. An emptied run folder is removed
/// by publishing itself, so a `Published` run, or one only waiting to try a
/// record again (`Updating` with no album record left to merge), asks only for
/// its library.
fn can_apply(journal: &RunJournal) -> bool {
    if journal.can_look() {
        return true;
    }
    let gone = matches!(
        journal.staging_dir.symlink_metadata(),
        Err(e) if e.kind() == io::ErrorKind::NotFound
    );
    let emptied = match journal.state {
        RunState::Published => true,
        RunState::Updating => journal
            .files
            .iter()
            .all(|f| f.result != FileResult::ToMerge),
        _ => false,
    };
    emptied
        && gone
        && journal.library_root.is_dir()
        && (journal.library_identity == (0, 0)
            || identity_or_unknown(&journal.library_root) == journal.library_identity
            || journal.files.iter().all(|f| match &f.result {
                FileResult::Moved { to } => journal.library_root.join(to).is_file(),
                _ => true,
            }))
}

/// The facts of the file at `path`, only when it holds what was published
/// and did not change while being read.
fn facts_if_as_published(
    path: &Path,
    file: &FileProgress,
) -> Option<crate::utils::tag_save::FileFacts> {
    if file.sha256.is_empty() || pubs::is_cloud_only(path).unwrap_or(true) {
        return None;
    }
    let before = file_facts(path).ok()?;
    let same = before.len == file.len && fingerprint(path).ok()? == file.sha256;
    (same && file_facts(path).ok()? == before).then_some(before)
}

/// Every file that moved into the library, with its facts then and now.
fn relocations(journal: &RunJournal, report: &mut Report) -> Vec<Relocated> {
    let mut moves = Vec::new();
    for file in &journal.files {
        let FileResult::Moved { to } = &file.result else {
            continue;
        };
        let from = journal.staging_dir.join(&file.staged);
        let to = journal.library_root.join(to);
        match to.symlink_metadata() {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                report.notes.push(format!(
                    "{} is no longer where it was put, so its records were left as they were.",
                    to.display()
                ));
                continue;
            }
            Err(e) => {
                report
                    .retry
                    .push(format!("{} could not be looked at: {e}", to.display()));
                continue;
            }
        }
        let after = facts_if_as_published(&to, file);
        moves.push(Relocated {
            from,
            to,
            before: file.facts,
            after,
        });
    }
    moves
}

fn follow_notes(ctx: &Context<'_>, moves: &[Relocated], report: &mut Report) {
    for moved in moves {
        let _held = crate::utils::file_locks::global().lock_blocking(&moved.to);
        if let Err(why) = ctx.notes.follow(moved) {
            report.retry.push(why);
            // The same list for every file: once is enough.
            break;
        }
    }
}

fn follow_repairs(
    ctx: &Context<'_>,
    journal: &RunJournal,
    moves: &[Relocated],
    report: &mut Report,
) {
    if let Err(why) = repair::relocate(ctx.data_dir, &journal.library_root, moves) {
        report.retry.push(why);
    }
}

fn follow_checks(ctx: &Context<'_>, moves: &[Relocated], report: &mut Report) {
    let pairs: Vec<(PathBuf, PathBuf)> = moves
        .iter()
        .map(|m| (m.from.clone(), m.to.clone()))
        .collect();
    let _manifest_write = lock_manifest_writes();
    if let Err(why) = check_records::relocate(ctx.data_dir, &pairs) {
        report.retry.push(why);
    }
}

fn follow_history(ctx: &Context<'_>, journal: &RunJournal, report: &mut Report) {
    let (Some(id), Some((place, _))) = (&journal.history_id, &report.output) else {
        return;
    };
    if let Err(why) = history_service::set_file_path(ctx.data_dir, id, &journal.staging_dir, place)
    {
        report.retry.push(why);
    }
}

/// Where the download is now: the one song's file, else the folder that holds
/// all of them.
pub(super) fn published_place(journal: &RunJournal) -> Option<(PathBuf, bool)> {
    let at = |media_only: bool| -> Vec<&PathBuf> {
        journal
            .files
            .iter()
            .filter(|f| !media_only || matches!(f.kind, Kind::Media { .. }))
            .filter_map(|f| match &f.result {
                FileResult::Moved { to } => Some(to),
                FileResult::Discarded { same_as } if media_only => Some(same_as),
                _ => None,
            })
            .collect()
    };
    let mut places = at(true);
    if let [one] = places[..] {
        return Some((journal.library_root.join(one), false));
    }
    if places.is_empty() {
        places = at(false);
    }
    let mut folder = places.first()?.parent()?.to_path_buf();
    while !places.iter().all(|p| p.starts_with(&folder)) {
        folder = folder.parent()?.to_path_buf();
    }
    let folder = if folder.as_os_str().is_empty() {
        journal.library_root.clone()
    } else {
        journal.library_root.join(folder)
    };
    Some((folder, true))
}

// ============================================================
// The album record
// ============================================================

/// What became of a file an album record names.
enum Fate {
    /// In the record's own library folder, under this name.
    Here(String),
    /// Somewhere the record cannot name: its result goes to the app's list.
    Elsewhere(PathBuf),
    /// The staged copy was not needed.
    Gone,
}

/// One name of the staged folder.
struct Named {
    fate: Fate,
    /// The staged file's size, to tell its check result from another's.
    len: u64,
}

fn slashed(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// What became of every file under the staged folder of the record at `i`.
fn fates(journal: &RunJournal, i: usize) -> BTreeMap<String, Named> {
    let parent = |p: &Path| p.parent().map(Path::to_path_buf).unwrap_or_default();
    let record = &journal.files[i];
    let (staged_dir, library_dir) = (parent(&record.staged), parent(&record.wanted));
    let mut found = BTreeMap::new();
    for (n, file) in journal.files.iter().enumerate() {
        let Ok(name) = file.staged.strip_prefix(&staged_dir) else {
            continue;
        };
        if n == i {
            continue;
        }
        let fate = match &file.result {
            FileResult::Moved { to } => match to.strip_prefix(&library_dir) {
                Ok(new) => Fate::Here(slashed(new)),
                Err(_) => Fate::Elsewhere(journal.library_root.join(to)),
            },
            FileResult::Left { .. } | FileResult::WithSong { .. } => {
                Fate::Elsewhere(journal.staging_dir.join(&file.staged))
            }
            FileResult::KeptAside { at } => Fate::Elsewhere(at.clone()),
            FileResult::Discarded { .. } => Fate::Gone,
            _ => continue,
        };
        found.insert(
            slashed(name),
            Named {
                fate,
                len: file.len,
            },
        );
    }
    found
}

/// Gives `manifest` (made in the staged folder) the names the files have now.
/// A step whose named files all went drops out of the staged record, so that
/// merging keeps what the library's record says about that step: an empty
/// list would read as "every file", which nothing here showed. A step left
/// with only failures stays, marked not finished, so they are not lost.
/// Returns the check results that have to go to the app's list instead.
fn rename_in(manifest: &mut ManifestFile, names: &BTreeMap<String, Named>) -> Vec<AppCheckRecord> {
    let mut elsewhere = Vec::new();
    let mut checks = Vec::new();
    for mut check in std::mem::take(&mut manifest.checks) {
        match names.get(&check.file).filter(|n| n.len == check.size) {
            None => checks.push(check),
            Some(Named {
                fate: Fate::Here(new),
                ..
            }) => {
                check.file.clone_from(new);
                checks.push(check);
            }
            Some(Named {
                fate: Fate::Elsewhere(path),
                ..
            }) => {
                check.file = crate::services::download_check::file_label(path);
                elsewhere.push(AppCheckRecord {
                    path: path.clone(),
                    check,
                });
            }
            Some(Named {
                fate: Fate::Gone, ..
            }) => {}
        }
    }
    manifest.checks = checks;
    let rename = |files: &mut Vec<String>| {
        *files = std::mem::take(files)
            .into_iter()
            .filter_map(|file| match names.get(&file).map(|n| &n.fate) {
                None => Some(file),
                Some(Fate::Here(new)) => Some(new.clone()),
                Some(_) => None,
            })
            .collect();
    };
    for source in &mut manifest.sources {
        let Some(stages) = source.enrichment.as_mut() else {
            continue;
        };
        stages.retain(|_, record| {
            let named_done = !record.files.is_empty();
            let named_failed = !record.failed_files.is_empty();
            rename(&mut record.files);
            rename(&mut record.failed_files);
            if named_done && record.files.is_empty() {
                record.completed_at = None;
            }
            let nothing_named = record.files.is_empty() && record.failed_files.is_empty();
            !((named_done || named_failed) && nothing_named)
        });
    }
    elsewhere
}

/// Whether everything in `original` is still in `kept`, so that writing
/// `kept` loses nothing. Empty, false and missing count as the same.
fn loses_nothing(original: &serde_json::Value, kept: &serde_json::Value) -> bool {
    use serde_json::Value;
    let empty = |v: &Value| match v {
        Value::Null | Value::Bool(false) => true,
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    };
    match (original, kept) {
        (Value::Object(a), Value::Object(b)) => a
            .iter()
            .all(|(k, v)| b.get(k).map_or_else(|| empty(v), |w| loses_nothing(v, w))),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(v, w)| loses_nothing(v, w))
        }
        _ => original == kept,
    }
}

/// Why an album record was not read.
enum Unread {
    /// It is not an album record any more, and no later try will change that.
    Damaged,
    /// Anything that may pass, or that another version can read.
    Other(String),
}

impl Unread {
    fn why(self, path: &Path) -> String {
        match self {
            Self::Damaged => format!("The album record {} is damaged", path.display()),
            Self::Other(why) => why,
        }
    }
}

/// An album record this version can rewrite without losing anything.
fn read_manifest(path: &Path) -> Result<ManifestFile, Unread> {
    let fail = |e: String| {
        Unread::Other(format!(
            "The album record {} could not be read, so it was left as it is: {e}",
            path.display()
        ))
    };
    let bytes = std::fs::read(path).map_err(|e| fail(e.to_string()))?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| Unread::Damaged)?;
    let manifest: ManifestFile =
        serde_json::from_value(value.clone()).map_err(|e| fail(e.to_string()))?;
    let again = serde_json::to_value(&manifest).map_err(|e| fail(e.to_string()))?;
    if manifest.version != MANIFEST_VERSION || !loses_nothing(&value, &again) {
        return Err(fail("it was written by a newer MeedyaDL".into()));
    }
    Ok(manifest)
}

/// Gives a damaged album record another name beside its own, never one that is
/// taken. Its content is not changed.
fn set_aside(path: &Path) -> Result<PathBuf, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let aside = (1..1000)
        .map(|n| match n {
            1 => path.with_file_name(format!("{name}.damaged")),
            n => path.with_file_name(format!("{name}.damaged-{n}")),
        })
        .find(|p| matches!(p.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound))
        .ok_or("no free name was found for the damaged album record")?;
    std::fs::rename(path, &aside).map_err(|e| {
        format!(
            "The damaged album record {} could not be renamed: {e}",
            path.display()
        )
    })?;
    Ok(aside)
}

/// Adds `records` to the app's list. The caller holds the manifest lock.
fn keep_in_app(data_dir: &Path, records: Vec<AppCheckRecord>) -> Result<(), String> {
    if records.is_empty() {
        return Ok(());
    }
    let mut list = check_records::load(data_dir)?;
    let before = list.clone();
    for record in records {
        match list.iter_mut().find(|r| r.path == record.path) {
            Some(old) => {
                let mut one = vec![old.check.clone()];
                put_check(&mut one, record.check);
                old.check = one.remove(0);
            }
            None => list.push(record),
        }
    }
    if list == before {
        return Ok(());
    }
    check_records::save(data_dir, &list)
}

/// Keeps, for each step, the files an earlier source recorded that the new one
/// does not speak of, so a later download of part of an album does not forget
/// the rest.
fn keep_earlier_files(new: &mut ManifestSource, old: &ManifestSource) {
    let (Some(new), Some(old)) = (new.enrichment.as_mut(), old.enrichment.as_ref()) else {
        return;
    };
    for (stage, record) in new {
        let Some(earlier) = old.get(stage) else {
            continue;
        };
        // Naming no file at all means "not said per file", which is not
        // added to. A record that names only failures is added to.
        let unsaid = record.files.is_empty() && record.failed_files.is_empty();
        if unsaid || earlier.stage_version != record.stage_version {
            continue;
        }
        let named: BTreeSet<String> = record
            .files
            .iter()
            .chain(&record.failed_files)
            .cloned()
            .collect();
        let unnamed = |f: &&String| !named.contains(*f);
        record
            .files
            .extend(earlier.files.iter().filter(unnamed).cloned());
        record
            .failed_files
            .extend(earlier.failed_files.iter().filter(unnamed).cloned());
    }
}

/// Whether every source of `staged` is in `manifest` already, from the same
/// download: a stop fell after the merge was written. Merging again would put
/// back a check result that has been cleared since.
fn already_merged(manifest: &ManifestFile, staged: &ManifestFile) -> bool {
    !staged.sources.is_empty()
        && staged.sources.iter().all(|new| {
            manifest.sources.iter().any(|old| {
                old.platform == new.platform
                    && old.url == new.url
                    && old.codec == new.codec
                    && old.downloaded_at == new.downloaded_at
            })
        })
}

/// Adds `staged` to the library's `manifest`.
fn merge_into(manifest: &mut ManifestFile, staged: ManifestFile) {
    for mut source in staged.sources {
        let same = manifest.sources.iter().find(|s| {
            s.platform == source.platform && s.url == source.url && s.codec == source.codec
        });
        if let Some(old) = same {
            // A later download's account is not put back by an earlier one.
            if old.downloaded_at > source.downloaded_at {
                continue;
            }
            keep_earlier_files(&mut source, old);
        }
        manifest.merge_source(source);
    }
    for check in staged.checks {
        put_check(&mut manifest.checks, check);
    }
}

fn albums(ctx: &Context<'_>, journal: &mut RunJournal, report: &mut Report) -> Result<(), String> {
    let records: Vec<usize> = journal
        .plan
        .iter()
        .flat_map(|p| &p.steps)
        .filter_map(|s| match s {
            Step::MergeRecord { file, .. } if *file < journal.files.len() => Some(*file),
            _ => None,
        })
        .collect();
    let _manifest_write = lock_manifest_writes();
    for i in records {
        match journal.files[i].result.clone() {
            FileResult::ToMerge => merge_record(ctx, journal, i, report)?,
            FileResult::Moved { to } => {
                let names = fates(journal, i);
                let path = journal.library_root.join(to);
                if let Err(why) = rename_moved(ctx, &path, &journal.files[i], &names) {
                    report.retry.push(why);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// An album record that was moved in as it was: give it the files' real names.
///
/// Only while it still holds exactly what was moved in. Once this has changed
/// it, or a later download has written to it, its names are not this run's to
/// change, so doing this again does nothing.
fn rename_moved(
    ctx: &Context<'_>,
    path: &Path,
    moved: &FileProgress,
    names: &BTreeMap<String, Named>,
) -> Result<(), String> {
    let fail = |e: String| {
        format!(
            "The album record {} could not be looked at: {e}",
            path.display()
        )
    };
    if matches!(path.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound) {
        return Ok(());
    }
    if pubs::is_cloud_only(path).map_err(|e| fail(e.to_string()))? {
        return Err(fail("it is not stored on this computer".into()));
    }
    if fingerprint(path).map_err(|e| fail(e.to_string()))? != moved.sha256 {
        return Ok(());
    }
    let mut manifest = match read_manifest(path) {
        Ok(manifest) => manifest,
        // It arrived like that, so there is no name in it to put right.
        Err(Unread::Damaged) => return Ok(()),
        Err(Unread::Other(why)) => return Err(why),
    };
    let before = serde_json::to_value(&manifest).map_err(|e| e.to_string())?;
    let elsewhere = rename_in(&mut manifest, names);
    keep_in_app(ctx.data_dir, elsewhere)?;
    if serde_json::to_value(&manifest).map_err(|e| e.to_string())? == before {
        return Ok(());
    }
    atomic_write_json(path, &manifest, "manifest")
}

/// Merges the staged album record at `i` into the library's, then removes the
/// staged one. The run record says so first, so a stop in between is known and
/// only the removal is left to do.
fn merge_record(
    ctx: &Context<'_>,
    journal: &mut RunJournal,
    i: usize,
    report: &mut Report,
) -> Result<(), String> {
    let source = journal.staging_dir.join(&journal.files[i].staged);
    let wanted = journal.files[i].wanted.clone();
    let there = existing_name(&journal.library_root, &wanted).unwrap_or(wanted);
    let target = journal.library_root.join(&there);
    match source.symlink_metadata() {
        Ok(m) if m.is_file() => {}
        Ok(_) => {
            journal.files[i].result = FileResult::Left {
                why: "it is no longer an ordinary file".into(),
            };
            return Ok(());
        }
        Err(e)
            if e.kind() == io::ErrorKind::NotFound
                && (journal.staging_dir.is_dir() || journal.run_folder_gone()) =>
        {
            journal.files[i].result = if journal.files[i].discarding.is_some() && target.is_file() {
                FileResult::Discarded { same_as: there }
            } else {
                FileResult::Left {
                    why: "it cannot be found".into(),
                }
            };
            return Ok(());
        }
        Err(e) => {
            report
                .retry
                .push(format!("The new album record could not be looked at: {e}"));
            return Ok(());
        }
    }
    if !target.parent().is_some_and(Path::is_dir) {
        journal.files[i].result = FileResult::Left {
            why: "its album folder is no longer in your library".into(),
        };
        return Ok(());
    }
    // Marked already: the merge was written, and only the removal is left.
    let written = journal.files[i].discarding.is_some() && target.is_file();
    if !written && matches!(read_manifest(&source), Err(Unread::Damaged)) {
        journal.files[i].result = FileResult::Left {
            why: "it is damaged".into(),
        };
        return Ok(());
    }
    let mut aside = None;
    let merged = (|| -> Result<(), String> {
        if written {
            return Ok(());
        }
        let mut staged = read_manifest(&source).map_err(|e| e.why(&source))?;
        let elsewhere = rename_in(&mut staged, &fates(journal, i));
        let library = match target.symlink_metadata() {
            Ok(_) => match read_manifest(&target) {
                Ok(library) if already_merged(&library, &staged) => return Ok(()),
                Ok(mut library) => {
                    merge_into(&mut library, staged);
                    library
                }
                Err(Unread::Damaged) => {
                    aside = Some(set_aside(&target)?);
                    staged
                }
                Err(e) => return Err(e.why(&target)),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => staged,
            Err(e) => return Err(format!("The album record could not be looked at: {e}")),
        };
        keep_in_app(ctx.data_dir, elsewhere)?;
        atomic_write_json(&target, &library, "manifest")
    })();
    if let Some(aside) = aside {
        report.notes.push(format!(
            "The album record {} was damaged. It was kept as {}, and a new one takes its place.",
            target.display(),
            aside.display()
        ));
    }
    if let Err(why) = merged {
        report.retry.push(why);
        return Ok(());
    }
    journal.files[i].discarding = Some(there.clone());
    journal.save(ctx.journal_dir)?;
    match std::fs::remove_file(&source) {
        Ok(()) => {
            journal.files[i].result = FileResult::Discarded { same_as: there };
            journal.save(ctx.journal_dir)?;
        }
        Err(e) => report.retry.push(format!(
            "The merged album record could not be removed from the working folder: {e}"
        )),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
