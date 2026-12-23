// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! Moving an engine out of the shared Python, against the same fake Python as
//! the install tests.

use super::*;
use crate::services::engine_env::install::tests::{environments, pip_calls, setup, the_env};
use crate::services::engine_env::{python_for_dir, python_replaced, write_record, Base, Record};

const MACOS: &str = "macos";

#[tokio::test]
async fn an_engine_in_the_shared_python_gets_its_own_environment_first() {
    let (dir, mut fake) = setup();
    fake.managed_version = Some("1.9.8");
    fake.installed_version = "1.9.8";
    let moved = move_out(
        &fake,
        the_env(&fake),
        dir.path(),
        MACOS,
        "votify",
        "votify",
        // A tested version no list is kept for.
        Some("1.9.7"),
    )
    .await
    .unwrap();
    // No list exists, so it is the same version, honestly "not checked".
    assert_eq!(moved, Some(("1.9.8".to_string(), false)));
    assert!(python_for_dir(dir.path(), "votify").is_ok());
    assert_eq!(read_record(dir.path(), "votify").unwrap().version, "1.9.8");
    // Moving out only builds; taking it out of the shared Python is a
    // separate step the caller takes afterwards.
    assert!(pip_calls(&fake, "uninstall").is_empty());
}

#[tokio::test]
async fn a_listed_tested_version_is_taken_over_an_unlisted_shared_one() {
    let (dir, mut fake) = setup();
    fake.managed_version = Some("1.9.8");
    // What the new environment reports: the version from the committed list.
    fake.installed_version = "1.9.9";
    let moved = move_out(
        &fake,
        the_env(&fake),
        dir.path(),
        MACOS,
        "votify",
        "votify",
        Some("1.9.9"),
    )
    .await
    .unwrap();
    assert_eq!(moved, Some(("1.9.9".to_string(), true)));
    assert!(read_record(dir.path(), "votify").unwrap().checked);
}

#[tokio::test]
async fn nothing_to_move_means_nothing_is_done() {
    let (dir, fake) = setup();
    let moved = move_out(
        &fake,
        the_env(&fake),
        dir.path(),
        MACOS,
        "votify",
        "votify",
        None,
    )
    .await
    .unwrap();
    assert_eq!(moved, None);
    assert!(pip_calls(&fake, "install").is_empty());
    assert!(!dir.path().join("engines").exists());
}

#[tokio::test]
async fn an_engine_that_already_has_an_environment_is_left_alone() {
    let (dir, mut fake) = setup();
    fake.managed_version = Some("1.9.8");
    fake.installed_version = "1.9.8";
    move_out(
        &fake,
        the_env(&fake),
        dir.path(),
        MACOS,
        "votify",
        "votify",
        None,
    )
    .await
    .unwrap();
    let before = read_record(dir.path(), "votify").unwrap();
    let again = move_out(
        &fake,
        the_env(&fake),
        dir.path(),
        MACOS,
        "votify",
        "votify",
        None,
    )
    .await
    .unwrap();
    assert_eq!(again, None);
    assert_eq!(read_record(dir.path(), "votify").unwrap(), before);
}

#[tokio::test]
async fn a_failed_build_leaves_nothing_behind_and_the_shared_copy_in_place() {
    let (dir, mut fake) = setup();
    fake.managed_version = Some("1.9.8");
    fake.installed_version = "1.9.8";
    fake.fail_venv = true;
    let error = move_out(
        &fake,
        the_env(&fake),
        dir.path(),
        MACOS,
        "votify",
        "votify",
        None,
    )
    .await
    .unwrap_err();
    assert!(error.contains("unchanged"), "{error}");
    assert!(read_record(dir.path(), "votify").is_none());
    assert_eq!(environments(dir.path()), Vec::<String>::new());
    assert!(pip_calls(&fake, "uninstall").is_empty());
}

#[tokio::test]
async fn the_shared_copy_is_removed_by_name_only() {
    let (_dir, fake) = setup();
    uninstall_from_shared(&fake, "votify").await.unwrap();
    assert_eq!(
        pip_calls(&fake, "uninstall"),
        [vec!["uninstall", "-y", "votify"]]
    );
}

fn a_record(env: &str, rebuild: bool) -> Record {
    Record {
        version: "1.9.8".into(),
        checked: false,
        lock_sha256: None,
        env: env.into(),
        base: Base {
            python_version: "3.12.8".into(),
            base_executable: "/managed/python3".into(),
        },
        at: "2026-12-21T00:00:00Z".into(),
        rebuild,
    }
}

