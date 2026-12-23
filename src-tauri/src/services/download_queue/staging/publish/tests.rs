// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

use super::*;
use crate::services::download_queue::staging::plan::BesideWhy;
use crate::services::held_files::RECORDS_FILE;
use std::time::SystemTime;

struct Rig {
    dir: tempfile::TempDir,
    store: WriteStore,
    hold: HoldWhere,
    journals: PathBuf,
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

fn staged(r: &Rig, rel: &str, text: &str) {
    write(r, &format!("{RUN}/{rel}"), text);
}

fn read(r: &Rig, rel: &str) -> String {
    std::fs::read_to_string(r.dir.path().join(rel)).unwrap_or_default()
}

fn exists(r: &Rig, rel: &str) -> bool {
    r.dir.path().join(rel).exists()
}

fn record(r: &Rig, staging: &str, plan: &PublishPlan) -> RunJournal {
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
    // Every file passed, as a checked run's would.
    let verdicts = plan
        .steps
        .iter()
        .map(|s| (step_source(s).to_path_buf(), SavedVerdict::Passed))
        .collect();
    set_plan(&mut journal, plan.clone(), &verdicts).unwrap();
    journal
}

fn run(r: &Rig, journal: &mut RunJournal) -> RunResult {
    let save = SaveSettings::default();
    let publisher = Publisher {
        store: &r.store,
        hold: &r.hold,
        journal_dir: &r.journals,
        machine_id: "m",
        save: &save,
        cancel: None,
    };
    let lock = RunLock::try_take(&r.journals, "run1").unwrap().unwrap();
    publisher.run(journal, &lock).unwrap()
}

fn done(result: RunResult) -> Outcome {
    match result {
        RunResult::Done(out) => out,
        RunResult::Blocked(why) => panic!("blocked: {why:?}"),
    }
}

fn publish(from: &str, to: &str) -> Step {
    Step::Publish {
        from: p(from),
        to: p(to),
    }
}

fn plan_of(steps: Vec<Step>) -> PublishPlan {
    PublishPlan {
        steps,
        rename_map: vec![],
        ask: None,
    }
}

/// Staged: A/01.m4a (new), A/02.m4a (name taken), A/cover.jpg (replaces), A/dup.m4a (duplicate).
fn plan() -> PublishPlan {
    plan_of(vec![
        publish("A/01.m4a", "A/01.m4a"),
        Step::PublishBeside {
            from: p("A/02.m4a"),
            to: p("A/02 (2).m4a"),
            why: BesideWhy::NameTaken,
        },
        Step::ReplaceAndHold {
            from: p("A/cover.jpg"),
            to: p("A/cover.jpg"),
            hold: p("A/cover.jpg"),
        },
        Step::Discard {
            from: p("A/dup.m4a"),
            why: DiscardWhy::TrueDuplicate,
            existing: Some(p("A/dup.m4a")),
        },
    ])
}

fn fill(r: &Rig) {
    staged(r, "A/01.m4a", "one");
    staged(r, "A/02.m4a", "two-new");
    staged(r, "A/cover.jpg", "big cover");
    staged(r, "A/dup.m4a", "same");
    write(r, "lib/A/02.m4a", "two-old");
    write(r, "lib/A/cover.jpg", "small cover");
    write(r, "lib/A/dup.m4a", "same");
}

fn held_covers(r: &Rig) -> usize {
    std::fs::read_dir(r.dir.path().join("lib/.MeedyaDL_held.nosync")).map_or(0, |d| {
        d.filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains("cover"))
            .count()
    })
}

fn check_end(r: &Rig) {
    assert_eq!(read(r, "lib/A/01.m4a"), "one");
    assert_eq!(read(r, "lib/A/02.m4a"), "two-old", "old copy untouched");
    assert_eq!(read(r, "lib/A/02 (2).m4a"), "two-new");
    assert_eq!(read(r, "lib/A/cover.jpg"), "big cover");
    assert_eq!(read(r, "lib/A/dup.m4a"), "same");
    assert!(!exists(r, RUN), "run folder gone");
    assert_eq!(held_covers(r), 1, "the old cover is kept hidden once");
}

#[test]
fn a_whole_run_moves_everything_and_keeps_the_old_cover() {
    let r = rig();
    fill(&r);
    let mut j = record(&r, RUN, &plan());
    let out = done(run(&r, &mut j));
    check_end(&r);
    assert_eq!(j.state, RunState::Published);
    assert!(out.left.is_empty());
    assert!(out.renamed.contains(&(p("A/02.m4a"), p("A/02 (2).m4a"))));
}

#[test]
fn a_stop_after_any_file_is_carried_on_to_the_same_end() {
    for stopped_after in 0..=plan().steps.len() {
        let r = rig();
        fill(&r);
        let mut j = record(&r, RUN, &plan());
        let save = SaveSettings::default();
        let publisher = Publisher {
            store: &r.store,
            hold: &r.hold,
            journal_dir: &r.journals,
            machine_id: "m",
            save: &save,
            cancel: None,
        };
        let place = r.hold.as_core();
        let hp = move |_: &Path| Some(place.clone());
        j.state = RunState::Publishing;
        for (i, step) in plan().steps.iter().enumerate().take(stopped_after) {
            publisher.one_file(&mut j, i, step, &hp).unwrap();
        }
        let out = done(run(&r, &mut j));
        check_end(&r);
        assert!(out.left.is_empty(), "stopped after {stopped_after}");
        assert_eq!(
            out.renamed.len(),
            3,
            "every rename is reported (#1626 item 9)"
        );
    }
}

