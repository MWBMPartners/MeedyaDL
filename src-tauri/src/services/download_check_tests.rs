// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Tests for checking a download's new files (#1508). None of them starts
// FFmpeg: a stand-in checker gives the answers.

use super::*;
use std::sync::atomic::AtomicUsize;
use std::sync::Mutex;
use std::time::Duration;

fn report(name: &str, outcome: Outcome) -> CheckReport {
    let mut report = not_checked(
        &Path::new("/music/Album").join(name),
        Part::Structure,
        CannotRun::TimedOut { after_secs: 1 },
    );
    if !matches!(outcome, Outcome::CouldNotRun { .. }) {
        report.kind = Some(MediaKind::Audio);
        report.ran.structure = Depth::Quick;
        report.ran.sound = Some(Depth::Full);
    }
    report.outcome = outcome;
    report
}

fn failed(name: &str) -> CheckReport {
    report(
        name,
        Outcome::Failed {
            part: Part::Sound,
            reason: "the sound stops at 2:31 of 4:05".to_string(),
        },
    )
}

fn could_not(name: &str, why: CannotRun) -> CheckReport {
    report(
        name,
        Outcome::CouldNotRun {
            part: Part::Sound,
            why,
        },
    )
}

const STANDARD: CheckDepths = CheckDepths::STANDARD;

#[test]
fn each_kind_of_file_is_expected_to_be_what_its_name_says() {
    for name in [
        "a.m4a", "a.FLAC", "a.mp3", "a.ogg", "a.opus", "a.wav", "a.aif", "a.aiff",
    ] {
        let expect = expect_for(Path::new(name), Some(1000)).expect(name);
        assert_eq!(expect.kind, Some(MediaKind::Audio), "{name}");
        assert_eq!(expect.has_sound, Some(true), "{name}");
        assert_eq!(expect.length_ms, Some(1000));
    }
    for name in ["a.mp4", "a.M4V", "a.mov", "a.mkv", "a.webm"] {
        let expect = expect_for(Path::new(name), None).expect(name);
        assert_eq!(expect.kind, Some(MediaKind::Video), "{name}");
        assert_eq!(expect.has_sound, Some(true), "{name}");
    }
    for name in [
        "FrontCover.mp4",
        "FrontCoverPortrait.mp4",
        "PortraitCover.mp4",
        "ArtistSpotlightCover.mp4",
        ".FrontCover.mp4",
    ] {
        let expect = expect_for(Path::new(name), None).expect(name);
        assert_eq!(expect.kind, Some(MediaKind::Video), "{name}");
        assert_eq!(expect.has_sound, None, "{name}");
    }
    for name in [
        "a.lrc",
        "a.ttml",
        "Cover.jpg",
        "a.srt",
        "manifest.meedyadl",
        "a",
    ] {
        assert!(expect_for(Path::new(name), None).is_none(), "{name}");
    }
}

#[test]
fn a_pass_gives_no_warning() {
    let judged = judge_item(&[report("a.m4a", Outcome::Passed)], &STANDARD);
    assert!(!judged.all_failed);
    assert!(judged.warnings.is_empty());
    assert_eq!(
        judged.log_line,
        "Checked 1 file(s): sound played through for 1."
    );
}