async fn built(dir: &Path, fake: &mut crate::services::engine_env::install::tests::Fake) {
    fake.managed_version = Some("1.9.8");
    fake.installed_version = "1.9.8";
    move_out(fake, the_env(fake), dir, MACOS, "votify", "votify", None)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_healthy_environment_is_not_rebuilt() {
    let (dir, mut fake) = setup();
    built(dir.path(), &mut fake).await;
    let before = read_record(dir.path(), "votify").unwrap();
    let again = repair(&fake, the_env(&fake), dir.path(), MACOS, "votify", "votify")
        .await
        .unwrap();
    assert_eq!(again, None);
    assert_eq!(read_record(dir.path(), "votify").unwrap(), before);
}

#[tokio::test]
async fn an_environment_marked_after_the_python_changed_is_rebuilt_at_its_version() {
    let (dir, mut fake) = setup();
    built(dir.path(), &mut fake).await;
    let old = read_record(dir.path(), "votify").unwrap();
    python_replaced(dir.path());
    assert!(read_record(dir.path(), "votify").unwrap().rebuild);
    // Marking deletes nothing.
    assert!(python_for_dir(dir.path(), "votify").is_ok());

    fake.installed_version = "1.9.8";
    let version = repair(&fake, the_env(&fake), dir.path(), MACOS, "votify", "votify")
        .await
        .unwrap();
    assert_eq!(version.as_deref(), Some("1.9.8"));
    let now = read_record(dir.path(), "votify").unwrap();
    assert!(!now.rebuild);
    assert_ne!(now.env, old.env);
    assert_eq!(environments(dir.path()).len(), 2); // record + one environment
}

#[tokio::test]
async fn an_environment_that_will_not_start_is_rebuilt() {
    let (dir, mut fake) = setup();
    built(dir.path(), &mut fake).await;
    // Its Python is gone.
    let python = python_for_dir(dir.path(), "votify").unwrap();
    std::fs::remove_file(python).unwrap();
    let version = repair(&fake, the_env(&fake), dir.path(), MACOS, "votify", "votify")
        .await
        .unwrap();
    assert!(version.is_some());
    assert!(python_for_dir(dir.path(), "votify").is_ok());
}

#[tokio::test]
async fn leftovers_of_a_stopped_install_are_cleaned_up_at_start() {
    let (dir, mut fake) = setup();
    built(dir.path(), &mut fake).await;
    let engine = crate::services::engine_env::engine_dir(dir.path(), "votify");
    std::fs::create_dir_all(engine.join("env-999/bin")).unwrap();
    std::fs::create_dir_all(engine.join("stage-999")).unwrap();
    repair(&fake, the_env(&fake), dir.path(), MACOS, "votify", "votify")
        .await
        .unwrap();
    assert_eq!(environments(dir.path()).len(), 2);
    // And with no record at all, leftovers still go.
    let (dir2, fake2) = setup();
    let e2 = crate::services::engine_env::engine_dir(dir2.path(), "votify");
    std::fs::create_dir_all(e2.join("env-1")).unwrap();
    repair(
        &fake2,
        the_env(&fake2),
        dir2.path(),
        MACOS,
        "votify",
        "votify",
    )
    .await
    .unwrap();
    assert_eq!(environments(dir2.path()), Vec::<String>::new());
    let _ = write_record; // keep the import used in both configurations
    let _ = a_record("env-1", false);
}

#[tokio::test]
async fn waiting_returns_at_once_when_nothing_is_moving_and_after_a_finish_otherwise() {
    // Nothing moving: no wait.
    tokio::time::timeout(Duration::from_secs(1), wait_until_settled())
        .await
        .expect("returns at once");
    MOVING.store(true, Ordering::SeqCst);
    let waiter = tokio::spawn(wait_until_settled());
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!waiter.is_finished(), "it waits while the move runs");
    MOVING.store(false, Ordering::SeqCst);
    SETTLED.notify_waiters();
    tokio::time::timeout(Duration::from_secs(1), waiter)
        .await
        .expect("wakes after the move")
        .unwrap();

    // #1626 item 7: a panic in the move must not leave the flag set.
    MOVING.store(true, Ordering::SeqCst);
    let crashed = tokio::spawn(async {
        let _settled = MovingGuard;
        panic!("the move crashed");
    });
    assert!(crashed.await.is_err());
    assert!(!MOVING.load(Ordering::SeqCst), "the flag is cleared");
}
