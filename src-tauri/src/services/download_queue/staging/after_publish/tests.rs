// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

use super::*;
use crate::models::manifest::{EnrichmentRecord, ManifestCheck, ManifestTrack, CHECK_FAILED};
use crate::services::download_queue::repair::{PendingCheck, PendingSubtitle};
use crate::services::download_queue::staging::journal::Recovery;
use crate::services::download_queue::staging::plan::{
    Advisory, PublishPlan, SavedVerdict, StagedFile,
};
use crate::services::download_queue::staging::publish::{set_plan, Publisher};
use crate::services::held_files::{HoldWhere, WriteStore, RECORDS_FILE};
use meedya_core::metadata::SaveSettings;
use serde_json::{json, Value};
use std::time::SystemTime;

const RUN: &str = "lib/.MeedyaDL_temp.nosync/run1";
const URL: &str = "https://music.apple.com/gb/album/a/1";

struct Rig {
    dir: tempfile::TempDir,
    notes: Store,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for d in ["lib/A", "records", "data", "notes"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        let notes = Store::at(&dir.path().join("notes"));
        Self { dir, notes }
    }

    fn at(&self, rel: &str) -> PathBuf {
        rel.split('/')
            .fold(self.dir.path().to_path_buf(), |p, part| p.join(part))
    }

    fn staged(&self, rel: &str) -> PathBuf {
        self.at(&format!("{RUN}/{rel}"))
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.at(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.at(rel)).unwrap_or_default()
    }

    fn json(&self, rel: &str) -> Value {
        serde_json::from_str(&self.read(rel)).unwrap()
    }

