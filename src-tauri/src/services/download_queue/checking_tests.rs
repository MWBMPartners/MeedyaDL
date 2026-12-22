// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Tests for listing a run's new files and remembering check results (#1508).

use super::*;
use crate::models::manifest::{ManifestFile, ManifestSource, CHECK_FAILED, CHECK_NOT_FULLY};
use crate::services::check_records;
use meedya_core::metadata::check::{not_checked, CannotRun, Depth, MediaKind, Outcome, Part};

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn report(path: &Path, outcome: Outcome) -> CheckReport {
    let mut report = not_checked(path, Part::Structure, CannotRun::TimedOut { after_secs: 1 });
    report.kind = Some(MediaKind::Audio);
    report.ran.structure = Depth::Quick;
    report.ran.sound = Some(Depth::Full);
    report.outcome = outcome;
    report
}

fn failed(path: &Path) -> CheckReport {
    report(
        path,
        Outcome::Failed {
            part: Part::Sound,
            reason: "broken".to_string(),
        },
    )
}

fn could_not(path: &Path) -> CheckReport {
    report(
        path,
        Outcome::CouldNotRun {
            part: Part::Sound,
            why: CannotRun::TimedOut { after_secs: 1 },
        },
    )
}

fn source() -> ManifestSource {
    serde_json::from_value(serde_json::json!({
        "platform": "apple-music",
        "url": "https://music.apple.com/gb/album/x/1",
        "downloaded_at": "2026-12-01T00:00:00Z",
    }))
    .unwrap()
}

fn manifest_at(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(
        folder.join("manifest.meedyadl"),
        serde_json::to_string(&ManifestFile::new(source())).unwrap(),
    )
    .unwrap();
}

fn read(folder: &Path) -> ManifestFile {
    serde_json::from_str(&std::fs::read_to_string(folder.join("manifest.meedyadl")).unwrap())
        .unwrap()
}

#[test]
fn a_manifest_without_checks_still_reads_and_the_field_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("lib");
    let album = library.join("Artist/Album");
    manifest_at(&album);
    let text = std::fs::read_to_string(album.join("manifest.meedyadl")).unwrap();
    assert!(!text.contains("checks"), "{text}");
    let song = album.join("Disc 1/01 Café – 東京.m4a");
    write(&song, b"12345");

    let warnings = record_checks(&[failed(&song)], &library, &dir.path().join("data"));
    assert!(warnings.is_empty(), "{warnings:?}");
    let manifest = read(&album);
    assert_eq!(manifest.version, 1);
    assert_eq!(manifest.checks.len(), 1);
    let check = &manifest.checks[0];
    assert_eq!(check.file, "Disc 1/01 Café – 東京.m4a");
    assert_eq!(check.result, CHECK_FAILED);
    assert_eq!(check.part, "sound");
    assert_eq!(check.reason, "broken");
    assert_eq!(check.ran, "sound: full; structure: quick");
    assert_eq!(check.size, 5);
    // The file itself is never touched.
    assert_eq!(std::fs::read(&song).unwrap(), b"12345");
    assert!(!dir
        .path()
        .join("data")
        .join(check_records::FILE_NAME)
        .exists());
}

#[test]
fn an_entry_is_replaced_removed_on_a_pass_and_others_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().to_path_buf();
    let data = dir.path().join("data");
    let album = library.join("Album");
    manifest_at(&album);
    let (one, two) = (album.join("1.m4a"), album.join("2.m4a"));
    write(&one, b"1");
    write(&two, b"22");
    record_checks(&[could_not(&one), failed(&two)], &library, &data);
    record_checks(&[failed(&one)], &library, &data);
    let checks = read(&album).checks;
    assert_eq!(checks.len(), 2);
    assert!(checks.iter().all(|c| c.result == CHECK_FAILED));

    // "Could not check" the same file does not take the failure away...
    record_checks(&[could_not(&two)], &library, &data);
    record_checks(&[report(&two, Outcome::BelowStandard)], &library, &data);
    assert_eq!(read(&album).checks[1].result, CHECK_FAILED);
    // ...and a cancelled check changes nothing.
    record_checks(&[report(&two, Outcome::Cancelled)], &library, &data);
    assert_eq!(read(&album).checks.len(), 2);
    // A different file under the same name is a new matter.
    write(&two, b"a new copy");
    record_checks(&[could_not(&two)], &library, &data);
    assert_eq!(read(&album).checks[1].result, CHECK_NOT_FULLY);

    record_checks(&[report(&one, Outcome::Passed)], &library, &data);
    let checks = read(&album).checks;
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].file, "2.m4a");
}

#[test]
fn writing_the_manifest_again_keeps_the_checks() {
    let dir = tempfile::tempdir().unwrap();
    let album = dir.path().join("Album");
    manifest_at(&album);
    let song = album.join("1.m4a");
    write(&song, b"1");
    record_checks(&[failed(&song)], dir.path(), &dir.path().join("data"));
    write_manifest(
        album.to_str().unwrap(),
        &["https://music.apple.com/gb/album/x/1".to_string()],
        None,
        &crate::models::settings::AppSettings::default(),
        "2026-12-01T01:00:00Z",
        None,
        None,
        None,
    );
    assert_eq!(read(&album).checks.len(), 1);
}