#[test]
fn every_result_has_its_own_message() {
    let lowered = CheckDepths {
        audio: Depth::Quick,
        ..STANDARD
    };
    let reports = [
        failed("f.m4a"),
        could_not(
            "t.m4a",
            CannotRun::ToolMissing {
                tool: "FFmpeg".into(),
            },
        ),
        could_not(
            "u.m4a",
            CannotRun::Unsupported {
                what: "the ac4 sound".into(),
            },
        ),
        could_not("s.m4a", CannotRun::TimedOut { after_secs: 600 }),
        could_not("r.m4a", CannotRun::Unreadable { detail: "d".into() }),
        report("b1.m4a", Outcome::BelowStandard),
        report("b2.m4a", Outcome::BelowStandard),
        report("ok.m4a", Outcome::Passed),
        report("c.m4a", Outcome::Cancelled),
    ];
    assert_eq!(
        describe(&reports, &lowered),
        vec![
            "1 file(s) failed their check and may be damaged: f.m4a. They were kept as they \
             are. Choose Check Again to check them again.",
            "1 file(s) are not fully checked because FFmpeg could not be found: t.m4a. They \
             were kept. Install FFmpeg in Settings > Tools, then choose Check Again.",
            "1 file(s) are not fully checked because this copy of FFmpeg cannot read the ac4 \
             sound: u.m4a. They were kept. Choose Check Again after changing FFmpeg in \
             Settings > Tools.",
            "2 file(s) are not fully checked because the check took too long or the file \
             could not be read: s.m4a, r.m4a. They were kept. Choose Check Again.",
            "Checking is set below the recommended level (Settings > Advanced > Checking \
             Downloaded Files), so 2 file(s) are marked not fully checked.",
        ]
    );
}

#[test]
fn at_most_five_names_are_listed() {
    let reports: Vec<_> = (1..=8).map(|n| failed(&format!("{n}.m4a"))).collect();
    let lines = describe(&reports, &STANDARD);
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].starts_with("8 file(s)")
            && lines[0].contains(": 1.m4a, 2.m4a, 3.m4a, 4.m4a, 5.m4a and 3 more."),
        "{}",
        lines[0]
    );
}

#[test]
fn only_a_download_whose_every_file_failed_is_failed() {
    assert!(judge_item(&[failed("a.m4a"), failed("b.m4a")], &STANDARD).all_failed);
    assert!(
        !judge_item(
            &[failed("a.m4a"), report("b.m4a", Outcome::Passed)],
            &STANDARD
        )
        .all_failed
    );
    assert!(!judge_item(&[], &STANDARD).all_failed);
    for why in [
        CannotRun::ToolMissing { tool: "t".into() },
        CannotRun::ToolFailed { detail: "d".into() },
        CannotRun::Unsupported { what: "w".into() },
        CannotRun::TimedOut { after_secs: 1 },
        CannotRun::Unreadable { detail: "d".into() },
    ] {
        let judged = judge_item(&[could_not("a.m4a", why.clone())], &STANDARD);
        assert!(!judged.all_failed, "{why:?}");
        assert!(!judged.warnings[0].contains("damaged"), "{why:?}");
        assert!(!judge_item(&[failed("b.m4a"), could_not("a.m4a", why)], &STANDARD).all_failed);
    }
    assert!(
        !judge_item(
            &[report("a.m4a", Outcome::BelowStandard)],
            &CheckDepths {
                audio: Depth::Off,
                ..STANDARD
            }
        )
        .all_failed
    );
}

#[test]
fn the_log_line_never_counts_what_did_not_run() {
    let missing = could_not("a.m4a", CannotRun::ToolMissing { tool: "t".into() });
    assert_eq!(
        judge_item(std::slice::from_ref(&missing), &STANDARD).log_line,
        "None of 1 file(s) could be checked: 1 not fully checked."
    );
    let mixed = judge_item(
        &[report("b.m4a", Outcome::Passed), failed("c.m4a"), missing],
        &STANDARD,
    )
    .log_line;
    assert_eq!(
        mixed,
        "Check of 3 file(s): sound played through for 1; 1 failed; 1 not fully checked."
    );
    let mut video = report("v.m4v", Outcome::Passed);
    video.kind = Some(MediaKind::Video);
    video.ran.picture = Some(Depth::Quick);
    assert_eq!(
        judge_item(&[video], &STANDARD).log_line,
        "Checked 1 file(s): sound played through for 1; structure checked for 1 video(s)."
    );
}

/// Passes everything after a short wait, counting how many run at once.
#[derive(Default)]
struct Slow {
    running: AtomicUsize,
    most: AtomicUsize,
    started: Mutex<Vec<PathBuf>>,
    wait_for_cancel: bool,
}

