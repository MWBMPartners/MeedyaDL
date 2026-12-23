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

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use meedya_core::metadata as mm;
use mm::writer::StandardAtoms;
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::models::settings::AppSettings;
use crate::utils::atomic_write::atomic_write_private_io;
use crate::utils::{matroska_tags, platform, working_folders};

/// Temporary files an earlier save left behind are removed only once they are
/// at least this old.
const LEFTOVER_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

/// A change kept for a later try is dropped after this long.
const CHANGE_KEEP: Duration = Duration::from_secs(90 * 24 * 3600);

/// How many file names one reported line spells out.
const NAMES_SHOWN: usize = 5;

// ============================================================
// What was being saved, and what went wrong
// ============================================================

/// What a save was putting into a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
    /// When it was recorded.
    pub at: std::time::Instant,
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

/// Writes one plain line to the activity log, when the app is running.
pub fn tell_activity_log(line: &str) {
    log::info!("{line}");
    if let Some((app, _)) = APP.get() {
        crate::utils::activity_log::emit_app_log(app, line);
    }
}

/// Hands over every problem recorded so far, and empties the list.
pub fn take_problems() -> Vec<SaveProblem> {
    std::mem::take(&mut *locked(&PROBLEMS))
}

/// How long a problem nobody claims waits before it is shown on its own.
const UNCLAIMED_AFTER: Duration = Duration::from_secs(2 * 3600);

/// Hands over the problems for files under `roots` (a download's own folders),
/// and leaves the rest for whoever they belong to. A problem nobody has
/// claimed in two hours (an abandoned save, or a stuck download that finished
/// late) is shown in the activity log instead of waiting for ever.
pub fn take_problems_under(roots: &[PathBuf]) -> Vec<SaveProblem> {
    let mut list = locked(&PROBLEMS);
    let (mine, stale, keep) = share_out(std::mem::take(&mut *list), roots);
    *list = keep;
    drop(list);
    if !stale.is_empty() {
        for line in describe(&stale) {
            log::warn!("{line}");
            if let Some((app, _)) = APP.get() {
                crate::utils::activity_log::emit_app_log(app, &line);
            }
        }
    }
    mine
}

/// Splits `all` into the problems for files under `roots`, the others that
/// have waited too long to be claimed, and the rest.
fn share_out(
    all: Vec<SaveProblem>,
    roots: &[PathBuf],
) -> (Vec<SaveProblem>, Vec<SaveProblem>, Vec<SaveProblem>) {
    let (mine, others): (Vec<_>, Vec<_>) = all
        .into_iter()
        .partition(|p| roots.iter().any(|root| p.path.starts_with(root)));
    let (stale, keep) = others
        .into_iter()
        .partition(|p| p.at.elapsed() >= UNCLAIMED_AFTER);
    (mine, stale, keep)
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
        at: std::time::Instant::now(),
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
                 they were. Free up space; MeedyaDL tries again when it next starts, or next saves them."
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
                 were left as they were; MeedyaDL tries again when it next starts, or next saves them."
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
    /// FFmpeg, for saving loudness values into Matroska files (#329). `None`
    /// when it is not installed.
    ffmpeg: Option<PathBuf>,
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
            ffmpeg: None,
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

/// The person's save settings, as publishing new files uses them (#1448): a
/// file with several names that is replaced is found in their folders.
pub(crate) fn with_publish_save_settings<R>(f: impl FnOnce(&mm::SaveSettings<'_>) -> R) -> R {
    let config = current_config();
    f(&config.library_settings(None, &STORE.journal, None))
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
        Some((app, _)) => {
            let settings = crate::services::download_queue::load_settings_for_queue(app);
            let mut config = SaveConfig::from_settings(&settings);
            let managed = crate::services::dependency_manager::get_tool_binary_path(app, "ffmpeg");
            config.ffmpeg = chosen_ffmpeg(settings.ffmpeg_path.as_deref(), managed);
            config
        }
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
    // The system's own error is handed back: the library tells a full disk
    // from other failures by its kind.
    atomic_write_private_io(path, &bytes, context)
}

// ------------------------------------------------------------
// The change a failed save was making (#1516, #1524)
// ------------------------------------------------------------

/// The name of one detail in an MP4-family file, in a form that is kept on
/// disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum StoredIdent {
    /// A four-character code.
    Code([u8; 4]),
    /// A detail with its own group and name.
    Freeform { mean: String, name: String },
}

impl StoredIdent {
    fn of(ident: &mp4ameta::DataIdent) -> Self {
        match ident {
            mp4ameta::DataIdent::Fourcc(code) => Self::Code(code.0),
            mp4ameta::DataIdent::Freeform { mean, name } => Self::Freeform {
                mean: mean.to_string(),
                name: name.to_string(),
            },
        }
    }

    fn to_ident(&self) -> mp4ameta::DataIdent {
        match self {
            Self::Code(bytes) => mp4ameta::DataIdent::fourcc(*bytes),
            Self::Freeform { mean, name } => {
                mp4ameta::DataIdent::freeform(mean.clone(), name.clone())
            }
        }
    }
}

/// One value of a detail. Bytes are kept as base64 text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum StoredData {
    Reserved(String),
    Utf8(String),
    Utf16(String),
    Jpeg(String),
    Png(String),
    Bmp(String),
    BeSigned(String),
    Unknown { code: u32, data: String },
}

fn to_base64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn from_base64(text: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(text).ok()
}

impl StoredData {
    fn of(data: &mp4ameta::Data) -> Self {
        use mp4ameta::Data as D;
        match data {
            D::Reserved(b) => Self::Reserved(to_base64(b)),
            D::Utf8(s) => Self::Utf8(s.clone()),
            D::Utf16(s) => Self::Utf16(s.clone()),
            D::Jpeg(b) => Self::Jpeg(to_base64(b)),
            D::Png(b) => Self::Png(to_base64(b)),
            D::Bmp(b) => Self::Bmp(to_base64(b)),
            D::BeSigned(b) => Self::BeSigned(to_base64(b)),
            D::Unknown { code, data } => Self::Unknown {
                code: *code,
                data: to_base64(data),
            },
        }
    }

    /// `None` when the stored bytes cannot be read back.
    fn to_data(&self) -> Option<mp4ameta::Data> {
        use mp4ameta::Data as D;
        Some(match self {
            Self::Reserved(b) => D::Reserved(from_base64(b)?),
            Self::Utf8(s) => D::Utf8(s.clone()),
            Self::Utf16(s) => D::Utf16(s.clone()),
            Self::Jpeg(b) => D::Jpeg(from_base64(b)?),
            Self::Png(b) => D::Png(from_base64(b)?),
            Self::Bmp(b) => D::Bmp(from_base64(b)?),
            Self::BeSigned(b) => D::BeSigned(from_base64(b)?),
            Self::Unknown { code, data } => D::Unknown {
                code: *code,
                data: from_base64(data)?,
            },
        })
    }
}

/// What one save changed in an MP4-family file: details given these values
/// (replacing any others of the same name), and details taken away.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Mp4Change {
    #[serde(default)]
    set: Vec<(StoredIdent, Vec<StoredData>)>,
    #[serde(default)]
    remove: Vec<StoredIdent>,
}

impl Mp4Change {
    fn is_empty(&self) -> bool {
        self.set.is_empty() && self.remove.is_empty()
    }
}

/// What `after` has that `before` has not, as a change that turns one into
/// the other. Only the details are compared (pictures are details too);
/// chapters are not.
fn diff_tags(before: &mp4ameta::Tag, after: &mp4ameta::Tag) -> Mp4Change {
    let mut names: Vec<mp4ameta::DataIdent> = Vec::new();
    for (ident, _) in before.data().chain(after.data()) {
        if !names.contains(ident) {
            names.push(ident.clone());
        }
    }
    let mut change = Mp4Change::default();
    for ident in names {
        let was: Vec<&mp4ameta::Data> = before.data_of(&ident).collect();
        let now: Vec<&mp4ameta::Data> = after.data_of(&ident).collect();
        if was == now {
            continue;
        }
        if now.is_empty() {
            change.remove.push(StoredIdent::of(&ident));
        } else {
            change.set.push((
                StoredIdent::of(&ident),
                now.into_iter().map(StoredData::of).collect(),
            ));
        }
    }
    change
}

/// Makes `change` to `tag`.
fn apply_change(tag: &mut mp4ameta::Tag, change: &Mp4Change) {
    for ident in &change.remove {
        tag.remove_data_of(&ident.to_ident());
    }
    for (ident, values) in &change.set {
        let ident = ident.to_ident();
        let values: Option<Vec<mp4ameta::Data>> = values.iter().map(StoredData::to_data).collect();
        // A value that cannot be read back is left out with all the others of
        // that name: a half-written list would be worse than none.
        let Some(values) = values else {
            log::warn!("A stored change to {ident} could not be read, so it was skipped");
            continue;
        };
        tag.remove_data_of(&ident);
        for value in values {
            tag.add_data(ident.clone(), value);
        }
    }
}

/// Everything a failed save was going to put into a file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct StoredChange {
    /// Changes to the file's own details, in the order they were made.
    #[serde(default)]
    mp4: Vec<Mp4Change>,
    /// Common tags, in the order they were asked for.
    #[serde(default)]
    common: Vec<(mm::CommonTag, String)>,
    /// What the saves were for.
    #[serde(default)]
    whats: Vec<SaveWhat>,
}

