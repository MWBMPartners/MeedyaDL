// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// The record of one staged run, and its lock (#1448, step S4b).
// =============================================================
//
// One small file per run, `<app data>/staging-records/<run-id>.json`, written
// whole and renamed into place (`atomic_write_json`), so a power cut leaves
// the old record or the new one. The lock sits beside it as `<run-id>.lock`.
// Neither is inside the run folder: that folder holds only the run's own
// files, so it can be removed once empty and nothing that lists staged files
// can mistake a record for one of them.
//
// The record says what state the run reached and, for each file, what the file
// was (size, file number, fingerprint) and what became of it. After a restart
// the app recognises a file it moved by those facts, never by its name alone.
//
// After a restart the app acts only on the runs this machine owns; a record
// from another machine (a library shared over a network), or one written by a
// different version of MeedyaDL, is never touched.
//
// Nothing here moves or deletes a person's file.

use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use meedya_core::metadata::publish as pubs;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::plan::{Kind, PublishPlan, SavedVerdict};
use crate::utils::atomic_write::atomic_write_private_io;
use crate::utils::tag_save::FileFacts;
use crate::utils::working_folders::is_working_folder;

/// The record layout this version writes. Any other is left alone.
pub const RUN_JOURNAL_VERSION: u32 = 2;

/// The folder under the app data folder that holds the run records.
pub const RECORDS_DIR_NAME: &str = "staging-records";

/// The file under the app data folder that names this computer.
const MACHINE_ID_FILE: &str = "staging-machine-id";

/// How far a run got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunState {
    /// GAMDL is writing into the run folder.
    Downloading,
    /// Tagging, lyrics, extra formats, checks and repairs.
    Processing,
    /// The plan is fixed and nothing has moved yet.
    ReadyToPublish,
    /// Carrying out the plan.
    Publishing,
    /// Files are in; records that name them are being brought up to date.
    Updating,
    /// Everything left the run folder; only the record is of any use.
    Published,
    /// The plan was carried out but something stayed behind. The run folder is
    /// never deleted automatically.
    PublishedWithLeft,
    /// The run is being thrown away (cancelled).
    Discarding,
}

/// What became of one file.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FileResult {
    #[default]
    Waiting,
    /// In the library under `to` (relative to the library folder).
    Moved { to: PathBuf },
    /// Removed from the run folder: the library already had `same_as`.
    Discarded { same_as: PathBuf },
    /// Moved to where kept files are held.
    KeptAside { at: PathBuf },
    /// Still where it was (or cannot be found), for a reason that trying
    /// again would not change.
    Left { why: String },
    /// A side file left only because its song was: looked at again whenever
    /// the song is.
    WithSong { why: String },
    /// A file the system or MeedyaDL put in the run folder; never moved in.
    Ignored,
    /// Something went wrong that may pass (a full disk, a locked file):
    /// tried again by the next run.
    Retry { why: String },
    /// An album record that waits to be merged with the library's own.
    ToMerge,
}

/// What is known of one file of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileProgress {
    /// Relative to the run folder.
    pub staged: PathBuf,
    #[serde(default)]
    pub len: u64,
    /// Drive and file number when the plan was made; `(0, 0)` when unknown.
    #[serde(default)]
    pub identity: (u64, u64),
    /// Empty when the file could not be read.
    #[serde(default)]
    pub sha256: String,
    /// The file's facts when the plan was made, to tell which records about
    /// it still describe it once it is in the library.
    #[serde(default)]
    pub facts: Option<FileFacts>,
    #[serde(default)]
    pub verdict: SavedVerdict,
    #[serde(default)]
    pub kind: Kind,
    /// Where the plan wants it, relative to the library folder.
    #[serde(default)]
    pub wanted: PathBuf,
    /// Size and fingerprint of the library file the plan means to replace, so
    /// that nothing else is ever replaced in its place.
    #[serde(default)]
    pub replaces: Option<(u64, String)>,
    /// Set, and saved, before the first change to this file: only then may a
    /// later start look for it in the library.
    #[serde(default)]
    pub started: bool,
    /// Set, and saved, just before the staged file is removed because the
    /// library has `discarding` already.
    #[serde(default)]
    pub discarding: Option<PathBuf>,
    #[serde(default)]
    pub result: FileResult,
}