impl MediaChecker for Slow {
    fn check(&self, request: &CheckRequest<'_>) -> CheckReport {
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(now, Ordering::SeqCst);
        self.started
            .lock()
            .unwrap()
            .push(request.path.to_path_buf());
        let cancel = request.cancel.unwrap();
        let mut outcome = Outcome::Passed;
        if self.wait_for_cancel {
            // Bounded, so a broken test fails instead of hanging.
            for _ in 0..2000 {
                if cancel.load(Ordering::SeqCst) {
                    outcome = Outcome::Cancelled;
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        } else {
            std::thread::sleep(Duration::from_millis(40));
        }
        self.running.fetch_sub(1, Ordering::SeqCst);
        let mut report = report("x", outcome);
        report.path = request.path.to_path_buf();
        report
    }
}

fn six_files() -> Vec<(PathBuf, Expect)> {
    (0..6)
        .map(|n| (PathBuf::from(format!("{n}.m4a")), Expect::default()))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn two_files_are_checked_at_once_and_reported_in_order() {
    let checker = Arc::new(Slow::default());
    let seen = Mutex::new(Vec::new());
    let reports = check_files_with(
        Some(checker.clone()),
        six_files(),
        STANDARD,
        RetrySettings::default(),
        Arc::new(AtomicBool::new(false)),
        |done, total| seen.lock().unwrap().push((done, total)),
    )
    .await;
    assert_eq!(checker.most.load(Ordering::SeqCst), CHECKS_AT_ONCE);
    let paths: Vec<_> = reports.iter().map(|r| r.path.clone()).collect();
    let wanted: Vec<_> = six_files().into_iter().map(|f| f.0).collect();
    assert_eq!(paths, wanted);
    assert_eq!(seen.lock().unwrap().last(), Some(&(6, 6)));
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_stops_the_checks_and_starts_no_more() {
    let checker = Arc::new(Slow {
        wait_for_cancel: true,
        ..Slow::default()
    });
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = {
        let (checker, cancel) = (checker.clone(), cancel.clone());
        tokio::spawn(async move {
            while checker.started.lock().unwrap().len() < CHECKS_AT_ONCE {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            cancel.store(true, Ordering::SeqCst);
        })
    };
    let reports = check_files_with(
        Some(checker.clone()),
        six_files(),
        STANDARD,
        RetrySettings::default(),
        cancel,
        |_, _| {},
    )
    .await;
    stop.await.unwrap();
    assert_eq!(checker.started.lock().unwrap().len(), CHECKS_AT_ONCE);
    assert_eq!(reports.len(), 6);
    assert!(reports.iter().all(|r| r.outcome == Outcome::Cancelled));
}

#[tokio::test]
async fn without_a_tool_every_file_is_not_checked() {
    let reports = check_files_with(
        None,
        six_files(),
        STANDARD,
        RetrySettings::default(),
        Arc::new(AtomicBool::new(false)),
        |_, _| {},
    )
    .await;
    assert_eq!(reports.len(), 6);
    for report in &reports {
        assert!(matches!(
            &report.outcome,
            Outcome::CouldNotRun {
                why: CannotRun::ToolMissing { .. },
                ..
            }
        ));
        assert_eq!(report.ran.structure, Depth::Off);
    }
}

#[test]
fn only_this_file_builds_a_checker() {
    fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs")
                && std::fs::read_to_string(&path)
                    .unwrap()
                    .contains(concat!("FfmpegChecker", "::new"))
            {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].ends_with("download_check.rs"), "{found:?}");
}

#[test]
fn the_old_sample_check_is_gone() {
    for source in [
        include_str!("metadata_tag_service.rs"),
        include_str!("download_queue/processing.rs"),
        include_str!("download_queue/helpers.rs"),
    ] {
        assert!(!source.contains("verify_output_integrity"));
        assert!(!source.contains("INTEGRITY_PROBE_CAP"));
    }
}

#[test]
fn memory_addresses_are_taken_out_of_reasons() {
    assert_eq!(
        tidy_reason("[mov,mp4 @ 0x7712808140] partial file / [aac @ 000001f3a2b4c0] x @ 5"),
        "[mov,mp4] partial file / [aac] x @ 5"
    );
}