    fn ctx<'a>(&'a self, data: &'a Path, journals: &'a Path) -> Context<'a> {
        Context {
            data_dir: data,
            journal_dir: journals,
            machine_id: "m1",
            notes: &self.notes,
        }
    }

    fn apply(&self, journal: &mut RunJournal) -> Report {
        let (data, journals) = (self.at("data"), self.at("records"));
        let lock = RunLock::try_take(&journals, &journal.run_id)
            .unwrap()
            .unwrap();
        run(&self.ctx(&data, &journals), journal, &lock).unwrap()
    }

    /// Publishes `files` of the run folder `run`: each song with no side
    /// files, album records merged.
    fn publish(&self, run: &str, files: &[&str], keep_aside: &[&str]) -> RunJournal {
        let staging = self.at(&format!("lib/.MeedyaDL_temp.nosync/{run}"));
        let mut staged = Vec::new();
        let mut steps = Vec::new();
        for (i, rel) in files.iter().enumerate() {
            let kind = if rel.ends_with(".m4a") {
                Kind::Media {
                    id: Some((*rel).to_string()),
                    advisory: Advisory::None,
                    format: "lossless".into(),
                }
            } else {
                Kind::Other
            };
            staged.push(StagedFile {
                rel: PathBuf::from(rel),
                kind,
                verdict: SavedVerdict::Passed,
            });
            steps.push(if keep_aside.contains(rel) {
                Step::KeepAside {
                    files: vec![i],
                    why: "kept for a test".into(),
                }
            } else if rel.ends_with("manifest.meedyadl") {
                Step::MergeRecord {
                    file: i,
                    to: PathBuf::from(rel),
                }
            } else {
                Step::Set {
                    media: i,
                    sides: Vec::new(),
                    wanted_media: PathBuf::from(rel),
                }
            });
        }
        let mut journal = RunJournal {
            version: RUN_JOURNAL_VERSION,
            run_id: run.into(),
            machine_id: "m1".into(),
            download_id: "dl".into(),
            links: vec![URL.into()],
            history_id: Some("h1".into()),
            first_started_at: SystemTime::UNIX_EPOCH,
            staging_dir: staging,
            library_root: self.at("lib"),
            library_identity: identity_or_unknown(&self.at("lib")),
            same_drive: true,
            state: RunState::Processing,
            plan: None,
            files: Vec::new(),
            records_updated: false,
        };
        set_plan(&mut journal, PublishPlan { steps, ask: None }, &staged).unwrap();
        let store = WriteStore::new(self.at("data").join(RECORDS_FILE));
        let settings = crate::services::held_files::recovery_settings(&store);
        let _ = pubs::recover_all(&SaveSettings::default(), &store, &settings);
        let hold = HoldWhere {
            folder: self.at("lib/.MeedyaDL_held.nosync"),
            inside_synced_library: false,
            note: String::new(),
        };
        let journals = self.at("records");
        let lock = RunLock::try_take(&journals, run).unwrap().unwrap();
        let save = SaveSettings::default();
        Publisher {
            store: &store,
            hold: &hold,
            journal_dir: &journals,
            machine_id: "m1",
            save: &save,
            cancel: None,
            same_song: &|_, _| false,
            check_now: &|_| SavedVerdict::Passed,
        }
        .run(&mut journal, &lock)
        .unwrap();
        journal
    }

    /// One record of each kind that names the staged file `rel`.
    fn records_about(&self, rel: &str) -> FileFactsNow {
        let path = self.staged(rel);
        let facts = file_facts(&path).unwrap();
        let data = self.at("data");
        repair::update(&data, |pending| {
            pending.checks.push(PendingCheck {
                download: "dl".into(),
                path: path.clone(),
                root: self.staged(""),
                urls: vec![URL.into()],
                overrides: None,
                facts,
                runs_left: 3,
            });
            pending.subtitles.push(PendingSubtitle {
                video: path.clone(),
                runs_left: 3,
            });
        });
        check_records::save(
            &data,
            &[AppCheckRecord {
                path: path.clone(),
                check: check("01.m4a", 4),
            }],
        )
        .unwrap();
        // A field this build does not know must survive.
        let note = json!([{
            "pending": { "path": path, "runs_left": 2, "class": "NamesNotFound",
                         "last_error": "x" },
            "run": "r", "facts": facts, "from_a_newer_build": 7
        }]);
        self.write("notes/retries.json", &note.to_string());
        let history = json!([
            { "id": "h1", "url": URL, "file_path": path, "started_at": "a",
              "completed_at": "b", "status": "success", "extra": true },
            { "id": "h2", "url": "other", "started_at": "a", "completed_at": "b",
              "status": "success" },
        ]);
        self.write("data/history.json", &history.to_string());
        FileFactsNow(facts)
    }

    fn all_records(&self) -> Vec<String> {
        [
            "data/pending-repairs.json",
            "data/check-records.json",
            "notes/retries.json",
            "data/history.json",
        ]
        .iter()
        .map(|f| self.read(f))
        .collect()
    }

    fn assert_records_at(&self, rel: &str) {
        let to = self.at(rel);
        let pending = self.json("data/pending-repairs.json");
        assert_eq!(path_in(&pending["checks"][0]["path"]), to);
        assert_eq!(path_in(&pending["checks"][0]["root"]), self.at("lib"));
        assert_eq!(path_in(&pending["subtitles"][0]["video"]), to);
        let checks = self.json("data/check-records.json");
        assert_eq!(path_in(&checks[0]["path"]), to);
        assert_eq!(
            checks[0]["check"]["file"],
            json!(self.at(rel).file_name().unwrap().to_str())
        );
        let note = self.json("notes/retries.json");
        assert_eq!(path_in(&note[0]["pending"]["path"]), to);
        assert_eq!(note[0]["from_a_newer_build"], 7);
        let history = self.json("data/history.json");
        assert_eq!(path_in(&history[0]["file_path"]), to);
        assert_eq!(history[0]["extra"], true);
        assert!(history[1].get("file_path").is_none());
    }
}

/// A stored path, compared by its parts so the separator does not matter.
fn path_in(value: &Value) -> PathBuf {
    PathBuf::from(value.as_str().unwrap())
}

struct FileFactsNow(crate::utils::tag_save::FileFacts);

