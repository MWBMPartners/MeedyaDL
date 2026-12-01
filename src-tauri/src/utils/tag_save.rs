// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Saving changes to music and video files
// =======================================
//
// The ONLY place in MeedyaDL that calls the shared library's save functions
// (`meedya_core::metadata`). Every change to a file's details goes through
// [`edit_mp4`] or [`write_common`], so that:
//
//   - no file is ever edited in place (the library changes a copy, reads it
//     back, then swaps it in);
//   - a file with several names (hard links) is changed under all of them or
//     under none, with a record kept so an interrupted save can be finished;
//   - a save that fails is remembered, logged, and reported to the person.
//
// Saving does not begin until [`start`] has finished any save an earlier run
// left unfinished.
//
// @see meedya_core::metadata -- the save engine

// A failed save carries everything needed to report it, so the library's
// failure type is large; failures are rare, so its size does not matter.
#![allow(clippy::result_large_err)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use meedya_core::metadata as mm;
use mm::writer::StandardAtoms;
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::models::settings::AppSettings;
use crate::utils::atomic_write::atomic_write_private;
use crate::utils::{platform, working_folders};

/// Temporary files an earlier save left behind are removed only once they are
/// at least this old.
const LEFTOVER_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

/// How many file names one reported line spells out.
const NAMES_SHOWN: usize = 5;

// ============================================================
// What was being saved, and what went wrong
// ============================================================

/// What a save was putting into a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveWhat {
    /// The track and album details.
    Details,
    /// The labels saying which format the file is in.
    FormatLabels,
    /// Details from the iTunes Store.
    ITunesDetails,
    /// The sound fingerprint.
    Fingerprint,
    /// The loudness values.
    Loudness,
    /// Links to the release on other services.
    Links,
    /// The lyrics.
    Lyrics,
    /// The subtitles.
    Subtitles,
    /// The cover picture.
    Cover,
    /// The tempo.
    Tempo,
}

impl SaveWhat {
    /// The words a person reads.
    pub fn plain(self) -> &'static str {
        match self {
            Self::Details => "details",
            Self::FormatLabels => "format labels",
            Self::ITunesDetails => "iTunes details",
            Self::Fingerprint => "the sound fingerprint",
            Self::Loudness => "loudness values",
            Self::Links => "links",
            Self::Lyrics => "lyrics",
            Self::Subtitles => "subtitles",
            Self::Cover => "the cover picture",
            Self::Tempo => "the tempo",
        }
    }
}

/// The kind of trouble a save met.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProblemKind {
    /// Not enough free disk space.
    NoSpace,
    /// Other names (hard links) of the file could not be found.
    NamesNotFound,
    /// An earlier save of the file is unfinished.
    Unfinished,
    /// This save stopped part-way.
    Incomplete,
    /// The file was busy, or the drive did not answer.
    Busy,
    /// The file is only in the cloud.
    CloudOnly,
    /// It could not be saved.
    Failed,
    /// The save went ahead, with a limit of the drive worth knowing about.
    DriveNote,
}

/// One thing to tell the person about a save.
#[derive(Debug, Clone)]
pub struct SaveProblem {
    pub path: PathBuf,
    pub what: SaveWhat,
    pub kind: ProblemKind,
    /// The full explanation, for the activity log.
    pub detail: String,
}

impl SaveProblem {
    pub fn is_no_space(&self) -> bool {
        self.kind == ProblemKind::NoSpace
    }
}

/// Why a file was not saved.
#[derive(Debug, Clone)]
pub enum NotSaved {
    /// Something went wrong; it has been recorded.
    Problem(SaveProblem),
    /// MeedyaDL is closing. Nothing is recorded.
    Cancelled { path: PathBuf },
}

impl NotSaved {
    /// Whether the disk is full, so that saving further files is pointless.
    pub fn is_no_space(&self) -> bool {
        matches!(self, Self::Problem(p) if p.is_no_space())
    }
}

impl std::fmt::Display for NotSaved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Problem(p) => f.write_str(&p.detail),
            Self::Cancelled { path } => {
                write!(f, "saving {} was cancelled", path.display())
            }
        }
    }
}

/// Problems recorded since they were last taken.
static PROBLEMS: Mutex<Vec<SaveProblem>> = Mutex::new(Vec::new());

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn record_problem(problem: SaveProblem) {
    log::warn!(
        "Saving {} into {}: {}",
        problem.what.plain(),
        problem.path.display(),
        problem.detail
    );
    locked(&PROBLEMS).push(problem);
}

/// Hands over every problem recorded so far, and empties the list.
pub fn take_problems() -> Vec<SaveProblem> {
    std::mem::take(&mut *locked(&PROBLEMS))
}

/// The library's failure as the problem to report.
fn not_saved(path: &Path, what: SaveWhat, failure: mm::SaveFailure) -> NotSaved {
    let kind = match &failure {
        mm::SaveFailure::Cancelled { .. } => {
            return NotSaved::Cancelled { path: path.into() };
        }
        _ => match failure.error() {
            Some(mm::SaveError::Incomplete { .. }) => ProblemKind::Incomplete,
            Some(error) => match error.class() {
                mm::FailureClass::NoSpace => ProblemKind::NoSpace,
                mm::FailureClass::NamesNotFound => ProblemKind::NamesNotFound,
                mm::FailureClass::Unfinished => ProblemKind::Unfinished,
                mm::FailureClass::Temporary => ProblemKind::Busy,
                mm::FailureClass::Permanent => ProblemKind::Failed,
                _ => ProblemKind::Failed,
            },
            None => ProblemKind::Failed,
        },
    };
    let problem = SaveProblem {
        path: path.into(),
        what,
        kind,
        detail: failure.to_string(),
    };
    record_problem(problem.clone());
    NotSaved::Problem(problem)
}

