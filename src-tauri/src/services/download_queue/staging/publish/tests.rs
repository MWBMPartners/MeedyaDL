// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

use super::*;
use crate::services::download_queue::staging::journal::Recovery;
use crate::services::download_queue::staging::plan::{
    plan_publish, Advisory, LibraryFile, PlanInput,
};
use crate::services::held_files::RECORDS_FILE;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Mutex;
use std::time::SystemTime;

struct Rig {
    dir: tempfile::TempDir,
    store: WriteStore,
    hold: HoldWhere,
    journals: PathBuf,
    links: Links,
}

/// The records of saves over several names, kept in memory.
#[derive(Default)]
struct Links(Mutex<HashMap<String, meedya_core::metadata::LinkRecord>>);

impl meedya_core::metadata::LinkJournal for Links {
    fn save(&self, record: &meedya_core::metadata::LinkRecord) -> std::io::Result<()> {
        self.0
            .lock()
            .unwrap()
            .insert(record.id().to_string(), record.clone());
        Ok(())
    }
    fn remove(&self, id: &str) -> std::io::Result<()> {
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
    fn records(&self) -> std::io::Result<Vec<meedya_core::metadata::LinkRecord>> {
        Ok(self.0.lock().unwrap().values().cloned().collect())
    }
}

/// The run folder, inside the library as it is for an unsynced one.
const RUN: &str = "lib/.MeedyaDL_temp.nosync/run1";

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    for d in [RUN, "lib/A", "records"] {
        std::fs::create_dir_all(dir.path().join(d)).unwrap();
    }
    let store = WriteStore::new(dir.path().join("data").join(RECORDS_FILE));
    let hold = HoldWhere {
        folder: dir.path().join("lib/.MeedyaDL_held.nosync"),
        inside_synced_library: false,
        note: String::new(),
    };
    // The shared library insists on recovery before the first publish.
    let settings = crate::services::held_files::recovery_settings(&store);
    let _ = pubs::recover_all(&SaveSettings::default(), &store, &settings);
    let journals = dir.path().join("records");
    Rig {
        dir,
        store,
        hold,
        journals,
        links: Links::default(),
    }
}

fn p(s: &str) -> PathBuf {
    PathBuf::from(s)
}