impl FileProgress {
    /// Whether it is a song or music video.
    pub fn kind_is_song(&self) -> bool {
        matches!(self.kind, Kind::Media { .. })
    }
}

/// The record of one run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunJournal {
    pub version: u32,
    pub run_id: String,
    /// Which computer owns the run (a library can be shared).
    pub machine_id: String,
    #[serde(default)]
    pub download_id: String,
    #[serde(default)]
    pub links: Vec<String>,
    #[serde(default)]
    pub history_id: Option<String>,
    #[serde(default = "epoch")]
    pub first_started_at: SystemTime,
    /// The run folder inside the staging folder.
    pub staging_dir: PathBuf,
    /// The library the files are going to.
    pub library_root: PathBuf,
    /// Drive and file number of the library folder; `(0, 0)` when unknown.
    #[serde(default)]
    pub library_identity: (u64, u64),
    /// Whether the run folder and the library were on one drive when the
    /// plan was made.
    #[serde(default)]
    pub same_drive: bool,
    pub state: RunState,
    #[serde(default)]
    pub plan: Option<PublishPlan>,
    #[serde(default)]
    pub files: Vec<FileProgress>,
    /// Whether the records that name the files (`after_publish`) are up to
    /// date with what was moved.
    #[serde(default)]
    pub records_updated: bool,
    /// At how many later starts the files held back because their check did
    /// not finish have been checked again.
    #[serde(default)]
    pub check_tries: u32,
    /// How many of the songs moved in have had their album's loudness looked
    /// at (`album_loudness`).
    #[serde(default)]
    pub loudness_covered: u32,
    /// The person asked for one song (D-139, D-156), so no other song is
    /// changed for it.
    #[serde(default)]
    pub single_song: bool,
}

fn epoch() -> SystemTime {
    SystemTime::UNIX_EPOCH
}

/// What start-up should do with a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// Carry on moving files in (the plan is in the record).
    FinishPublishing,
    /// Bring the records that name the files up to date.
    ApplyUpdates,
    /// Download again. Only while `Downloading` may the folder be used again.
    RunAgain,
    /// Finish throwing the run away.
    FinishDiscarding,
    /// Only the record and an empty folder are left.
    Tidy,
    /// Files stayed in the run folder: tell the person, delete nothing.
    LeftBehind,
    /// Another computer's run, or another version's record: leave it alone.
    NotOurs,
}

/// Why a run cannot be carried on right now. Nothing was changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    /// The run folder or the library is not there (a drive is away).
    DriveAway,
    /// The record belongs to another computer or another version.
    NotOurs,
    /// Cancelled before the first file moved.
    Cancelled,
}

/// Where the run records live under the app data folder.
pub fn records_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(RECORDS_DIR_NAME)
}

/// The note that the person cancelled the download of `run_id`. A file of its
/// own: the download still going on has the record in hand and saves it whole.
fn cancel_note(records: &Path, run_id: &str) -> PathBuf {
    records.join(format!("{run_id}.cancelled"))
}

/// Notes, at the moment of the cancel, that a run is to be thrown away, so
/// that closing the app before that is done cannot turn it into a download
/// that was merely interrupted.
///
/// # Errors
///
/// When the note cannot be written.
pub fn note_cancelled(records: &Path, run_id: &str) -> std::io::Result<()> {
    File::create(cancel_note(records, run_id))?.sync_all()
}

/// Takes the note back: the files are kept after all, or are gone.
pub fn forget_cancelled(records: &Path, run_id: &str) {
    let _ = std::fs::remove_file(cancel_note(records, run_id));
}

/// The note that no older song is to be measured for this run. Apart from
/// [`note_cancelled`], as a run whose files are kept has it too, and apart from
/// the record, which the run going on saves whole.
fn loudness_note(records: &Path, run_id: &str) -> PathBuf {
    records.join(format!("{run_id}.no-loudness"))
}

