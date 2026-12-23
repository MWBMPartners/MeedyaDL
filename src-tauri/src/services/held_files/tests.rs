// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

use super::*;
use meedya_core::metadata::publish::{self as pubs, WriteJournal, WriteRecord};

fn setup() -> (tempfile::TempDir, WriteStore, HoldWhere) {
    let dir = tempfile::tempdir().unwrap();
    let store = WriteStore::new(dir.path().join("data").join(RECORDS_FILE));
    let place = HoldWhere {
        folder: dir.path().join("lib").join(".MeedyaDL_held.nosync"),
        inside_synced_library: false,
        note: String::new(),
    };
    std::fs::create_dir_all(dir.path().join("lib").join("A")).unwrap();
    (dir, store, place)
}

#[test]
fn the_old_file_is_kept_and_the_new_one_takes_its_name() {
    let (dir, store, place) = setup();
    let target = dir.path().join("lib/A/Cover.jpg");
    std::fs::write(&target, b"old picture").unwrap();
    let keeping = Keeping {
        store: &store,
        place: &place,
    };
    let held = replace_keeping_old(&keeping, &target, b"new bigger picture")
        .unwrap()
        .expect("the old copy was held");
    assert_eq!(std::fs::read(&target).unwrap(), b"new bigger picture");
    assert_eq!(std::fs::read(&held.hold_name).unwrap(), b"old picture");
    assert!(held.hold_name.starts_with(&place.folder));
    // The hidden folder carries the markers a media server obeys.
    assert!(place.folder.join(".plexignore").exists());
    // The record says what was kept.
    let records = store.records().unwrap();
    assert!(records.iter().any(|r| matches!(r, WriteRecord::Held(_))));
    // No temporary copy is left beside the picture.
    let names: Vec<_> = std::fs::read_dir(dir.path().join("lib/A"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
}

#[test]
fn nothing_changes_when_the_old_copy_cannot_be_kept() {
    let (dir, store, mut place) = setup();
    // A file where the hidden folder should be: it cannot be made.
    std::fs::write(dir.path().join("blocker"), b"x").unwrap();
    place.folder = dir.path().join("blocker").join("held");
    let target = dir.path().join("lib/A/Cover.jpg");
    std::fs::write(&target, b"old picture").unwrap();
    let keeping = Keeping {
        store: &store,
        place: &place,
    };
    assert!(replace_keeping_old(&keeping, &target, b"new").is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"old picture");
    assert!(std::fs::read_dir(dir.path().join("lib/A")).unwrap().count() == 1);
}

#[test]
fn the_store_round_trips_and_refuses_to_overwrite_a_file_it_cannot_read() {
    let (dir, store, _) = setup();
    assert!(store.records().unwrap().is_empty());
    let path = dir.path().join("data").join(RECORDS_FILE);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"{ not json").unwrap();
    assert!(store.records().is_err());
    // A failed read must not let a later save wipe the file.
    let rec = WriteRecord::Unknown {
        id: "x".into(),
        raw: serde_json::json!({"id": "x"}),
    };
    assert!(store.save(&rec).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"{ not json");
}

#[test]
fn the_folder_is_inside_the_library_unless_it_is_synced() {
    let lib = Path::new("/Users/p/Music/Apple Music");
    let data = Path::new("/Users/p/Library/Application Support/x");
    let place = HoldWhere::choose(lib, data, |_, _| true);
    assert_eq!(place.folder, lib.join(".MeedyaDL_held.nosync"));
    assert!(!place.inside_synced_library);
    let synced = Path::new("/Users/p/Library/Mobile Documents/com~apple~CloudDocs/Music");
    let place = HoldWhere::choose(synced, data, |_, _| true);
    assert_eq!(place.folder, data.join("held"));
    let place = HoldWhere::choose(synced, data, |_, _| false);
    assert!(place.inside_synced_library);
}

#[test]
fn without_a_running_app_the_old_way_writes() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("a.ttml");
    let wrote = write_or_replace(&target, b"hi", |p, b| {
        std::fs::write(p, b).map_err(|e| e.to_string())
    });
    assert!(wrote.is_ok());
    assert_eq!(std::fs::read(&target).unwrap(), b"hi");
}

fn keep_one(
    dir: &tempfile::TempDir,
    store: &WriteStore,
    place: &HoldWhere,
    name: &str,
) -> pubs::HeldFile {
    let target = dir.path().join("lib/A").join(name);
    std::fs::write(&target, b"old").unwrap();
    let keeping = Keeping { store, place };
    replace_keeping_old(&keeping, &target, b"new")
        .unwrap()
        .unwrap()
}