impl StoredChange {
    fn is_empty(&self) -> bool {
        self.mp4.iter().all(Mp4Change::is_empty) && self.common.is_empty()
    }

    /// This change, then `later`.
    fn then(mut self, later: StoredChange) -> StoredChange {
        self.mp4.extend(later.mp4);
        self.common.extend(later.common);
        for what in later.whats {
            if !self.whats.contains(&what) {
                self.whats.push(what);
            }
        }
        self
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A file to try again, and the run of MeedyaDL that noted it.
///
/// The fields after `run` were added later: a note written before them has
/// none, and is only counted (it cannot be redone).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredRetry {
    pending: mm::PendingRetry,
    run: String,
    /// The file as it was after the failure. A redo writes only if the file
    /// still matches.
    #[serde(default)]
    facts: Option<FileFacts>,
    /// The name of the file in `changes/` holding the change.
    #[serde(default)]
    change_file: Option<String>,
    /// The folders searched for other names when the save failed.
    #[serde(default)]
    link_folders: Vec<PathBuf>,
    /// When it was first noted, in Unix seconds (0: not known).
    #[serde(default)]
    created: u64,
}

/// A file moved from one place to another, for the records that name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Relocated {
    pub from: PathBuf,
    pub to: PathBuf,
    /// Its facts before the move.
    pub before: Option<FileFacts>,
    /// Its facts now, only when it is shown to hold what was moved.
    pub after: Option<FileFacts>,
}

/// The app's own notes of saves to try again. Used by publishing (#1448),
/// which nothing calls yet.
#[allow(dead_code)]
pub(crate) fn notes_store() -> &'static Store {
    &STORE
}

/// The records and the files to try again, both in one folder.
pub struct Store {
    journal: FileJournal,
    retries: PathBuf,
    changes: PathBuf,
    /// New copies of Matroska files being made by FFmpeg (#329).
    rewrites: PathBuf,
    retry_lock: Mutex<()>,
    run: String,
}

impl Store {
    /// A store in `folder`, for one run of the app.
    pub fn at(folder: &Path) -> Self {
        Self {
            journal: FileJournal::new(folder.join("records.json")),
            retries: folder.join("retries.json"),
            changes: folder.join("changes"),
            rewrites: folder.join("rewrites"),
            retry_lock: Mutex::new(()),
            run: uuid::Uuid::new_v4().to_string(),
        }
    }

    /// Removes every file in the folder of new Matroska copies. Each is only a
    /// derived copy made beside the real file, never the last copy of anything,
    /// so one left by a run that ended early is safe to delete. Called before
    /// saving opens, so no rewrite is running.
    fn empty_rewrites(&self) {
        let Ok(entries) = std::fs::read_dir(&self.rewrites) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                let _ = std::fs::remove_file(&path);
            }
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

    fn write_retries(&self, list: &[StoredRetry]) {
        if let Err(e) = write_json(&self.retries, &list, "the files to save again") {
            log::warn!("{e}");
        }
    }

    fn change_path(&self, name: &str) -> PathBuf {
        self.changes.join(name)
    }

