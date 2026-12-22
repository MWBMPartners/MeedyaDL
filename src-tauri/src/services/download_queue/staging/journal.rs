// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// The record of one staged run, and its lock (#1448, step S4b).
// =============================================================
//
// One small file per run, `<dir>/<run-id>.json`, written whole and renamed
// into place (`atomic_write_json`), so a power cut leaves the old record or
// the new one. It says what state the run reached. After a restart the app
// finishes or restarts only the runs this machine owns; a record from
// another machine (a library shared over a network) is never touched.
//
// The plan is written in full before the first step runs, so a carried-out
// plan can always be resumed from the record alone.
//
// Nothing here moves or deletes a person's file.

use std::fs::File;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::plan::PublishPlan;
use crate::utils::atomic_write::atomic_write_json;

/// How far a run got.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunState {
    /// GAMDL is writing into the run folder.
    Downloading,
    /// Tagging, lyrics, extra formats, checks and repairs.
    Processing,
    /// Everything is done; the plan is fixed and nothing has moved yet.
    ReadyToPublish { plan: PublishPlan },
    /// Carrying out the plan; `done` steps are finished.
    Publishing { plan: PublishPlan, done: usize },
    /// Every step is done; only the record and the run folder are left.
    Published,
    /// The run is being thrown away (cancelled).
    Discarding,
}

/// The record of one run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunJournal {
    pub run_id: String,
    /// Which computer owns the run (a library can be shared).
    pub machine_id: String,
    /// The run folder inside the staging folder.
    pub staging_dir: PathBuf,
    /// The library the files are going to.
    pub library_root: PathBuf,
    pub state: RunState,
    /// Staged path → the name the file really got in the library, written
    /// after each step that moved a file in. A stop part-way is carried on
    /// from this, never from a guess that a name in the library is ours.
    #[serde(default)]
    pub finals: Vec<(PathBuf, PathBuf)>,
}

/// What start-up should do with a record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recovery {
    /// Carry on moving files in (the plan is in the record).
    FinishPublishing,
    /// Download again into the same folder with Overwrite off, so finished
    /// songs are not fetched twice.
    RunAgain,
    /// Finish throwing the run away.
    FinishDiscarding,
    /// Only the record and an empty folder are left.
    Tidy,
    /// Another computer's run: leave it alone and report it once.
    NotOurs,
}

impl RunJournal {
    /// Where the record of `run_id` lives under `dir`.
    pub fn path_in(dir: &Path, run_id: &str) -> PathBuf {
        dir.join(format!("{run_id}.json"))
    }

    /// Writes the record.
    ///
    /// # Errors
    ///
    /// A plain message when it cannot be written.
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Could not create the run-record folder: {e}"))?;
        atomic_write_json(&Self::path_in(dir, &self.run_id), self, "run record")
    }

    /// Reads the record of `run_id`; `Ok(None)` when there is none.
    ///
    /// # Errors
    ///
    /// A plain message when a record exists but cannot be read.
    pub fn load(dir: &Path, run_id: &str) -> Result<Option<Self>, String> {
        match std::fs::read_to_string(Self::path_in(dir, run_id)) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|e| format!("The run record {run_id} could not be read: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("The run record {run_id} could not be read: {e}")),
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
                .and_then(|t| serde_json::from_str::<Self>(&t).ok())
            {
                Some(j) => found.push(j),
                None => unreadable += 1,
            }
        }
        found.sort_by(|a, b| a.run_id.cmp(&b.run_id));
        (found, unreadable)
    }

    /// What start-up does with this record on `machine_id`.
    pub fn recovery(&self, machine_id: &str) -> Recovery {
        if self.machine_id != machine_id {
            return Recovery::NotOurs;
        }
        match self.state {
            RunState::ReadyToPublish { .. } | RunState::Publishing { .. } => {
                Recovery::FinishPublishing
            }
            RunState::Downloading | RunState::Processing => Recovery::RunAgain,
            RunState::Discarding => Recovery::FinishDiscarding,
            RunState::Published => Recovery::Tidy,
        }
    }
}

