// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

//! What each enrichment stage did, kept while a download is enriched (#759
//! part A, D-140).
//!
//! The enrichment task fills a [`StageLog`] as it goes and saves it into the
//! album's `manifest.meedyadl` at a few points (see `record_stages` in
//! `download_queue/helpers.rs`). Library Scan reads the saved records to say
//! which stages are done for which files.
//!
//! Only a stage that really finished is recorded as done. A stretch of work
//! cut off by a deadline or a quit simply has no record yet, which reads as
//! "missing", never as "done".

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::models::manifest::EnrichmentRecord;
use crate::services::enrichment_gaps::EnrichmentStage;

/// How a stage ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It did its work.
    Done,
    /// It ran and the service had nothing to give; nothing more to do.
    NothingAvailable,
    /// It ran and could not finish (all files, or some of them).
    Failed,
    /// It was switched off for this download. Never saved: a stage switched
    /// off then may be switched on later and must read as missing.
    Off,
}

impl Outcome {
    /// The word saved in the manifest.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::NothingAvailable => "nothing_available",
            Self::Failed => "failed",
            Self::Off => "off",
        }
    }
}

/// One stage's entry.
#[derive(Debug, Clone)]
pub struct StageEntry {
    pub outcome: Outcome,
    pub files: Vec<PathBuf>,
    pub failed: Vec<PathBuf>,
}

/// The stages that have reported so far, keyed by manifest key.
#[derive(Debug, Default, Clone)]
pub struct StageLog {
    entries: BTreeMap<&'static str, StageEntry>,
}

/// The log as the enrichment task shares it between the blocks it starts at the same moment.
pub type SharedStageLog = Arc<Mutex<StageLog>>;

impl StageLog {
    /// A new, shareable, empty log.
    pub fn shared() -> SharedStageLog {
        Arc::new(Mutex::new(Self::default()))
    }

    /// Notes how a stage ended. A later call for the same stage replaces the
    /// earlier one.
    pub fn record(
        &mut self,
        stage: EnrichmentStage,
        outcome: Outcome,
        files: Vec<PathBuf>,
        failed: Vec<PathBuf>,
    ) {
        self.entries.insert(
            stage.manifest_key(),
            StageEntry {
                outcome,
                files,
                failed,
            },
        );
    }

    /// Notes a stage whose result is one answer for the whole download.
    pub fn record_whole(&mut self, stage: EnrichmentStage, outcome: Outcome) {
        self.record(stage, outcome, Vec::new(), Vec::new());
    }

    /// Notes a stage that writes one sidecar file beside each target (a
    /// `.lrc` beside each song), judged from what is on disk NOW, so call it
    /// after the renames: a target whose sidecar exists is finished, one
    /// without is failed. With the stage switched off, or no targets, only
    /// the off / done-for-nothing case is noted.
    pub fn record_sidecar(
        &mut self,
        stage: EnrichmentStage,
        switched_on: bool,
        targets: &[PathBuf],
        extension: &str,
    ) {
        if !switched_on {
            self.record_whole(stage, Outcome::Off);
            return;
        }
        let (files, failed) = split_by_sidecar(targets, extension);
        let outcome = if targets.is_empty() {
            Outcome::NothingAvailable
        } else if failed.is_empty() {
            Outcome::Done
        } else {
            Outcome::Failed
        };
        self.record(stage, outcome, files, failed);
    }

    /// Notes a stage that reports only HOW MANY of `expected` files it
    /// finished (AcoustID, ReplayGain). All of them is done; none is
    /// "nothing available" (no match, nothing to analyse); some is failed
    /// with no file list, since the count does not say which: a stage that
    /// cannot say which files it finished is never recorded as done.
    /// `None` is a stage that stopped with an error.
    pub fn record_counted(
        &mut self,
        stage: EnrichmentStage,
        expected: &[PathBuf],
        finished: Option<usize>,
    ) {
        match finished {
            None => self.record_whole(stage, Outcome::Failed),
            Some(0) => self.record_whole(stage, Outcome::NothingAvailable),
            Some(n) if n >= expected.len() => {
                self.record(stage, Outcome::Done, expected.to_vec(), Vec::new());
            }
            Some(_) => self.record_whole(stage, Outcome::Failed),
        }
    }

    /// The entry for a stage, if it has reported.
    pub fn get(&self, stage: EnrichmentStage) -> Option<&StageEntry> {
        self.entries.get(stage.manifest_key())
    }