// ============================================================
// Plain wording
// ============================================================

/// Up to five of `items`, then "and N more".
fn capped(items: &[String], separator: &str) -> String {
    let mut text = items
        .iter()
        .take(NAMES_SHOWN)
        .cloned()
        .collect::<Vec<_>>()
        .join(separator);
    if items.len() > NAMES_SHOWN {
        text.push_str(&format!(" and {} more", items.len() - NAMES_SHOWN));
    }
    text
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !list.contains(&item) {
        list.push(item);
    }
}

/// One plain line for each kind of problem in `problems`.
pub fn describe(problems: &[SaveProblem]) -> Vec<String> {
    use ProblemKind as K;
    let mut lines = Vec::new();
    for kind in [
        K::NoSpace,
        K::NamesNotFound,
        K::Unfinished,
        K::Incomplete,
        K::Busy,
        K::CloudOnly,
        K::Failed,
        K::DriveNote,
    ] {
        let of_kind: Vec<&SaveProblem> = problems.iter().filter(|p| p.kind == kind).collect();
        if of_kind.is_empty() {
            continue;
        }
        let mut paths: Vec<&Path> = Vec::new();
        let mut names = Vec::new();
        let mut whats = Vec::new();
        let mut notes = Vec::new();
        for problem in &of_kind {
            if !paths.contains(&problem.path.as_path()) {
                paths.push(&problem.path);
                names.push(problem.path.file_name().map_or_else(
                    || problem.path.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                ));
            }
            push_unique(&mut whats, problem.what.plain().to_string());
            push_unique(&mut notes, problem.detail.clone());
        }
        let what = whats.join(", ");
        let files = format!("{} file(s) ({})", paths.len(), capped(&names, ", "));
        lines.push(match kind {
            K::NoSpace => format!(
                "Not enough free disk space to save {what} into {files}; they were left as \
                 they were. Free up space; MeedyaDL tries again next time it saves them."
            ),
            K::NamesNotFound => format!(
                "Could not save {what} into {files}: they have other names (hard links) \
                 MeedyaDL could not find, so they were left as they were; add their folders \
                 under Settings > Advanced > Saving Changes to Files."
            ),
            K::Unfinished => format!(
                "Could not save {what} into {files}; they were left as they were: an earlier \
                 save is unfinished; restart MeedyaDL or the other MeedyaSuite app that \
                 began it."
            ),
            K::Incomplete => format!(
                "Saving {what} into {files} stopped part-way; every name still opens a whole \
                 file; MeedyaDL finishes it when it next starts."
            ),
            K::Busy => format!(
                "Could not save {what} into {files}: busy or the drive did not answer. They \
                 were left as they were; MeedyaDL tries again next time it saves them."
            ),
            K::CloudOnly => format!(
                "Did not save {what} into {files}: they are only in the cloud, so they were \
                 not opened and were left as they were."
            ),
            K::Failed => format!(
                "Could not save {what} into {files}; they were left as they were. See the \
                 activity log."
            ),
            K::DriveNote => capped(&notes, "; "),
        });
    }
    lines
}

// ============================================================
// Settings for a save
// ============================================================

/// The person's choices about saving.
#[derive(Debug, Clone)]
pub struct SaveConfig {
    link_folders: Vec<PathBuf>,
    skip_folders: Vec<PathBuf>,
    retries: mm::RetrySettings,
    keep_modification_time: bool,
    standard: StandardAtoms,
}

fn standard_of(settings: &AppSettings) -> StandardAtoms {
    if settings.save_replace_standard_tags {
        StandardAtoms::Replace
    } else {
        StandardAtoms::Keep
    }
}

impl SaveConfig {
    pub fn from_settings(settings: &AppSettings) -> Self {
        let output = if settings.output_path.is_empty() {
            crate::services::config_service::get_default_output_path().ok()
        } else {
            Some(settings.output_path.clone())
        };
        let mut link_folders: Vec<PathBuf> = output.into_iter().map(PathBuf::from).collect();
        link_folders.extend(
            settings
                .save_link_folders
                .iter()
                .map(PathBuf::from)
                .filter(|p| p.is_absolute() && p.is_dir()),
        );
        let mut skip_folders: Vec<PathBuf> = link_folders
            .iter()
            .flat_map(|root| {
                [
                    root.join(working_folders::STAGING_DIR_NAME),
                    root.join(working_folders::HELD_DIR_NAME),
                ]
            })
            .collect();
        skip_folders.push(if settings.temp_path.is_empty() {
            std::env::temp_dir().join("MeedyaDL")
        } else {
            PathBuf::from(&settings.temp_path)
        });
        Self {
            link_folders,
            skip_folders,
            retries: mm::RetrySettings {
                immediate: settings.save_retries_immediate.min(5),
                later_runs: settings.save_retries_later_runs.min(10),
            },
            keep_modification_time: settings.save_keep_modified_date,
            standard: standard_of(settings),
        }
    }