/// Holds a run folder for as long as it lives, so a second copy of the app
/// (or a second task) cannot act on the same run. The lock is the operating
/// system's own, so it goes away if the app dies.
#[derive(Debug)]
pub struct RunLock {
    _file: File,
}

impl RunLock {
    /// Name of the lock file inside the run folder.
    pub const FILE_NAME: &'static str = ".run.lock";

    /// Takes the lock for the run folder `run_dir`, creating the folder if
    /// needed. `Ok(None)` when someone else holds it.
    ///
    /// # Errors
    ///
    /// A plain message when the lock file cannot be made.
    pub fn try_take(run_dir: &Path) -> Result<Option<Self>, String> {
        std::fs::create_dir_all(run_dir)
            .map_err(|e| format!("Could not create the run folder: {e}"))?;
        let path = run_dir.join(Self::FILE_NAME);
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| format!("Could not open the run lock: {e}"))?;
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => Ok(Some(Self { _file: file })),
            Err(e) if e.kind() == fs2::lock_contended_error().kind() => Ok(None),
            Err(e) => Err(format!("Could not lock the run folder: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::download_queue::staging::plan::Step;

    fn journal(state: RunState, machine: &str) -> RunJournal {
        RunJournal {
            finals: Vec::new(),
            run_id: "abcd1234".into(),
            machine_id: machine.into(),
            staging_dir: PathBuf::from("/lib/.MeedyaDL_temp.nosync/abcd1234"),
            library_root: PathBuf::from("/lib"),
            state,
        }
    }

    fn a_plan() -> PublishPlan {
        PublishPlan {
            steps: vec![Step::Publish {
                from: "A/x.m4a".into(),
                to: "A/x.m4a".into(),
            }],
            rename_map: vec![("A/x.m4a".into(), "A/x.m4a".into())],
            ask: None,
        }
    }

    #[test]
    fn every_state_survives_a_write_and_a_read() {
        let tmp = tempfile::tempdir().unwrap();
        for state in [
            RunState::Downloading,
            RunState::Processing,
            RunState::ReadyToPublish { plan: a_plan() },
            RunState::Publishing {
                plan: a_plan(),
                done: 1,
            },
            RunState::Published,
            RunState::Discarding,
        ] {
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
    fn load_all_counts_unreadable_records_and_skips_other_files() {
        let tmp = tempfile::tempdir().unwrap();
        journal(RunState::Processing, "m1")
            .save(tmp.path())
            .unwrap();
        std::fs::write(tmp.path().join("bad.json"), "oops").unwrap();
        std::fs::write(tmp.path().join("note.txt"), "x").unwrap();
        let (found, unreadable) = RunJournal::load_all(tmp.path());
        assert_eq!(found.len(), 1);
        assert_eq!(unreadable, 1);
    }

    #[test]
    fn recovery_follows_the_state_and_ignores_other_machines() {
        let r = |s: RunState, m: &str| journal(s, m).recovery("m1");
        assert_eq!(r(RunState::Downloading, "m1"), Recovery::RunAgain);
        assert_eq!(r(RunState::Processing, "m1"), Recovery::RunAgain);
        assert_eq!(
            r(RunState::ReadyToPublish { plan: a_plan() }, "m1"),
            Recovery::FinishPublishing
        );
        assert_eq!(
            r(
                RunState::Publishing {
                    plan: a_plan(),
                    done: 0
                },
                "m1"
            ),
            Recovery::FinishPublishing
        );
        assert_eq!(r(RunState::Discarding, "m1"), Recovery::FinishDiscarding);
        assert_eq!(r(RunState::Published, "m1"), Recovery::Tidy);
        for s in [
            RunState::Downloading,
            RunState::Published,
            RunState::Discarding,
        ] {
            assert_eq!(r(s, "other"), Recovery::NotOurs);
        }
    }

    #[test]
    fn a_second_holder_of_the_lock_is_refused_until_the_first_lets_go() {
        let tmp = tempfile::tempdir().unwrap();
        let run = tmp.path().join("abcd1234");
        let first = RunLock::try_take(&run).unwrap().expect("first gets it");
        assert!(RunLock::try_take(&run).unwrap().is_none());
        drop(first);
        assert!(RunLock::try_take(&run).unwrap().is_some());
    }
}