    fn read_change(&self, name: &str) -> Option<StoredChange> {
        // A name that could point outside the folder is never followed.
        if name.contains(['/', '\\']) || name.contains("..") {
            return None;
        }
        let bytes = std::fs::read(self.change_path(name)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn delete_change(&self, name: &str) {
        if !name.contains(['/', '\\']) && !name.contains("..") {
            let _ = std::fs::remove_file(self.change_path(name));
        }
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

    /// The note about `path`, whatever run made it.
    fn record_of(&self, path: &Path) -> Option<StoredRetry> {
        let _held = locked(&self.retry_lock);
        self.read_retries()?
            .into_iter()
            .find(|r| r.pending.path == path)
    }

    /// Removes the note about `path`, and the change kept with it.
    fn note(&self, path: &Path, pending: Option<mm::PendingRetry>) {
        debug_assert!(pending.is_none(), "use note_failure to store a failure");
        let _held = locked(&self.retry_lock);
        let Some(mut list) = self.read_retries() else {
            return;
        };
        let Some(at) = list.iter().position(|r| r.pending.path == path) else {
            return;
        };
        let gone = list.remove(at);
        if let Some(name) = &gone.change_file {
            self.delete_change(name);
        }
        self.write_retries(&list);
    }

    /// Writes `body` for a record, reusing `reuse` as its file name. `None`
    /// when there is no body or it could not be written.
    fn store_body(&self, reuse: Option<&String>, body: Option<StoredChange>) -> Option<String> {
        let body = body.filter(|b| !b.is_empty());
        let Some(body) = body else {
            if let Some(name) = reuse {
                self.delete_change(name);
            }
            return None;
        };
        let name = reuse
            .cloned()
            .unwrap_or_else(|| format!("{}.json", uuid::Uuid::new_v4()));
        match write_json(&self.change_path(&name), &body, "a change to save again") {
            Ok(()) => Some(name),
            Err(e) => {
                log::warn!("{e}");
                None
            }
        }
    }

    /// Notes a failed save of `path`: `pending` says when to try again,
    /// `change` what was being saved, `facts` how the file was just after.
    ///
    /// An earlier note for the file keeps its change: when the file is still
    /// as that note found it, the new change is added after it; otherwise the
    /// new change replaces it, because the old one no longer fits the file.
    fn note_failure(
        &self,
        path: &Path,
        mut pending: mm::PendingRetry,
        change: Option<StoredChange>,
        facts: Option<FileFacts>,
        folders: &[PathBuf],
    ) {
        let _held = locked(&self.retry_lock);
        let Some(mut list) = self.read_retries() else {
            return;
        };
        let earlier = list
            .iter()
            .position(|r| r.pending.path == path)
            .map(|at| list.remove(at));
        let mut body = change;
        let mut created = unix_now();
        let mut reuse = None;
        if let Some(earlier) = &earlier {
            // A second failure in the same run must not give the file more
            // tries than the first one left it.
            if earlier.run == self.run {
                pending.runs_left = pending.runs_left.min(earlier.pending.runs_left);
            }
            reuse = earlier.change_file.clone();
            let old = earlier
                .change_file
                .as_deref()
                .and_then(|n| self.read_change(n));
            let same_file = facts.is_some() && earlier.facts == facts;
            match (old, body.take()) {
                (Some(old), Some(new)) if same_file => body = Some(old.then(new)),
                (Some(old), None) if same_file => body = Some(old),
                (old, new) => {
                    if old.is_some() && new.is_some() {
                        log::debug!(
                            "The file {} changed since an earlier save of it failed, so \
                             that earlier change is dropped",
                            path.display()
                        );
                    }
                    body = new;
                }
            }
            if same_file && earlier.created > 0 {
                created = earlier.created;
            }
        }
        let change_file = self.store_body(reuse.as_ref(), body);
        list.push(StoredRetry {
            pending,
            run: self.run.clone(),
            facts,
            change_file,
            link_folders: folders.to_vec(),
            created,
        });
        self.write_retries(&list);
    }

    /// Replaces the note about `path` after a redo: `left` is what is still to
    /// do, and the note counts as made in this run.
    fn keep(
        &self,
        path: &Path,
        pending: mm::PendingRetry,
        left: StoredChange,
        facts: Option<FileFacts>,
        earlier: &StoredRetry,
    ) {
        let _held = locked(&self.retry_lock);
        let Some(mut list) = self.read_retries() else {
            return;
        };
        list.retain(|r| r.pending.path != path);
        let change_file = self.store_body(earlier.change_file.as_ref(), Some(left));
        list.push(StoredRetry {
            pending,
            run: self.run.clone(),
            facts,
            change_file,
            link_folders: earlier.link_folders.clone(),
            created: earlier.created,
        });
        self.write_retries(&list);
    }

    /// Updates the notes after a save of `path`. `capture` works out what the
    /// save was changing; it is called only when the save is to be tried again.
    fn after<T>(
        &self,
        path: &Path,
        folders: &[PathBuf],
        result: &Result<T, mm::SaveFailure>,
        capture: impl FnOnce() -> Option<StoredChange>,
    ) {
        match result {
            Ok(_) | Err(mm::SaveFailure::Final { .. }) => self.note(path, None),
            Err(mm::SaveFailure::RetryLater { pending, .. }) => {
                self.note_failure(
                    path,
                    pending.clone(),
                    capture(),
                    file_facts(path).ok(),
                    folders,
                );
            }
            // Stopped by the app, or a kind this build does not know: an
            // earlier note stays as it is.
            Err(_) => {}
        }
    }

    /// Notes that the file at `old` is now at `new`. Only a note whose file
    /// is still exactly as `facts_before` says follows it; the new place's
    /// facts are taken here.
    fn moved(&self, old: &Path, new: &Path, facts_before: &FileFacts) {
        let _held = locked(&self.retry_lock);
        let Some(mut list) = self.read_retries() else {
            return;
        };
        let Some(record) = list.iter_mut().find(|r| r.pending.path == old) else {
            return;
        };
        if record.facts.as_ref() != Some(facts_before) || facts_before.changed.is_none() {
            return;
        }
        record.pending.path = new.to_path_buf();
        record.facts = file_facts(new).ok();
        self.write_retries(&list);
    }

    /// As [`Self::moved`], for a move made by publishing: repeatable, says
    /// when the notes cannot be read, keeps fields this build does not know,
    /// and takes the new facts from the caller. With `after` `None` the note
    /// follows the file but keeps its old facts, so nothing is written to a
    /// file that could not be shown to be the one moved.
    ///
    /// A note already under the new place that describes the file there now
    /// stays, and ours is left where it was; an older one is removed with its
    /// change.
    ///
    /// # Errors
    ///
    /// The notes cannot be read or written; they are then left as they are.
    pub(crate) fn follow(&self, moved: &Relocated) -> Result<(), String> {
        let _held = locked(&self.retry_lock);
        let fail = |e: String| format!("Could not update the files to save again: {e}");
        let bytes = match std::fs::read(&self.retries) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(fail(e.to_string())),
        };
        let known: Vec<StoredRetry> =
            serde_json::from_slice(&bytes).map_err(|e| fail(e.to_string()))?;
        let mut list: Vec<serde_json::Value> =
            serde_json::from_slice(&bytes).map_err(|e| fail(e.to_string()))?;
        let Some(before) = moved.before.filter(|f| f.changed.is_some()) else {
            return Ok(());
        };
        let now = file_facts(&moved.to).ok();
        if known
            .iter()
            .any(|n| n.pending.path == moved.to && now.is_some() && n.facts == now)
        {
            return Ok(());
        }
        let mut any = false;
        for (note, value) in known.iter().zip(&mut list) {
            if note.pending.path != moved.from || note.facts != Some(before) {
                continue;
            }
            value["pending"]["path"] =
                serde_json::to_value(&moved.to).map_err(|e| fail(e.to_string()))?;
            if let Some(after) = moved.after {
                value["facts"] = serde_json::to_value(after).map_err(|e| fail(e.to_string()))?;
            }
            any = true;
        }
        if any {
            let older: Vec<bool> = known.iter().map(|n| n.pending.path == moved.to).collect();
            let mut next = older.iter();
            list.retain(|_| !next.next().copied().unwrap_or(false));
            write_json(&self.retries, &list, "the files to save again")
                .map_err(|e| fail(e.to_string()))?;
            let gone = known.iter().zip(&older).filter(|(_, older)| **older);
            for name in gone.filter_map(|(n, _)| n.change_file.as_deref()) {
                self.delete_change(name);
            }
        }
        Ok(())
    }

    /// Notes that the folder `old` is now `new`: every note for a file under
    /// it follows. The facts are kept (a folder's own name is not a file's
    /// change time).
    fn moved_folder(&self, old: &Path, new: &Path) {
        let _held = locked(&self.retry_lock);
        let Some(mut list) = self.read_retries() else {
            return;
        };
        let mut any = false;
        for record in &mut list {
            if let Ok(rest) = record.pending.path.strip_prefix(old) {
                record.pending.path = new.join(rest);
                any = true;
            }
        }
        if any {
            self.write_retries(&list);
        }
    }

    /// The notes that hold a change that can be redone.
    fn redoable(&self) -> Vec<StoredRetry> {
        let _held = locked(&self.retry_lock);
        self.read_retries()
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.change_file.is_some() && r.facts.is_some())
            .collect()
    }

    fn last_cleanup_path(&self) -> PathBuf {
        self.retries.with_file_name("last-cleanup")
    }

    /// Whether the search for leftover temporary files is due again. A time
    /// that cannot be read, or that is in the future, counts as due.
    fn cleanup_due(&self, now: u64) -> bool {
        std::fs::read_to_string(self.last_cleanup_path())
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
            .is_none_or(|last| last > now || now - last >= LEFTOVER_AGE.as_secs())
    }

    /// Notes that the search for leftover temporary files ran at `now`.
    fn cleaned(&self, now: u64) {
        if let Err(e) = write_json(&self.last_cleanup_path(), &now, "the last tidy-up time") {
            log::warn!("{e}");
        }
    }

    /// Removes change files that no note names.
    fn remove_unowned_changes(&self) {
        let _held = locked(&self.retry_lock);
        let Some(list) = self.read_retries() else {
            return;
        };
        let Ok(entries) = std::fs::read_dir(&self.changes) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".json")
                && !list
                    .iter()
                    .any(|r| r.change_file.as_deref() == Some(name.as_str()))
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

// ------------------------------------------------------------
// Doing a failed save again
// ------------------------------------------------------------

/// How a redo of one stored change ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Redo {
    /// The change was saved.
    Saved,
    /// It could not be saved yet; it stays noted.
    Left,
    /// The file is not as it was when the save failed, so nothing was written
    /// and the change was dropped.
    ChangedSince,
    /// It could not be saved after the tries allowed, or the stored change
    /// was too old or unreadable. Dropped.
    GaveUp,
    /// The file is gone. Dropped.
    Missing,
    /// The note holds no change to redo.
    Nothing,
}

/// How the parts of one redo ended.
#[derive(Default)]
struct Tally {
    saved: bool,
    cancelled: bool,
    retry: Option<mm::PendingRetry>,
}

impl Tally {
    /// Records one part's result; `true` when the part is still to do.
    fn judge(&mut self, path: &Path, what: &str, result: Result<(), mm::SaveFailure>) -> bool {
        match result {
            Ok(()) => {
                self.saved = true;
                false
            }
            Err(mm::SaveFailure::RetryLater { pending, .. }) => {
                self.retry = Some(match self.retry.take() {
                    Some(first) if first.runs_left <= pending.runs_left => first,
                    _ => pending,
                });
                true
            }
            Err(mm::SaveFailure::Final { error, .. }) => {
                log::warn!("Saving {what} into {} again: {error}", path.display());
                false
            }
            Err(_) => {
                self.cancelled = true;
                true
            }
        }
    }
}

/// Tries one noted change again, to the file as it is now.
///
/// **Nothing is written unless the file still matches the facts taken when the
/// save failed**, and never in answer to a mismatch are new facts taken
/// (`ChangedSinceChecked` is final). The caller holds the file's write lock.
fn redo_record(
    config: &SaveConfig,
    store: &Store,
    cancel: Option<&AtomicBool>,
    record: &StoredRetry,
) -> Redo {
    let path = record.pending.path.as_path();
    let (Some(name), Some(facts)) = (record.change_file.as_deref(), record.facts) else {
        return Redo::Nothing;
    };
    let age = unix_now().saturating_sub(record.created);
    if record.created > 0 && age > CHANGE_KEEP.as_secs() {
        log::info!(
            "A change to {} was kept for more than 90 days and is dropped",
            path.display()
        );
        store.note(path, None);
        return Redo::GaveUp;
    }
    if crate::services::library_check::read::is_cloud_only(path) {
        return Redo::Left;
    }
    match std::fs::metadata(path) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // A drive that is not connected leaves the folder missing too:
            // the change waits. A folder that is there with the file gone
            // means it was moved or deleted.
            if path.parent().is_some_and(Path::exists) {
                log::debug!("{} is gone; its stored change is dropped", path.display());
                store.note(path, None);
                return Redo::Missing;
            }
            return Redo::Left;
        }
        Err(_) => return Redo::Left,
    }
    let Some(change) = store.read_change(name) else {
        log::warn!("The stored change for {} cannot be read", path.display());
        store.note(path, None);
        return Redo::GaveUp;
    };
    match file_facts(path) {
        Ok(now) if now.changed.is_some() && now == facts => {}
        Ok(_) => {
            log::info!(
                "{} changed since the save failed, so the stored change was not \
                 written and is dropped",
                path.display()
            );
            store.note(path, None);
            return Redo::ChangedSince;
        }
        Err(_) => return Redo::Left,
    }

    let warned = |warning: &mm::SaveWarning| log::warn!("Saving again: {warning}");
    let settings = config.library_settings(cancel, &store.journal, Some(&warned));
    // A note from an earlier run counts this run once; one made in this run
    // does not count again.
    let previous = (record.run != store.run).then(|| record.pending.clone());

    let mut left = StoredChange {
        whats: change.whats.clone(),
        ..Default::default()
    };
    let mut tally = Tally::default();
    if !change.mp4.is_empty() {
        let result = in_library(|| {
            mm::edit_tags_with(path, &settings, previous.as_ref(), |tag| {
                for step in &change.mp4 {
                    apply_change(tag, step);
                }
            })
        })
        .map(|_| ());
        if tally.judge(path, "details", result) {
            left.mp4 = change.mp4.clone();
        }
    }
    if !change.common.is_empty() {
        if tally.cancelled {
            left.common = change.common.clone();
        } else {
            let result = write_tags_any(
                config,
                store,
                path,
                &change.common,
                &settings,
                previous.as_ref(),
            );
            if tally.judge(path, "tags", result) {
                left.common = change.common.clone();
            }
        }
    }
    let Tally {
        saved,
        cancelled,
        retry,
        ..
    } = tally;

    if left.is_empty() {
        store.note(path, None);
        return if saved { Redo::Saved } else { Redo::GaveUp };
    }
    if cancelled && !saved {
        return Redo::Left;
    }
    let mut pending = retry.unwrap_or_else(|| record.pending.clone());
    if record.run == store.run {
        // Asked again in the same run: it has not used up another run.
        pending.runs_left = pending.runs_left.min(record.pending.runs_left);
    }
    store.keep(path, pending, left, file_facts(path).ok(), record);
    Redo::Left
}

