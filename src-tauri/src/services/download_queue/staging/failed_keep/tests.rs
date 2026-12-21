// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

use super::*;
use std::cell::RefCell;

const DAY: i64 = 86_400;

fn kept(dir: &Path, now: i64) -> PathBuf {
    let f = dir.join("work/bad.m4a");
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::fs::write(&f, "broken").unwrap();
    keep(
        &dir.join("data"),
        &dir.join("held"),
        &f,
        Path::new("A/01 Song.m4a"),
        now,
    )
    .unwrap()
}

fn trash(p: &Path) -> std::io::Result<()> {
    std::fs::remove_file(p)
}

#[test]
fn a_failed_song_is_moved_out_of_the_way_and_listed() {
    let d = tempfile::tempdir().unwrap();
    let held = kept(d.path(), 0);
    assert!(held.is_file());
    assert!(!d.path().join("work/bad.m4a").exists());
    assert_eq!(
        read_list(&d.path().join("data")).unwrap()[0].runs_left,
        RETRIES
    );
}

#[test]
fn a_name_taken_in_the_holding_folder_is_never_overwritten() {
    let d = tempfile::tempdir().unwrap();
    let a = kept(d.path(), 0);
    let b = kept(d.path(), 0);
    assert_ne!(a, b);
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "broken");
}

#[test]
fn a_song_that_still_fails_is_tried_three_starts_and_then_waits_for_its_time() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    kept(d.path(), 0);
    let looked = std::cell::Cell::new(0);
    for expected in [2, 1, 0, 0] {
        let r = at_start(
            &data,
            DAY,
            |_| {
                looked.set(looked.get() + 1);
                false
            },
            |_| Ok(()),
            trash,
        )
        .unwrap();
        assert!(r.published.is_empty() && r.trashed.is_empty());
        assert_eq!(read_list(&data).unwrap()[0].runs_left, expected);
    }
    assert!(!is_retried(&read_list(&data).unwrap()[0]));
    // The fourth start did not look again.
    assert_eq!(looked.get(), 3);
}

#[test]
fn a_move_on_one_drive_is_a_plain_rename() {
    let d = tempfile::tempdir().unwrap();
    let from = d.path().join("a.m4a");
    let to = d.path().join("b.m4a");
    std::fs::write(&from, "data").unwrap();
    // Across drives the copy is read back and compared before the original goes.
    move_file(&from, &to).unwrap();
    assert!(!from.exists() && to.is_file());
}

#[test]
fn the_list_is_written_before_the_move_and_put_back_if_the_move_fails() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let missing = d.path().join("nothing-here.m4a");
    let r = keep(
        &data,
        &d.path().join("held"),
        &missing,
        Path::new("A/x.m4a"),
        0,
    );
    assert!(r.is_err());
    assert!(read_list(&data).unwrap().is_empty());
}

#[test]
fn a_song_that_passes_later_is_handed_on_and_taken_off_the_list() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    kept(d.path(), 0);
    let seen = RefCell::new(Vec::new());
    let r = at_start(
        &data,
        DAY,
        |_| true,
        |s| {
            seen.borrow_mut().push(s.intended.clone());
            Ok(())
        },
        trash,
    )
    .unwrap();
    assert_eq!(r.published, vec![PathBuf::from("A/01 Song.m4a")]);
    assert!(read_list(&data).unwrap().is_empty());
}

#[test]
fn a_failed_hand_on_keeps_the_song_for_next_time() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    kept(d.path(), 0);
    let r = at_start(
        &data,
        DAY,
        |_| true,
        |_| Err("library offline".into()),
        trash,
    )
    .unwrap();
    assert!(r.published.is_empty());
    assert_eq!(read_list(&data).unwrap().len(), 1);
    assert!(r.lines[0].contains("library offline"));
}

#[test]
fn after_thirty_days_it_goes_to_the_trash_and_not_before() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let held = kept(d.path(), 0);
    at_start(&data, 29 * DAY, |_| false, |_| Ok(()), trash).unwrap();
    assert!(held.is_file());
    let r = at_start(&data, 30 * DAY, |_| false, |_| Ok(()), trash).unwrap();
    assert_eq!(r.trashed, vec![held.clone()]);
    assert!(!held.exists());
    assert!(read_list(&data).unwrap().is_empty());
}

#[test]
fn a_song_that_has_gone_is_dropped_with_a_line() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let held = kept(d.path(), 0);
    std::fs::remove_file(&held).unwrap();
    let r = at_start(&data, DAY, |_| true, |_| Ok(()), trash).unwrap();
    assert_eq!(r.lines.len(), 1);
    assert!(read_list(&data).unwrap().is_empty());
}
