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

// ============================================================
// Retry
// ============================================================

use super::super::check_retry::{
    file_link, not_downloaded_lines, skipped_failed_message, targets_after_recheck,
    targets_after_run,
};
use crate::models::download::{DownloadRequest, DownloadState};
use crate::models::settings::AppSettings;

const ALBUM: &str = "https://music.apple.com/gb/album/x/100";

fn target(path: &Path, failed: bool) -> CheckTarget {
    CheckTarget {
        path: path.to_path_buf(),
        root: path.parent().unwrap().to_path_buf(),
        failed,
        ask: failed,
        link: failed.then(|| {
            format!(
                "https://music.apple.com/gb/album/_/100?i=1{}",
                path.display()
            )
        }),
    }
}

/// A queue holding one finished item with `targets`.
fn finished(targets: Vec<CheckTarget>) -> (DownloadQueue, String) {
    let settings = AppSettings::default();
    let mut queue = DownloadQueue::new();
    let id = queue.enqueue(
        DownloadRequest {
            urls: vec![ALBUM.to_string()],
            options: None,
            mv_companion_override: None,
        },
        &settings,
    );
    let attempt = queue.next_pending().unwrap().attempt;
    let lines = vec!["a check warning".to_string()];
    add_check_warnings(&mut queue, &attempt, &lines);
    queue.set_check_result(&attempt, targets, lines);
    queue.set_complete(&attempt);
    queue.release_slot(&attempt);
    (queue, id)
}

#[test]
fn a_finished_item_is_retried_only_for_files_to_download_again() {
    let settings = AppSettings::default();
    let (mut queue, id) = finished(Vec::new());
    assert!(!queue.retry(&id, &settings));
    let (mut queue, id) = finished(vec![target(Path::new("/m/a.m4a"), false)]);
    assert!(queue.get_status()[0].check_retry);
    assert!(!queue.retry(&id, &settings));

    let failed = target(Path::new("/m/b.m4a"), true);
    let link = failed.link.clone().unwrap();
    let (mut queue, id) = finished(vec![target(Path::new("/m/a.m4a"), false), failed]);
    assert!(queue.retry(&id, &settings));
    let status = queue.get_status().remove(0);
    assert_eq!(status.state, DownloadState::Queued);
    assert_eq!(status.urls, [link]);
    assert!(status.warnings.is_empty(), "{:?}", status.warnings);
    // Saved with the queue, and offered again after a restart.
    let saved = queue.get_persistable_items();
    assert_eq!(saved[0].check_targets.len(), 2);
    let json = serde_json::to_string(&saved).unwrap();
    let mut restored = DownloadQueue::new();
    restored.restore_items(serde_json::from_str(&json).unwrap(), &settings);
    assert!(restored.get_status()[0].check_retry);

    // Without a link, a finished item is not asked for whole.
    let mut no_link = target(Path::new("/m/c.m4v"), true);
    no_link.link = None;
    let (mut queue, id) = finished(vec![no_link]);
    assert!(!queue.retry(&id, &settings));
}

#[test]
fn a_file_that_passes_a_second_look_is_cleared_and_not_asked_for() {
    let root = Path::new("/m");
    let (a, b, c, d) = (
        root.join("a.m4a"),
        root.join("b.m4a"),
        root.join("c.m4a"),
        root.join("d.m4a"),
    );
    let old = vec![
        target(&a, true),
        target(&b, true),
        target(&c, true),
        target(&d, false),
    ];
    let reports = [
        report(&a, Outcome::Passed),
        could_not(&b),
        failed(&c),
        could_not(&d),
    ];
    let next = targets_after_recheck(&old, &reports, |_| true);
    let facts: Vec<_> = next.iter().map(|t| (&t.path, t.failed, t.ask)).collect();
    assert_eq!(
        facts,
        [(&b, true, false), (&c, true, true), (&d, false, false)]
    );
    // A failed file that was deleted is asked for; an unchecked one that is
    // gone is forgotten; with its whole folder missing nothing is asked.
    let next = targets_after_recheck(&old[2..], &[], |_| true);
    assert_eq!(next.len(), 1);
    assert!(next[0].ask);
    let next = targets_after_recheck(&old[2..], &[], |_| false);
    assert_eq!(next.len(), 2);
    assert!(next.iter().all(|t| !t.ask));
    // A lowered check never clears a failure.
    let next = targets_after_recheck(&old[..1], &[report(&a, Outcome::BelowStandard)], |_| true);
    assert!(next[0].failed && !next[0].ask);
}

