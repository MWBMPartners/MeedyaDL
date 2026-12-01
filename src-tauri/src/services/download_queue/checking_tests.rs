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
// Retry on such a download: "Check Again" only (D-102)
// ============================================================

use super::super::check_retry::{
    look_again, targets_after_recheck, targets_after_run, LookedAgain,
};
use crate::models::download::{DownloadRequest, DownloadState};
use crate::models::gamdl_options::GamdlOptions;
use crate::models::settings::AppSettings;
use crate::services::download_check::{ALL_FAILED_PREFIX, REPLACE_ADVICE, STOPPED_LINE};
use meedya_core::metadata::check::{CheckDepths, CheckRequest, MediaChecker};
use meedya_core::metadata::RetrySettings;
use std::collections::HashSet;
use std::sync::atomic::AtomicBool;

const ALBUM: &str = "https://music.apple.com/gb/album/x/100";

/// Fails every file whose bytes start with "bad"; passes the rest, or says
/// they were checked below the standard.
struct ByContent {
    below: bool,
}

impl MediaChecker for ByContent {
    fn check(&self, request: &CheckRequest<'_>) -> CheckReport {
        let bytes = std::fs::read(request.path).unwrap_or_default();
        if self.below {
            report(request.path, Outcome::BelowStandard)
        } else if bytes.starts_with(b"bad") {
            failed(request.path)
        } else {
            report(request.path, Outcome::Passed)
        }
    }
}

async fn look(targets: Vec<CheckTarget>, below: bool, data: &Path) -> LookedAgain {
    look_again(
        Some(Arc::new(ByContent { below })),
        targets,
        CheckDepths::STANDARD,
        RetrySettings::default(),
        Arc::new(AtomicBool::new(false)),
        data.to_path_buf(),
    )
    .await
    .expect("not stopped")
}

fn target(path: &Path, root: &Path, failed: bool) -> CheckTarget {
    CheckTarget {
        path: path.to_path_buf(),
        root: root.to_path_buf(),
        failed,
    }
}

/// A queue holding one item that has been run with `targets`: finished, or
/// failed with `error`.
fn ran(
    targets: Vec<CheckTarget>,
    error: Option<&str>,
    overwrite: Option<bool>,
) -> (DownloadQueue, String) {
    let mut queue = DownloadQueue::new();
    let id = queue.enqueue(
        DownloadRequest {
            urls: vec![ALBUM.to_string()],
            options: overwrite.map(|overwrite| GamdlOptions {
                overwrite: Some(overwrite),
                ..GamdlOptions::default()
            }),
            mv_companion_override: None,
        },
        &AppSettings::default(),
    );
    let attempt = queue.next_pending().unwrap().attempt;
    let lines = vec!["a check warning".to_string()];
    add_check_warnings(&mut queue, &attempt, &lines);
    queue.set_check_result(&attempt, targets, lines);
    match error {
        Some(error) => queue.set_error(&attempt, error),
        None => queue.set_complete(&attempt),
    };
    queue.release_slot(&attempt);
    (queue, id)
}

/// Presses "Check Again" the way the app does, without the app.
async fn check_again(queue: &mut DownloadQueue, id: &str, data: &Path) -> Recheck {
    let snapshot = queue.begin_recheck(id).unwrap().expect("files to check");
    let looked = look(snapshot.targets.clone(), false, data).await;
    let outcome = queue.apply_recheck(id, &snapshot, looked.targets, looked.lines);
    queue.end_recheck(id);
    outcome
}

/// Everything under `dir` but the download records: name, bytes and time.
fn tree(dir: &Path) -> Vec<(PathBuf, Vec<u8>, Option<SystemTime>)> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            all.extend(tree(&path));
        } else if path.file_name().is_some_and(|n| n == "manifest.meedyadl") {
            all.push((path, Vec::new(), None));
        } else {
            let modified = entry.metadata().unwrap().modified().unwrap();
            all.push((path.clone(), std::fs::read(&path).unwrap(), Some(modified)));
        }
    }
    all.sort();
    all
}

#[test]
fn retry_never_starts_a_download_for_checked_files() {
    let settings = AppSettings::default();
    let root = Path::new("/m");
    let damaged = vec![target(Path::new("/m/a.m4a"), root, true)];
    let all_failed = format!("{ALL_FAILED_PREFIX}1 file(s)");
    for error in [None, Some(all_failed.as_str())] {
        let (mut queue, id) = ran(damaged.clone(), error, None);
        let before = queue.get_status().remove(0);
        let attempt = queue.attempt_number(&id);
        assert!(!queue.retry(&id, &settings));
        assert!(!queue.retry_without_wrapper(&id, &settings));
        let after = queue.get_status().remove(0);
        assert_eq!(after.state, before.state);
        assert_eq!(after.urls, before.urls);
        assert_eq!(after.warnings, before.warnings);
        assert_eq!(queue.attempt_number(&id), attempt);
    }
    // Even with nothing left to check, an item that failed by its check is
    // not downloaded again.
    let (mut queue, id) = ran(Vec::new(), Some(&all_failed), None);
    assert!(!queue.retry(&id, &settings));
}