#[test]
fn the_list_shows_what_was_kept_with_the_day_it_goes() {
    let (dir, store, place) = setup();
    let held = keep_one(&dir, &store, &place, "01 Song.ttml");
    let list = list_in(&store, 30).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "01 Song.ttml");
    assert_eq!(list[0].kept_at, held.completed_at);
    assert_eq!(list[0].goes_to_trash_at, held.completed_at + 30 * 86_400);
    assert_eq!(
        list_in(&store, 0).unwrap()[0].goes_to_trash_at,
        held.completed_at
    );
}

fn trash_into(bin: PathBuf) -> impl Fn(&Path) -> io::Result<()> {
    move |p: &Path| std::fs::rename(p, bin.join(p.file_name().unwrap()))
}

#[test]
fn a_kept_file_goes_to_the_trash_only_after_its_days_and_only_if_the_new_file_is_unchanged() {
    let (dir, store, place) = setup();
    let held = keep_one(&dir, &store, &place, "Cover.jpg");
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let move_to = trash_into(bin.clone());
    let kind = |_: &Path| pubs::TrashKind::Available;
    let mut settings = pubs::ExpirySettings::default();
    settings.trash_kind = Some(&kind);
    settings.move_to_trash = Some(&move_to);
    // Not yet: within the days.
    let early = expire_in(&store, held.completed_at + 29 * 86_400, 30, &settings).unwrap();
    assert_eq!(early.not_due, 1);
    assert!(held.hold_name.exists());
    // Due.
    let due = expire_in(&store, held.completed_at + 30 * 86_400, 30, &settings).unwrap();
    assert_eq!(due.trashed.len(), 1);
    assert!(!held.hold_name.exists());
    assert!(bin.join(held.hold_name.file_name().unwrap()).exists());
    assert!(list_in(&store, 30).unwrap().is_empty());
}

#[test]
fn on_a_drive_with_no_trash_a_changed_new_file_keeps_the_old_one() {
    let (dir, store, place) = setup();
    let held = keep_one(&dir, &store, &place, "Cover.jpg");
    // Somebody changed the new file after it was put in.
    std::fs::write(dir.path().join("lib/A/Cover.jpg"), b"someone else's edit").unwrap();
    let kind = |_: &Path| pubs::TrashKind::None;
    let mut settings = pubs::ExpirySettings::default();
    settings.trash_kind = Some(&kind);
    let report = expire_in(&store, held.completed_at + 99 * 86_400, 30, &settings).unwrap();
    assert_eq!(report.kept.len(), 1);
    assert!(held.hold_name.exists(), "the old copy must stay");
}

#[test]
fn put_back_and_delete_now_are_the_persons_own_choices() {
    let (dir, store, place) = setup();
    let first = keep_one(&dir, &store, &place, "a.ttml");
    let second = keep_one(&dir, &store, &place, "b.ttml");
    let settings = pubs::PublishSettings::default();
    let back = pubs::put_back(&first.record_id, &store, &settings).unwrap();
    // The name is taken by the new file, so the old one comes back numbered.
    assert_eq!(std::fs::read(&back).unwrap(), b"old");
    assert_eq!(
        std::fs::read(dir.path().join("lib/A/a.ttml")).unwrap(),
        b"new"
    );
    assert!(pubs::delete_held_now(&second.record_id, &store).unwrap());
    assert!(!second.hold_name.exists());
    assert!(list_in(&store, 30).unwrap().is_empty());
}

fn unfinished_publish_record(temp: &Path, final_name: &Path) -> WriteRecord {
    let (volume, file) = pubs::identity_at(temp).unwrap();
    serde_json::from_value(serde_json::json!({
        "kind": "publish", "version": 1, "id": "p1",
        "temp": temp, "final_name": final_name,
        "identity": {"volume": volume, "file": file},
    }))
    .unwrap()
}

#[test]
fn start_up_recovery_finishes_a_publish_a_crash_left_through_this_store() {
    let (dir, store, _) = setup();
    let temp = dir.path().join("lib/A/.01 Song.m4a.tmp");
    let final_name = dir.path().join("lib/A/01 Song.m4a");
    std::fs::write(&temp, b"finished song").unwrap();
    store
        .save(&unfinished_publish_record(&temp, &final_name))
        .unwrap();
    // The app was closed: a fresh store reads the same file.
    let reopened = WriteStore::new(dir.path().join("data").join(RECORDS_FILE));
    let settings = recovery_settings(&reopened);
    let report = pubs::recover_all(&Default::default(), &reopened, &settings).unwrap();
    assert_eq!(std::fs::read(&final_name).unwrap(), b"finished song");
    assert!(!temp.exists());
    assert!(!report.needs_attention(), "{report:?}");
    assert!(recovery_lines(&report).is_empty());
    // Running it again changes nothing.
    let again = pubs::recover_all(&Default::default(), &reopened, &settings).unwrap();
    assert_eq!(std::fs::read(&final_name).unwrap(), b"finished song");
    assert!(recovery_lines(&again).is_empty());
}