#[test]
fn a_second_look_updates_the_item() {
    let settings = AppSettings::default();
    let path = Path::new("/m/a.m4a");
    // Everything passes: a finished item has nothing left.
    let (mut queue, id) = finished(vec![target(path, false)]);
    let snapshot = queue.begin_recheck(&id).unwrap().unwrap();
    assert!(queue.begin_recheck(&id).is_err());
    assert_eq!(
        queue.apply_recheck(&id, &snapshot, Vec::new(), Vec::new()),
        Recheck::NothingToDownload
    );
    queue.end_recheck(&id);
    let status = queue.get_status().remove(0);
    assert!(!status.check_retry && status.warnings.is_empty());
    assert!(queue.begin_recheck(&id).unwrap().is_none());

    // A download that failed only by its check: "could not check" keeps it
    // failed and downloads nothing; a pass finishes it.
    let all_failed = || {
        let mut queue = DownloadQueue::new();
        let id = queue.enqueue(
            DownloadRequest {
                urls: vec![ALBUM.to_string()],
                options: None,
                mv_companion_override: None,
            },
            &settings,
        );
        let attempt = queue.next_pending().unwrap().attempt;
        queue.set_check_result(&attempt, vec![target(path, true)], Vec::new());
        queue.set_error(
            &attempt,
            &format!(
                "{}1 file(s)",
                crate::services::download_check::ALL_FAILED_PREFIX
            ),
        );
        queue.release_slot(&attempt);
        (queue, id)
    };
    let (mut queue, id) = all_failed();
    assert!(queue.failed_by_check(&id));
    let snapshot = queue.begin_recheck(&id).unwrap().unwrap();
    let mut unchecked = target(path, true);
    unchecked.ask = false;
    assert_eq!(
        queue.apply_recheck(&id, &snapshot, vec![unchecked], Vec::new()),
        Recheck::NothingToDownload
    );
    assert_eq!(queue.get_status()[0].state, DownloadState::Error);
    assert_eq!(
        queue.apply_recheck(&id, &snapshot, Vec::new(), Vec::new()),
        Recheck::NothingToDownload
    );
    assert_eq!(queue.get_status()[0].state, DownloadState::Complete);
    // Still failing: the retry goes on, for that file only.
    let (mut queue, id) = all_failed();
    let snapshot = queue.begin_recheck(&id).unwrap().unwrap();
    assert_eq!(
        queue.apply_recheck(&id, &snapshot, vec![target(path, true)], Vec::new()),
        Recheck::Continue
    );
    assert!(queue.retry(&id, &settings));
    assert_eq!(
        queue.get_status()[0].urls,
        [target(path, true).link.unwrap()]
    );
}

#[test]
fn a_failed_file_gamdl_kept_gets_the_message_saying_how_to_replace_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("01 Song.m4a");
    write(&path, b"x");
    let targets = vec![target(&path, true)];
    let skipped = vec![path.clone()];
    let message = skipped_failed_message(&targets, &skipped, false).unwrap();
    assert_eq!(
        message,
        "\"01 Song.m4a\" was not downloaded again: the copy that failed its check is still \
         there and Overwrite Existing Files is off. Delete that file, or turn on Overwrite \
         Existing Files, then choose Retry."
    );
    assert_eq!(skipped_failed_message(&targets, &skipped, true), None);
    assert_eq!(skipped_failed_message(&targets, &[], false), None);
    // The skip line GAMDL prints names the file.
    assert!(super::super::companions::is_already_there_skip_line(
        &format!("↷ Song: skipped → {}", path.display())
    ));

    // After the run: carried over, and said again.
    let (next, carried) = targets_after_run(&targets, &[], dir.path(), |_| None, |p| p.is_file());
    assert_eq!(next, targets);
    assert_eq!(carried, skipped);
    assert_eq!(
        not_downloaded_lines(&carried, &skipped, false, |p| p.is_file()),
        [message]
    );
    // Not named by GAMDL, or Overwrite on: turning Overwrite on is not offered.
    for (skipped, overwrite) in [(Vec::new(), false), (skipped.clone(), true)] {
        let lines = not_downloaded_lines(&carried, &skipped, overwrite, |p| p.is_file());
        assert!(
            lines[0].ends_with("Delete that file, then choose Retry."),
            "{lines:?}"
        );
    }
    // A file this run wrote again is judged afresh.
    let (next, carried) = targets_after_run(
        &targets,
        &[report(&path, Outcome::Passed)],
        dir.path(),
        |_| None,
        |p| p.is_file(),
    );
    assert!(next.is_empty() && carried.is_empty());
}

#[test]
fn a_song_link_comes_from_the_files_own_numbers_or_a_single_item_link() {
    let urls = |u: &str| vec![u.to_string()];
    let missing = Path::new("/none/01 Song.m4a");
    assert_eq!(file_link(missing, &urls(ALBUM)), None);
    let single = "https://music.apple.com/gb/album/x/100?i=7";
    assert_eq!(file_link(missing, &urls(single)).as_deref(), Some(single));
    let video = "https://music.apple.com/gb/music-video/x/9";
    assert_eq!(
        file_link(Path::new("/none/v.m4v"), &urls(video)).as_deref(),
        Some(video)
    );
    // An animated cover cannot be asked for.
    assert_eq!(
        file_link(Path::new("/none/FrontCover.mp4"), &urls(single)),
        None
    );
}