/// Redoes whatever is noted for `path`, before a new save of it. The caller
/// holds the file's write lock.
fn redo_before_save(config: &SaveConfig, store: &Store, cancel: Option<&AtomicBool>, path: &Path) {
    let Some(record) = store.record_of(path) else {
        return;
    };
    if record.change_file.is_none() {
        return;
    }
    let ended = redo_record(config, store, cancel, &record);
    log::debug!(
        "Saving an earlier change to {} again: {ended:?}",
        path.display()
    );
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
    capture: impl FnOnce() -> Option<StoredChange>,
) -> Result<T, NotSaved> {
    if crate::services::library_check::read::is_cloud_only(path) {
        let problem = SaveProblem {
            at: std::time::Instant::now(),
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
            at: std::time::Instant::now(),
            path: warning.path().into(),
            what,
            kind: ProblemKind::DriveNote,
            detail: warning.to_string(),
        });
    };
    // A change that failed to save earlier is redone first, so the new one
    // goes on top of it. The caller holds the file's write lock.
    redo_before_save(config, store, cancel, path);
    let settings = config.library_settings(cancel, &store.journal, Some(&on_warning));
    let previous = store.previous(path);
    let result = run(&settings, previous.as_ref());
    store.after(path, &config.link_folders, &result, capture);
    result.map_err(|failure| not_saved(path, what, failure))
}

/// [`edit_mp4`] with the settings and store given, and no start-up gate.
pub fn edit_mp4_with(
    config: &SaveConfig,
    store: &Store,
    cancel: Option<&AtomicBool>,
    path: &Path,
    what: SaveWhat,
    edit: impl FnMut(&mut mp4ameta::Tag),
) -> Result<mm::MigrationReport, NotSaved> {
    let edit = std::cell::RefCell::new(edit);
    save(
        config,
        store,
        cancel,
        path,
        what,
        |settings, previous| {
            in_library(|| {
                mm::edit_tags_with(path, settings, previous, |tag: &mut mp4ameta::Tag| {
                    (edit.borrow_mut())(tag)
                })
            })
        },
        // Only for a save to be tried again: the file is as it was, so the
        // change is what `edit` does to a fresh reading of it.
        || {
            let before = mp4ameta::Tag::read_from_path(path).ok()?;
            let mut after = before.clone();
            (edit.borrow_mut())(&mut after);
            let change = diff_tags(&before, &after);
            (!change.is_empty()).then(|| StoredChange {
                mp4: vec![change],
                common: Vec::new(),
                whats: vec![what],
            })
        },
    )
}

/// Writes common tags to a file: a Matroska file by a checked FFmpeg rewrite,
/// any other by the shared library.
fn write_tags_any(
    config: &SaveConfig,
    store: &Store,
    path: &Path,
    tags: &[(mm::CommonTag, String)],
    settings: &mm::SaveSettings<'_>,
    previous: Option<&mm::PendingRetry>,
) -> Result<(), mm::SaveFailure> {
    if matroska_tags::is_matroska(path) {
        matroska_save(config, store, path, tags, settings, previous)
    } else {
        in_library(|| mm::write_tags_with(path, tags, settings, previous))
    }
}

/// Deletes a new Matroska copy however the save ends.
struct TempCopy(PathBuf);

impl Drop for TempCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The FFmpeg to use: the person's own path from Settings when it names a
/// file that is there, else MeedyaDL's own copy when that is there.
fn chosen_ffmpeg(own: Option<&str>, managed: PathBuf) -> Option<PathBuf> {
    own.map(str::trim)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| managed.exists().then_some(managed))
}

/// FFmpeg's `ffprobe`, which sits beside it; a plain refusal saying so when
/// it is not there (rather than "FFmpeg is not installed").
fn ffprobe_for(ffmpeg: &Path) -> Result<PathBuf, matroska_tags::Refused> {
    let probe = ffprobe_beside(ffmpeg);
    // A bare name (`ffprobe`) is looked up on the PATH when it is started;
    // only a full path can be checked here.
    if probe.components().count() <= 1 || probe.is_file() {
        Ok(probe)
    } else {
        Err(matroska_tags::Refused::Other(
            "ffprobe, which comes with FFmpeg, was not found beside it, so it could not be changed safely"
                .into(),
        ))
    }
}

/// FFmpeg's `ffprobe`, which sits beside it.
fn ffprobe_beside(ffmpeg: &Path) -> PathBuf {
    let mut probe = ffmpeg.with_file_name("ffprobe");
    if let Some(ext) = ffmpeg.extension() {
        probe.set_extension(ext);
    }
    probe
}