#[test]
fn start_up_recovery_keeps_both_and_says_so_when_the_name_was_taken() {
    let (dir, store, _) = setup();
    let temp = dir.path().join("lib/A/.01 Song.m4a.tmp");
    let final_name = dir.path().join("lib/A/01 Song.m4a");
    std::fs::write(&temp, b"finished song").unwrap();
    store
        .save(&unfinished_publish_record(&temp, &final_name))
        .unwrap();
    std::fs::write(&final_name, b"someone else's file").unwrap();
    let settings = recovery_settings(&store);
    let report = pubs::recover_all(&Default::default(), &store, &settings).unwrap();
    assert_eq!(std::fs::read(&final_name).unwrap(), b"someone else's file");
    assert_eq!(std::fs::read(&temp).unwrap(), b"finished song");
    let lines = recovery_lines(&report);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("Both are kept"));
}

#[test]
fn the_temporary_copy_has_a_name_the_shared_library_recognises() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("Cover.jpg");
    std::fs::write(&target, b"old").unwrap();
    let temp = write_new_copy(dir.path(), &target, b"new").unwrap();
    assert_eq!(std::fs::read(&temp).unwrap(), b"new");
    let name = temp.file_name().unwrap().to_str().unwrap().to_string();
    let rest = name
        .strip_prefix(".meedya-new-")
        .expect("a recognised prefix");
    let stem = rest.strip_suffix(".tmp").expect("a recognised ending");
    let (hash, random) = stem.split_once('-').unwrap();
    assert_eq!(hash.len(), 16);
    assert!(hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    assert_eq!(random.len(), 6);
    assert!(random.bytes().all(|b| b.is_ascii_alphanumeric()));
}

#[test]
fn the_new_copy_is_kept_where_the_shared_library_keeps_everything() {
    let kept = pubs::HoldError::NameTakenMeanwhile {
        final_name: "/a/b".into(),
        held_at: "/h/b".into(),
    };
    let left = pubs::HoldError::LeftHeld {
        final_name: "/a/b".into(),
        held_at: "/h/b".into(),
        why: "x".into(),
    };
    assert!(keeps_the_new_copy(&kept));
    assert!(keeps_the_new_copy(&left));
    assert!(!keeps_the_new_copy(&pubs::HoldError::NotChecked));
}

#[test]
fn the_sentence_does_not_claim_the_file_is_unchanged_after_a_late_failure() {
    let target = Path::new("lib/A/Cover.jpg");
    let early = NotReplaced {
        why: "no room".into(),
        unchanged: true,
    };
    assert!(not_replaced_sentence(target, &early).contains("left as it was"));
    let late = NotReplaced {
        why: "taken meanwhile".into(),
        unchanged: false,
    };
    let text = not_replaced_sentence(target, &late);
    assert!(!text.contains("left as it was"), "{text}");
    assert!(text.contains("may not be as it was"));
}

#[test]
fn only_failures_before_the_old_file_is_touched_count_as_unchanged() {
    use pubs::HoldError as E;
    assert!(left_untouched(&E::OverwriteOff));
    assert!(!left_untouched(&E::NameTakenMeanwhile {
        final_name: "a".into(),
        held_at: "b".into(),
    }));
    assert!(!left_untouched(&E::LeftHeld {
        final_name: "a".into(),
        held_at: "b".into(),
        why: "x".into(),
    }));
}

#[test]
fn files_in_a_working_folder_are_never_held() {
    let app_data = Path::new("/app");
    for inside in [
        "/music/.MeedyaDL_temp.nosync/ab12cd34/Artist/Album/Cover.jpg",
        "/music/.meedyadl_TEMP.nosync/ab12cd34/Cover.jpg",
        "/music/.MeedyaDL_held.nosync/Cover.jpg",
        "/app/staging/ab12cd34/Artist/Album/01 Song.ttml",
    ] {
        assert!(
            inside_working_folder(Path::new(inside), app_data),
            "{inside}"
        );
    }
    for outside in [
        "/music/Artist/Album/Cover.jpg",
        "/music/MeedyaDL_temp/Cover.jpg",
        "/app/staging-records/ab12cd34.json",
        "/music/staging/Cover.jpg",
    ] {
        assert!(
            !inside_working_folder(Path::new(outside), app_data),
            "{outside}"
        );
    }
}