fn write(r: &Rig, rel: &str, text: &str) {
    let path = r.dir.path().join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read(r: &Rig, rel: &str) -> String {
    std::fs::read_to_string(r.dir.path().join(rel)).unwrap_or_default()
}

fn exists(r: &Rig, rel: &str) -> bool {
    r.dir.path().join(rel).exists()
}

/// The text of a file still in the run folder.
fn kept(r: &Rig, rel: &str) -> String {
    read(r, &format!("{RUN}/{rel}"))
}

fn kind_of(rel: &str) -> Kind {
    let path = Path::new(rel);
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    match ext {
        "m4a" => Kind::Media {
            id: Some(path.file_stem().unwrap().to_string_lossy().into_owned()),
            advisory: Advisory::None,
            format: "lossless".into(),
        },
        "ttml" | "lrc" => Kind::Side {
            of: path.with_extension("m4a"),
        },
        "jpg" => Kind::Cover { pixels: 900 },
        _ => Kind::Other,
    }
}

/// Writes the files into the run folder, every one passed.
fn fill(r: &Rig, files: &[(&str, &str)]) -> Vec<StagedFile> {
    files
        .iter()
        .map(|(rel, text)| {
            write(r, &format!("{RUN}/{rel}"), text);
            StagedFile {
                rel: p(rel),
                kind: kind_of(rel),
                verdict: SavedVerdict::Passed,
            }
        })
        .collect()
}

/// What the planner is told of a library file.
fn known(rel: &str) -> LibraryFile {
    let kind = match kind_of(rel) {
        Kind::Cover { .. } => Kind::Cover { pixels: 100 },
        other => other,
    };
    LibraryFile {
        rel: p(rel),
        kind,
        cloud_only: false,
        passes_check: true,
    }
}

fn planned(staged: &[StagedFile], library: &[&str], overwrite: bool) -> PublishPlan {
    plan_publish(&PlanInput {
        run_id: "run1".into(),
        staged: staged.to_vec(),
        library: library.iter().map(|l| known(l)).collect(),
        existing_folders: BTreeMap::new(),
        overwrite,
    })
}

fn record_in(r: &Rig, staging: &str, plan: &PublishPlan, staged: &[StagedFile]) -> RunJournal {
    let library_root = r.dir.path().join("lib");
    let mut journal = RunJournal {
        version: RUN_JOURNAL_VERSION,
        run_id: "run1".into(),
        machine_id: "m".into(),
        download_id: String::new(),
        links: Vec::new(),
        history_id: None,
        first_started_at: SystemTime::now(),
        staging_dir: r.dir.path().join(staging),
        library_identity: identity_or_unknown(&library_root),
        same_drive: false,
        library_root,
        state: RunState::Processing,
        plan: None,
        files: Vec::new(),
        records_updated: false,
        check_tries: 0,
        loudness_covered: 0,
        single_song: false,
        loudness_not_wanted: false,
    };
    set_plan(&mut journal, plan.clone(), staged).unwrap();
    journal
}

fn record(r: &Rig, plan: &PublishPlan, staged: &[StagedFile]) -> RunJournal {
    record_in(r, RUN, plan, staged)
}

struct Answers {
    same: bool,
    check: SavedVerdict,
}

const GOOD: Answers = Answers {
    same: true,
    check: SavedVerdict::Passed,
};

fn with_publisher<T>(r: &Rig, answers: &Answers, f: impl FnOnce(&Publisher<'_>) -> T) -> T {
    let save = SaveSettings {
        link_folders: vec![r.dir.path().join("lib")],
        journal: Some(&r.links),
        ..Default::default()
    };
    let same = |_: &Path, _: &Path| answers.same;
    let check = |_: &Path| answers.check;
    f(&Publisher {
        store: &r.store,
        hold: &r.hold,
        journal_dir: &r.journals,
        machine_id: "m",
        save: &save,
        cancel: None,
        same_song: &same,
        check_now: &check,
        keep_failed: None,
    })
}

fn run_with(r: &Rig, answers: &Answers, journal: &mut RunJournal) -> Outcome {
    let lock = RunLock::try_take(&r.journals, "run1").unwrap().unwrap();
    match with_publisher(r, answers, |p| p.run(journal, &lock)).unwrap() {
        RunResult::Done(out) => out,
        RunResult::Blocked(why) => panic!("blocked: {why:?}"),
    }
}

fn run(r: &Rig, journal: &mut RunJournal) -> Outcome {
    run_with(r, &GOOD, journal)
}

fn held(r: &Rig, containing: &str) -> usize {
    std::fs::read_dir(r.dir.path().join("lib/.MeedyaDL_held.nosync")).map_or(0, |d| {
        d.filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(containing))
            .count()
    })
}

/// A new song with lyrics, a song whose name is taken by another, a bigger
/// cover and a duplicate with a side file the library lacks.
fn mixed(r: &Rig) -> RunJournal {
    let staged = fill(
        r,
        &[
            ("A/01.m4a", "one"),
            ("A/01.ttml", "one words"),
            ("A/02.m4a", "two-new"),
            ("A/02.lrc", "two words"),
            ("A/cover.jpg", "big cover"),
            ("A/dup.m4a", "same, tagged again"),
            ("A/dup.lrc", "dup words"),
        ],
    );
    write(r, "lib/A/02.m4a", "two-old");
    write(r, "lib/A/cover.jpg", "small cover");
    write(r, "lib/A/dup.m4a", "same");
    // "02.m4a" is another song under that name.
    let plan = planned(&staged, &["A/cover.jpg", "A/dup.m4a"], false);
    record(r, &plan, &staged)
}

fn check_mixed(r: &Rig) {
    assert_eq!(read(r, "lib/A/01.m4a"), "one");
    assert_eq!(read(r, "lib/A/01.ttml"), "one words");
    assert_eq!(read(r, "lib/A/02.m4a"), "two-old", "old copy untouched");
    assert_eq!(read(r, "lib/A/02 (2).m4a"), "two-new");
    assert_eq!(read(r, "lib/A/02 (2).lrc"), "two words");
    assert_eq!(read(r, "lib/A/cover.jpg"), "big cover");
    assert_eq!(read(r, "lib/A/dup.m4a"), "same");
    assert_eq!(read(r, "lib/A/dup.lrc"), "dup words");
    assert!(!exists(r, RUN), "run folder gone");
    assert_eq!(held(r, "cover"), 1, "the old cover is kept hidden once");
}

#[test]
fn a_whole_run_moves_everything_and_keeps_the_old_cover() {
    let r = rig();
    let mut j = mixed(&r);
    let out = run(&r, &mut j);
    check_mixed(&r);
    assert_eq!(j.state, RunState::Published);
    assert!(out.left.is_empty(), "{:?}", out.left);
    assert!(out.renamed.contains(&(p("A/02.lrc"), p("A/02 (2).lrc"))));
}

#[test]
fn running_it_twice_changes_nothing_the_second_time() {
    let r = rig();
    let mut j = mixed(&r);
    let first = run(&r, &mut j);
    j.state = RunState::Publishing;
    assert_eq!(run(&r, &mut j), first);
    check_mixed(&r);
}

/// One new song with its lyrics, and the record a stop inside its step leaves.
fn stopped_inside(r: &Rig) -> RunJournal {
    let staged = fill(r, &[("A/01.m4a", "one"), ("A/01.lrc", "words")]);
    let mut j = record(r, &planned(&staged, &[], false), &staged);
    j.state = RunState::Publishing;
    for f in &mut j.files {
        f.started = true;
    }
    j
}

fn rename(r: &Rig, from: &str, to: &str) {
    std::fs::rename(r.dir.path().join(from), r.dir.path().join(to)).unwrap();
}

#[test]
fn a_stop_after_the_song_moved_finishes_its_side_files_under_its_number() {
    let r = rig();
    write(&r, "lib/A/01.m4a", "someone else's");
    let mut j = stopped_inside(&r);
    rename(&r, &format!("{RUN}/A/01.m4a"), "lib/A/01 (2).m4a");
    let out = run(&r, &mut j);
    assert_eq!(out.renamed[0], (p("A/01.m4a"), p("A/01 (2).m4a")));
    assert_eq!(read(&r, "lib/A/01 (2).lrc"), "words");
    assert!(!exists(&r, "lib/A/01.lrc"), "not beside the other song");
    assert_eq!(j.state, RunState::Published);
}

#[test]
fn a_stop_after_a_copy_but_before_the_source_went_does_not_copy_again() {
    let r = rig();
    let mut j = stopped_inside(&r);
    write(&r, "lib/A/01.m4a", "one");
    write(&r, "lib/A/01.lrc", "words");
    let out = run(&r, &mut j);
    assert_eq!(out.renamed.len(), 2);
    assert!(!exists(&r, RUN), "the copied sources are tidied away");
    assert!(!exists(&r, "lib/A/01 (2).m4a"));
}

#[test]
fn a_stop_after_a_replace_does_not_replace_again() {
    let r = rig();
    let staged = fill(&r, &[("A/cover.jpg", "big cover")]);
    write(&r, "lib/A/cover.jpg", "small cover");
    let mut j = record(&r, &planned(&staged, &["A/cover.jpg"], false), &staged);
    j.state = RunState::Publishing;
    j.files[0].started = true;
    write(&r, "lib/A/cover.jpg", "big cover");
    let out = run(&r, &mut j);
    assert_eq!(out.renamed.len(), 1);
    assert_eq!(held(&r, "cover"), 0, "the new cover is not held as if old");
    assert!(!exists(&r, RUN));
}

#[test]
fn a_move_the_record_never_heard_of_is_found_by_its_content() {
    for (text, found) in [("one", true), ("two", false)] {
        let r = rig();
        let staged = fill(&r, &[("A/01.m4a", "one"), ("A/01.lrc", "words")]);
        let mut j = record(&r, &planned(&staged, &[], false), &staged);
        std::fs::remove_file(r.dir.path().join(RUN).join("A/01.m4a")).unwrap();
        write(&r, "lib/A/01.m4a", text);
        let out = run(&r, &mut j);
        assert_eq!(read(&r, "lib/A/01.m4a"), text);
        assert_eq!(out.renamed.len(), if found { 2 } else { 0 });
        assert_eq!(exists(&r, "lib/A/01.lrc"), found);
    }
}

#[test]
fn a_moved_song_is_recognised_under_another_unicode_form() {
    let r = rig();
    let staged = fill(&r, &[("A/Caf\u{e9}.m4a", "one"), ("A/Caf\u{e9}.lrc", "w")]);
    let mut j = record(&r, &planned(&staged, &[], false), &staged);
    j.state = RunState::Publishing;
    for f in &mut j.files {
        f.started = true;
    }
    // As a drive that stores the accent apart would hold it.
    rename(
        &r,
        &format!("{RUN}/A/Caf\u{e9}.m4a"),
        "lib/A/Cafe\u{301}.m4a",
    );
    let out = run(&r, &mut j);
    assert!(out.left.is_empty(), "{:?}", out.left);
    assert_eq!(out.renamed.len(), 2);
}

#[test]
fn another_programs_file_of_the_same_length_is_not_taken_for_ours() {
    let r = rig();
    let mut j = stopped_inside(&r);
    std::fs::remove_file(r.dir.path().join(RUN).join("A/01.m4a")).unwrap();
    write(&r, "lib/A/01.m4a", "two");
    let out = run(&r, &mut j);
    assert!(out.renamed.is_empty());
    assert_eq!(out.left.len(), 2, "the lyrics stay with their missing song");
    assert_eq!(j.state, RunState::PublishedWithLeft);
    assert_eq!(read(&r, "lib/A/01.m4a"), "two");
    assert_eq!(kept(&r, "A/01.lrc"), "words");
}

#[test]
fn nothing_is_done_while_the_library_is_away() {
    // The library folder gone, then an empty folder where the drive was.
    for empty_folder in [false, true] {
        for staging in [RUN, "elsewhere/run1"] {
            let r = rig();
            write(&r, &format!("{staging}/A/01.m4a"), "one");
            let staged = vec![StagedFile {
                rel: p("A/01.m4a"),
                kind: kind_of("A/01.m4a"),
                verdict: SavedVerdict::Passed,
            }];
            let mut j = record_in(&r, staging, &planned(&staged, &[], false), &staged);
            let lib = r.dir.path().join("lib");
            std::fs::rename(&lib, r.dir.path().join("unplugged")).unwrap();
            if empty_folder {
                std::fs::create_dir(&lib).unwrap();
            }
            let before = j.clone();
            let lock = RunLock::try_take(&r.journals, "run1").unwrap().unwrap();
            assert_eq!(
                with_publisher(&r, &GOOD, |p| p.run(&mut j, &lock)).unwrap(),
                RunResult::Blocked(Blocked::DriveAway)
            );
            assert_eq!(j, before, "nothing recorded as done");
            assert_eq!(lib.exists(), empty_folder, "the library is never made");
            if empty_folder {
                assert_eq!(std::fs::read_dir(&lib).unwrap().count(), 0);
            }
        }
    }
}

#[test]
fn a_name_taken_after_planning_numbers_the_whole_set() {
    // Only a side file's name, then only the song's.
    for (taken, text) in [("lib/A/01.lrc", "their words"), ("lib/A/01.m4a", "them")] {
        let r = rig();
        let staged = fill(
            &r,
            &[
                ("A/01.m4a", "one"),
                ("A/01.lrc", "words"),
                ("A/01.ttml", "t"),
            ],
        );
        let mut j = record(&r, &planned(&staged, &[], false), &staged);
        write(&r, taken, text);
        let out = run(&r, &mut j);
        assert_eq!(read(&r, taken), text);
        assert_eq!(read(&r, "lib/A/01 (2).m4a"), "one");
        assert_eq!(read(&r, "lib/A/01 (2).lrc"), "words");
        assert_eq!(read(&r, "lib/A/01 (2).ttml"), "t");
        assert_eq!(out.renamed.len(), 3);
        assert_eq!(j.state, RunState::Published);
    }
}

#[test]
fn a_failed_songs_side_files_stay_with_it() {
    let r = rig();
    let mut staged = fill(&r, &[("A/01.m4a", "bad"), ("A/01.lrc", "words")]);
    staged[0].verdict = SavedVerdict::Failed;
    let mut j = record(&r, &planned(&staged, &[], false), &staged);
    let out = run(&r, &mut j);
    assert_eq!(out.left.len(), 2);
    assert_eq!(
        std::fs::read_dir(r.dir.path().join("lib/A"))
            .unwrap()
            .count(),
        0
    );
    assert_eq!(kept(&r, "A/01.m4a"), "bad");
    assert_eq!(kept(&r, "A/01.lrc"), "words");
    assert_eq!(j.state, RunState::PublishedWithLeft);
}

#[test]
fn a_retagged_duplicate_goes_only_when_the_library_copy_still_holds_up() {
    for answers in [
        GOOD,
        Answers {
            same: false,
            ..GOOD
        },
        Answers {
            check: SavedVerdict::Failed,
            ..GOOD
        },
        Answers {
            check: SavedVerdict::NotFullyChecked,
            ..GOOD
        },
    ] {
        let good = answers.same && answers.check == SavedVerdict::Passed;
        let r = rig();
        let staged = fill(&r, &[("A/01.m4a", "new tags")]);
        write(&r, "lib/A/01.m4a", "old tags");
        let mut j = record(&r, &planned(&staged, &["A/01.m4a"], false), &staged);
        run_with(&r, &answers, &mut j);
        assert_eq!(read(&r, "lib/A/01.m4a"), "old tags");
        assert_eq!(!exists(&r, "lib/A/01 (2).m4a"), good);
        assert!(!exists(&r, RUN));
        assert_eq!(j.state, RunState::Published);
    }
}

#[test]
fn a_duplicate_whose_library_twin_has_gone_is_published_instead() {
    let r = rig();
    let staged = fill(&r, &[("A/01.m4a", "one")]);
    write(&r, "lib/A/01 [Lossless].m4a", "one");
    let plan = planned(&staged, &["A/01 [Lossless].m4a"], false);
    // Same id as the library copy, under its labelled name.
    let mut j = record(&r, &plan, &staged);
    std::fs::remove_file(r.dir.path().join("lib/A/01 [Lossless].m4a")).unwrap();
    run(&r, &mut j);
    assert_eq!(read(&r, "lib/A/01.m4a"), "one");
}

#[test]
fn a_duplicates_differing_side_file_is_kept_not_numbered_or_dropped() {
    let r = rig();
    let staged = fill(&r, &[("A/01.m4a", "one"), ("A/01.lrc", "new words")]);
    write(&r, "lib/A/01.m4a", "one");
    write(&r, "lib/A/01.lrc", "my own words");
    let mut j = record(&r, &planned(&staged, &["A/01.m4a"], false), &staged);
    let out = run(&r, &mut j);
    assert_eq!(read(&r, "lib/A/01.lrc"), "my own words");
    assert_eq!(kept(&r, "A/01.lrc"), "new words");
    assert!(!exists(&r, "lib/A/01 (2).lrc"));
    assert_eq!(out.left.len(), 1);
}

#[test]
fn an_unchecked_song_never_replaces_and_replacing_a_song_is_not_done_yet() {
    let r = rig();
    let mut staged = fill(&r, &[("A/01.m4a", "new")]);
    write(&r, "lib/A/01.m4a", "old");
    let mut j = record(&r, &planned(&staged, &["A/01.m4a"], true), &staged);
    let out = run(&r, &mut j);
    assert_eq!(out.left.len(), 1);
    assert_eq!(read(&r, "lib/A/01.m4a"), "old");
    assert_eq!(kept(&r, "A/01.m4a"), "new");
    staged = fill(&r, &[("A/01.m4a", "new")]);
    staged[0].verdict = SavedVerdict::NotFullyChecked;
    let mut j = record(&r, &planned(&staged, &["A/01.m4a"], true), &staged);
    run(&r, &mut j);
    assert_eq!(read(&r, "lib/A/01.m4a"), "old");
    assert_eq!(read(&r, "lib/A/01 (2).m4a"), "new");
}

#[test]
fn of_two_files_with_one_id_one_is_published_and_the_other_kept() {
    let r = rig();
    let mut staged = fill(&r, &[("A/01.m4a", "first"), ("A/again.m4a", "second")]);
    staged[1].kind = staged[0].kind.clone();
    let mut j = record(&r, &planned(&staged, &[], false), &staged);
    run(&r, &mut j);
    assert_eq!(read(&r, "lib/A/01.m4a"), "first");
    assert!(!exists(&r, "lib/A/again.m4a"));
    assert_eq!(kept(&r, "A/again.m4a"), "second");
    assert_eq!(j.state, RunState::PublishedWithLeft);
}

#[cfg(unix)]
#[test]
fn a_cover_with_two_names_is_replaced_under_both() {
    let r = rig();
    let staged = fill(&r, &[("A/cover.jpg", "big cover")]);
    write(&r, "lib/A/cover.jpg", "small cover");
    std::fs::hard_link(
        r.dir.path().join("lib/A/cover.jpg"),
        r.dir.path().join("lib/A/other-name.jpg"),
    )
    .unwrap();
    let mut j = record(&r, &planned(&staged, &["A/cover.jpg"], false), &staged);
    let out = run(&r, &mut j);
    assert!(out.left.is_empty(), "{:?}", out.left);
    assert_eq!(read(&r, "lib/A/cover.jpg"), "big cover");
    assert_eq!(read(&r, "lib/A/other-name.jpg"), "big cover");
    assert_eq!(held(&r, "cover"), 1);
}

#[test]
fn a_cover_changed_since_planning_or_unchecked_is_not_replaced() {
    for unchecked in [false, true] {
        let r = rig();
        let mut staged = fill(&r, &[("A/cover.jpg", "big cover")]);
        if unchecked {
            staged[0].verdict = SavedVerdict::NotFullyChecked;
        }
        write(&r, "lib/A/cover.jpg", "small cover");
        let mut j = record(&r, &planned(&staged, &["A/cover.jpg"], false), &staged);
        let expected = if unchecked {
            "small cover"
        } else {
            write(&r, "lib/A/cover.jpg", "edited since");
            "edited since"
        };
        let out = run(&r, &mut j);
        assert_eq!(read(&r, "lib/A/cover.jpg"), expected);
        assert_eq!(kept(&r, "A/cover.jpg"), "big cover");
        assert_eq!(out.left.len(), 1);
    }
}

#[test]
fn one_blocked_file_does_not_stop_the_others() {
    let r = rig();
    let staged = fill(&r, &[("Blocked/01.m4a", "one"), ("A/02.m4a", "two")]);
    let mut j = record(&r, &planned(&staged, &[], false), &staged);
    // A file stands where the album folder should go.
    write(&r, "lib/Blocked", "in the way");
    let out = run(&r, &mut j);
    assert_eq!(out.left.len(), 1);
    assert_eq!(read(&r, "lib/A/02.m4a"), "two");
    assert_eq!(kept(&r, "Blocked/01.m4a"), "one");
    assert_eq!(j.state, RunState::Publishing, "to be tried again");
}

#[test]
fn the_album_record_is_moved_in_or_kept_for_merging_never_dropped() {
    for existing in [None, Some("the record"), Some("another record")] {
        let r = rig();
        let staged = fill(&r, &[("A/manifest.meedyadl", "the record")]);
        if let Some(text) = existing {
            write(&r, "lib/A/manifest.meedyadl", text);
        }
        let mut j = record(&r, &planned(&staged, &[], false), &staged);
        run(&r, &mut j);
        assert!(!exists(&r, "lib/A/manifest (2).meedyadl"));
        match existing {
            None => assert_eq!(read(&r, "lib/A/manifest.meedyadl"), "the record"),
            Some(text) => {
                assert_eq!(read(&r, "lib/A/manifest.meedyadl"), text);
                assert_eq!(kept(&r, "A/manifest.meedyadl"), "the record");
                assert_eq!(j.state, RunState::Updating);
            }
        }
    }
}

#[test]
fn a_replacement_that_is_not_supported_leaves_the_other_files_alone() {
    let r = rig();
    let staged = fill(&r, &[("A/01.m4a", "new"), ("A/02.m4a", "two")]);
    write(&r, "lib/A/01.m4a", "old");
    let mut j = record(&r, &planned(&staged, &["A/01.m4a"], true), &staged);
    let out = run(&r, &mut j);
    assert_eq!(out.left.len(), 1);
    assert_eq!(read(&r, "lib/A/01.m4a"), "old");
    assert_eq!(read(&r, "lib/A/02.m4a"), "two");
}

#[test]
fn an_album_record_waiting_to_be_merged_does_not_hide_a_left_file() {
    for extra in [false, true] {
        let r = rig();
        let staged = fill(&r, &[("A/manifest.meedyadl", "new record")]);
        write(&r, "lib/A/manifest.meedyadl", "record");
        let mut j = record(&r, &planned(&staged, &[], false), &staged);
        if extra {
            write(&r, &format!("{RUN}/A/late.lrc"), "late");
        }
        let out = run(&r, &mut j);
        assert_eq!(out.to_merge, vec![p("A/manifest.meedyadl")]);
        assert_eq!(out.left.len(), usize::from(extra));
        let want = if extra {
            RunState::PublishedWithLeft
        } else {
            RunState::Updating
        };
        assert_eq!(j.state, want);
    }
}

#[test]
fn what_failed_for_a_passing_reason_is_tried_again() {
    let r = rig();
    let staged = fill(&r, &[("Blocked/01.m4a", "one"), ("Blocked/01.lrc", "w")]);
    let mut j = record(&r, &planned(&staged, &[], false), &staged);
    write(&r, "lib/Blocked", "in the way");
    let out = run(&r, &mut j);
    assert_eq!(out.left.len(), 2);
    assert_eq!(j.state, RunState::Publishing);
    assert_eq!(j.recovery("m"), Recovery::FinishPublishing);
    std::fs::remove_file(r.dir.path().join("lib/Blocked")).unwrap();
    let mut again = RunJournal::load(&r.journals, "run1").unwrap().unwrap();
    let out = run(&r, &mut again);
    assert!(out.left.is_empty(), "{:?}", out.left);
    assert_eq!(read(&r, "lib/Blocked/01.m4a"), "one");
    assert_eq!(again.state, RunState::Published);
}

#[test]
fn a_drive_pulled_out_during_a_step_records_nothing_more() {
    let r = rig();
    let mut j = mixed(&r);
    let (lib, away) = (r.dir.path().join("lib"), r.dir.path().join("unplugged"));
    let (from, to) = (lib.clone(), away.clone());
    let mut pulled = false;
    fault::set(move |point| {
        if matches!(point, Point::Change { after: false, .. }) && !pulled {
            pulled = true;
            std::fs::rename(&from, &to).unwrap();
        }
        false
    });
    let lock = RunLock::try_take(&r.journals, "run1").unwrap().unwrap();
    let result = with_publisher(&r, &GOOD, |p| p.run(&mut j, &lock)).unwrap();
    fault::clear();
    drop(lock);
    assert_eq!(result, RunResult::Blocked(Blocked::DriveAway));
    assert!(!lib.exists(), "the library is never made");
    let mut saved = RunJournal::load(&r.journals, "run1").unwrap().unwrap();
    assert!(saved.files.iter().all(|f| f.result == FileResult::Waiting));
    std::fs::rename(&away, &lib).unwrap();
    run(&r, &mut saved);
    check_mixed(&r);
}

#[test]
fn a_run_is_not_called_published_while_its_drive_is_away() {
    let r = rig();
    let staged = fill(&r, &[("A/01.m4a", "one")]);
    let mut j = record(&r, &planned(&staged, &[], false), &staged);
    run(&r, &mut j);
    // A stop after the last file was saved but before the final state.
    j.state = RunState::Publishing;
    let (lib, away) = (r.dir.path().join("lib"), r.dir.path().join("unplugged"));
    std::fs::rename(&lib, &away).unwrap();
    for empty_folder in [false, true] {
        if empty_folder {
            std::fs::create_dir(&lib).unwrap();
        }
        let mut again = j.clone();
        let lock = RunLock::try_take(&r.journals, "run1").unwrap().unwrap();
        assert_eq!(
            with_publisher(&r, &GOOD, |p| p.run(&mut again, &lock)).unwrap(),
            RunResult::Blocked(Blocked::DriveAway)
        );
    }
    std::fs::remove_dir(&lib).unwrap();
    std::fs::rename(&away, &lib).unwrap();
    run(&r, &mut j);
    assert_eq!(j.state, RunState::Published);
}

#[test]
fn a_drive_given_another_number_does_not_block_a_run_kept_elsewhere() {
    let r = rig();
    write(&r, "elsewhere/run1/A/01.m4a", "one");
    let staged = vec![StagedFile {
        rel: p("A/01.m4a"),
        kind: kind_of("A/01.m4a"),
        verdict: SavedVerdict::Passed,
    }];
    let mut j = record_in(&r, "elsewhere/run1", &planned(&staged, &[], false), &staged);
    assert!(j.same_drive);
    j.library_identity.0 = j.library_identity.0.wrapping_add(1);
    run(&r, &mut j);
    assert_eq!(read(&r, "lib/A/01.m4a"), "one");
}

#[test]
fn another_file_is_dropped_only_when_the_library_has_the_same_bytes() {
    for (old, numbered) in [("same", false), ("different", true)] {
        let r = rig();
        let staged = fill(&r, &[("A/notes.txt", "same")]);
        write(&r, "lib/A/notes.txt", old);
        let mut j = record(&r, &planned(&staged, &["A/notes.txt"], false), &staged);
        run(&r, &mut j);
        assert_eq!(read(&r, "lib/A/notes.txt"), old);
        assert_eq!(exists(&r, "lib/A/notes (2).txt"), numbered);
        assert!(!exists(&r, RUN));
    }
}

#[test]
fn a_file_the_plan_does_not_name_keeps_the_folder() {
    let r = rig();
    let staged = fill(&r, &[("A/01.m4a", "one")]);
    let mut j = record(&r, &planned(&staged, &[], false), &staged);
    write(&r, &format!("{RUN}/A/late.lrc"), "written late");
    run(&r, &mut j);
    assert_eq!(j.state, RunState::PublishedWithLeft);
    assert_eq!(kept(&r, "A/late.lrc"), "written late");
}

#[test]
fn another_computers_run_and_a_cancel_change_nothing() {
    let r = rig();
    let staged = fill(&r, &[("A/01.m4a", "one")]);
    let mut j = record(&r, &planned(&staged, &[], false), &staged);
    let cancel = AtomicBool::new(true);
    let lock = RunLock::try_take(&r.journals, "run1").unwrap().unwrap();
    for (machine, why) in [("m", Blocked::Cancelled), ("other", Blocked::NotOurs)] {
        let result = with_publisher(&r, &GOOD, |p| {
            let publisher = Publisher {
                machine_id: machine,
                cancel: Some(&cancel),
                ..*p
            };
            publisher.run(&mut j, &lock)
        });
        assert_eq!(result.unwrap(), RunResult::Blocked(why));
    }
    assert!(!exists(&r, "lib/A/01.m4a"));
}

#[test]
fn a_plan_naming_something_outside_its_folders_is_refused() {
    let r = rig();
    let staged = fill(&r, &[("A/x", "x")]);
    let mut j = record(&r, &PublishPlan::default(), &staged);
    for wanted in ["../x", "/tmp/x", "A/.MeedyaDL_held.nosync/x"] {
        let plan = PublishPlan {
            steps: vec![Step::Set {
                media: 0,
                sides: vec![],
                wanted_media: p(wanted),
            }],
            ask: None,
        };
        assert!(set_plan(&mut j, plan, &staged).is_err(), "{wanted}");
    }
}

// ---- Stops at every record save and every file change. ----

/// Every kind of step: a set, a set numbered because its song's name is taken,
/// a replaced cover, a duplicate with a side file to add, a song whose side
/// file is already there, a smaller artist file and two album records.
fn everything(r: &Rig, staging: &str) -> RunJournal {
    let files = [
        ("A/01.m4a", "one"),
        ("A/01.ttml", "one words"),
        ("A/02.m4a", "two-new"),
        ("A/02.lrc", "two words"),
        ("A/cover.jpg", "big cover"),
        ("A/dup.m4a", "same, tagged again"),
        ("A/dup.lrc", "dup words"),
        ("A/twin.m4a", "twin, tagged again"),
        ("A/twin.lrc", "twin words"),
        ("A/notes.txt", "notes"),
        ("B/manifest.meedyadl", "record"),
    ];
    let staged: Vec<StagedFile> = files
        .iter()
        .map(|(rel, text)| {
            write(r, &format!("{staging}/{rel}"), text);
            StagedFile {
                rel: p(rel),
                kind: kind_of(rel),
                verdict: SavedVerdict::Passed,
            }
        })
        .collect();
    write(r, "lib/A/02.m4a", "two-old");
    write(r, "lib/A/cover.jpg", "small cover");
    write(r, "lib/A/dup.m4a", "same");
    write(r, "lib/A/twin.m4a", "twin");
    write(r, "lib/A/twin.lrc", "twin words");
    write(r, "lib/A/notes.txt", "notes");
    let library = ["A/cover.jpg", "A/dup.m4a", "A/twin.m4a"];
    record_in(r, staging, &planned(&staged, &library, false), &staged)
}

fn check_everything(r: &Rig, staging: &Path, at: &str) {
    for (rel, text) in [
        ("A/01.m4a", "one"),
        ("A/01.ttml", "one words"),
        ("A/02.m4a", "two-old"),
        ("A/02 (2).m4a", "two-new"),
        ("A/02 (2).lrc", "two words"),
        ("A/cover.jpg", "big cover"),
        ("A/dup.m4a", "same"),
        ("A/dup.lrc", "dup words"),
        ("A/twin.m4a", "twin"),
        ("A/twin.lrc", "twin words"),
        ("A/notes.txt", "notes"),
        ("B/manifest.meedyadl", "record"),
    ] {
        assert_eq!(read(r, &format!("lib/{rel}")), text, "{rel}, {at}");
    }
    let names = std::fs::read_dir(r.dir.path().join("lib/A"))
        .unwrap()
        .count();
    assert_eq!(names, 11, "nothing extra in the library, {at}");
    assert!(!staging.exists(), "run folder gone, {at}");
    assert_eq!(held(r, "cover"), 1, "old cover held once, {at}");
}

/// What the record on disk must already say at `point`, so that a stop there
/// can be resumed. `changed` are the files changed so far in this run.
fn check_record(records: &Path, point: Point<'_>, changed: &mut BTreeSet<usize>) {
    let load = || RunJournal::load(records, "run1").unwrap().unwrap();
    let settled = |j: &RunJournal, but: &[usize], changed: &BTreeSet<usize>| {
        for &i in changed.iter().filter(|i| !but.contains(i)) {
            assert_ne!(
                j.files[i].result,
                FileResult::Waiting,
                "change to file {i} never saved, at {point:?}"
            );
        }
    };
    match point {
        Point::Change {
            after: false,
            files,
            removes,
        } => {
            let j = load();
            for &i in files {
                assert!(j.files[i].started, "file {i} not marked started");
                if removes {
                    assert!(j.files[i].discarding.is_some(), "removal of {i} unmarked");
                }
            }
            settled(&j, files, changed);
            changed.extend(files);
        }
        Point::Tidy { files } if files.iter().any(|i| changed.contains(i)) => {
            settled(&load(), &[], changed);
        }
        Point::Save {
            after: false,
            last: true,
        } => settled(&load(), &[], changed),
        _ => {}
    }
}

/// Runs once to the end, stopping at point number `stop` if given. Returns how
/// many points there were.
fn run_to(r: &Rig, journal: &mut RunJournal, stop: Option<usize>) -> usize {
    let records = r.journals.clone();
    let count = Rc::new(RefCell::new(0));
    let seen = count.clone();
    let mut changed = BTreeSet::new();
    fault::set(move |point| {
        check_record(&records, point, &mut changed);
        let n = *seen.borrow();
        *seen.borrow_mut() += 1;
        stop == Some(n)
    });
    let lock = RunLock::try_take(&r.journals, "run1").unwrap().unwrap();
    let result = with_publisher(r, &GOOD, |p| p.run(journal, &lock));
    fault::clear();
    match stop {
        None => assert!(matches!(result, Ok(RunResult::Done(_))), "{result:?}"),
        Some(_) => assert!(result.is_err(), "{result:?}"),
    }
    let points = *count.borrow();
    points
}

/// Stops at every point, forgets everything held in memory, recovers as the
/// app does at start-up and resumes.
fn stop_everywhere(staging: impl Fn(&Rig) -> String) {
    let r = rig();
    let run_folder = staging(&r);
    let mut journal = everything(&r, &run_folder);
    journal.save(&r.journals).unwrap();
    let points = run_to(&r, &mut journal, None);
    let expected = outcome(&journal).renamed;
    assert_eq!(expected.len(), 7);
    assert!(points > 30, "{points}");
    let on_disk = RunJournal::load(&r.journals, "run1").unwrap().unwrap();
    assert_eq!(on_disk, journal, "the end of the run is saved");
    assert_eq!(on_disk.state, RunState::Published);
    check_everything(&r, &journal.staging_dir, "not stopped");
    for stop in 0..points {
        let r = rig();
        let run_folder = staging(&r);
        let mut journal = everything(&r, &run_folder);
        journal.save(&r.journals).unwrap();
        run_to(&r, &mut journal, Some(stop));
        let staging_dir = journal.staging_dir.clone();
        drop(journal);
        let settings = crate::services::held_files::recovery_settings(&r.store);
        let save = SaveSettings {
            journal: Some(&r.links),
            ..Default::default()
        };
        pubs::recover_all(&save, &r.store, &settings).unwrap();
        let mut journal = RunJournal::load(&r.journals, "run1").unwrap().unwrap();
        let out = run(&r, &mut journal);
        let at = format!("stopped at point {stop}");
        assert!(out.left.is_empty(), "{:?}, {at}", out.left);
        assert_eq!(journal.state, RunState::Published, "{at}");
        for rename in &expected {
            assert!(
                out.renamed.contains(rename),
                "{rename:?} not reported, {at}"
            );
        }
        // A file the library had already, byte for byte, may be reported as
        // moved in under its own name after a stop: both are true of it.
        for (from, to) in &out.renamed {
            assert!(
                expected.contains(&(from.clone(), to.clone())) || from == to,
                "{from:?} to {to:?}, {at}"
            );
        }
        check_everything(&r, &staging_dir, &at);
    }
}

#[test]
fn a_stop_at_any_save_or_change_is_carried_on_to_the_same_end() {
    stop_everywhere(|_| RUN.to_string());
}

/// A run folder on another drive, where files are copied, not renamed.
#[cfg(target_os = "linux")]
#[test]
fn a_stop_anywhere_across_two_drives_is_carried_on_to_the_same_end() {
    use std::os::unix::fs::MetadataExt;
    let Ok(other) = tempfile::tempdir_in("/dev/shm") else {
        return; // No second drive to try with here.
    };
    let elsewhere = other.path().metadata().unwrap().dev();
    if tempfile::tempdir()
        .unwrap()
        .path()
        .metadata()
        .unwrap()
        .dev()
        == elsewhere
    {
        return;
    }
    let n = RefCell::new(0);
    stop_everywhere(|_| {
        // A run folder of its own for each attempt.
        *n.borrow_mut() += 1;
        other
            .path()
            .join(format!("{}/run1", n.borrow()))
            .to_string_lossy()
            .into_owned()
    });
}

/// A removal that was marked but never made, followed by a decision to move
/// the file in: the mark must be gone from disk before it moves.
#[test]
fn a_removal_mark_is_cleared_on_disk_before_the_file_is_moved_in() {
    let r = rig();
    let staged = fill(&r, &[("A/01.m4a", "new")]);
    write(&r, "lib/A/01.m4a", "old");
    let mut j = record(&r, &planned(&staged, &["A/01.m4a"], false), &staged);
    j.state = RunState::Publishing;
    j.files[0].started = true;
    j.files[0].discarding = Some(p("A/01.m4a"));
    j.save(&r.journals).unwrap();
    let records = r.journals.clone();
    let changes = Rc::new(RefCell::new(0));
    let seen = changes.clone();
    fault::set(move |point| {
        if let Point::Change { after: false, .. } = point {
            let on_disk = RunJournal::load(&records, "run1").unwrap().unwrap();
            assert_eq!(on_disk.files[0].discarding, None);
            *seen.borrow_mut() += 1;
        }
        false
    });
    let other = Answers {
        same: false,
        ..GOOD
    };
    run_with(&r, &other, &mut j);
    fault::clear();
    assert_eq!(*changes.borrow(), 1);
    assert_eq!(read(&r, "lib/A/01 (2).m4a"), "new");
}

/// A song and its lyrics as a stop just after the song moved leaves them.
fn stopped_after_the_song(r: &Rig) -> RunJournal {
    let j = stopped_inside(r);
    rename(r, &format!("{RUN}/A/01.m4a"), "lib/A/01.m4a");
    j.save(&r.journals).unwrap();
    j
}

#[test]
fn a_library_that_cannot_be_looked_at_is_asked_again_later() {
    let r = rig();
    let mut j = stopped_after_the_song(&r);
    // A file where the album folder should be: looking in it fails.
    rename(&r, "lib/A", "lib/A.away");
    write(&r, "lib/A", "in the way");
    run(&r, &mut j);
    assert_eq!(j.state, RunState::Publishing, "not given up on");
    assert!(j
        .files
        .iter()
        .all(|f| matches!(f.result, FileResult::Retry { .. })));
    std::fs::remove_file(r.dir.path().join("lib/A")).unwrap();
    rename(&r, "lib/A.away", "lib/A");
    let out = run(&r, &mut j);
    assert!(out.left.is_empty(), "{:?}", out.left);
    assert_eq!(read(&r, "lib/A/01.lrc"), "words");
}

#[test]
fn side_files_left_because_of_their_song_are_looked_at_again_with_it() {
    let r = rig();
    let mut j = stopped_after_the_song(&r);
    // Gone from both places for now.
    rename(&r, "lib/A/01.m4a", "elsewhere.m4a");
    run(&r, &mut j);
    assert_eq!(j.state, RunState::PublishedWithLeft);
    rename(&r, "elsewhere.m4a", "lib/A/01.m4a");
    let out = run(&r, &mut j);
    assert!(out.left.is_empty(), "{:?}", out.left);
    assert_eq!(read(&r, "lib/A/01.lrc"), "words");
}

#[test]
fn lyrics_that_cannot_be_compared_are_tried_again() {
    let r = rig();
    let staged = fill(&r, &[("A/01.m4a", "one"), ("A/01.lrc", "words")]);
    write(&r, "lib/A/01.m4a", "one");
    write(&r, "lib/A/01.lrc", "words");
    let mut j = record(&r, &planned(&staged, &["A/01.m4a"], false), &staged);
    let lyrics = r.dir.path().join("lib/A/01.lrc");
    locate::UNREADABLE.with(|u| u.borrow_mut().push(lyrics));
    run(&r, &mut j);
    assert_eq!(j.state, RunState::Publishing);
    locate::UNREADABLE.with(|u| u.borrow_mut().clear());
    run(&r, &mut j);
    assert_eq!(j.state, RunState::Published);
}

#[test]
fn a_run_folder_on_another_drive_that_is_away_is_not_called_gone() {
    let r = rig();
    write(&r, "elsewhere/run1/A/01.m4a", "one");
    let staged = vec![StagedFile {
        rel: p("A/01.m4a"),
        kind: kind_of("A/01.m4a"),
        verdict: SavedVerdict::Passed,
    }];
    let mut j = record_in(&r, "elsewhere/run1", &planned(&staged, &[], false), &staged);
    run(&r, &mut j);
    j.state = RunState::Publishing;
    j.same_drive = false;
    let _ = std::fs::remove_dir_all(r.dir.path().join("elsewhere"));
    let lock = RunLock::try_take(&r.journals, "run1").unwrap().unwrap();
    assert_eq!(
        with_publisher(&r, &GOOD, |p| p.run(&mut j, &lock)).unwrap(),
        RunResult::Blocked(Blocked::DriveAway)
    );
}

#[test]
fn a_deleted_run_folder_is_settled_after_looking_for_each_file() {
    for staging in [RUN, "elsewhere/run1"] {
        let r = rig();
        for (name, text) in [("01", "one"), ("02", "two")] {
            write(&r, &format!("{staging}/A/{name}.m4a"), text);
        }
        let staged: Vec<StagedFile> = ["A/01.m4a", "A/02.m4a"]
            .iter()
            .map(|rel| StagedFile {
                rel: p(rel),
                kind: kind_of(rel),
                verdict: SavedVerdict::Passed,
            })
            .collect();
        let mut j = record_in(&r, staging, &planned(&staged, &[], false), &staged);
        j.state = RunState::Publishing;
        // The first moved but was not yet recorded; then the folder was
        // deleted.
        rename(&r, &format!("{staging}/A/01.m4a"), "lib/A/01.m4a");
        std::fs::remove_dir_all(r.dir.path().join(staging)).unwrap();
        let out = run(&r, &mut j);
        assert_eq!(out.renamed, vec![(p("A/01.m4a"), p("A/01.m4a"))]);
        assert_eq!(out.left.len(), 1);
        assert_eq!(j.state, RunState::PublishedWithLeft, "record kept");
    }
}

#[test]
fn cancel_is_honoured_until_a_file_has_really_moved() {
    for moved in [false, true] {
        let r = rig();
        let staged = fill(&r, &[("Blocked/01.m4a", "one"), ("Blocked/02.m4a", "two")]);
        let mut j = record(&r, &planned(&staged, &[], false), &staged);
        write(&r, "lib/Blocked", "in the way");
        run(&r, &mut j);
        std::fs::remove_file(r.dir.path().join("lib/Blocked")).unwrap();
        if moved {
            std::fs::create_dir(r.dir.path().join("lib/Blocked")).unwrap();
            rename(&r, &format!("{RUN}/Blocked/01.m4a"), "lib/Blocked/01.m4a");
        }
        let cancel = AtomicBool::new(true);
        let lock = RunLock::try_take(&r.journals, "run1").unwrap().unwrap();
        let before = j.clone();
        let result = with_publisher(&r, &GOOD, |p| {
            Publisher {
                cancel: Some(&cancel),
                ..*p
            }
            .run(&mut j, &lock)
        })
        .unwrap();
        if moved {
            // That one stays, no other is begun, and the next time it is
            // finished.
            assert_eq!(result, RunResult::Blocked(Blocked::Cancelled));
            assert!(!exists(&r, "lib/Blocked/02.m4a"));
            let saved = RunJournal::load(&r.journals, "run1").unwrap().unwrap();
            assert_eq!(saved, j);
            assert!(matches!(j.files[0].result, FileResult::Moved { .. }));
            drop(lock);
            run(&r, &mut j);
            assert_eq!(read(&r, "lib/Blocked/02.m4a"), "two");
            assert_eq!(j.state, RunState::Published);
        } else {
            assert_eq!(result, RunResult::Blocked(Blocked::Cancelled));
            assert_eq!(j, before);
            assert!(!exists(&r, "lib/Blocked"));
        }
    }
}

#[test]
fn system_and_marker_files_do_not_make_a_clean_run_look_unfinished() {
    use crate::utils::working_folders::write_markers;
    let r = rig();
    let mut staged = fill(&r, &[("A/01.m4a", "one"), ("A/.DS_Store", "finder")]);
    staged[1].kind = Kind::Other;
    let mut j = record(&r, &planned(&staged, &[], false), &staged);
    write_markers(&r.dir.path().join(RUN)).unwrap();
    write(&r, &format!("{RUN}/A/Thumbs.db"), "windows");
    write(&r, &format!("{RUN}/A/desktop.ini"), "windows");
    let out = run(&r, &mut j);
    assert!(out.left.is_empty(), "{:?}", out.left);
    assert_eq!(j.state, RunState::Published);
    assert!(!exists(&r, RUN));
    assert!(!exists(&r, "lib/A/.DS_Store"));
}

#[test]
fn a_marker_name_holding_something_else_is_kept_and_reported() {
    let r = rig();
    let staged = fill(&r, &[("A/01.m4a", "one")]);
    let mut j = record(&r, &planned(&staged, &[], false), &staged);
    write(&r, &format!("{RUN}/.plexignore"), "someone's own rules");
    let out = run(&r, &mut j);
    assert_eq!(out.left.len(), 1);
    assert_eq!(kept(&r, ".plexignore"), "someone's own rules");
}

#[test]
fn an_album_record_to_merge_is_not_forgotten_when_something_else_was_left() {
    let r = rig();
    let mut staged = fill(
        &r,
        &[("A/manifest.meedyadl", "new record"), ("A/01.m4a", "bad")],
    );
    staged[1].verdict = SavedVerdict::Failed;
    write(&r, "lib/A/manifest.meedyadl", "record");
    let mut j = record(&r, &planned(&staged, &[], false), &staged);
    run(&r, &mut j);
    assert_eq!(j.state, RunState::PublishedWithLeft);
    assert_eq!(j.recovery("m"), Recovery::ApplyUpdates);
}

fn mark(list: &'static std::thread::LocalKey<RefCell<Vec<PathBuf>>>, r: &Rig, rel: &str) {
    let path = r.dir.path().join(rel);
    list.with(|l| l.borrow_mut().push(path));
}

#[test]
fn cloud_only_lyrics_at_the_name_are_kept_and_the_run_settles() {
    let r = rig();
    let staged = fill(&r, &[("A/01.m4a", "one"), ("A/01.lrc", "words")]);
    write(&r, "lib/A/01.m4a", "one");
    write(&r, "lib/A/01.lrc", "cloud");
    let mut j = record(&r, &planned(&staged, &["A/01.m4a"], false), &staged);
    mark(&locate::CLOUD_ONLY, &r, "lib/A/01.lrc");
    run(&r, &mut j);
    assert_eq!(j.state, RunState::PublishedWithLeft, "not retried for ever");
    assert_eq!(kept(&r, "A/01.lrc"), "words");
}

#[test]
fn a_name_that_cannot_be_looked_at_does_not_hide_our_moved_file() {
    for list in [&locate::CLOUD_ONLY, &locate::UNREADABLE] {
        let r = rig();
        write(&r, "lib/A/01.m4a", "old");
        let mut j = stopped_inside(&r);
        rename(&r, &format!("{RUN}/A/01.m4a"), "lib/A/01 (2).m4a");
        mark(list, &r, "lib/A/01.m4a");
        let out = run(&r, &mut j);
        list.with(|l| l.borrow_mut().clear());
        assert!(out.left.is_empty(), "{:?}", out.left);
        assert_eq!(read(&r, "lib/A/01 (2).lrc"), "words");
    }
}

#[test]
fn a_song_still_here_goes_in_beside_a_cloud_only_file() {
    let r = rig();
    write(&r, "lib/A/01.m4a", "old");
    // As after a failure that passed: started, and still here.
    let mut j = stopped_inside(&r);
    mark(&locate::CLOUD_ONLY, &r, "lib/A/01.m4a");
    let out = run(&r, &mut j);
    assert!(out.left.is_empty(), "{:?}", out.left);
    assert_eq!(read(&r, "lib/A/01 (2).m4a"), "one");
}

#[test]
fn a_song_gone_with_only_a_cloud_file_at_its_name_is_left() {
    let r = rig();
    let mut j = stopped_inside(&r);
    std::fs::remove_file(r.dir.path().join(RUN).join("A/01.m4a")).unwrap();
    write(&r, "lib/A/01.m4a", "old");
    mark(&locate::CLOUD_ONLY, &r, "lib/A/01.m4a");
    let out = run(&r, &mut j);
    assert_eq!(j.state, RunState::PublishedWithLeft);
    assert!(
        out.left.iter().any(|l| l.contains("cloud")),
        "{:?}",
        out.left
    );
}

#[test]
fn a_cloud_only_cover_is_kept_and_the_run_settles() {
    let r = rig();
    let staged = fill(&r, &[("A/cover.jpg", "big cover")]);
    write(&r, "lib/A/cover.jpg", "small cover");
    let mut j = record(&r, &planned(&staged, &["A/cover.jpg"], false), &staged);
    mark(&locate::CLOUD_ONLY, &r, "lib/A/cover.jpg");
    run(&r, &mut j);
    assert_eq!(j.state, RunState::PublishedWithLeft);
    assert_eq!(read(&r, "lib/A/cover.jpg"), "small cover");
}

#[test]
fn a_matching_file_alone_does_not_vouch_for_a_drive() {
    // A mirror copy of the library holds the same cover from before; the run
    // folder is not there. Nothing may be settled.
    let r = rig();
    let staged = fill(&r, &[("A/01.m4a", "one")]);
    let mut j = record(&r, &planned(&staged, &[], false), &staged);
    j.state = RunState::Publishing;
    j.library_identity.0 = j.library_identity.0.wrapping_add(1);
    j.library_identity.1 = j.library_identity.1.wrapping_add(1);
    std::fs::remove_dir_all(r.dir.path().join(RUN)).unwrap();
    write(&r, "lib/A/01.m4a", "one");
    let lock = RunLock::try_take(&r.journals, "run1").unwrap().unwrap();
    let result = with_publisher(&r, &GOOD, |p| p.run(&mut j, &lock)).unwrap();
    assert_eq!(result, RunResult::Blocked(Blocked::DriveAway));
}

#[test]
fn a_staged_file_that_cannot_be_read_for_a_moment_is_tried_again() {
    let r = rig();
    let staged = fill(&r, &[("A/01.m4a", "one"), ("A/01.lrc", "words")]);
    let mut j = record(&r, &planned(&staged, &[], false), &staged);
    // Marked as unreadable rather than blocked on disk: Windows reports a
    // path through a file as "not there", which is a different thing.
    mark(&locate::UNREADABLE, &r, &format!("{RUN}/A/01.m4a"));
    run(&r, &mut j);
    assert_eq!(j.state, RunState::Publishing);
    locate::UNREADABLE.with(|u| u.borrow_mut().clear());
    let out = run(&r, &mut j);
    assert!(out.left.is_empty(), "{:?}", out.left);
    assert_eq!(read(&r, "lib/A/01.lrc"), "words");
}

#[test]
fn a_stop_anywhere_while_keeping_a_failed_song_is_carried_on_to_the_same_end() {
    use crate::services::download_queue::staging::failed_keep;
    for stop in 0.. {
        let r = rig();
        let mut staged = fill(&r, &[("A/01.m4a", "broken"), ("A/01.lrc", "words")]);
        staged[0].verdict = SavedVerdict::Failed;
        let mut journal = record(&r, &planned(&staged, &[], false), &staged);
        let data = r.dir.path().join("data");
        let carry = |journal: &mut RunJournal| {
            let lock = RunLock::try_take(&r.journals, "run1").unwrap().unwrap();
            with_publisher(&r, &GOOD, |p| {
                Publisher {
                    keep_failed: Some(&data),
                    ..*p
                }
                .run(journal, &lock)
            })
        };
        let seen = Rc::new(RefCell::new(0));
        let count = seen.clone();
        fault::set(move |_| {
            let n = *count.borrow();
            *count.borrow_mut() += 1;
            n == stop
        });
        let first = carry(&mut journal);
        fault::clear();
        if first.is_err() {
            // As after a restart: from the saved record, if one was saved.
            if let Some(saved) = RunJournal::load(&r.journals, "run1").unwrap() {
                journal = saved;
            }
            carry(&mut journal).unwrap();
        }
        let songs = failed_keep::list(&data).unwrap();
        assert_eq!(songs.len(), 1, "point {stop}");
        assert_eq!(songs[0].files.len(), 2, "point {stop}");
        let held = |rel: &str| std::fs::read_to_string(songs[0].folder.join(rel)).unwrap();
        assert_eq!(held("A/01.m4a"), "broken", "point {stop}");
        assert_eq!(held("A/01.lrc"), "words", "point {stop}");
        assert!(
            journal
                .files
                .iter()
                .all(|f| matches!(f.result, FileResult::KeptAside { .. })),
            "point {stop}: {:?}",
            journal.files
        );
        assert!(!exists(&r, "lib/A/01.m4a"), "point {stop}");
        if first.is_ok() {
            break;
        }
    }
}

/// A drive that hung during a song and answers again later: by then the run
/// was given up on, and another download may be going on.
#[test]
fn a_stop_during_the_move_begins_no_other_song() {
    for in_the_first in [true, false] {
        let r = rig();
        let staged = fill(&r, &[("A/01.m4a", "one"), ("A/02.m4a", "two")]);
        let mut j = record(&r, &planned(&staged, &[], false), &staged);
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        fault::set(move |point| {
            // While the first song is made ready, or once it has gone in.
            let now = match point {
                Point::Save { after: true, .. } => in_the_first,
                Point::Tidy { .. } => true,
                _ => false,
            };
            if now {
                stop.store(true, Ordering::Relaxed);
            }
            false
        });
        let lock = RunLock::try_take(&r.journals, "run1").unwrap().unwrap();
        let result = with_publisher(&r, &GOOD, |p| {
            Publisher {
                cancel: Some(&cancel),
                ..*p
            }
            .run(&mut j, &lock)
        });
        fault::clear();
        assert_eq!(result.unwrap(), RunResult::Blocked(Blocked::Cancelled));
        assert_eq!(exists(&r, "lib/A/01.m4a"), !in_the_first);
        assert!(!exists(&r, "lib/A/02.m4a"));
        drop(lock);
        // The next start finishes it, each song once.
        let mut j = RunJournal::load(&r.journals, "run1").unwrap().unwrap();
        run(&r, &mut j);
        assert_eq!(j.state, RunState::Published);
        assert_eq!(read(&r, "lib/A/01.m4a"), "one");
        assert_eq!(read(&r, "lib/A/02.m4a"), "two");
        assert!(!exists(&r, "lib/A/01 (2).m4a"));
    }
}

/// Nor is anything else of the plan done: here a song the library has.
#[test]
fn a_stop_during_the_move_discards_nothing_more() {
    let r = rig();
    let staged = fill(&r, &[("A/01.m4a", "one"), ("A/02.m4a", "two")]);
    write(&r, "lib/A/02.m4a", "two");
    let mut j = record(&r, &planned(&staged, &["A/02.m4a"], false), &staged);
    let cancel = std::sync::Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    fault::set(move |point| {
        if matches!(point, Point::Tidy { .. }) {
            stop.store(true, Ordering::Relaxed);
        }
        false
    });
    let lock = RunLock::try_take(&r.journals, "run1").unwrap().unwrap();
    let result = with_publisher(&r, &GOOD, |p| {
        Publisher {
            cancel: Some(&cancel),
            ..*p
        }
        .run(&mut j, &lock)
    });
    fault::clear();
    assert_eq!(result.unwrap(), RunResult::Blocked(Blocked::Cancelled));
    let waiting = j.files.iter().filter(|f| f.result == FileResult::Waiting);
    assert_eq!(waiting.count(), 1);
}