fn check(file: &str, size: u64) -> ManifestCheck {
    ManifestCheck {
        file: file.into(),
        result: CHECK_FAILED.into(),
        part: "sound".into(),
        reason: "r".into(),
        ran: "sound: full".into(),
        checked_at: "2026-01-01T00:00:00Z".into(),
        tool: None,
        size,
    }
}

/// An album record with one source; `files` are the names its stage finished.
fn manifest(codec: &str, at: &str, files: &[&str], checks: Vec<ManifestCheck>) -> String {
    let record = EnrichmentRecord {
        completed_at: Some(at.into()),
        files: files.iter().map(|f| (*f).to_string()).collect(),
        ..EnrichmentRecord::default()
    };
    let mut m = ManifestFile::new(ManifestSource {
        platform: "apple-music".into(),
        url: URL.into(),
        storefront: None,
        downloaded_at: at.into(),
        codec: Some(codec.into()),
        last_modified_date: None,
        companion_tiers: None,
        tracks: Vec::<ManifestTrack>::new(),
        enrichment: Some(BTreeMap::from([("lyrics".to_string(), record)])),
        cross_platform_urls: None,
        is_library: false,
    });
    m.checks = checks;
    serde_json::to_string(&m).unwrap()
}

fn parsed(text: &str) -> ManifestFile {
    serde_json::from_str(text).unwrap()
}

fn stage_files(m: &ManifestFile, codec: &str) -> Vec<String> {
    let source = m
        .sources
        .iter()
        .find(|s| s.codec.as_deref() == Some(codec))
        .unwrap();
    source.enrichment.as_ref().unwrap()["lyrics"].files.clone()
}

#[test]
fn every_record_follows_the_file_and_doing_it_again_changes_nothing() {
    let r = Rig::new();
    r.write(&format!("{RUN}/A/01.m4a"), "song");
    r.records_about("A/01.m4a");
    let mut journal = r.publish("run1", &["A/01.m4a"], &[]);

    let report = r.apply(&mut journal);
    assert_eq!(report.retry, Vec::<String>::new());
    assert_eq!(report.output, Some((r.at("lib/A/01.m4a"), false)));
    r.assert_records_at("lib/A/01.m4a");
    // The facts are the new file's.
    let facts = json!(file_facts(&r.at("lib/A/01.m4a")).unwrap());
    assert_eq!(
        r.json("data/pending-repairs.json")["checks"][0]["facts"],
        facts
    );
    assert_eq!(r.json("notes/retries.json")[0]["facts"], facts);
    assert_eq!(journal.state, RunState::Published);
    assert!(journal.records_updated);
    assert_eq!(journal.recovery("m1"), Recovery::Tidy);

    let before = r.all_records();
    assert_eq!(r.apply(&mut journal).retry, Vec::<String>::new());
    journal.records_updated = false;
    r.apply(&mut journal);
    assert_eq!(r.all_records(), before);
}

#[test]
fn a_stop_between_any_two_steps_is_finished_later() {
    for done in 0..5 {
        let r = Rig::new();
        r.write(&format!("{RUN}/A/01.m4a"), "song");
        r.records_about("A/01.m4a");
        let mut journal = r.publish("run1", &["A/01.m4a"], &[]);
        assert_eq!(journal.recovery("m1"), Recovery::ApplyUpdates);

        let (data, journals) = (r.at("data"), r.at("records"));
        let ctx = r.ctx(&data, &journals);
        let mut report = Report::default();
        let moves = relocations(&journal, &mut report);
        if done >= 1 {
            follow_notes(&ctx, &moves, &mut report);
        }
        if done >= 2 {
            follow_repairs(&ctx, &journal, &moves, &mut report);
        }
        if done >= 3 {
            follow_checks(&ctx, &moves, &mut report);
        }
        if done >= 4 {
            report.output = published_place(&journal);
            follow_history(&ctx, &journal, &mut report);
        }
        assert_eq!(report.retry, Vec::<String>::new(), "{done}");
        assert_eq!(r.apply(&mut journal).retry, Vec::<String>::new(), "{done}");
        r.assert_records_at("lib/A/01.m4a");
    }
}

