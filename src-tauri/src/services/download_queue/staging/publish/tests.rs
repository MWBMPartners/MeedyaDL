// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

use super::*;
use crate::services::download_queue::staging::plan::{BesideWhy, DiscardWhy};
use crate::services::held_files::RECORDS_FILE;
use meedya_core::metadata::publish as pubs;

struct Rig {
    dir: tempfile::TempDir,
    store: WriteStore,
    hold: HoldWhere,
    journals: PathBuf,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    for d in ["stage/run1/A", "lib/A", "journals"] {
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
    let _ = pubs::recover_all(
        &meedya_core::metadata::SaveSettings::default(),
        &store,
        &settings,
    );
    let journals = dir.path().join("journals");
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

fn journal(r: &Rig, plan: &PublishPlan, done: Option<usize>) -> RunJournal {
    RunJournal {
        finals: Vec::new(),
        run_id: "run1".into(),
        machine_id: "m".into(),
        staging_dir: r.dir.path().join("stage/run1"),
        library_root: r.dir.path().join("lib"),
        state: match done {
            None => RunState::ReadyToPublish { plan: plan.clone() },
            Some(d) => RunState::Publishing {
                plan: plan.clone(),
                done: d,
            },
        },
    }
}

fn write(r: &Rig, rel: &str, text: &str) {
    let path = r.dir.path().join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read(r: &Rig, rel: &str) -> String {
    std::fs::read_to_string(r.dir.path().join(rel)).unwrap_or_default()
}

/// Staged: A/01.m4a (new), A/02.m4a (name taken), A/cover.jpg (replaces), A/dup.m4a (duplicate).
fn plan() -> PublishPlan {
    PublishPlan {
        steps: vec![
            Step::Publish {
                from: p("A/01.m4a"),
                to: p("A/01.m4a"),
            },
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
        ],
        rename_map: vec![],
        ask: None,
    }
}

fn fill(r: &Rig) {
    write(r, "stage/run1/A/01.m4a", "one");
    write(r, "stage/run1/A/02.m4a", "two-new");
    write(r, "stage/run1/A/cover.jpg", "big cover");
    write(r, "stage/run1/A/dup.m4a", "same");
    write(r, "lib/A/02.m4a", "two-old");
    write(r, "lib/A/cover.jpg", "small cover");
    write(r, "lib/A/dup.m4a", "same");
}

fn check_end(r: &Rig) {
    assert_eq!(read(r, "lib/A/01.m4a"), "one");
    assert_eq!(
        read(r, "lib/A/02.m4a"),
        "two-old",
        "the old copy is untouched"
    );
    assert_eq!(read(r, "lib/A/02 (2).m4a"), "two-new");
    assert_eq!(read(r, "lib/A/cover.jpg"), "big cover");
    assert_eq!(read(r, "lib/A/dup.m4a"), "same");
    assert!(!r.dir.path().join("stage/run1").exists(), "run folder gone");
    let kept: Vec<_> = std::fs::read_dir(r.dir.path().join("lib/.MeedyaDL_held.nosync"))
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains("cover"))
        .collect();
    assert_eq!(kept.len(), 1, "the old cover is kept hidden");
}

fn publisher<'a>(r: &'a Rig, passed: &'a HashMap<PathBuf, bool>) -> Publisher<'a> {
    Publisher {
        store: &r.store,
        hold: &r.hold,
        passed,
        journal_dir: &r.journals,
    }
}

#[test]
fn a_whole_run_moves_everything_and_keeps_the_old_cover() {
    let r = rig();
    fill(&r);
    let passed = HashMap::from([(p("A/cover.jpg"), true)]);
    let pl = plan();
    let mut j = journal(&r, &pl, None);
    let out = publisher(&r, &passed).run(&mut j, &pl).unwrap();
    check_end(&r);
    assert_eq!(j.state, RunState::Published);
    assert!(out.left.is_empty());
    assert!(out.renamed.contains(&(p("A/02.m4a"), p("A/02 (2).m4a"))));
}

#[test]
fn a_stop_after_any_step_is_carried_on_to_the_same_end() {
    let n = plan().steps.len();
    for stopped_after in 0..=n {
        let r = rig();
        fill(&r);
        let passed = HashMap::from([(p("A/cover.jpg"), true)]);
        let pl = plan();
        // Do the first `stopped_after` steps as a plan of their own, then
        // "restart" from a record that says that many are done.
        let mut first = pl.clone();
        first.steps.truncate(stopped_after);
        let mut j = journal(&r, &first, None);
        let mut head = RunJournal { ..j.clone() };
        head.state = RunState::ReadyToPublish {
            plan: first.clone(),
        };
        // Run only the prefix without the final clean-up by using the steps directly.
        let pubr = publisher(&r, &passed);
        let place = r.hold.as_core();
        let hp = move |_: &Path| Some(place.clone());
        let mut out = Outcome::default();
        for s in &first.steps {
            pubr.one_step(&j, s, &hp, &mut out).unwrap();
        }
        j.state = RunState::Publishing {
            plan: pl.clone(),
            done: stopped_after,
        };
        let out = pubr.run(&mut j, &pl).unwrap();
        check_end(&r);
        assert!(out.left.is_empty(), "stopped after {stopped_after}");
    }
}

#[test]
fn running_it_twice_changes_nothing_the_second_time() {
    let r = rig();
    fill(&r);
    let passed = HashMap::from([(p("A/cover.jpg"), true)]);
    let pl = plan();
    let mut j = journal(&r, &pl, None);
    publisher(&r, &passed).run(&mut j, &pl).unwrap();
    j.state = RunState::Publishing {
        plan: pl.clone(),
        done: 0,
    };
    publisher(&r, &passed).run(&mut j, &pl).unwrap();
    assert_eq!(read(&r, "lib/A/cover.jpg"), "big cover");
    assert_eq!(read(&r, "lib/A/02 (2).m4a"), "two-new");
}

#[test]
fn an_unchecked_replacement_is_left_and_the_library_file_stays() {
    let r = rig();
    fill(&r);
    let passed = HashMap::new();
    let pl = plan();
    let mut j = journal(&r, &pl, None);
    let out = publisher(&r, &passed).run(&mut j, &pl).unwrap();
    assert_eq!(read(&r, "lib/A/cover.jpg"), "small cover");
    assert_eq!(read(&r, "stage/run1/A/cover.jpg"), "big cover");
    assert_eq!(out.left.len(), 1);
}

#[test]
fn a_duplicate_is_kept_if_its_library_twin_has_gone() {
    let r = rig();
    fill(&r);
    std::fs::remove_file(r.dir.path().join("lib/A/dup.m4a")).unwrap();
    let passed = HashMap::from([(p("A/cover.jpg"), true)]);
    let pl = plan();
    let mut j = journal(&r, &pl, None);
    let out = publisher(&r, &passed).run(&mut j, &pl).unwrap();
    assert_eq!(read(&r, "stage/run1/A/dup.m4a"), "same");
    assert_eq!(out.left.len(), 1);
}

#[test]
fn a_true_duplicate_is_only_discarded_while_the_library_copy_still_matches() {
    let r = rig();
    write(&r, "stage/run1/A/dup.m4a", "same");
    write(&r, "lib/A/dup.m4a", "changed since");
    let plan = PublishPlan {
        steps: vec![Step::Discard {
            from: p("A/dup.m4a"),
            why: DiscardWhy::TrueDuplicate,
            existing: Some(p("A/dup.m4a")),
        }],
        rename_map: vec![],
        ask: None,
    };
    let passed = HashMap::new();
    let mut j = journal(&r, &plan, None);
    let out = publisher(&r, &passed).run(&mut j, &plan).unwrap();
    assert_eq!(out.left.len(), 1);
    assert_eq!(read(&r, "stage/run1/A/dup.m4a"), "same", "kept");
}

#[test]
fn a_resume_does_not_call_a_numbered_name_done_without_a_record() {
    let r = rig();
    // The staged file is gone and a file sits at the planned numbered name,
    // but nothing recorded that this run put it there.
    write(&r, "lib/A/02 (2).m4a", "someone else's");
    let plan = PublishPlan {
        steps: vec![Step::PublishBeside {
            from: p("A/02.m4a"),
            to: p("A/02 (2).m4a"),
            why: BesideWhy::NameTaken,
        }],
        rename_map: vec![],
        ask: None,
    };
    let passed = HashMap::new();
    let mut j = journal(&r, &plan, None);
    let out = publisher(&r, &passed).run(&mut j, &plan).unwrap();
    assert!(out.renamed.is_empty());
    assert_eq!(out.left.len(), 1);
}