/// Saves loudness values into a Matroska file (#329, D-136).
///
/// Only a file FFmpeg itself made is rewritten. FFmpeg copies every track as
/// it is into a new file in the app's own folder; the copy is accepted only
/// if every packet and every detail is the same apart from the new tags, and
/// then goes in through the library's own swap (`replace_with_checked`), which
/// compares the copy byte for byte, keeps permissions, handles every name of a
/// hard-linked file and keeps the records. The file is untouched on every
/// failure. The caller holds the file's write lock throughout.
fn matroska_save(
    config: &SaveConfig,
    store: &Store,
    path: &Path,
    tags: &[(mm::CommonTag, String)],
    settings: &mm::SaveSettings<'_>,
    previous: Option<&mm::PendingRetry>,
) -> Result<(), mm::SaveFailure> {
    use matroska_tags::Refused;
    let fail = |refused: Refused| {
        let error = match refused {
            Refused::Cancelled => mm::SaveError::Cancelled { path: path.into() },
            Refused::NoSpace => mm::SaveError::NotEnoughSpace { path: path.into() },
            other => mm::SaveError::NotConfirmed {
                path: path.into(),
                reason: other.reason(),
            },
        };
        mm::after_failure(previous, path, error, 1, &config.retries)
    };
    let cancel = settings.cancel;
    let work = || -> Result<(PathBuf, mm::FileFacts, TempCopy), Refused> {
        // 1. Only the five loudness values are written this way.
        let mut names = Vec::new();
        for (tag, value) in tags {
            let name = tag.vorbis_comment_name().to_ascii_uppercase();
            if !matroska_tags::LOUDNESS_NAMES.contains(&name.as_str()) {
                return Err(Refused::NotLoudness);
            }
            names.push((name, value.clone()));
        }
        let ffmpeg = config.ffmpeg.clone().ok_or(Refused::NoFfmpeg)?;
        let ffprobe = ffprobe_for(&ffmpeg)?;
        // 2. The facts, before anything reads the file.
        let facts = mm::file_facts(path)
            .map_err(|e| Refused::Other(format!("the file could not be read: {e}")))?;
        // 3. Only a file FFmpeg made.
        let head = {
            use std::io::Read;
            let mut head = Vec::new();
            std::fs::File::open(path)
                .and_then(|f| {
                    f.take(matroska_tags::HEAD_BYTES as u64)
                        .read_to_end(&mut head)
                })
                .map_err(|e| Refused::Other(format!("the file could not be read: {e}")))?;
            head
        };
        if !matroska_tags::made_by_ffmpeg(&head) {
            return Err(Refused::NotMadeByFfmpeg);
        }
        // 4. FFmpeg makes the new copy in the app's own folder.
        std::fs::create_dir_all(&store.rewrites).map_err(|e| {
            Refused::Other(format!("a place for the new copy could not be made: {e}"))
        })?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mkv")
            .to_ascii_lowercase();
        let copy = store
            .rewrites
            .join(format!("{}.{ext}", uuid::Uuid::new_v4()));
        let guard = TempCopy(copy.clone());
        let made = matroska_tags::run_tool(
            &ffmpeg,
            &matroska_tags::rewrite_args(path, &copy, &names),
            cancel,
            matroska_tags::REWRITE_LIMIT,
        )?;
        if !made.success {
            log::debug!(
                "FFmpeg rewrite of {} failed: {}",
                path.display(),
                made.stderr
            );
            return Err(if matroska_tags::says_no_space(&made.stderr) {
                Refused::NoSpace
            } else {
                Refused::Other("FFmpeg could not make a new copy of it".into())
            });
        }
        // 5. Every packet the same.
        let limit = matroska_tags::REWRITE_LIMIT;
        let listing = |file: &Path| -> Result<String, Refused> {
            let out = matroska_tags::run_tool(
                &ffmpeg,
                &matroska_tags::framehash_args(file),
                cancel,
                limit,
            )?;
            if out.success {
                Ok(out.stdout)
            } else {
                Err(Refused::NotIdentical)
            }
        };
        if !matroska_tags::listings_match(&listing(path)?, &listing(&copy)?) {
            return Err(Refused::NotIdentical);
        }
        // 6. Every track, chapter and detail the same.
        let probe = |file: &Path| -> Result<serde_json::Value, Refused> {
            let out =
                matroska_tags::run_tool(&ffprobe, &matroska_tags::probe_args(file), cancel, limit)?;
            if !out.success {
                return Err(Refused::LostDetails);
            }
            serde_json::from_str(&out.stdout).map_err(|_| Refused::LostDetails)
        };
        matroska_tags::compare_probes(&probe(path)?, &probe(&copy)?, &names)?;
        Ok((copy, facts, guard))
    };
    let (copy, facts, _guard) = work().map_err(fail)?;
    // 7. The library's own swap.
    in_library(|| mm::replace_with_checked(path, &copy, &facts, settings, previous))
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
    save(
        config,
        store,
        cancel,
        path,
        what,
        |settings, previous| write_tags_any(config, store, path, tags, settings, previous),
        || {
            Some(StoredChange {
                mp4: Vec::new(),
                common: tags.to_vec(),
                whats: vec![what],
            })
        },
    )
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
    in_library(|| {
        mm::edit_tags_with(to, &settings, None, |tag: &mut mp4ameta::Tag| {
            tag.clear_meta_items();
            for (ident, data) in source.data() {
                tag.add_data(ident.clone(), data.clone());
            }
        })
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
    in_library(|| mm::replace_with_checked(path, new_copy, expected, &settings, previous))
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
        at: std::time::Instant::now(),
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
    crate::services::held_files::start(app);
    set_gate(Gate::Finishing);
    let spawned = std::thread::Builder::new()
        .name("finish-saves".into())
        .spawn(|| {
            let opened = OpenGate;
            let began = std::time::Instant::now();
            let Some((app, closing)) = APP.get() else {
                return;
            };
            let config = current_config();
            let mut trouble = Vec::new();
            let warned = |warning: &mm::SaveWarning| log::warn!("{warning}");
            let settings = config.library_settings(Some(closing), &STORE.journal, Some(&warned));
            // One recovery for everything a crash can leave half done: saves
            // of existing files first, then the shared library's records of
            // new files being given their names and of old files being
            // set aside (#1448), before anything new is saved or published.
            let write_store = crate::services::held_files::store(app);
            let publish = crate::services::held_files::recovery_settings(write_store);
            match in_library(|| mm::publish::recover_all(&settings, write_store, &publish)) {
                Ok(report) => {
                    trouble.extend(crate::services::held_files::recovery_lines(&report));
                    for (record, result) in report.saves {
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
            // Old new-copies of Matroska files are only derived copies.
            STORE.empty_rewrites();
            drop(opened);
            // Old copies whose days are up go to the Trash, now that
            // recovery has settled every record.
            crate::services::held_files::expire_at_start(app);

            // Walking the whole download folder is slow on a cloud or network
            // drive, so it is done at most once in the time a leftover file
            // must be old before it is removed.
            if !STORE.cleanup_due(unix_now()) {
                wait_for_the_page(began, closing);
                tell_the_person(app, &trouble);
                return;
            }
            let report = in_library(|| {
                mm::remove_leftover_save_files(
                    &config.link_folders,
                    LEFTOVER_AGE,
                    Some(&STORE.journal),
                )
            });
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
            STORE.cleaned(unix_now());
            wait_for_the_page(began, closing);
            tell_the_person(app, &trouble);
        });
    if let Err(e) = spawned {
        log::error!("Could not start finishing earlier saves: {e}");
        set_gate(Gate::Open);
    }
}

/// How long after start-up the screen is taken to be listening.
const PAGE_READY_AFTER: Duration = Duration::from_secs(10);

/// Holds a start-up notice back until the screen can receive it.
fn wait_for_the_page(began: std::time::Instant, closing: &AtomicBool) {
    while began.elapsed() < PAGE_READY_AFTER && !closing.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(200));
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
// Doing failed saves again, in the running app (#1516, #1524)
// ============================================================

/// What makes MeedyaDL go through the changes that could not be saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedoWhen {
    /// At start, after any repairs.
    Start,
    /// The folders searched for other names of a file were changed: only the
    /// files that were waiting for that are tried.
    FoldersChanged,
}

/// How many files each kind of end came to.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct RedoCounts {
    saved: usize,
    changed: usize,
    waiting: usize,
    gave_up: usize,
}

impl RedoCounts {
    fn add(&mut self, ended: Redo) {
        match ended {
            Redo::Saved => self.saved += 1,
            Redo::ChangedSince => self.changed += 1,
            Redo::Left => self.waiting += 1,
            Redo::GaveUp => self.gave_up += 1,
            Redo::Missing | Redo::Nothing => {}
        }
    }

    /// The plain lines to show, one for each kind that happened.
    fn lines(self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.saved > 0 {
            lines.push(format!(
                "MeedyaDL finished saving changes to {} file(s) that could not be saved earlier.",
                self.saved
            ));
        }
        if self.changed > 0 {
            lines.push(format!(
                "Changes to {} file(s) were not saved because the file changed since; they \
                 were left as they are.",
                self.changed
            ));
        }
        if self.waiting > 0 {
            lines.push(format!(
                "{} file(s) still could not be saved; MeedyaDL will try again next time it \
                 starts.",
                self.waiting
            ));
        }
        if self.gave_up > 0 {
            lines.push(format!(
                "{} file(s) could not be saved after several tries and were left as they are.",
                self.gave_up
            ));
        }
        lines
    }
}

/// Whether anything noted could be redone.
pub fn has_changes_to_redo() -> bool {
    !STORE.redoable().is_empty()
}

/// Waits for the start-up gate. `false` when MeedyaDL is closing or saving
/// never started.
fn wait_for_gate(closing: &AtomicBool) -> bool {
    let mut gate = locked(&GATE.0);
    while *gate != Gate::Open {
        if *gate == Gate::NotStarted || closing.load(Ordering::Relaxed) {
            return false;
        }
        gate = GATE
            .1
            .wait_timeout(gate, Duration::from_millis(200))
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    true
}

/// Waits until earlier saves have been finished off, so that saving and
/// publishing may begin. `false` when MeedyaDL is closing or saving never
/// started.
pub(crate) async fn wait_until_open() -> bool {
    tauri::async_runtime::spawn_blocking(|| {
        APP.get().is_some_and(|(_, closing)| wait_for_gate(closing))
    })
    .await
    .unwrap_or(false)
}

/// Tries again each change that could not be saved. Local files only, so it
/// works offline. Runs on a blocking thread, one file at a time, each under
/// its own write lock and never two at once.
pub async fn run_pending_saves(app: AppHandle, when: RedoWhen) {
    let _ = tauri::async_runtime::spawn_blocking(move || redo_all(&app, when)).await;
}

fn redo_all(app: &AppHandle, when: RedoWhen) {
    let Some((_, closing)) = APP.get() else {
        return;
    };
    if !wait_for_gate(closing) {
        return;
    }
    if when == RedoWhen::Start {
        STORE.remove_unowned_changes();
    }
    let config = current_config();
    let mut counts = RedoCounts::default();
    for record in STORE.redoable() {
        if closing.load(Ordering::Relaxed) {
            break;
        }
        if when == RedoWhen::FoldersChanged
            && (record.pending.class != mm::FailureClass::NamesNotFound
                || record.link_folders == config.link_folders)
        {
            continue;
        }
        let _held = crate::utils::file_locks::global().lock_blocking(&record.pending.path);
        // The note may have changed while this one waited for the lock.
        let Some(now) = STORE.record_of(&record.pending.path) else {
            continue;
        };
        counts.add(redo_record(&config, &STORE, Some(closing), &now));
    }
    for line in counts.lines() {
        log::info!("{line}");
        crate::utils::activity_log::emit_app_log(app, &line);
    }
}

/// A file noted for a later try was renamed from `old` to `new`; `facts_before`
/// are the file's facts just before. Call right after the rename, while the
/// file's write lock is held.
pub fn moved(old: &Path, new: &Path, facts_before: Option<&FileFacts>) {
    if let (Some(facts), Some(_)) = (facts_before, APP.get()) {
        STORE.moved(old, new, facts);
    }
}

/// A folder was renamed from `old` to `new`.
pub fn moved_folder(old: &Path, new: &Path) {
    // Without a running app (tests) there is nothing noted to follow.
    if APP.get().is_some() {
        STORE.moved_folder(old, new);
    }
}

// ============================================================
// Faults inside the tag library
// ============================================================

thread_local! {
    /// Set while this thread is inside one of the shared library's save
    /// functions, which catches a fault in the tag library itself.
    static IN_LIBRARY_SAVE: Cell<bool> = const { Cell::new(false) };
}

/// Runs `call`, a shared-library save, marked as such for the panic filter.
fn in_library<T>(call: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            IN_LIBRARY_SAVE.set(self.0);
        }
    }
    let _restore = Restore(IN_LIBRARY_SAVE.replace(true));
    call()
}

/// Reads one file's MP4 tags for a look-only purpose. A damaged file that
/// makes the tag library panic is answered with `None` (and is not filed as a
/// crash of MeedyaDL), so the caller can carry on instead of hanging.
#[must_use]
pub fn read_tag_guarded(path: &Path) -> Option<mp4ameta::Tag> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        in_library(|| mp4ameta::Tag::read_from_path(path).ok())
    }))
    .unwrap_or(None)
}

#[cfg(test)]
mod ffmpeg_choice_tests {
    use super::*;

    #[test]
    fn the_persons_own_ffmpeg_wins_when_it_is_there() {
        let d = tempfile::tempdir().unwrap();
        let own = d.path().join("ffmpeg");
        std::fs::write(&own, b"x").unwrap();
        let managed = d.path().join("managed-ffmpeg");
        std::fs::write(&managed, b"x").unwrap();
        assert_eq!(
            chosen_ffmpeg(own.to_str(), managed.clone()),
            Some(own.clone())
        );
        // A path that is not a file falls back to the managed copy.
        assert_eq!(
            chosen_ffmpeg(Some("/no/such/ffmpeg"), managed.clone()),
            Some(managed)
        );
        assert_eq!(chosen_ffmpeg(None, d.path().join("absent")), None);
    }