#[test]
fn a_file_changed_after_publishing_keeps_the_old_facts() {
    let r = Rig::new();
    r.write(&format!("{RUN}/A/01.m4a"), "song");
    let FileFactsNow(old) = r.records_about("A/01.m4a");
    let mut journal = r.publish("run1", &["A/01.m4a"], &[]);
    r.write("lib/A/01.m4a", "edit");

    assert_eq!(r.apply(&mut journal).retry, Vec::<String>::new());
    r.assert_records_at("lib/A/01.m4a");
    assert_eq!(
        r.json("data/pending-repairs.json")["checks"][0]["facts"],
        json!(old)
    );
    assert_eq!(r.json("notes/retries.json")[0]["facts"], json!(old));
}

#[test]
fn records_that_cannot_be_read_are_left_alone_and_tried_again() {
    let r = Rig::new();
    r.write(&format!("{RUN}/A/01.m4a"), "song");
    r.records_about("A/01.m4a");
    let mut journal = r.publish("run1", &["A/01.m4a"], &[]);
    let damaged = [
        "data/pending-repairs.json",
        "data/check-records.json",
        "notes/retries.json",
        "data/history.json",
    ];
    for file in damaged {
        r.write(file, "{ not json");
    }

    let report = r.apply(&mut journal);
    assert_eq!(report.retry.len(), 4, "{:?}", report.retry);
    for file in damaged {
        assert_eq!(r.read(file), "{ not json");
    }
    assert_eq!(journal.state, RunState::Updating);
    assert_eq!(journal.recovery("m1"), Recovery::ApplyUpdates);
    // Once they can be read again the run finishes.
    for file in damaged {
        std::fs::remove_file(r.at(file)).unwrap();
    }
    assert_eq!(r.apply(&mut journal).retry, Vec::<String>::new());
    assert_eq!(journal.state, RunState::Published);
}

#[test]
fn a_numbered_name_is_what_the_records_and_the_album_record_get() {
    let r = Rig::new();
    r.write("lib/A/01.m4a", "another song already here");
    r.write(&format!("{RUN}/A/01.m4a"), "song");
    r.records_about("A/01.m4a");
    r.write(
        &format!("{RUN}/A/manifest.meedyadl"),
        &manifest(
            "alac",
            "2026-02-01T00:00:00Z",
            &["01.m4a"],
            vec![check("01.m4a", 4)],
        ),
    );
    let mut journal = r.publish("run1", &["A/01.m4a", "A/manifest.meedyadl"], &[]);
    let FileResult::Moved { to } = journal.files[0].result.clone() else {
        panic!("not moved");
    };
    assert_ne!(to, Path::new("A/01.m4a"));
    let name = to.file_name().unwrap().to_str().unwrap().to_string();

    assert_eq!(r.apply(&mut journal).retry, Vec::<String>::new());
    r.assert_records_at(&format!("lib/A/{name}"));
    // The album record was moved in (there was none), with the real name.
    let m = parsed(&r.read("lib/A/manifest.meedyadl"));
    assert_eq!(stage_files(&m, "alac"), std::slice::from_ref(&name));
    assert_eq!(m.checks[0].file, name);
    assert_eq!(r.read("lib/A/01.m4a"), "another song already here");
}