/// The cases a re-download got wrong: MeedyaDL's own renames mean a new
/// copy could land on a healthy file, or beside the damaged one.
#[tokio::test(flavor = "multi_thread")]
async fn check_again_changes_no_media_file_and_adds_none() {
    for overwrite in [true, false] {
        for (folder, damaged, healthy) in [
            (
                "Album [Explicit]",
                "01 Song [Explicit].m4a",
                "../Album/01 Song.m4a",
            ),
            ("Album", "01 Song [Dolby Atmos].m4a", "01 Song.m4a"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let library = dir.path().join("lib");
            let album = library.join("Artist").join(folder);
            manifest_at(&album);
            let damaged = album.join(damaged);
            write(&damaged, b"bad copy");
            let healthy = match healthy.strip_prefix("../") {
                Some(sibling) => library.join("Artist").join(sibling),
                None => album.join(healthy),
            };
            write(&healthy, b"good copy");
            let data = dir.path().join("data");
            record_checks(&[failed(&damaged)], &library, &data);
            let before = tree(&library);

            let (mut queue, id) = ran(
                vec![target(&damaged, &library, true)],
                None,
                Some(overwrite),
            );
            for _ in 0..2 {
                assert_eq!(
                    check_again(&mut queue, &id, &data).await,
                    Recheck::NothingToDownload
                );
                assert!(!queue.retry(&id, &AppSettings::default()));
                let status = queue.get_status().remove(0);
                assert_eq!(status.state, DownloadState::Complete);
                assert!(status.check_retry);
                assert_eq!(
                    status
                        .warnings
                        .iter()
                        .filter(|w| *w == REPLACE_ADVICE)
                        .count(),
                    1,
                    "{:?}",
                    status.warnings
                );
                assert_eq!(status.warnings.last().unwrap(), REPLACE_ADVICE);
                assert!(!status.warnings.contains(&"a check warning".to_string()));
                assert!(queue.next_pending().is_none(), "nothing is queued");
            }
            assert_eq!(tree(&library), before);
            assert_eq!(read(&album).checks.len(), 1);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_that_failed_by_its_check_finishes_only_once_everything_passes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let data = root.join("data");
    let song = root.join("Album/1.m4a");
    write(&song, b"bad");
    manifest_at(song.parent().unwrap());
    record_checks(&[failed(&song)], &root, &data);
    let error = format!("{ALL_FAILED_PREFIX}1 file(s)");
    let (mut queue, id) = ran(vec![target(&song, &root, true)], Some(&error), None);

    assert_eq!(
        check_again(&mut queue, &id, &data).await,
        Recheck::NothingToDownload
    );
    let status = queue.get_status().remove(0);
    assert_eq!(status.state, DownloadState::Error);
    assert_eq!(status.error.as_deref(), Some(error.as_str()));
    assert!(status.warnings.contains(&REPLACE_ADVICE.to_string()));

    // The person replaced the file.
    write(&song, b"good");
    assert_eq!(
        check_again(&mut queue, &id, &data).await,
        Recheck::NothingToDownload
    );
    let status = queue.get_status().remove(0);
    assert_eq!(status.state, DownloadState::Complete);
    assert_eq!(status.error, None);
    assert!(!status.check_retry);
    assert_eq!(
        status.warnings,
        ["\"1.m4a\" passed its check this time and is no longer marked."]
    );
    assert!(read(song.parent().unwrap()).checks.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_look_clears_deleted_files_and_keeps_what_it_cannot_judge() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let data = root.join("data");
    let album = root.join("Album");
    manifest_at(&album);
    let deleted = album.join("deleted.m4a");
    let away = root.join("Away/away.m4a");
    write(&deleted, b"bad");
    write(&away, b"bad");
    record_checks(&[failed(&deleted), failed(&away)], &root, &data);
    std::fs::remove_file(&deleted).unwrap();
    std::fs::remove_dir_all(away.parent().unwrap()).unwrap();
    // `away` had no manifest, so its record is in the app's list.
    let targets = vec![target(&deleted, &root, true), target(&away, &root, true)];

    let looked = look(targets, false, &data).await;
    assert_eq!(looked.targets, [target(&away, &root, true)]);
    assert!(looked
        .lines
        .contains(&"\"deleted.m4a\" is no longer there, so it is no longer marked.".to_string()));
    assert!(read(&album).checks.is_empty());
    let kept = check_records::load(&data).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].check.result, CHECK_FAILED);

    // A lowered check never clears a failure.
    let song = album.join("low.m4a");
    write(&song, b"bad");
    record_checks(&[failed(&song)], &root, &data);
    let looked = look(vec![target(&song, &root, true)], true, &data).await;
    assert_eq!(looked.targets, [target(&song, &root, true)]);
    assert!(looked.lines.contains(
        &"\"low.m4a\" was checked below the recommended level, so it is still marked as \
          failed. Set checking back to the recommended level (Settings > Advanced > \
          Checking Downloaded Files) and choose Check Again."
            .to_string()
    ));
    assert_eq!(read(&album).checks[0].result, CHECK_FAILED);

    // A record that cannot be removed stays marked, and nothing says
    // otherwise.
    write(&song, b"good");
    write(&album.join("manifest.meedyadl"), b"not json");
    let looked = look(vec![target(&song, &root, true)], false, &data).await;
    assert_eq!(looked.targets, [target(&song, &root, true)]);
    assert!(!looked.lines.iter().any(|l| l.contains("no longer marked")));
    assert!(
        looked.lines[0].contains("could not be saved"),
        "{:?}",
        looked.lines
    );
}

#[tokio::test]
async fn a_stopped_look_records_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let song = dir.path().join("1.m4a");
    write(&song, b"good");
    let data = dir.path().join("data");
    record_checks(&[failed(&song)], dir.path(), &data);
    let before = check_records::load(&data).unwrap();
    let looked = look_again(
        Some(Arc::new(ByContent { below: false })),
        vec![target(&song, dir.path(), true)],
        CheckDepths::STANDARD,
        RetrySettings::default(),
        Arc::new(AtomicBool::new(true)),
        data.clone(),
    )
    .await;
    assert!(looked.is_none());
    assert_eq!(check_records::load(&data).unwrap(), before);
    let judged = crate::services::download_check::judge_item(
        &[report(&song, Outcome::Cancelled)],
        &CheckDepths::STANDARD,
    );
    assert_eq!(judged.log_line, STOPPED_LINE);
    assert!(judged.warnings.is_empty());
    // Applying nothing changes nothing.
    let (next, lines) = targets_after_recheck(
        &[target(&song, dir.path(), true)],
        &[],
        &HashSet::new(),
        |_| true,
    );
    assert_eq!(next.len(), 1);
    assert!(lines.is_empty());
}

#[test]
fn an_ordinary_retry_still_works_and_leaves_the_damaged_file_alone() {
    let dir = tempfile::tempdir().unwrap();
    let song = dir.path().join("01 Song.m4a");
    write(&song, b"bad");
    let targets = vec![target(&song, dir.path(), true)];
    let (mut queue, id) = ran(targets.clone(), Some("network error"), None);
    let snapshot = queue.begin_recheck(&id).unwrap().unwrap();
    assert_eq!(
        queue.apply_recheck(&id, &snapshot, targets.clone(), Vec::new()),
        Recheck::Continue
    );
    queue.end_recheck(&id);
    assert!(queue.retry(&id, &AppSettings::default()));
    let status = queue.get_status().remove(0);
    assert_eq!(status.state, DownloadState::Queued);
    assert_eq!(status.urls, [ALBUM]);
    // Saved with the queue, and offered again after a restart.
    let saved = queue.get_persistable_items();
    assert_eq!(saved[0].check_targets, targets);
    let json = serde_json::to_string(&saved).unwrap();
    let mut restored = DownloadQueue::new();
    restored.restore_items(
        serde_json::from_str(&json).unwrap(),
        &AppSettings::default(),
    );
    assert!(restored.get_status()[0].check_retry);
    // The run did not check the damaged file again: it stays marked.
    assert_eq!(
        targets_after_run(&targets, &[], dir.path(), |p| p.is_file()),
        targets
    );
    // A file the run did check is judged afresh.
    assert!(targets_after_run(
        &targets,
        &[report(&song, Outcome::Passed)],
        dir.path(),
        |p| p.is_file(),
    )
    .is_empty());
}

#[test]
fn nothing_promises_a_new_download_or_suggests_overwriting() {
    for source in [
        include_str!("../download_check.rs"),
        include_str!("check_retry.rs"),
        include_str!("../../../../help/troubleshooting.md"),
    ] {
        // Bold marks in the help must not hide a phrase.
        let source = source.replace('*', "");
        let words = source.split_whitespace().collect::<Vec<_>>().join(" ");
        let words = words.to_lowercase();
        assert!(!words.contains("was not downloaded again"));
        assert!(!words.contains("turn on overwrite"));
    }
    let advice = crate::utils::process::error_guidance("damaged");
    assert!(advice.starts_with("Every file in this download failed its check"));
    assert!(!advice.contains("disk"));
    assert!(!advice.contains("output directory"));
}