    #[test]
    fn a_missing_ffprobe_is_reported_as_missing_ffprobe() {
        let d = tempfile::tempdir().unwrap();
        let ffmpeg = d.path().join("ffmpeg");
        std::fs::write(&ffmpeg, b"x").unwrap();
        let reason = ffprobe_for(&ffmpeg).unwrap_err().reason();
        assert!(reason.contains("ffprobe"), "{reason}");
        std::fs::write(d.path().join("ffprobe"), b"x").unwrap();
        assert!(ffprobe_for(&ffmpeg).is_ok());
    }
}

#[cfg(test)]
mod read_guard_tests {
    #[test]
    fn a_file_that_is_not_audio_reads_as_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("x.m4a");
        std::fs::write(&f, b"not really audio").unwrap();
        assert!(super::read_tag_guarded(&f).is_none());
    }
}

/// Whether a fault there is one the shared library catches and handles. A
/// fault from MeedyaDL's own reading of a file is not, so it is still filed.
fn is_handled_panic(file: &str) -> bool {
    IN_LIBRARY_SAVE.get() && is_tag_library_panic(file)
}

/// Whether a fault at this source location is inside the MP4 tag library.
fn is_tag_library_panic(file: &str) -> bool {
    file.replace('\\', "/")
        .split('/')
        .any(|part| part == "mp4ameta" || part.starts_with("mp4ameta-"))
}