/// Notes, at the moment the person cancels or removes a download, that its
/// album loudness is not wanted, so that neither closing the app nor an
/// unfinished move can lose that.
///
/// # Errors
///
/// When the note cannot be written.
pub fn note_loudness_unwanted(records: &Path, run_id: &str) -> std::io::Result<()> {
    File::create(loudness_note(records, run_id))?.sync_all()
}

pub fn loudness_unwanted(records: &Path, run_id: &str) -> bool {
    loudness_note(records, run_id).exists()
}

/// For when the run's record is removed.
pub fn forget_loudness_unwanted(records: &Path, run_id: &str) {
    let _ = std::fs::remove_file(loudness_note(records, run_id));
}

/// The drive and file number of `path`, `(0, 0)` when they cannot be told.
pub fn identity_or_unknown(path: &Path) -> (u64, u64) {
    pubs::identity_at(path).unwrap_or((0, 0))
}

/// A content fingerprint of a whole file, read in pieces of 1 MB.
pub fn fingerprint(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        crate::utils::signs_of_life::sign();
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether `rel` is safe to join to a folder: relative, no `..`, and not
/// inside one of MeedyaDL's own working folders.
pub fn is_safe_relative(rel: &Path) -> bool {
    rel.file_name().is_some()
        && rel
            .components()
            .all(|c| matches!(c, Component::Normal(n) if !is_working_folder(n)))
}

/// This computer's random name, made the first time it is asked for.
///
/// # Errors
///
/// A plain message when it can be neither read nor written.
pub fn machine_id(data_dir: &Path) -> Result<String, String> {
    let path = data_dir.join(MACHINE_ID_FILE);
    let fail = |e: std::io::Error| format!("Could not read this computer's staging name: {e}");
    std::fs::create_dir_all(data_dir).map_err(fail)?;
    let stored = |path: &Path| match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text.trim().to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(fail(e)),
    };
    match stored(&path)? {
        Some(id) if !id.is_empty() => return Ok(id),
        // An empty file holds no name any record could have been given, so it
        // is written again.
        Some(_) => {
            atomic_write_private_io(
                &path,
                uuid::Uuid::new_v4().to_string().as_bytes(),
                "staging name",
            )
            .map_err(fail)?;
        }
        None => {
            // Written whole beside it first, then given the name without
            // overwriting, so the name never holds half of it.
            let id = uuid::Uuid::new_v4().to_string();
            let temp = data_dir.join(format!("{MACHINE_ID_FILE}.{id}"));
            atomic_write_private_io(&temp, id.as_bytes(), "staging name").map_err(fail)?;
            let linked = std::fs::hard_link(&temp, &path);
            if linked.is_err_and(|e| e.kind() != std::io::ErrorKind::AlreadyExists)
                && path.symlink_metadata().is_err()
            {
                // A drive with no hard links.
                std::fs::rename(&temp, &path).map_err(fail)?;
            }
            let _ = std::fs::remove_file(&temp);
        }
    }
    stored(&path)?
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "Could not write this computer's staging name.".into())
}

/// A short run name that has no record and no folder yet.
///
/// # Errors
///
/// A plain message when none can be found.
pub fn new_run_id(records: &Path, staging_dir: &Path) -> Result<String, String> {
    free_run_id(records, staging_dir, || {
        crate::utils::working_folders::short_run_id(&uuid::Uuid::new_v4().to_string())
    })
}

fn free_run_id(
    records: &Path,
    staging_dir: &Path,
    mut candidate: impl FnMut() -> String,
) -> Result<String, String> {
    for _ in 0..32 {
        let id = candidate();
        let taken = [
            RunJournal::path_in(records, &id),
            staging_dir.join(&id),
            records.join(format!("{id}.lock")),
            cancel_note(records, &id),
        ]
        .iter()
        .any(|p| p.symlink_metadata().is_ok());
        if !taken {
            return Ok(id);
        }
    }
    Err("Could not find a free name for this download's working folder.".into())
}