/// The disk as a stop inside a step leaves it: the file changed, the record
/// only saying that the step had started.
fn stopped_inside(r: &Rig, pl: &PublishPlan) -> RunJournal {
    let mut j = record(r, RUN, pl);
    j.state = RunState::Publishing;
    j.files[0].started = true;
    j
}

#[test]
fn a_stop_just_after_the_move_is_recognised() {
    let r = rig();
    staged(&r, "A/01.m4a", "one");
    let mut j = stopped_inside(&r, &plan_of(vec![publish("A/01.m4a", "A/01.m4a")]));
    // Moved under a numbered name before the record could be saved.
    std::fs::rename(
        r.dir.path().join(RUN).join("A/01.m4a"),
        r.dir.path().join("lib/A/01 (2).m4a"),
    )
    .unwrap();
    let out = done(run(&r, &mut j));
    assert_eq!(out.renamed, vec![(p("A/01.m4a"), p("A/01 (2).m4a"))]);
    assert!(!exists(&r, "lib/A/01.m4a"), "not moved in twice");
    assert_eq!(j.state, RunState::Published);
}

#[test]
fn a_stop_after_a_copy_but_before_the_source_went_does_not_copy_again() {
    let r = rig();
    staged(&r, "A/01.m4a", "one");
    let mut j = stopped_inside(&r, &plan_of(vec![publish("A/01.m4a", "A/01.m4a")]));
    write(&r, "lib/A/01.m4a", "one");
    let out = done(run(&r, &mut j));
    assert_eq!(out.renamed, vec![(p("A/01.m4a"), p("A/01.m4a"))]);
    assert!(!exists(&r, RUN), "the copied source is tidied away");
    assert!(!exists(&r, "lib/A/01 (2).m4a"));
}

#[test]
fn a_stop_after_a_replace_does_not_replace_again() {
    let r = rig();
    staged(&r, "A/cover.jpg", "big cover");
    write(&r, "lib/A/cover.jpg", "small cover");
    let pl = plan_of(vec![Step::ReplaceAndHold {
        from: p("A/cover.jpg"),
        to: p("A/cover.jpg"),
        hold: p("A/cover.jpg"),
    }]);
    let mut j = stopped_inside(&r, &pl);
    write(&r, "lib/A/cover.jpg", "big cover");
    let out = done(run(&r, &mut j));
    assert_eq!(out.renamed.len(), 1);
    assert_eq!(held_covers(&r), 0, "the new cover is not held as if old");
    assert!(!exists(&r, RUN));
}

#[test]
fn another_programs_file_of_the_same_length_is_not_taken_for_ours() {
    let r = rig();
    staged(&r, "A/01.m4a", "ours");
    let mut j = stopped_inside(&r, &plan_of(vec![publish("A/01.m4a", "A/01.m4a")]));
    std::fs::remove_file(r.dir.path().join(RUN).join("A/01.m4a")).unwrap();
    write(&r, "lib/A/01.m4a", "them");
    let out = done(run(&r, &mut j));
    assert!(out.renamed.is_empty());
    assert_eq!(out.left.len(), 1);
    assert_eq!(j.state, RunState::PublishedWithLeft);
    assert_eq!(read(&r, "lib/A/01.m4a"), "them");
}

#[test]
fn a_file_missing_before_anything_started_is_never_counted_as_moved() {
    let r = rig();
    staged(&r, "A/01.m4a", "one");
    let mut j = record(&r, RUN, &plan_of(vec![publish("A/01.m4a", "A/01.m4a")]));
    // The same content at the name, but this run never touched the file.
    std::fs::remove_file(r.dir.path().join(RUN).join("A/01.m4a")).unwrap();
    write(&r, "lib/A/01.m4a", "one");
    let out = done(run(&r, &mut j));
    assert!(out.renamed.is_empty());
    assert_eq!(out.left.len(), 1);
}

#[test]
fn nothing_is_done_while_the_library_is_away() {
    // The library folder gone, then an empty folder where the drive was.
    for empty_folder in [false, true] {
        for staging in [RUN, "elsewhere/run1"] {
            let r = rig();
            write(&r, &format!("{staging}/A/01.m4a"), "one");
            let mut j = record(&r, staging, &plan_of(vec![publish("A/01.m4a", "A/01.m4a")]));
            let lib = r.dir.path().join("lib");
            std::fs::rename(&lib, r.dir.path().join("unplugged")).unwrap();
            if empty_folder {
                std::fs::create_dir(&lib).unwrap();
            }
            let before = j.clone();
            assert_eq!(run(&r, &mut j), RunResult::Blocked(Blocked::DriveAway));
            assert_eq!(j, before, "nothing recorded as done");
            assert_eq!(lib.exists(), empty_folder, "the library is never made");
            if empty_folder {
                assert_eq!(std::fs::read_dir(&lib).unwrap().count(), 0);
            }
        }
    }
}

