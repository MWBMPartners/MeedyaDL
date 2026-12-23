// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

use super::*;
use crate::services::download_queue::staging::plan::{
    plan_publish, Advisory, LibraryFile, PlanInput,
};
use crate::services::held_files::RECORDS_FILE;
use std::collections::{BTreeMap, HashMap};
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
        library_root,
        state: RunState::Processing,
        plan: None,
        files: Vec::new(),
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
fn a_stop_after_any_step_is_carried_on_to_the_same_end() {
    let steps = 4;
    for stopped_after in 0..=steps {
        let r = rig();
        let mut j = mixed(&r);
        let plan = j.plan.clone().unwrap();
        assert_eq!(plan.steps.len(), steps);
        j.state = RunState::Publishing;
        with_publisher(&r, &GOOD, |publisher| {
            let place = r.hold.as_core();
            let hp = move |_: &Path| Some(place.clone());
            for step in plan.steps.iter().take(stopped_after) {
                publisher.one_step(&mut j, step, &hp).unwrap();
            }
        });
        let out = run(&r, &mut j);
        check_mixed(&r);
        assert!(out.left.is_empty(), "stopped after {stopped_after}");
        assert_eq!(
            out.renamed.len(),
            6,
            "every rename is reported (#1626 item 9)"
        );
    }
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
fn an_unchecked_song_never_replaces_and_replacing_songs_is_refused() {
    let r = rig();
    let mut staged = fill(&r, &[("A/01.m4a", "new")]);
    write(&r, "lib/A/01.m4a", "old");
    let mut j = record(&r, &planned(&staged, &["A/01.m4a"], true), &staged);
    let lock = RunLock::try_take(&r.journals, "run1").unwrap().unwrap();
    assert!(with_publisher(&r, &GOOD, |p| p.run(&mut j, &lock)).is_err());
    assert_eq!(read(&r, "lib/A/01.m4a"), "old");
    assert!(j.nothing_moved());
    drop(lock);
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
    assert_eq!(j.state, RunState::PublishedWithLeft);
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
                assert_eq!(j.state, RunState::PublishedWithLeft);
            }
        }
    }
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