    /// The manifest records for everything that has reported, with file
    /// names relative to `album_dir` (`Disc 1/01 Song.m4a`), at the names
    /// they have now. Stages that were off are left out.
    pub fn to_records(
        &self,
        album_dir: &Path,
        completed_at: &str,
    ) -> BTreeMap<String, EnrichmentRecord> {
        let relative = |p: &PathBuf| -> String {
            p.strip_prefix(album_dir)
                .unwrap_or(p.as_path())
                .to_string_lossy()
                .replace('\\', "/")
        };
        self.entries
            .iter()
            .filter(|(_, e)| e.outcome != Outcome::Off)
            .map(|(key, e)| {
                let finished = matches!(e.outcome, Outcome::Done | Outcome::NothingAvailable);
                (
                    (*key).to_string(),
                    EnrichmentRecord {
                        completed_at: finished.then(|| completed_at.to_string()),
                        outcome: Some(e.outcome.as_str().to_string()),
                        files: e.files.iter().map(relative).collect(),
                        failed_files: e.failed.iter().map(relative).collect(),
                        ..EnrichmentRecord::default()
                    },
                )
            })
            .collect()
    }
}

/// Splits `targets` into those with `<same name>.<extension>` beside them and
/// those without.
fn split_by_sidecar(targets: &[PathBuf], extension: &str) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut present = Vec::new();
    let mut absent = Vec::new();
    for t in targets {
        if t.with_extension(extension).is_file() {
            present.push(t.clone());
        } else {
            absent.push(t.clone());
        }
    }
    (present, absent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecar_stage_lists_present_and_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("01 A.m4a");
        let b = dir.path().join("02 B.m4a");
        std::fs::write(&a, b"x").unwrap();
        std::fs::write(&b, b"x").unwrap();
        std::fs::write(dir.path().join("01 A.lrc"), b"x").unwrap();
        let mut log = StageLog::default();
        log.record_sidecar(
            EnrichmentStage::EnhancedLrc,
            true,
            &[a.clone(), b.clone()],
            "lrc",
        );
        let e = log.get(EnrichmentStage::EnhancedLrc).unwrap();
        assert_eq!(e.outcome, Outcome::Failed);
        assert_eq!(e.files, vec![a]);
        assert_eq!(e.failed, vec![b]);
    }

    #[test]
    fn sidecar_stage_done_when_every_target_has_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("01 A.m4a");
        std::fs::write(dir.path().join("01 A.srt"), b"x").unwrap();
        let mut log = StageLog::default();
        log.record_sidecar(EnrichmentStage::RichSrt, true, &[a], "srt");
        assert_eq!(
            log.get(EnrichmentStage::RichSrt).unwrap().outcome,
            Outcome::Done
        );
    }

    #[test]
    fn off_stages_are_never_saved() {
        let mut log = StageLog::default();
        log.record_sidecar(EnrichmentStage::WebVtt, false, &[], "vtt");
        log.record_whole(EnrichmentStage::ItunesLookup, Outcome::Done);
        let records = log.to_records(Path::new("/x"), "2026-12-21T00:00:00Z");
        assert!(!records.contains_key("webvtt"));
        assert!(records.contains_key("itunes_lookup"));
    }

    #[test]
    fn records_use_names_relative_to_the_album_folder_and_mark_unfinished_stages() {
        let album = PathBuf::from("/music/Album");
        let mut log = StageLog::default();
        log.record(
            EnrichmentStage::ReplayGain,
            Outcome::Failed,
            vec![album.join("Disc 1/01 A.m4a")],
            vec![album.join("Disc 1/02 B.m4a")],
        );
        let records = log.to_records(&album, "2026-12-21T00:00:00Z");
        let r = &records["replaygain"];
        assert_eq!(r.completed_at, None);
        assert_eq!(r.outcome.as_deref(), Some("failed"));
        assert_eq!(r.files, vec!["Disc 1/01 A.m4a".to_string()]);
        assert_eq!(r.failed_files, vec!["Disc 1/02 B.m4a".to_string()]);
    }

    #[test]
    fn a_count_below_the_expected_files_is_never_done() {
        let files = vec![PathBuf::from("/a/1.m4a"), PathBuf::from("/a/2.m4a")];
        let mut log = StageLog::default();
        log.record_counted(EnrichmentStage::ReplayGain, &files, Some(1));
        assert_eq!(
            log.get(EnrichmentStage::ReplayGain).unwrap().outcome,
            Outcome::Failed
        );
        log.record_counted(EnrichmentStage::ReplayGain, &files, Some(2));
        let e = log.get(EnrichmentStage::ReplayGain).unwrap();
        assert_eq!(e.outcome, Outcome::Done);
        assert_eq!(e.files, files);
        log.record_counted(EnrichmentStage::AcoustId, &files, Some(0));
        assert_eq!(
            log.get(EnrichmentStage::AcoustId).unwrap().outcome,
            Outcome::NothingAvailable
        );
        log.record_counted(EnrichmentStage::AcoustId, &files, None);
        assert_eq!(
            log.get(EnrichmentStage::AcoustId).unwrap().outcome,
            Outcome::Failed
        );
    }

    #[test]
    fn nothing_available_counts_as_finished() {
        let mut log = StageLog::default();
        log.record_whole(EnrichmentStage::ItunesLookup, Outcome::NothingAvailable);
        let r = &log.to_records(Path::new("/x"), "t")["itunes_lookup"];
        assert_eq!(r.completed_at.as_deref(), Some("t"));
    }
}