#[test]
fn a_new_album_record_is_merged_without_forgetting_the_old_one() {
    let r = Rig::new();
    r.write("lib/A/01.m4a", "old");
    r.write(
        "lib/A/manifest.meedyadl",
        &manifest(
            "alac",
            "2026-01-01T00:00:00Z",
            &["01.m4a"],
            vec![check("01.m4a", 3)],
        ),
    );
    r.write(&format!("{RUN}/A/02.m4a"), "new");
    r.write(
        &format!("{RUN}/A/manifest.meedyadl"),
        &manifest("alac", "2026-02-01T00:00:00Z", &["02.m4a"], vec![]),
    );
    let mut journal = r.publish("run1", &["A/02.m4a", "A/manifest.meedyadl"], &[]);
    let staged = r.read(&format!("{RUN}/A/manifest.meedyadl"));

    let report = r.apply(&mut journal);
    assert_eq!(report.retry, Vec::<String>::new());
    assert_eq!(report.left, Vec::<String>::new());
    let m = parsed(&r.read("lib/A/manifest.meedyadl"));
    assert_eq!(m.sources.len(), 1);
    assert_eq!(stage_files(&m, "alac"), ["02.m4a", "01.m4a"]);
    assert_eq!(m.checks.len(), 1);
    assert_eq!(journal.state, RunState::Published);
    assert!(!r.staged("A/manifest.meedyadl").exists());

    // A stop after the write but before the staged one was removed: the merge
    // is repeated to the same effect.
    r.write(&format!("{RUN}/A/manifest.meedyadl"), &staged);
    journal.files[1].result = FileResult::ToMerge;
    journal.state = RunState::Updating;
    r.apply(&mut journal);
    let again = parsed(&r.read("lib/A/manifest.meedyadl"));
    assert_eq!(stage_files(&again, "alac"), ["02.m4a", "01.m4a"]);
    assert_eq!((again.sources.len(), again.checks.len()), (1, 1));

    // A stop after the removal but before the record said so.
    journal.files[1].result = FileResult::ToMerge;
    journal.state = RunState::Updating;
    assert_eq!(r.apply(&mut journal).left, Vec::<String>::new());
    assert_eq!(journal.state, RunState::Published);
}

#[test]
fn an_unreadable_or_newer_album_record_is_not_overwritten() {
    let mut newer: Value = serde_json::from_str(&manifest("alac", "a", &[], vec![])).unwrap();
    newer["sources"][0]["something_new"] = json!("keep me");
    let mut later: Value = serde_json::from_str(&manifest("alac", "a", &[], vec![])).unwrap();
    later["version"] = json!(2);
    for old in [
        "{ not json".to_string(),
        newer.to_string(),
        later.to_string(),
    ] {
        let r = Rig::new();
        r.write("lib/A/manifest.meedyadl", &old);
        r.write(&format!("{RUN}/A/01.m4a"), "song");
        let staged = manifest("alac", "2026-02-01T00:00:00Z", &["01.m4a"], vec![]);
        r.write(&format!("{RUN}/A/manifest.meedyadl"), &staged);
        let mut journal = r.publish("run1", &["A/01.m4a", "A/manifest.meedyadl"], &[]);

        for _ in 0..2 {
            let report = r.apply(&mut journal);
            assert_eq!(report.retry.len(), 1, "{:?}", report.retry);
            assert_eq!(r.read("lib/A/manifest.meedyadl"), old);
            assert_eq!(r.read(&format!("{RUN}/A/manifest.meedyadl")), staged);
            assert_eq!(journal.state, RunState::Updating);
        }
    }
}

#[test]
fn files_left_behind_are_reported_when_records_are_applied() {
    let r = Rig::new();
    r.write(
        "lib/A/manifest.meedyadl",
        &manifest("aac", "a", &[], vec![]),
    );
    r.write(&format!("{RUN}/A/01.m4a"), "song");
    r.write(&format!("{RUN}/A/02.m4a"), "kept");
    r.write(
        &format!("{RUN}/A/manifest.meedyadl"),
        &manifest("alac", "b", &["01.m4a", "02.m4a"], vec![check("02.m4a", 4)]),
    );
    let mut journal = r.publish(
        "run1",
        &["A/01.m4a", "A/02.m4a", "A/manifest.meedyadl"],
        &["A/02.m4a"],
    );
    assert_eq!(journal.state, RunState::PublishedWithLeft);
    assert_eq!(journal.recovery("m1"), Recovery::ApplyUpdates);

    let report = r.apply(&mut journal);
    assert_eq!(report.retry, Vec::<String>::new());
    assert_eq!(report.left.len(), 1, "{:?}", report.left);
    assert!(report.left[0].contains("02.m4a"));
    assert_eq!(journal.state, RunState::PublishedWithLeft);
    assert_eq!(journal.recovery("m1"), Recovery::LeftBehind);
    assert!(r.staged("A/02.m4a").exists());
    // The left file is not named as being in the library; its check result is
    // kept under where it really is.
    let m = parsed(&r.read("lib/A/manifest.meedyadl"));
    assert_eq!(stage_files(&m, "alac"), ["01.m4a"]);
    assert!(m.checks.is_empty());
    let kept = check_records::load(&r.at("data")).unwrap();
    assert_eq!(kept[0].path, r.staged("A/02.m4a"));
    // Said again however often it is looked at.
    assert_eq!(r.apply(&mut journal).left, report.left);
}