    fn library_settings<'a>(
        &self,
        cancel: Option<&'a AtomicBool>,
        journal: &'a FileJournal,
        on_warning: Option<&'a dyn Fn(&mm::SaveWarning)>,
    ) -> mm::SaveSettings<'a> {
        mm::SaveSettings {
            link_folders: self.link_folders.clone(),
            skip_folders: self.skip_folders.clone(),
            cancel,
            journal: Some(journal),
            retries: self.retries,
            keep_modification_time: self.keep_modification_time,
            on_warning,
            ..Default::default()
        }
    }
}

/// What the person chose for standard details another program put in a file.
/// Before [`start`] (only in tests) they are kept.
pub fn standard_atoms() -> StandardAtoms {
    current_config().standard
}

/// The settings a save uses now: the person's, or the defaults when there is
/// no running app (tests).
fn current_config() -> SaveConfig {
    match APP.get() {
        Some((app, _)) => SaveConfig::from_settings(
            &crate::services::download_queue::load_settings_for_queue(app),
        ),
        None => SaveConfig::from_settings(&AppSettings::default()),
    }
}

// ============================================================
// What is kept between runs
// ============================================================

/// The records of hard-link saves in progress, in one JSON file.
///
/// A file that cannot be read is reported as an error and is never deleted or
/// written over: it may be all that says how to finish a save.
pub struct FileJournal {
    path: PathBuf,
    lock: Mutex<()>,
}

impl FileJournal {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    fn read(&self) -> std::io::Result<Vec<mm::LinkRecord>> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    fn write(&self, records: &[mm::LinkRecord]) -> std::io::Result<()> {
        write_json(&self.path, &records, "the records of unfinished saves")
    }
}

impl mm::LinkJournal for FileJournal {
    fn save(&self, record: &mm::LinkRecord) -> std::io::Result<()> {
        let _held = locked(&self.lock);
        let mut records = self.read()?;
        records.retain(|r| r.id() != record.id());
        records.push(record.clone());
        self.write(&records)
    }

    fn remove(&self, id: &str) -> std::io::Result<()> {
        let _held = locked(&self.lock);
        let mut records = self.read()?;
        records.retain(|r| r.id() != id);
        self.write(&records)
    }

    fn records(&self) -> std::io::Result<Vec<mm::LinkRecord>> {
        let _held = locked(&self.lock);
        self.read()
    }
}

/// Writes `value` as JSON, durably, readable by this account only.
fn write_json<T: Serialize>(path: &Path, value: &T, context: &str) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    atomic_write_private(path, &bytes, context).map_err(std::io::Error::other)
}

/// A file to try again, and the run of MeedyaDL that noted it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredRetry {
    pending: mm::PendingRetry,
    run: String,
}

/// The records and the files to try again, both in one folder.
pub struct Store {
    journal: FileJournal,
    retries: PathBuf,
    retry_lock: Mutex<()>,
    run: String,
}

impl Store {
    /// A store in `folder`, for one run of the app.
    pub fn at(folder: &Path) -> Self {
        Self {
            journal: FileJournal::new(folder.join("records.json")),
            retries: folder.join("retries.json"),
            retry_lock: Mutex::new(()),
            run: uuid::Uuid::new_v4().to_string(),
        }
    }

    /// `None` when the list exists but cannot be read: it is then left alone.
    fn read_retries(&self) -> Option<Vec<StoredRetry>> {
        let read = match std::fs::read(&self.retries) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.to_string()),
        };
        read.map_err(|e| {
            log::warn!(
                "Could not read {} (left as it is): {e}",
                self.retries.display()
            );
        })
        .ok()
    }

    /// The note about `path` from an earlier run, if there is one. A note made
    /// in this run is not handed back: one run counts once.
    fn previous(&self, path: &Path) -> Option<mm::PendingRetry> {
        let _held = locked(&self.retry_lock);
        self.read_retries()?
            .into_iter()
            .find(|r| r.pending.path == path && r.run != self.run)
            .map(|r| r.pending)
    }

    /// Replaces the note about `path` with `pending`, or removes it.
    fn note(&self, path: &Path, pending: Option<mm::PendingRetry>) {
        let _held = locked(&self.retry_lock);
        let Some(mut list) = self.read_retries() else {
            return;
        };
        let at = list.iter().position(|r| r.pending.path == path);
        if at.is_none() && pending.is_none() {
            return;
        }
        let earlier = at.map(|at| list.remove(at));
        if let Some(mut pending) = pending {
            // A second failure in the same run must not give the file more
            // tries than the first one left it.
            if let Some(earlier) = earlier.filter(|e| e.run == self.run) {
                pending.runs_left = pending.runs_left.min(earlier.pending.runs_left);
            }
            list.push(StoredRetry {
                pending,
                run: self.run.clone(),
            });
        }
        if let Err(e) = write_json(&self.retries, &list, "the files to save again") {
            log::warn!("{e}");
        }
    }

    /// Updates the notes after a save of `path`.
    fn after<T>(&self, path: &Path, result: &Result<T, mm::SaveFailure>) {
        match result {
            Ok(_) | Err(mm::SaveFailure::Final { .. }) => self.note(path, None),
            Err(mm::SaveFailure::RetryLater { pending, .. }) => {
                self.note(path, Some(pending.clone()));
            }
            // Stopped by the app, or a kind this build does not know: an
            // earlier note stays as it is.
            Err(_) => {}
        }
    }
}

// ============================================================
// Saving
// ============================================================