#[test]
fn without_a_manifest_the_app_remembers_and_nothing_above_the_library_is_touched() {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("lib");
    let data = dir.path().join("data");
    // A manifest above the library, and one too far above the file.
    manifest_at(dir.path());
    manifest_at(&library);
    let near = library.join("a/1.m4a");
    let deep = library.join("a/b/c/2.m4a");
    let top = library.join("3.m4a");
    for file in [&near, &deep, &top] {
        write(file, b"x");
    }
    record_checks(
        &[failed(&near), failed(&deep), could_not(&top)],
        &library,
        &data,
    );
    let in_library: Vec<_> = read(&library).checks.into_iter().map(|c| c.file).collect();
    assert_eq!(in_library, ["a/1.m4a", "3.m4a"]);
    assert!(read(dir.path()).checks.is_empty());
    let app = check_records::load(&data).unwrap();
    assert_eq!(app.len(), 1);
    assert_eq!(app[0].path, deep);
    assert_eq!(app[0].check.file, "2.m4a");

    // A later "could not check" keeps the failure; a pass clears it.
    record_checks(&[could_not(&deep)], &library, &data);
    assert_eq!(
        check_records::load(&data).unwrap()[0].check.result,
        CHECK_FAILED
    );
    // A manifest appears: the record moves into it, still a failure.
    manifest_at(&library.join("a/b/c"));
    record_checks(&[could_not(&deep)], &library, &data);
    assert!(check_records::load(&data).unwrap().is_empty());
    assert_eq!(read(&library.join("a/b/c")).checks[0].result, CHECK_FAILED);
    record_checks(&[report(&deep, Outcome::Passed)], &library, &data);
    assert!(read(&library.join("a/b/c")).checks.is_empty());
}

#[test]
fn unreadable_records_are_never_written_over() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let album = dir.path().join("Album");
    let song = album.join("1.m4a");
    write(&song, b"1");
    write(&album.join("manifest.meedyadl"), b"not json");
    write(&data.join(check_records::FILE_NAME), b"nor this");
    let warnings = record_checks(&[failed(&song)], dir.path(), &data);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("1.m4a"));
    assert_eq!(
        std::fs::read(album.join("manifest.meedyadl")).unwrap(),
        b"not json"
    );
    assert_eq!(
        std::fs::read(data.join(check_records::FILE_NAME)).unwrap(),
        b"nor this"
    );
}

#[test]
fn only_this_runs_music_and_videos_are_listed() {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().to_path_buf();
    let old = library.join("A/old.m4a");
    let old_video = library.join("A/old.m4v");
    write(&old, b"o");
    write(&old_video, b"o");
    let (_, videos, music) = super::super::lyrics_pass::files_before_run(&library);
    let new = library.join("A/new.m4a");
    let new_video = library.join("A/FrontCover.mp4");
    write(&new, b"n");
    write(&new_video, b"n");
    write(&library.join("A/new.lrc"), b"n");
    let run = RunFiles {
        folder: library.to_str().map(str::to_string),
        music_before: music,
        videos_before: Some(videos),
        // Far in the future, so only the before-run lists decide.
        since: Some(SystemTime::now() + Duration::from_secs(3600)),
        overwrite: false,
    };
    assert_eq!(new_files(&run, &|| false).unwrap(), [new_video, new]);
    assert_eq!(new_files(&run, &|| true), None);
    for folder in [
        None,
        Some(String::new()),
        Some("/no/such/folder".to_string()),
    ] {
        let run = RunFiles {
            folder,
            ..run.clone()
        };
        assert_eq!(new_files(&run, &|| false), None);
    }
}

#[test]
fn check_warnings_make_a_download_finish_with_warnings_and_all_failed_fails_it() {
    use crate::services::notification_service::NotifyKind;
    let settings = crate::models::settings::AppSettings::default();
    for (failure, lines, kind, state) in [
        (
            None,
            vec!["1 file(s) are not fully checked".to_string()],
            NotifyKind::DownloadWarnings,
            crate::models::download::DownloadState::Complete,
        ),
        (
            Some("All files failed their check: 1 file(s)"),
            Vec::new(),
            NotifyKind::DownloadFailed,
            crate::models::download::DownloadState::Error,
        ),
    ] {
        let mut queue = DownloadQueue::new();
        queue.enqueue(
            crate::models::download::DownloadRequest {
                urls: vec!["https://music.apple.com/gb/album/x/1".to_string()],
                options: None,
                mv_companion_override: None,
                urls_rewritten: false,
            },
            &settings,
        );
        let attempt = queue.next_pending().unwrap().attempt;
        let warned = add_check_warnings(&mut queue, &attempt, &lines);
        assert_eq!(warned, !lines.is_empty());
        assert_eq!(
            finish_item(&mut queue, &attempt, failure, warned),
            Some(kind)
        );
        let status = queue.get_status().remove(0);
        assert_eq!(status.state, state);
        assert_eq!(status.warnings, lines);
        assert_eq!(status.error.as_deref(), failure);
    }
}