/// A damaged file can make the MP4 tag library panic. During a save the shared
/// library catches that and refuses the save, so it must not also be filed as
/// a crash of MeedyaDL. Any other fault goes to the earlier handlers. Call after crash reporting has set up its own handlers.
pub fn install_panic_filter() {
    let earlier = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(at) = info.location() {
            if is_handled_panic(at.file()) {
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
    use mp4ameta::{Data, DataIdent, FreeformIdent, Tag};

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
        // The first change has used up its tries and is given up when this
        // run redoes it. The new change is a new save, with tries of its own.
        assert!(mark(&cfg, &fourth, &file).is_err());
        assert_eq!(runs_left(&fourth), Some(3));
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
    fn a_tag_library_fault_is_filtered_only_during_a_library_save() {
        let inside = "vendor/mp4ameta/src/lib.rs";
        assert!(!is_handled_panic(inside));
        assert!(in_library(|| is_handled_panic(inside)));
        assert!(!in_library(|| is_handled_panic("src/utils/tag_save.rs")));
        assert!(!is_handled_panic(inside));
    }

    #[test]
    fn problems_go_to_the_download_they_belong_to() {
        let mut old = problem(ProblemKind::Busy, "old.m4a");
        old.path = PathBuf::from("/other/old.m4a");
        old.at = std::time::Instant::now()
            .checked_sub(UNCLAIMED_AFTER)
            .unwrap_or(old.at);
        let mut new = problem(ProblemKind::Busy, "new.m4a");
        new.path = PathBuf::from("/other/new.m4a");
        let mine = problem(ProblemKind::Busy, "mine.m4a");
        let aged = old.at.elapsed() >= UNCLAIMED_AFTER;

        let (taken, stale, keep) = share_out(vec![old, new, mine], &[PathBuf::from("/music")]);

        assert_eq!(taken.len(), 1);
        assert!(taken[0].path.ends_with("mine.m4a"));
        // On a machine started less than two hours ago no earlier moment can
        // be named, so nothing is old there.
        assert_eq!(stale.len(), usize::from(aged));
        assert_eq!(keep.len(), 2 - usize::from(aged));
    }

    #[test]
    fn leftover_files_are_looked_for_at_most_once_a_week() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        let week = LEFTOVER_AGE.as_secs();
        assert!(store.cleanup_due(week * 10));
        store.cleaned(week * 10);
        assert!(!store.cleanup_due(week * 10));
        assert!(!store.cleanup_due(week * 11 - 1));
        assert!(store.cleanup_due(week * 11));
        assert!(store.cleanup_due(week * 9), "a time in the future");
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
            at: std::time::Instant::now(),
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
    // Redoing a failed save (#1516, #1524)
    // ----------------------------------------------------------

    fn tag_with(values: &[(DataIdent, Data)]) -> Tag {
        let mut tag = Tag::default();
        for (ident, data) in values {
            tag.add_data(ident.clone(), data.clone());
        }
        tag
    }

    fn freeform(name: &'static str) -> DataIdent {
        DataIdent::freeform("MeedyaMeta", name)
    }

    fn pending(path: &Path, runs_left: u32, class: mm::FailureClass) -> mm::PendingRetry {
        mm::PendingRetry {
            path: path.to_path_buf(),
            runs_left,
            class,
            last_error: "x".into(),
        }
    }

    fn some_facts(len: u64) -> FileFacts {
        FileFacts {
            len,
            modified: None,
            identity: (1, 2),
            changed: Some(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(5)),
        }
    }

    fn change_of(mark: &'static str) -> StoredChange {
        StoredChange {
            mp4: vec![diff_tags(
                &Tag::default(),
                &tag_with(&[(freeform(mark), Data::Utf8("v".into()))]),
            )],
            common: Vec::new(),
            whats: vec![SaveWhat::Details],
        }
    }

    #[test]
    fn a_change_found_by_comparing_turns_the_old_tag_into_the_new_one() {
        let title = DataIdent::fourcc(*b"\xa9nam");
        let before = tag_with(&[
            (title.clone(), Data::Utf8("Old".into())),
            (freeform("Gone"), Data::Utf8("x".into())),
            (freeform("Kept"), Data::Utf8("same".into())),
            (freeform("Many"), Data::Utf8("one".into())),
        ]);
        let mut after = before.clone();
        after.set_data(title.clone(), Data::Utf8("New".into()));
        after.remove_data_of(&freeform("Gone"));
        after.set_data(freeform("Fresh"), Data::Utf8("f".into()));
        after.remove_data_of(&freeform("Many"));
        after.add_data(freeform("Many"), Data::Utf8("a".into()));
        after.add_data(freeform("Many"), Data::Utf8("b".into()));
        after.set_data(
            DataIdent::fourcc(*b"covr"),
            Data::Jpeg(vec![0xff, 0xd8, 0, 1, 2]),
        );
        let change = diff_tags(&before, &after);
        assert!(!change.is_empty());

        let mut rebuilt = before.clone();
        apply_change(&mut rebuilt, &change);
        let all = |t: &Tag| -> Vec<(String, Data)> {
            let mut v: Vec<(String, Data)> =
                t.data().map(|(i, d)| (i.to_string(), d.clone())).collect();
            v.sort_by(|a, b| a.0.cmp(&b.0));
            v
        };
        assert_eq!(all(&rebuilt), all(&after));
        assert!(diff_tags(&after, &after).is_empty());
    }

    #[test]
    fn every_kind_of_value_survives_being_stored() {
        let values = [
            Data::Reserved(vec![0, 1, 2]),
            Data::Utf8("é".into()),
            Data::Utf16("ü".into()),
            Data::Jpeg(vec![1, 2, 3]),
            Data::Png(vec![4]),
            Data::Bmp(vec![5, 6]),
            Data::BeSigned(vec![7]),
            Data::Unknown {
                code: 99,
                data: vec![8, 9],
            },
        ];
        for value in values {
            let text = serde_json::to_string(&StoredData::of(&value)).unwrap();
            let back: StoredData = serde_json::from_str(&text).unwrap();
            assert_eq!(back.to_data(), Some(value));
        }
        for ident in [DataIdent::fourcc(*b"\xa9nam"), freeform("Name")] {
            let text = serde_json::to_string(&StoredIdent::of(&ident)).unwrap();
            let back: StoredIdent = serde_json::from_str(&text).unwrap();
            assert_eq!(back.to_ident(), ident);
        }
        assert_eq!(StoredData::Jpeg("!!not base64".into()).to_data(), None);
    }

    #[test]
    fn a_note_written_before_changes_were_kept_still_loads() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        std::fs::write(
            &store.retries,
            br#"[{"pending":{"path":"/m/a.m4a","runs_left":2,"class":"NamesNotFound",
                "last_error":"e"},"run":"old"}]"#,
        )
        .unwrap();
        let list = store.read_retries().unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].facts.is_none() && list[0].change_file.is_none());
        assert_eq!(list[0].created, 0);
        // It cannot be redone, and nothing is lost by asking.
        assert!(store.redoable().is_empty());
        let cfg = config(&[]);
        assert_eq!(redo_record(&cfg, &store, None, &list[0]), Redo::Nothing);
    }

    #[test]
    fn a_second_failure_is_added_after_the_first_while_the_file_is_the_same() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        let path = Path::new("/m/a.m4a");
        let facts = Some(some_facts(10));
        let class = mm::FailureClass::NamesNotFound;
        store.note_failure(
            path,
            pending(path, 3, class),
            Some(change_of("A")),
            facts,
            &[],
        );
        store.note_failure(
            path,
            pending(path, 3, class),
            Some(change_of("B")),
            facts,
            &[],
        );
        let list = store.read_retries().unwrap();
        assert_eq!(list.len(), 1);
        let body = store
            .read_change(list[0].change_file.as_ref().unwrap())
            .unwrap();
        assert_eq!(body.mp4.len(), 2);
        assert_eq!(body.mp4[0], change_of("A").mp4[0]);
        assert_eq!(body.mp4[1], change_of("B").mp4[0]);
        // Only one body file is kept for the one note.
        assert_eq!(std::fs::read_dir(&store.changes).unwrap().count(), 1);

        // A file that is different now gets only the new change.
        store.note_failure(
            path,
            pending(path, 3, class),
            Some(change_of("C")),
            Some(some_facts(11)),
            &[],
        );
        let list = store.read_retries().unwrap();
        let body = store
            .read_change(list[0].change_file.as_ref().unwrap())
            .unwrap();
        assert_eq!(body.mp4, change_of("C").mp4);

        // A failure with no change worked out keeps the earlier one.
        store.note_failure(
            path,
            pending(path, 3, class),
            None,
            Some(some_facts(11)),
            &[],
        );
        let list = store.read_retries().unwrap();
        let body = store
            .read_change(list[0].change_file.as_ref().unwrap())
            .unwrap();
        assert_eq!(body.mp4, change_of("C").mp4);

        store.note(path, None);
        assert!(store.read_retries().unwrap().is_empty());
        assert_eq!(std::fs::read_dir(&store.changes).unwrap().count(), 0);
    }

    #[test]
    fn a_change_is_dropped_when_the_facts_do_not_match_or_cannot_be_trusted() {
        let data = tempfile::tempdir().unwrap();
        let music = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        let cfg = config(&[music.path()]);
        let file = music.path().join("a.m4a");
        minimal_m4a(&file, 1, 1, false);
        let real = file_facts(&file).unwrap();
        let before = std::fs::read(&file).unwrap();
        let class = mm::FailureClass::NamesNotFound;

        for facts in [
            // The file is not as it was.
            FileFacts {
                len: real.len + 1,
                ..real
            },
            // The drive gives no change time: it can never be shown unchanged.
            FileFacts {
                changed: None,
                ..real
            },
        ] {
            store.note_failure(
                &file,
                pending(&file, 3, class),
                Some(change_of("A")),
                Some(facts),
                &[],
            );
            let record = store.record_of(&file).unwrap();
            assert_eq!(redo_record(&cfg, &store, None, &record), Redo::ChangedSince);
            assert!(store.record_of(&file).is_none());
            assert_eq!(std::fs::read(&file).unwrap(), before);
        }
        // Even equal facts with no change time are refused.
        let no_time = FileFacts {
            changed: None,
            ..real
        };
        assert_ne!(Some(real), Some(no_time));
    }

    #[test]
    fn a_missing_file_waits_if_its_drive_is_missing_and_is_dropped_if_not() {
        let data = tempfile::tempdir().unwrap();
        let music = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        let cfg = config(&[]);
        let class = mm::FailureClass::Temporary;

        let gone = music.path().join("gone.m4a");
        store.note_failure(
            &gone,
            pending(&gone, 3, class),
            Some(change_of("A")),
            Some(some_facts(1)),
            &[],
        );
        let record = store.record_of(&gone).unwrap();
        assert_eq!(redo_record(&cfg, &store, None, &record), Redo::Missing);
        assert!(store.record_of(&gone).is_none());

        let unplugged = music.path().join("no-such-drive").join("a.m4a");
        store.note_failure(
            &unplugged,
            pending(&unplugged, 3, class),
            Some(change_of("A")),
            Some(some_facts(1)),
            &[],
        );
        let record = store.record_of(&unplugged).unwrap();
        assert_eq!(redo_record(&cfg, &store, None, &record), Redo::Left);
        assert!(store.record_of(&unplugged).is_some());
    }

    #[test]
    fn a_noted_file_follows_a_rename_only_if_it_is_unchanged() {
        let data = tempfile::tempdir().unwrap();
        let music = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        let old = music.path().join("a.m4a");
        let new = music.path().join("a [Explicit].m4a");
        minimal_m4a(&old, 1, 1, false);
        let facts = file_facts(&old).unwrap();
        let class = mm::FailureClass::NamesNotFound;
        store.note_failure(
            &old,
            pending(&old, 3, class),
            Some(change_of("A")),
            Some(facts),
            &[],
        );
        std::fs::rename(&old, &new).unwrap();

        // Facts that do not match: the note stays where it was.
        store.moved(
            &old,
            &new,
            &FileFacts {
                len: facts.len + 1,
                ..facts
            },
        );
        assert!(store.record_of(&old).is_some() && store.record_of(&new).is_none());

        store.moved(&old, &new, &facts);
        assert!(store.record_of(&old).is_none());
        let record = store.record_of(&new).unwrap();
        assert_eq!(record.facts, file_facts(&new).ok());

        // A folder rename rewrites the front of the path and keeps the facts.
        let renamed = music.path().with_file_name("moved-folder");
        store.moved_folder(music.path(), &renamed);
        let record = store.record_of(&renamed.join("a [Explicit].m4a")).unwrap();
        assert_eq!(Some(record.facts), Some(file_facts(&new).ok()));
    }

    #[test]
    fn old_changes_expire_and_unowned_change_files_are_removed() {
        let data = tempfile::tempdir().unwrap();
        let music = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        let cfg = config(&[]);
        let file = music.path().join("a.m4a");
        minimal_m4a(&file, 1, 1, false);
        let class = mm::FailureClass::NamesNotFound;
        store.note_failure(
            &file,
            pending(&file, 3, class),
            Some(change_of("A")),
            file_facts(&file).ok(),
            &[],
        );

        let mut list = store.read_retries().unwrap();
        list[0].created = unix_now() - CHANGE_KEEP.as_secs() - 10;
        store.write_retries(&list);
        let record = store.record_of(&file).unwrap();
        assert_eq!(redo_record(&cfg, &store, None, &record), Redo::GaveUp);
        assert!(store.record_of(&file).is_none());

        std::fs::create_dir_all(&store.changes).unwrap();
        std::fs::write(store.changes.join("stray.json"), b"{}").unwrap();
        store.remove_unowned_changes();
        assert_eq!(std::fs::read_dir(&store.changes).unwrap().count(), 0);
    }

    #[cfg(unix)]
    fn failed_for_other_names() -> (
        tempfile::TempDir,
        tempfile::TempDir,
        tempfile::TempDir,
        Store,
        PathBuf,
        PathBuf,
    ) {
        let music = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        let file = music.path().join("a.m4a");
        let other = elsewhere.path().join("b.m4a");
        minimal_m4a(&file, 1, 1, false);
        std::fs::hard_link(&file, &other).unwrap();
        assert_eq!(
            kind_of(mark(&config(&[music.path()]), &store, &file)),
            ProblemKind::NamesNotFound
        );
        (music, elsewhere, data, store, file, other)
    }

    #[cfg(unix)]
    #[test]
    fn a_save_that_failed_for_other_names_is_redone_once_their_folder_is_added() {
        let (music, elsewhere, _data, store, file, other) = failed_for_other_names();
        let record = store.record_of(&file).unwrap();
        assert!(record.change_file.is_some() && record.facts.is_some());
        assert_eq!(record.link_folders, vec![music.path().to_path_buf()]);
        assert!(!marked(&file) && !marked(&other));

        let cfg = config(&[music.path(), elsewhere.path()]);
        assert_eq!(redo_record(&cfg, &store, None, &record), Redo::Saved);

        assert!(marked(&file) && marked(&other));
        assert!(store.read_retries().unwrap().is_empty());
        assert_eq!(std::fs::read_dir(&store.changes).unwrap().count(), 0);
        assert_eq!(leftovers(music.path()), Vec::<String>::new());
    }

    #[cfg(unix)]
    #[test]
    fn a_file_touched_after_the_failure_is_left_exactly_as_it_is() {
        let (music, elsewhere, _data, store, file, _other) = failed_for_other_names();
        let record = store.record_of(&file).unwrap();
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&file)
                .unwrap();
            f.write_all(&[0]).unwrap();
        }
        let touched = std::fs::read(&file).unwrap();

        let cfg = config(&[music.path(), elsewhere.path()]);
        assert_eq!(redo_record(&cfg, &store, None, &record), Redo::ChangedSince);

        assert_eq!(std::fs::read(&file).unwrap(), touched);
        assert!(store.record_of(&file).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_redo_that_still_cannot_save_stays_noted_and_counts_one_run() {
        let (music, _elsewhere, data, store, file, _other) = failed_for_other_names();
        // The same folders as before: it fails the same way, in a later run.
        let later = Store::at(data.path());
        let record = later.record_of(&file).unwrap();
        let cfg = config(&[music.path()]);
        assert_eq!(redo_record(&cfg, &later, None, &record), Redo::Left);
        assert_eq!(runs_left(&later), Some(2));
        // The same run asking again does not count again.
        let record = later.record_of(&file).unwrap();
        assert_eq!(redo_record(&cfg, &later, None, &record), Redo::Left);
        assert_eq!(runs_left(&later), Some(2));
        assert!(later.record_of(&file).unwrap().change_file.is_some());
        drop(store);
    }

    #[cfg(unix)]
    #[test]
    fn a_new_save_of_the_same_file_redoes_the_earlier_change_first() {
        let (music, elsewhere, _data, store, file, other) = failed_for_other_names();
        let cfg = config(&[music.path(), elsewhere.path()]);
        edit_mp4_with(&cfg, &store, None, &file, SaveWhat::Details, |tag| {
            tag.set_data(
                FreeformIdent::new_static("MeedyaMeta", "SaveTest2"),
                Data::Utf8("second".into()),
            );
        })
        .unwrap();
        assert!(marked(&file) && marked(&other));
        assert!(store.read_retries().unwrap().is_empty());
    }

    #[test]
    fn the_plain_lines_for_a_redo_say_only_what_happened() {
        assert!(RedoCounts::default().lines().is_empty());
        let lines = RedoCounts {
            saved: 2,
            changed: 1,
            waiting: 3,
            gave_up: 4,
        }
        .lines();
        assert_eq!(lines.len(), 4);
        assert!(lines[0].contains("finished saving changes to 2 file(s)"));
        assert!(lines[1].contains("changed since"));
        assert!(lines[2].contains("try again next time it starts"));
        assert!(lines[3].contains("after several tries"));
    }

    #[test]
    fn a_stored_name_that_points_outside_the_folder_is_never_read() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        std::fs::write(data.path().join("secret.json"), b"{}").unwrap();
        assert!(store.read_change("../secret.json").is_none());
        assert!(store.read_change("..\\secret.json").is_none());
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

    // ------------------------------------------------------------
    // Matroska loudness saves (#329, D-136)
    // ------------------------------------------------------------

    fn loudness() -> Vec<(mm::CommonTag, String)> {
        vec![
            (mm::CommonTag::ReplayGainTrackGain, "-4.20 dB".to_owned()),
            (mm::CommonTag::ReplayGainTrackPeak, "0.933254".to_owned()),
            (
                mm::CommonTag::ReplayGainReferenceLoudness,
                "-18.0 LUFS".to_owned(),
            ),
        ]
    }

    /// FFmpeg and ffprobe when both run here; the real-file tests say so and
    /// pass without doing anything when they do not.
    fn real_ffmpeg() -> Option<PathBuf> {
        let ffmpeg = PathBuf::from("ffmpeg");
        for tool in ["ffmpeg", "ffprobe"] {
            let ok = std::process::Command::new(tool)
                .arg("-version")
                .output()
                .is_ok_and(|o| o.status.success());
            if !ok {
                eprintln!("NOT RUN: {tool} is not on the PATH");
                return None;
            }
        }
        Some(ffmpeg)
    }

    /// A tiny file made by FFmpeg itself, with built-in codecs only.
    fn make_matroska(path: &Path, video: bool) {
        let mut args: Vec<&str> = vec!["-v", "error", "-y"];
        if video {
            args.extend(["-f", "lavfi", "-i", "testsrc=duration=1:size=64x64:rate=5"]);
        }
        args.extend(["-f", "lavfi", "-i", "sine=duration=1:frequency=440"]);
        if video {
            args.extend(["-c:v", "ffv1"]);
        }
        args.extend(["-c:a", "flac"]);
        let status = std::process::Command::new("ffmpeg")
            .args(&args)
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn matroska_config(link_folders: &[&Path], ffmpeg: Option<PathBuf>) -> SaveConfig {
        let mut cfg = config(link_folders);
        cfg.ffmpeg = ffmpeg;
        cfg
    }

    fn packets_of(path: &Path) -> String {
        let out = matroska_tags::run_tool(
            Path::new("ffmpeg"),
            &matroska_tags::framehash_args(path),
            None,
            Duration::from_secs(60),
        )
        .unwrap();
        assert!(out.success, "{}", out.stderr);
        matroska_tags::normalise_listing(&out.stdout)
    }

    fn file_tags_of(path: &Path) -> serde_json::Value {
        let out = matroska_tags::run_tool(
            Path::new("ffprobe"),
            &matroska_tags::probe_args(path),
            None,
            Duration::from_secs(60),
        )
        .unwrap();
        let json: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        json["format"]["tags"].clone()
    }

    #[test]
    fn matroska_loudness_is_saved_into_ffmpeg_made_files() {
        let Some(ffmpeg) = real_ffmpeg() else { return };
        for (name, video) in [("a.mkv", true), ("a.mka", false)] {
            let music = tempfile::tempdir().unwrap();
            let data = tempfile::tempdir().unwrap();
            let store = Store::at(data.path());
            let file = music.path().join(name);
            make_matroska(&file, video);
            let before = packets_of(&file);

            write_common_with(
                &matroska_config(&[music.path()], Some(ffmpeg.clone())),
                &store,
                None,
                &file,
                SaveWhat::Loudness,
                &loudness(),
            )
            .unwrap();

            let tags = file_tags_of(&file);
            assert_eq!(tags["REPLAYGAIN_TRACK_GAIN"], "-4.20 dB", "{name}");
            assert_eq!(tags["REPLAYGAIN_TRACK_PEAK"], "0.933254", "{name}");
            assert_eq!(
                tags["REPLAYGAIN_REFERENCE_LOUDNESS"], "-18.0 LUFS",
                "{name}"
            );
            assert_eq!(
                packets_of(&file),
                before,
                "{name}: sound or picture changed"
            );
            let rewrites = data.path().join("rewrites");
            let left = std::fs::read_dir(&rewrites).map_or(0, Iterator::count);
            assert_eq!(left, 0, "{name}: the new copy was left behind");
            assert_eq!(leftovers(music.path()), Vec::<String>::new());
        }
    }

    #[cfg(unix)]
    #[test]
    fn matroska_loudness_changes_every_name_of_a_linked_file() {
        let Some(ffmpeg) = real_ffmpeg() else { return };
        let music = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        let first = music.path().join("a.mka");
        let second = music.path().join("b.mka");
        make_matroska(&first, false);
        std::fs::hard_link(&first, &second).unwrap();

        write_common_with(
            &matroska_config(&[music.path()], Some(ffmpeg)),
            &store,
            None,
            &first,
            SaveWhat::Loudness,
            &loudness(),
        )
        .unwrap();

        for p in [&first, &second] {
            assert_eq!(file_tags_of(p)["REPLAYGAIN_TRACK_GAIN"], "-4.20 dB");
        }
    }

    #[test]
    fn a_matroska_file_from_another_program_is_left_alone() {
        let Some(ffmpeg) = real_ffmpeg() else { return };
        let music = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        let file = music.path().join("other.mka");
        make_matroska(&file, false);
        // Same-length rename of the writing program, as another tool would leave.
        let mut bytes = std::fs::read(&file).unwrap();
        let head = bytes.len().min(matroska_tags::HEAD_BYTES);
        let mut at = 0;
        while let Some(i) = bytes[at..head].windows(4).position(|w| w == b"Lavf") {
            bytes[at + i..at + i + 4].copy_from_slice(b"mkvm");
            at += i + 4;
        }
        std::fs::write(&file, &bytes).unwrap();

        let result = write_common_with(
            &matroska_config(&[music.path()], Some(ffmpeg)),
            &store,
            None,
            &file,
            SaveWhat::Loudness,
            &loudness(),
        );

        assert_eq!(kind_of(result), ProblemKind::Failed);
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        assert!(take_problems().iter().any(|p| p.path == file
            && p.kind == ProblemKind::Failed
            && p.detail.contains("program other than FFmpeg")));
    }

    #[test]
    fn a_matroska_file_is_left_alone_when_ffmpeg_is_missing() {
        let music = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        let file = music.path().join("a.mka");
        std::fs::write(&file, b"not really a file").unwrap();

        let result = write_common_with(
            &matroska_config(&[music.path()], None),
            &store,
            None,
            &file,
            SaveWhat::Loudness,
            &loudness(),
        );

        assert_eq!(kind_of(result), ProblemKind::Failed);
        assert_eq!(std::fs::read(&file).unwrap(), b"not really a file");
        assert!(take_problems()
            .iter()
            .any(|p| p.path == file && p.detail.contains("FFmpeg is not installed")));
    }

    #[test]
    fn only_loudness_values_are_written_into_matroska() {
        let music = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        let file = music.path().join("a.mkv");
        std::fs::write(&file, b"x").unwrap();

        let result = write_common_with(
            &matroska_config(&[music.path()], Some(PathBuf::from("ffmpeg"))),
            &store,
            None,
            &file,
            SaveWhat::Loudness,
            &[(mm::CommonTag::Title, "T".to_owned())],
        );

        assert_eq!(kind_of(result), ProblemKind::Failed);
        assert_eq!(std::fs::read(&file).unwrap(), b"x");
    }

    #[test]
    fn leftover_matroska_copies_are_emptied_at_start_up() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::at(data.path());
        std::fs::create_dir_all(&store.rewrites).unwrap();
        std::fs::write(store.rewrites.join("old.mkv"), b"x").unwrap();
        store.empty_rewrites();
        assert_eq!(std::fs::read_dir(&store.rewrites).unwrap().count(), 0);
    }

    #[test]
    fn the_probe_is_found_beside_ffmpeg() {
        assert_eq!(
            ffprobe_beside(Path::new("ffmpeg")),
            PathBuf::from("ffprobe")
        );
        assert_eq!(
            ffprobe_beside(Path::new("/t/ffmpeg.exe")),
            PathBuf::from("/t/ffprobe.exe")
        );
    }
}