/// One save, with its settings and store given.
fn save<T>(
    config: &SaveConfig,
    store: &Store,
    cancel: Option<&AtomicBool>,
    path: &Path,
    what: SaveWhat,
    run: impl FnOnce(&mm::SaveSettings<'_>, Option<&mm::PendingRetry>) -> Result<T, mm::SaveFailure>,
) -> Result<T, NotSaved> {
    if crate::services::library_check::read::is_cloud_only(path) {
        let problem = SaveProblem {
            path: path.into(),
            what,
            kind: ProblemKind::CloudOnly,
            detail: format!(
                "{} is only in the cloud, so it was not opened",
                path.display()
            ),
        };
        record_problem(problem.clone());
        return Err(NotSaved::Problem(problem));
    }
    let on_warning = |warning: &mm::SaveWarning| {
        record_problem(SaveProblem {
            path: warning.path().into(),
            what,
            kind: ProblemKind::DriveNote,
            detail: warning.to_string(),
        });
    };
    let settings = config.library_settings(cancel, &store.journal, Some(&on_warning));
    let previous = store.previous(path);
    let result = run(&settings, previous.as_ref());
    store.after(path, &result);
    result.map_err(|failure| not_saved(path, what, failure))
}

/// [`edit_mp4`] with the settings and store given, and no start-up gate.
pub fn edit_mp4_with(
    config: &SaveConfig,
    store: &Store,
    cancel: Option<&AtomicBool>,
    path: &Path,
    what: SaveWhat,
    mut edit: impl FnMut(&mut mp4ameta::Tag),
) -> Result<mm::MigrationReport, NotSaved> {
    save(config, store, cancel, path, what, |settings, previous| {
        mm::edit_tags_with(path, settings, previous, &mut edit)
    })
}

/// [`write_common`] with the settings and store given, and no start-up gate.
pub fn write_common_with(
    config: &SaveConfig,
    store: &Store,
    cancel: Option<&AtomicBool>,
    path: &Path,
    what: SaveWhat,
    tags: &[(mm::CommonTag, String)],
) -> Result<(), NotSaved> {
    save(config, store, cancel, path, what, |settings, previous| {
        mm::write_tags_with(path, tags, settings, previous)
    })
}

/// Changes the tags of an MP4-family file. `edit` may be run more than once,
/// on a fresh reading of the file each time, so it must start from scratch.
pub fn edit_mp4(
    path: &Path,
    what: SaveWhat,
    edit: impl FnMut(&mut mp4ameta::Tag),
) -> Result<mm::MigrationReport, NotSaved> {
    let ready = ready(path, what)?;
    edit_mp4_with(&ready.config, ready.store, ready.cancel, path, what, edit)
}

/// Writes common tags to a media file of any supported format.
pub fn write_common(
    path: &Path,
    what: SaveWhat,
    tags: &[(mm::CommonTag, String)],
) -> Result<(), NotSaved> {
    let ready = ready(path, what)?;
    write_common_with(&ready.config, ready.store, ready.cancel, path, what, tags)
}

// ============================================================
// Replacing a damaged file (#1508)
// ============================================================

/// The facts the library compares to tell whether a file has changed.
pub use mm::{file_facts, FileFacts};

/// Why a damaged file was not replaced.
#[derive(Debug)]
pub enum NotReplaced {
    /// The damaged file is only in the cloud, so it is not opened.
    CloudOnly,
    /// Saving has not started, or MeedyaDL is closing.
    NotReady,
    /// The library did not replace it.
    Failed(mm::SaveFailure),
}

/// Copies every tag and picture of `from` onto `to`, in place of the ones
/// `to` has. `to` is a new copy in MeedyaDL's own private folder, not yet
/// anywhere the person keeps music. What could not be kept is only logged.
pub fn copy_all_tags_with(
    config: &SaveConfig,
    store: &Store,
    cancel: Option<&AtomicBool>,
    from: &Path,
    to: &Path,
) -> Result<(), String> {
    let source = mp4ameta::Tag::read_from_path(from)
        .map_err(|e| format!("the damaged file's tags cannot be read: {e}"))?;
    let warned = |warning: &mm::SaveWarning| log::warn!("Repair: {warning}");
    let settings = config.library_settings(cancel, &store.journal, Some(&warned));
    mm::edit_tags_with(to, &settings, None, |tag: &mut mp4ameta::Tag| {
        tag.clear_meta_items();
        for (ident, data) in source.data() {
            tag.add_data(ident.clone(), data.clone());
        }
    })
    .map(|_| ())
    .map_err(|failure| match failure.error() {
        Some(error) => error.to_string(),
        None => "stopped".to_string(),
    })
}

/// Puts the checked `new_copy` in the place of the damaged file at `path`,
/// only if that file still matches `expected` (the facts taken when it was
/// checked). A pending retry from an earlier run is handed back as
/// `previous`, with the same facts. The damaged content is not kept.
///
/// What could not be carried over to the new file is only logged: the person
/// is not shown it.
pub fn replace_damaged_with(
    config: &SaveConfig,
    store: &Store,
    cancel: Option<&AtomicBool>,
    path: &Path,
    new_copy: &Path,
    expected: &FileFacts,
    previous: Option<&mm::PendingRetry>,
) -> Result<(), NotReplaced> {
    if crate::services::library_check::read::is_cloud_only(path) {
        return Err(NotReplaced::CloudOnly);
    }
    let warned = |warning: &mm::SaveWarning| log::warn!("Repair: {warning}");
    let settings = config.library_settings(cancel, &store.journal, Some(&warned));
    mm::replace_with_checked(path, new_copy, expected, &settings, previous)
        .map_err(NotReplaced::Failed)
}

/// [`copy_all_tags_with`] in the running app.
pub fn copy_all_tags(from: &Path, to: &Path) -> Result<(), String> {
    let ready = ready(to, SaveWhat::Details).map_err(|e| e.to_string())?;
    copy_all_tags_with(&ready.config, ready.store, ready.cancel, from, to)
}

/// [`replace_damaged_with`] in the running app. Waits for earlier saves to be
/// finished first.
pub fn replace_damaged(
    path: &Path,
    new_copy: &Path,
    expected: &FileFacts,
    previous: Option<&mm::PendingRetry>,
) -> Result<(), NotReplaced> {
    let ready = ready(path, SaveWhat::Details).map_err(|_| NotReplaced::NotReady)?;
    replace_damaged_with(
        &ready.config,
        ready.store,
        ready.cancel,
        path,
        new_copy,
        expected,
        previous,
    )
}

// ============================================================
// The start-up gate
// ============================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gate {
    NotStarted,
    Finishing,
    Open,
}