impl RunJournal {
    /// Where the record of `run_id` lives under `dir`.
    pub fn path_in(dir: &Path, run_id: &str) -> PathBuf {
        dir.join(format!("{run_id}.json"))
    }

    /// Writes the record, and flushes it to the disk before returning, so a
    /// power cut cannot keep a moved file and lose the note that says so.
    ///
    /// # Errors
    ///
    /// A plain message when it cannot be written.
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Could not create the run-record folder: {e}"))?;
        let fail = |e: String| format!("Could not save the run record: {e}");
        let text = serde_json::to_vec_pretty(self).map_err(|e| fail(e.to_string()))?;
        atomic_write_private_io(&Self::path_in(dir, &self.run_id), &text, "run record")
            .map_err(|e| fail(e.to_string()))
    }

    fn parse(text: &str) -> Result<Self, String> {
        let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        // The version is looked at first: a record laid out differently must
        // not be half understood.
        match value.get("version").and_then(serde_json::Value::as_u64) {
            Some(v) if v == u64::from(RUN_JOURNAL_VERSION) => {}
            _ => return Err("it was written by a different version of MeedyaDL".into()),
        }
        serde_json::from_value(value).map_err(|e| e.to_string())
    }

    /// Reads the record of `run_id`; `Ok(None)` when there is none.
    ///
    /// # Errors
    ///
    /// A plain message when a record exists but cannot be read.
    pub fn load(dir: &Path, run_id: &str) -> Result<Option<Self>, String> {
        let unreadable = |e: String| format!("The run record {run_id} could not be read: {e}");
        match std::fs::read_to_string(Self::path_in(dir, run_id)) {
            Ok(text) => Self::parse(&text).map(Some).map_err(unreadable),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(unreadable(e.to_string())),
        }
    }

    /// Every record in `dir` that can be read, and how many could not.
    pub fn load_all(dir: &Path) -> (Vec<Self>, usize) {
        let mut found = Vec::new();
        let mut unreadable = 0;
        let Ok(entries) = std::fs::read_dir(dir) else {
            return (found, 0);
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            match std::fs::read_to_string(&path)
                .ok()
                .and_then(|t| Self::parse(&t).ok())
            {
                Some(j) => found.push(j),
                None => unreadable += 1,
            }
        }
        found.sort_by(|a, b| a.run_id.cmp(&b.run_id));
        (found, unreadable)
    }

    /// What start-up does with this record on `machine_id`. Records not yet
    /// brought up to date (an album record still to be merged included) are
    /// applied first, even when files were left behind; applying reports
    /// those files again.
    pub fn recovery(&self, machine_id: &str) -> Recovery {
        if self.machine_id != machine_id || self.version != RUN_JOURNAL_VERSION {
            return Recovery::NotOurs;
        }
        let to_merge = self.files.iter().any(|f| f.result == FileResult::ToMerge);
        if (to_merge || !self.records_updated)
            && matches!(
                self.state,
                RunState::Published | RunState::PublishedWithLeft
            )
        {
            return Recovery::ApplyUpdates;
        }
        match self.state {
            RunState::ReadyToPublish | RunState::Publishing => Recovery::FinishPublishing,
            RunState::Updating => Recovery::ApplyUpdates,
            RunState::Downloading | RunState::Processing => Recovery::RunAgain,
            RunState::Discarding => Recovery::FinishDiscarding,
            RunState::Published => Recovery::Tidy,
            RunState::PublishedWithLeft => Recovery::LeftBehind,
        }
    }

    /// Whether no file has been touched yet, so the plan may be made again
    /// from fresh library facts.
    pub fn nothing_moved(&self) -> bool {
        self.files
            .iter()
            .all(|f| !f.started && f.result == FileResult::Waiting)
    }

    /// Whether the run folder and the library are both where they were. With a
    /// drive away a missing file means nothing, so nothing may be concluded
    /// from one and no folder may be created.
    pub fn drives_present(&self) -> bool {
        if !self.staging_dir.is_dir() || !self.library_root.is_dir() {
            return false;
        }
        // A run folder inside the library proves the drive by being there (its
        // name is unique to this run). The drive's number is not compared then:
        // Linux and macOS may give a drive another number after a restart.
        if self.staging_dir.starts_with(&self.library_root) || self.library_identity == (0, 0) {
            return true;
        }
        let now = identity_or_unknown(&self.library_root);
        if now == self.library_identity {
            return true;
        }
        // For the same reason a run kept elsewhere on the library's drive asks
        // only that the two still share a drive and that the library folder
        // is the same one.
        self.same_drive
            && now.1 == self.library_identity.1
            && now.0 == identity_or_unknown(&self.staging_dir).0
    }

    /// Whether the run folder has really gone (deleted), as opposed to being
    /// on a drive that is away. Said only of a folder that was inside the
    /// library or on its drive, and only when the library folder is shown to
    /// be the same one: by its drive and file number, or, where the drive's
    /// number has changed, by its file number and every file recorded as moved
    /// there. A matching file alone never counts: a mirror copy of the library
    /// has those too.
    pub fn run_folder_gone(&self) -> bool {
        let missing = matches!(
            self.staging_dir.symlink_metadata(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound
        );
        let near = self.same_drive || self.staging_dir.starts_with(&self.library_root);
        if !missing || !near || !self.library_root.is_dir() || self.library_identity == (0, 0) {
            return false;
        }
        let now = identity_or_unknown(&self.library_root);
        if now == self.library_identity {
            return true;
        }
        let named: Vec<&PathBuf> = self
            .files
            .iter()
            .filter_map(|f| match &f.result {
                FileResult::Moved { to } => Some(to),
                FileResult::Discarded { same_as } => Some(same_as),
                _ => None,
            })
            .collect();
        now.1 == self.library_identity.1
            && !named.is_empty()
            && named.iter().all(|to| self.library_root.join(to).is_file())
    }

    /// [`Self::run_folder_gone`], or the folder was in the app's own data
    /// folder. That one is there (this record is read from it), so nothing
    /// more has to be shown, unless the working folder inside it is itself
    /// on another drive.
    pub fn run_folder_gone_from(&self, data_dir: &Path) -> bool {
        if self.run_folder_gone() {
            return true;
        }
        let missing = |path: &Path| {
            matches!(
                path.symlink_metadata(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound
            )
        };
        let root = data_dir.join("staging");
        if self.staging_dir.parent() != Some(&root)
            || !missing(&self.staging_dir)
            || !data_dir.is_dir()
        {
            return false;
        }
        let drive = identity_or_unknown(data_dir);
        missing(&root)
            || (root.symlink_metadata().is_ok_and(|m| m.is_dir())
                && drive != (0, 0)
                && identity_or_unknown(&root).0 == drive.0)
    }

    /// Whether the person cancelled this download before any of it was moved.
    pub fn was_cancelled(&self, records: &Path) -> bool {
        matches!(
            self.state,
            RunState::Downloading | RunState::Processing | RunState::ReadyToPublish
        ) && self.nothing_moved()
            && cancel_note(records, &self.run_id).exists()
    }

    /// Whether what is seen on disk can be believed.
    pub fn can_look(&self) -> bool {
        self.drives_present() || self.run_folder_gone()
    }
}

/// Holds a run for as long as it lives, so a second copy of the app (or a
/// second task) cannot act on it. The lock is the operating system's own, so
/// it goes away if the app dies.
#[derive(Debug)]
pub struct RunLock {
    run_id: String,
    file: File,
}

impl Drop for RunLock {
    /// Lets go of the lock by name, not only by closing the file. A program
    /// being started on another thread holds a copy of the open file for a
    /// moment, and closing ours would leave the lock held until that copy
    /// closed too.
    fn drop(&mut self) {
        // Closing the file still releases it if this fails.
        let _ = fs2::FileExt::unlock(&self.file);
    }
}

impl RunLock {
    /// Takes the lock of `run_id` in the records folder. `Ok(None)` when
    /// someone else holds it.
    ///
    /// # Errors
    ///
    /// A plain message when the lock file cannot be made.
    pub fn try_take(records: &Path, run_id: &str) -> Result<Option<Self>, String> {
        std::fs::create_dir_all(records)
            .map_err(|e| format!("Could not create the run-record folder: {e}"))?;
        let path = records.join(format!("{run_id}.lock"));
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| format!("Could not open the run lock: {e}"))?;
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => Ok(Some(Self {
                run_id: run_id.to_string(),
                file,
            })),
            Err(e) if e.kind() == fs2::lock_contended_error().kind() => Ok(None),
            Err(e) => Err(format!("Could not lock the run: {e}")),
        }
    }

    /// The run this lock is for.
    pub fn run_id(&self) -> &str {
        &self.run_id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn journal(state: RunState, machine: &str) -> RunJournal {
        RunJournal {
            version: RUN_JOURNAL_VERSION,
            run_id: "abcd1234".into(),
            machine_id: machine.into(),
            download_id: "dl".into(),
            links: vec!["https://music.apple.com/x".into()],
            history_id: Some("h".into()),
            first_started_at: SystemTime::UNIX_EPOCH,
            staging_dir: PathBuf::from("/lib/.MeedyaDL_temp.nosync/abcd1234"),
            library_root: PathBuf::from("/lib"),
            library_identity: (1, 2),
            same_drive: true,
            state,
            plan: Some(PublishPlan::default()),
            files: vec![FileProgress {
                staged: "A/x.m4a".into(),
                len: 3,
                identity: (1, 9),
                sha256: "ab".into(),
                facts: None,
                verdict: SavedVerdict::Passed,
                kind: Kind::Other,
                wanted: "A/x.m4a".into(),
                replaces: Some((1, "cd".into())),
                started: true,
                discarding: None,
                result: FileResult::Moved {
                    to: "A/x.m4a".into(),
                },
            }],
            records_updated: true,
            check_tries: 0,
            loudness_covered: 0,
            single_song: false,
        }
    }

    const STATES: [RunState; 8] = [
        RunState::Downloading,
        RunState::Processing,
        RunState::ReadyToPublish,
        RunState::Publishing,
        RunState::Updating,
        RunState::Published,
        RunState::PublishedWithLeft,
        RunState::Discarding,
    ];

    #[test]
    fn every_state_survives_a_write_and_a_read() {
        let tmp = tempfile::tempdir().unwrap();
        for state in STATES {
            let j = journal(state, "m1");
            j.save(tmp.path()).unwrap();
            assert_eq!(RunJournal::load(tmp.path(), "abcd1234").unwrap(), Some(j));
        }
    }

    #[test]
    fn a_missing_record_is_none_and_a_damaged_one_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(RunJournal::load(tmp.path(), "nope").unwrap(), None);
        std::fs::write(RunJournal::path_in(tmp.path(), "bad"), "{ not json").unwrap();
        assert!(RunJournal::load(tmp.path(), "bad").is_err());
    }

    #[test]
    fn old_and_unknown_record_versions_are_never_acted_on() {
        let tmp = tempfile::tempdir().unwrap();
        let mut value = serde_json::to_value(journal(RunState::Publishing, "m1")).unwrap();
        for version in [None, Some(1), Some(RUN_JOURNAL_VERSION + 1)] {
            let map = value.as_object_mut().unwrap();
            match version {
                Some(v) => map.insert("version".into(), v.into()),
                None => map.remove("version"),
            };
            let path = RunJournal::path_in(tmp.path(), "old");
            std::fs::write(&path, value.to_string()).unwrap();
            assert!(RunJournal::load(tmp.path(), "old").is_err(), "{version:?}");
            assert_eq!(RunJournal::load_all(tmp.path()), (Vec::new(), 1));
            assert!(path.exists(), "an unreadable record is left where it is");
        }
        let mut newer = journal(RunState::Published, "m1");
        newer.version += 1;
        assert_eq!(newer.recovery("m1"), Recovery::NotOurs);
    }

    #[test]
    fn load_all_counts_unreadable_records_and_skips_other_files() {
        let tmp = tempfile::tempdir().unwrap();
        journal(RunState::Processing, "m1")
            .save(tmp.path())
            .unwrap();
        std::fs::write(tmp.path().join("bad.json"), "oops").unwrap();
        std::fs::write(tmp.path().join("abcd1234.lock"), "").unwrap();
        let (found, unreadable) = RunJournal::load_all(tmp.path());
        assert_eq!(found.len(), 1);
        assert_eq!(unreadable, 1);
    }

    #[test]
    fn recovery_follows_the_state_and_ignores_other_machines() {
        use Recovery as R;
        let expected = [
            R::RunAgain,
            R::RunAgain,
            R::FinishPublishing,
            R::FinishPublishing,
            R::ApplyUpdates,
            R::Tidy,
            R::LeftBehind,
            R::FinishDiscarding,
        ];
        for (state, want) in STATES.into_iter().zip(expected) {
            assert_eq!(journal(state, "m1").recovery("m1"), want, "{state:?}");
            assert_eq!(journal(state, "other").recovery("m1"), R::NotOurs);
        }
    }

    #[test]
    fn records_not_yet_updated_are_updated_first() {
        for state in [RunState::Published, RunState::PublishedWithLeft] {
            let mut j = journal(state, "m1");
            j.records_updated = false;
            assert_eq!(j.recovery("m1"), Recovery::ApplyUpdates, "{state:?}");
        }
    }

    #[test]
    fn a_second_holder_of_the_lock_is_refused_until_the_first_lets_go() {
        let tmp = tempfile::tempdir().unwrap();
        let first = RunLock::try_take(tmp.path(), "abcd1234")
            .unwrap()
            .expect("first gets it");
        assert!(RunLock::try_take(tmp.path(), "abcd1234").unwrap().is_none());
        drop(first);
        assert!(RunLock::try_take(tmp.path(), "abcd1234").unwrap().is_some());
    }

    #[test]
    fn a_lock_is_let_go_even_while_a_copy_of_its_file_is_open() {
        let tmp = tempfile::tempdir().unwrap();
        let first = RunLock::try_take(tmp.path(), "abcd1234")
            .unwrap()
            .expect("first gets it");
        // What a program being started holds until it replaces itself.
        let _copy = first.file.try_clone().unwrap();
        drop(first);
        assert!(RunLock::try_take(tmp.path(), "abcd1234").unwrap().is_some());
    }

    #[test]
    fn a_run_name_that_is_in_use_is_not_chosen_again() {
        let tmp = tempfile::tempdir().unwrap();
        let (records, staging) = (tmp.path().join("r"), tmp.path().join("s"));
        std::fs::create_dir_all(&records).unwrap();
        std::fs::create_dir_all(staging.join("folder01")).unwrap();
        std::fs::write(records.join("record01.json"), "x").unwrap();
        let mut names = ["record01", "folder01", "free0001"].into_iter();
        let id = free_run_id(&records, &staging, || names.next().unwrap().into()).unwrap();
        assert_eq!(id, "free0001");
        assert_eq!(new_run_id(&records, &staging).unwrap().len(), 8);
    }

    #[test]
    fn this_computer_keeps_one_name() {
        let tmp = tempfile::tempdir().unwrap();
        let first = machine_id(tmp.path()).unwrap();
        assert_eq!(machine_id(tmp.path()).unwrap(), first);
        // Left empty by a stop: written again rather than blocking for ever.
        std::fs::write(tmp.path().join(MACHINE_ID_FILE), "").unwrap();
        let second = machine_id(tmp.path()).unwrap();
        assert_ne!(second, first);
        assert_eq!(machine_id(tmp.path()).unwrap(), second);
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn only_plain_relative_names_outside_working_folders_are_safe() {
        assert!(is_safe_relative(Path::new("A/B/01 S.m4a")));
        for bad in [
            "",
            "/etc/x",
            "../x",
            "A/../../x",
            "./x",
            "A/.MeedyaDL_held.nosync/x",
        ] {
            assert!(!is_safe_relative(Path::new(bad)), "{bad}");
        }
    }
}