#[test]
fn two_runs_merging_at_once_both_end_up_in_the_album_record() {
    let r = Rig::new();
    r.write(
        "lib/A/manifest.meedyadl",
        &manifest("aac", "a", &[], vec![]),
    );
    let mut journals: Vec<RunJournal> = [("run1", "alac", "01"), ("run2", "atmos", "02")]
        .into_iter()
        .map(|(run_id, codec, n)| {
            let folder = format!("lib/.MeedyaDL_temp.nosync/{run_id}/A");
            r.write(&format!("{folder}/{n}.m4a"), n);
            r.write(
                &format!("{folder}/manifest.meedyadl"),
                &manifest(codec, "b", &[&format!("{n}.m4a")], vec![]),
            );
            let song = format!("A/{n}.m4a");
            r.publish(run_id, &[&song, "A/manifest.meedyadl"], &[])
        })
        .collect();
    let r = &r;
    std::thread::scope(|scope| {
        for journal in &mut journals {
            scope.spawn(move || assert_eq!(r.apply(journal).retry, Vec::<String>::new()));
        }
    });
    let m = parsed(&r.read("lib/A/manifest.meedyadl"));
    assert_eq!(m.sources.len(), 3);
    assert_eq!(stage_files(&m, "alac"), ["01.m4a"]);
    assert_eq!(stage_files(&m, "atmos"), ["02.m4a"]);
}

#[test]
fn nothing_is_touched_while_the_library_is_away_or_for_another_computer() {
    let r = Rig::new();
    r.write(&format!("{RUN}/A/01.m4a"), "song");
    r.records_about("A/01.m4a");
    let mut journal = r.publish("run1", &["A/01.m4a"], &[]);
    let before = r.all_records();
    let saved = journal.clone();

    std::fs::rename(r.at("lib"), r.at("away")).unwrap();
    assert_eq!(r.apply(&mut journal).blocked, Some(Blocked::DriveAway));
    std::fs::rename(r.at("away"), r.at("lib")).unwrap();
    journal.machine_id = "other".into();
    assert_eq!(r.apply(&mut journal).blocked, Some(Blocked::NotOurs));
    journal.machine_id = "m1".into();
    assert_eq!(journal, saved);
    assert_eq!(r.all_records(), before);
}

#[test]
fn a_run_still_publishing_keeps_its_album_record_and_history_waiting() {
    let r = Rig::new();
    r.write(&format!("{RUN}/A/01.m4a"), "song");
    r.records_about("A/01.m4a");
    let mut journal = r.publish("run1", &["A/01.m4a"], &[]);
    journal.state = RunState::Publishing;
    let history = r.read("data/history.json");

    let report = r.apply(&mut journal);
    assert_eq!(report.output, None);
    assert_eq!(r.read("data/history.json"), history);
    assert_eq!(
        path_in(&r.json("data/pending-repairs.json")["checks"][0]["path"]),
        r.at("lib/A/01.m4a")
    );
    assert_eq!(journal.state, RunState::Publishing);
    assert!(!journal.records_updated);
}