#[test]
fn running_it_twice_changes_nothing_the_second_time() {
    let r = rig();
    fill(&r);
    let mut j = record(&r, RUN, &plan());
    let first = done(run(&r, &mut j));
    j.state = RunState::Publishing;
    assert_eq!(done(run(&r, &mut j)), first);
    check_end(&r);
}

#[test]
fn one_file_that_cannot_move_does_not_stop_the_others() {
    let r = rig();
    staged(&r, "A/01.m4a", "one");
    staged(&r, "A/02.m4a", "two");
    write(&r, "lib/A/01.m4a", "taken");
    let pl = plan_of(vec![
        publish("A/01.m4a", "A/01.m4a"),
        publish("A/02.m4a", "A/02.m4a"),
    ]);
    let mut j = record(&r, RUN, &pl);
    let out = done(run(&r, &mut j));
    assert_eq!(out.left.len(), 1);
    assert_eq!(read(&r, "lib/A/01.m4a"), "taken");
    assert_eq!(read(&r, "lib/A/02.m4a"), "two");
    assert_eq!(j.state, RunState::PublishedWithLeft);
    assert_eq!(read(&r, &format!("{RUN}/A/01.m4a")), "one", "kept");
}

#[test]
fn a_file_changed_since_planning_is_not_replaced() {
    let r = rig();
    fill(&r);
    let mut j = record(&r, RUN, &plan());
    write(&r, "lib/A/cover.jpg", "edited since");
    let out = done(run(&r, &mut j));
    assert_eq!(read(&r, "lib/A/cover.jpg"), "edited since");
    assert_eq!(read(&r, &format!("{RUN}/A/cover.jpg")), "big cover");
    assert_eq!(out.left.len(), 1);
}

#[test]
fn an_unchecked_replacement_is_left_and_the_library_file_stays() {
    let r = rig();
    fill(&r);
    let mut j = record(&r, RUN, &plan());
    for f in &mut j.files {
        f.verdict = SavedVerdict::NotFullyChecked;
    }
    let out = done(run(&r, &mut j));
    assert_eq!(read(&r, "lib/A/cover.jpg"), "small cover");
    assert_eq!(read(&r, &format!("{RUN}/A/cover.jpg")), "big cover");
    assert_eq!(out.left.len(), 1);
}

#[test]
fn a_duplicate_is_kept_if_its_library_twin_has_gone_or_changed() {
    for twin in [None, Some("changed since")] {
        let r = rig();
        fill(&r);
        let mut j = record(&r, RUN, &plan());
        std::fs::remove_file(r.dir.path().join("lib/A/dup.m4a")).unwrap();
        if let Some(text) = twin {
            write(&r, "lib/A/dup.m4a", text);
        }
        let out = done(run(&r, &mut j));
        assert_eq!(read(&r, &format!("{RUN}/A/dup.m4a")), "same");
        assert_eq!(out.left.len(), 1);
        assert_eq!(j.state, RunState::PublishedWithLeft);
    }
}

#[test]
fn a_file_the_plan_does_not_name_keeps_the_folder() {
    let r = rig();
    staged(&r, "A/01.m4a", "one");
    staged(&r, "A/late.lrc", "written late");
    let mut j = record(&r, RUN, &plan_of(vec![publish("A/01.m4a", "A/01.m4a")]));
    done(run(&r, &mut j));
    assert_eq!(j.state, RunState::PublishedWithLeft);
    assert_eq!(read(&r, &format!("{RUN}/A/late.lrc")), "written late");
}

#[test]
fn another_computers_run_and_a_cancel_change_nothing() {
    let r = rig();
    staged(&r, "A/01.m4a", "one");
    let mut j = record(&r, RUN, &plan_of(vec![publish("A/01.m4a", "A/01.m4a")]));
    let save = SaveSettings::default();
    let cancel = AtomicBool::new(true);
    let lock = RunLock::try_take(&r.journals, "run1").unwrap().unwrap();
    for (machine, why) in [("m", Blocked::Cancelled), ("other", Blocked::NotOurs)] {
        let publisher = Publisher {
            store: &r.store,
            hold: &r.hold,
            journal_dir: &r.journals,
            machine_id: machine,
            save: &save,
            cancel: Some(&cancel),
        };
        assert_eq!(
            publisher.run(&mut j, &lock).unwrap(),
            RunResult::Blocked(why)
        );
    }
    assert!(!exists(&r, "lib/A/01.m4a"));
}

#[test]
fn a_plan_naming_something_outside_its_folders_is_refused() {
    let r = rig();
    let mut j = record(&r, RUN, &plan_of(vec![]));
    for bad in [publish("A/x", "../x"), publish("../x", "A/x")] {
        assert!(set_plan(&mut j, plan_of(vec![bad]), &HashMap::new()).is_err());
    }
}