static GATE: (Mutex<Gate>, Condvar) = (Mutex::new(Gate::NotStarted), Condvar::new());

/// The running app and its "closing" flag, once [`start`] has been called.
static APP: OnceLock<(AppHandle, Arc<AtomicBool>)> = OnceLock::new();

static STORE: LazyLock<Store> =
    LazyLock::new(|| Store::at(&platform::resolve_early_app_data_root().join("saving")));

fn set_gate(state: Gate) {
    *locked(&GATE.0) = state;
    GATE.1.notify_all();
}

/// Opens the gate when dropped, so that a fault while finishing earlier saves
/// cannot leave every later save waiting for ever.
struct OpenGate;

impl Drop for OpenGate {
    fn drop(&mut self) {
        set_gate(Gate::Open);
    }
}

/// What a save in the running app uses.
struct Ready {
    config: SaveConfig,
    store: &'static Store,
    cancel: Option<&'static AtomicBool>,
}

fn not_ready(path: &Path, what: SaveWhat) -> NotSaved {
    let problem = SaveProblem {
        path: path.into(),
        what,
        kind: ProblemKind::Failed,
        detail: format!(
            "{} was not saved and was left unchanged: saving is not ready",
            path.display()
        ),
    };
    record_problem(problem.clone());
    NotSaved::Problem(problem)
}

/// Waits for the start-up gate.
fn ready(path: &Path, what: SaveWhat) -> Result<Ready, NotSaved> {
    let Some((_, closing)) = APP.get() else {
        return without_app(path, what);
    };
    let mut gate = locked(&GATE.0);
    while *gate != Gate::Open {
        if *gate == Gate::NotStarted {
            drop(gate);
            return Err(not_ready(path, what));
        }
        if closing.load(Ordering::Relaxed) {
            return Err(NotSaved::Cancelled { path: path.into() });
        }
        gate = GATE
            .1
            .wait_timeout(gate, Duration::from_millis(200))
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    drop(gate);
    Ok(Ready {
        config: current_config(),
        store: &STORE,
        cancel: Some(closing),
    })
}

/// [`start`] was never called: refuse.
#[cfg(not(test))]
fn without_app(path: &Path, what: SaveWhat) -> Result<Ready, NotSaved> {
    Err(not_ready(path, what))
}

/// Tests run without an app: the callers of [`edit_mp4`] and [`write_common`]
/// then save with default settings, no folders to search, and a store in a
/// temporary folder.
#[cfg(test)]
fn without_app(_path: &Path, _what: SaveWhat) -> Result<Ready, NotSaved> {
    static TEST_STORE: LazyLock<Store> = LazyLock::new(|| {
        Store::at(
            &std::env::temp_dir().join(format!("meedyadl-test-saving-{}", uuid::Uuid::new_v4())),
        )
    });
    let mut config = SaveConfig::from_settings(&AppSettings::default());
    config.link_folders.clear();
    config.skip_folders.clear();
    Ok(Ready {
        config,
        store: &TEST_STORE,
        cancel: None,
    })
}

/// Called once at start-up, before anything that saves. On a thread of its
/// own it finishes any save an earlier run left unfinished, lets saving
/// begin, then removes old temporary files and tells the person about
/// anything that needs them.
pub fn start(app: &AppHandle) {
    use tauri::Manager;
    let closing = app
        .state::<crate::services::download_queue::ShutdownSignal>()
        .flag();
    if APP.set((app.clone(), closing)).is_err() {
        return;
    }
    set_gate(Gate::Finishing);
    let spawned = std::thread::Builder::new()
        .name("finish-saves".into())
        .spawn(|| {
            let opened = OpenGate;
            let Some((app, closing)) = APP.get() else {
                return;
            };
            let config = current_config();
            let mut trouble = Vec::new();
            let warned = |warning: &mm::SaveWarning| log::warn!("{warning}");
            let settings = config.library_settings(Some(closing), &STORE.journal, Some(&warned));
            match mm::finish_interrupted_saves(&settings) {
                Ok(results) => {
                    for (record, result) in results {
                        match result {
                            Ok(done) => log::info!(
                                "Finished an earlier save of {}: {done:?}",
                                record.target().display()
                            ),
                            Err(e) => trouble.push(format!(
                                "An earlier save of {} could not be finished: {e}",
                                record.target().display()
                            )),
                        }
                    }
                }
                Err(e) => trouble.push(format!(
                    "The record of unfinished saves could not be read, so none was \
                     finished: {e}"
                )),
            }
            drop(opened);

            let report = mm::remove_leftover_save_files(
                &config.link_folders,
                LEFTOVER_AGE,
                Some(&STORE.journal),
            );
            for removed in &report.removed {
                log::info!("Removed a leftover save file: {}", removed.display());
            }
            for (path, why) in &report.kept {
                use mm::LeftoverKept as K;
                if matches!(
                    why,
                    K::OnlyName
                        | K::OriginalMissing
                        | K::OriginalNotWhole
                        | K::MayBeOnlyGoodCopy
                        | K::UnfinishedWithoutRecord
                ) {
                    trouble.push(format!(
                        "Kept a temporary file left by an earlier save, which may be the \
                         only good copy of something ({why:?}): {}",
                        path.display()
                    ));
                }
            }
            for (path, why) in &report.unreadable {
                log::warn!(
                    "Could not look for leftover save files in {}: {why}",
                    path.display()
                );
            }
            tell_the_person(app, &trouble);
        });
    if let Err(e) = spawned {
        log::error!("Could not start finishing earlier saves: {e}");
        set_gate(Gate::Open);
    }
}

fn tell_the_person(app: &AppHandle, trouble: &[String]) {
    if trouble.is_empty() {
        return;
    }
    for line in trouble {
        log::warn!("{line}");
        crate::utils::activity_log::emit_app_log(app, line);
    }
    crate::services::notification_service::notify(
        app,
        crate::services::notification_service::NotifyEvent {
            kind: crate::services::notification_service::NotifyKind::Error,
            title: "Unfinished file changes".to_string(),
            body: format!(
                "{} earlier change(s) to your files need your attention. See the activity log.",
                trouble.len()
            ),
            toast_type: "warning",
            label: None,
        },
    );
}

// ============================================================
// Faults inside the tag library
// ============================================================

/// Whether a fault at this source location is inside the MP4 tag library.
fn is_tag_library_panic(file: &str) -> bool {
    file.replace('\\', "/")
        .split('/')
        .any(|part| part == "mp4ameta" || part.starts_with("mp4ameta-"))
}

/// A damaged file can make the MP4 tag library panic. The shared library
/// catches that and refuses the save, so it must not also be filed as a crash
/// of MeedyaDL. Call after crash reporting has set up its own handlers.
pub fn install_panic_filter() {
    let earlier = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(at) = info.location() {
            if is_tag_library_panic(at.file()) {
                log::error!(
                    "The MP4 tag library stopped on a file at {}:{}",
                    at.file(),
                    at.line()
                );
                return;
            }
        }
        earlier(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::metadata_tag_service::test_support::minimal_m4a;
    use mm::LinkJournal;
    use mp4ameta::{Data, FreeformIdent, Tag};

    /// A detail only these tests write.
    macro_rules! atom {
        () => {
            FreeformIdent::new_static("MeedyaMeta", "SaveTest")
        };
    }

    fn config(link_folders: &[&Path]) -> SaveConfig {
        let mut config = SaveConfig::from_settings(&AppSettings::default());
        config.link_folders = link_folders.iter().map(|p| p.to_path_buf()).collect();
        config.skip_folders.clear();
        config
    }

    fn mark(config: &SaveConfig, store: &Store, path: &Path) -> Result<(), NotSaved> {
        edit_mp4_with(config, store, None, path, SaveWhat::Details, |tag| {
            tag.set_data(atom!(), Data::Utf8("yes".to_owned()));
        })
        .map(|_| ())
    }

    fn marked(path: &Path) -> bool {
        Tag::read_from_path(path)
            .unwrap()
            .strings_of(&atom!())
            .next()
            .is_some()
    }

    fn kind_of(result: Result<(), NotSaved>) -> ProblemKind {
        match result {
            Err(NotSaved::Problem(p)) => p.kind,
            other => panic!("expected a problem, got {other:?}"),
        }
    }

    fn runs_left(store: &Store) -> Option<u32> {
        let list = store.read_retries().unwrap();
        assert!(list.len() <= 1);
        list.first().map(|r| r.pending.runs_left)
    }

    fn leftovers(folder: &Path) -> Vec<String> {
        std::fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".meedya-"))
            .collect()
    }

    #[test]
    fn a_detail_is_saved_and_nothing_is_left_behind() {
        let music = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        let file = music.path().join("a.m4a");
        minimal_m4a(&file, 1, 1, false);

        mark(&config(&[music.path()]), &store, &file).unwrap();

        assert!(marked(&file));
        assert_eq!(leftovers(music.path()), Vec::<String>::new());
        assert_eq!(runs_left(&store), None);
    }

    #[cfg(unix)]
    #[test]
    fn every_name_of_a_linked_file_changes_or_none_does() {
        use std::os::unix::fs::MetadataExt;
        let music = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        let cfg = config(&[music.path()]);
        let ino = |p: &Path| std::fs::metadata(p).unwrap().ino();

        let first = music.path().join("a.m4a");
        let second = music.path().join("b.m4a");
        minimal_m4a(&first, 1, 1, false);
        std::fs::hard_link(&first, &second).unwrap();
        mark(&cfg, &store, &first).unwrap();
        assert!(marked(&first) && marked(&second));
        assert_eq!(ino(&first), ino(&second));
        assert!(store.journal.records().unwrap().is_empty());

        let inside = music.path().join("c.m4a");
        let outside = elsewhere.path().join("d.m4a");
        minimal_m4a(&inside, 1, 1, false);
        std::fs::hard_link(&inside, &outside).unwrap();
        let before = std::fs::read(&inside).unwrap();
        assert_eq!(
            kind_of(mark(&cfg, &store, &inside)),
            ProblemKind::NamesNotFound
        );
        assert_eq!(std::fs::read(&inside).unwrap(), before);
        assert_eq!(std::fs::read(&outside).unwrap(), before);
        assert_eq!(ino(&inside), ino(&outside));
        assert_eq!(runs_left(&store), Some(3));
    }

    #[cfg(unix)]
    #[test]
    fn later_tries_are_counted_once_per_run() {
        let music = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let cfg = config(&[music.path()]);
        let file = music.path().join("a.m4a");
        minimal_m4a(&file, 1, 1, false);
        std::fs::hard_link(&file, elsewhere.path().join("b.m4a")).unwrap();

        let first = Store::at(data.path());
        assert!(mark(&cfg, &first, &file).is_err());
        assert_eq!(runs_left(&first), Some(3));
        assert!(mark(&cfg, &first, &file).is_err());
        assert_eq!(runs_left(&first), Some(3));

        let second = Store::at(data.path());
        assert!(mark(&cfg, &second, &file).is_err());
        assert_eq!(runs_left(&second), Some(2));
        assert!(mark(&cfg, &second, &file).is_err());
        assert_eq!(runs_left(&second), Some(2));

        let third = Store::at(data.path());
        assert!(mark(&cfg, &third, &file).is_err());
        assert_eq!(runs_left(&third), Some(1));

        let fourth = Store::at(data.path());
        assert!(mark(&cfg, &fourth, &file).is_err());
        assert_eq!(runs_left(&fourth), None);
    }

    /// #1513: the old tag writer could damage a FLAC file that has no spare
    /// room for tags. It is now refused and left alone.
    #[test]
    fn a_flac_file_without_padding_is_left_as_it_was() {
        let music = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        let file = music.path().join("tone.flac");
        let original: &[u8] = include_bytes!("../../tests/fixtures/tone-nopad.flac");
        std::fs::write(&file, original).unwrap();

        let result = write_common_with(
            &config(&[music.path()]),
            &store,
            None,
            &file,
            SaveWhat::Loudness,
            &[(mm::CommonTag::ReplayGainTrackGain, "-6.50 dB".to_string())],
        );

        assert_eq!(kind_of(result), ProblemKind::Failed);
        assert_eq!(std::fs::read(&file).unwrap(), original);
        assert_eq!(runs_left(&store), None);
    }

    #[test]
    fn a_read_only_file_is_reported_as_failed() {
        let music = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        let file = music.path().join("a.m4a");
        minimal_m4a(&file, 1, 1, false);
        let before = std::fs::read(&file).unwrap();
        let writable = std::fs::metadata(&file).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        std::fs::set_permissions(&file, read_only).unwrap();

        let result = mark(&config(&[music.path()]), &store, &file);

        std::fs::set_permissions(&file, writable).unwrap();
        assert_eq!(kind_of(result), ProblemKind::Failed);
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }

    /// Keeps a copy of every record the library saves.
    #[cfg(unix)]
    struct Watching<'a> {
        inner: &'a FileJournal,
        seen: Mutex<Vec<mm::LinkRecord>>,
    }

    #[cfg(unix)]
    impl LinkJournal for Watching<'_> {
        fn save(&self, record: &mm::LinkRecord) -> std::io::Result<()> {
            locked(&self.seen).push(record.clone());
            self.inner.save(record)
        }
        fn remove(&self, id: &str) -> std::io::Result<()> {
            self.inner.remove(id)
        }
        fn records(&self) -> std::io::Result<Vec<mm::LinkRecord>> {
            self.inner.records()
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_record_file_keeps_and_gives_back_a_record() {
        let music = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let file = music.path().join("a.m4a");
        minimal_m4a(&file, 1, 1, false);
        std::fs::hard_link(&file, music.path().join("b.m4a")).unwrap();
        let real = FileJournal::new(data.path().join("saving").join("records.json"));
        let watching = Watching {
            inner: &real,
            seen: Mutex::new(Vec::new()),
        };
        let settings = mm::SaveSettings {
            link_folders: vec![music.path().to_path_buf()],
            journal: Some(&watching),
            ..Default::default()
        };
        mm::edit_tags_with(&file, &settings, None, |tag| {
            tag.set_data(atom!(), Data::Utf8("yes".to_owned()));
        })
        .unwrap();
        let record = locked(&watching.seen).first().cloned().expect("a record");

        real.save(&record).unwrap();
        real.save(&record).unwrap();
        assert_eq!(real.records().unwrap(), vec![record.clone()]);
        real.remove(record.id()).unwrap();
        assert!(real.records().unwrap().is_empty());
    }

    #[test]
    fn a_damaged_record_file_is_an_error_and_is_left_alone() {
        let data = tempfile::tempdir().unwrap();
        let path = data.path().join("records.json");
        std::fs::write(&path, b"not records").unwrap();
        let journal = FileJournal::new(path.clone());
        assert!(journal.records().is_err());
        assert!(journal.remove("x").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"not records");
    }

    #[test]
    fn only_faults_inside_the_tag_library_are_filtered() {
        for inside in [
            "/Users/x/.cargo/registry/src/index.crates.io-1/mp4ameta-0.13.0/src/atom/mod.rs",
            "/home/x/.cargo/registry/src/index.crates.io-1/mp4ameta-0.13.0/src/lib.rs",
            r"C:\Users\x\.cargo\registry\src\index.crates.io-1\mp4ameta-0.13.0\src\lib.rs",
            "vendor/mp4ameta/src/lib.rs",
        ] {
            assert!(is_tag_library_panic(inside), "{inside}");
        }
        assert!(!is_tag_library_panic("src/utils/tag_save.rs"));
    }

    fn problem(kind: ProblemKind, name: &str) -> SaveProblem {
        SaveProblem {
            path: Path::new("/music").join(name),
            what: SaveWhat::Loudness,
            kind,
            detail: format!("note about {name}"),
        }
    }

    #[test]
    fn each_kind_of_problem_gets_one_plain_line() {
        use ProblemKind as K;
        let all = [
            K::NoSpace,
            K::NamesNotFound,
            K::Unfinished,
            K::Incomplete,
            K::Busy,
            K::CloudOnly,
            K::Failed,
            K::DriveNote,
        ];
        let problems: Vec<SaveProblem> = all.iter().map(|k| problem(*k, "a.m4a")).collect();
        let lines = describe(&problems);
        assert_eq!(lines.len(), all.len());
        for (line, kind) in lines.iter().zip(all) {
            let says_unchanged = line.contains("left as they were");
            assert_eq!(
                says_unchanged,
                !matches!(kind, K::Incomplete | K::DriveNote),
                "{line}"
            );
        }
        assert!(lines[0].starts_with("Not enough free disk space to save loudness values"));
        assert!(lines[1].contains("Settings > Advanced > Saving Changes to Files"));
        assert!(lines[3].contains("stopped part-way"));
        assert_eq!(lines[7], "note about a.m4a");
        assert!(describe(&[]).is_empty());
    }

    #[test]
    fn a_line_names_five_files_then_counts_the_rest() {
        let mut problems: Vec<SaveProblem> = (1..=7)
            .map(|n| problem(ProblemKind::Failed, &format!("{n}.m4a")))
            .collect();
        // The same file twice counts once.
        problems.push(problem(ProblemKind::Failed, "1.m4a"));
        let lines = describe(&problems);
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].contains("7 file(s) (1.m4a, 2.m4a, 3.m4a, 4.m4a, 5.m4a and 2 more)"),
            "{}",
            lines[0]
        );
    }

    // ----------------------------------------------------------
    // Guards (#1444)
    // ----------------------------------------------------------

    fn crate_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    fn rust_files(folder: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_files(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") {
                found.push(path);
            }
        }
    }

    /// The file without its comment lines, up to its first test module.
    fn production_code(source: &str) -> String {
        let end = source
            .match_indices("#[cfg(test)]")
            .find(|(at, marker)| {
                let after = source[at + marker.len()..].trim_start();
                ["mod ", "pub mod ", "pub(crate) mod "]
                    .iter()
                    .any(|m| after.starts_with(m))
            })
            .map_or(source.len(), |(at, _)| at);
        source[..end]
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// This module is the only code that saves tags into a file.
    #[test]
    fn nothing_else_saves_tags_into_files() {
        let src = crate_dir().join("src");
        let this = src.join("utils").join("tag_save.rs");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        assert!(files.len() > 50 && files.contains(&this));
        for file in files {
            let name = file.file_name().unwrap().to_string_lossy().into_owned();
            if file == this || name == "tests.rs" || name.ends_with("_tests.rs") {
                continue;
            }
            let code = production_code(&std::fs::read_to_string(&file).unwrap());
            for forbidden in [
                ".write_to_path(",
                ".write_to(",
                "save_to_path(",
                ".save_to(",
                "edit_tags_with",
                "write_tags_with",
                "edit_tags(",
                "write_registry_tags",
                "replace_with_checked",
            ] {
                assert!(
                    !code.contains(forbidden),
                    "{} saves tags itself (`{forbidden}`); use utils::tag_save",
                    file.display()
                );
            }
        }
    }

    /// Every tag name the help page gives is a current one, except under
    /// "Older names", where each must be an old one.
    #[test]
    fn the_help_page_gives_current_tag_names() {
        let page =
            std::fs::read_to_string(crate_dir().join("../help/metadata-mapping.md")).unwrap();
        let atoms = mm::registry::all_atoms();
        let mut older = false;
        let (mut current_seen, mut older_seen) = (0, 0);
        for line in page.lines() {
            if let Some(heading) = line.strip_prefix("## ") {
                older = heading.trim() == "Older names";
            }
            // Every second piece between backticks is inside a pair.
            for quoted in line.split('`').skip(1).step_by(2) {
                let Some((group, name)) = quoted.split_once(':') else {
                    continue;
                };
                if !matches!(group, "MeedyaMeta" | "com.apple.iTunes") || name.is_empty() {
                    continue;
                }
                let listed = atoms
                    .iter()
                    .any(|a| a.namespace == group && a.name == name && a.is_alias == older);
                assert!(
                    listed,
                    "{quoted} is not {} name",
                    if older { "an old" } else { "a current" }
                );
                if older {
                    older_seen += 1;
                } else {
                    current_seen += 1;
                }
            }
        }
        assert!(
            current_seen > 20 && older_seen > 20,
            "{current_seen} {older_seen}"
        );
    }

    #[test]
    fn there_is_no_second_tag_list() {
        assert!(!crate_dir().join("tags.toml").exists());
    }
}
