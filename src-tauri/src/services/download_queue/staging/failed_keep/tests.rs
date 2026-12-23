// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

use super::*;
use crate::services::download_queue::staging::plan::{Kind, PublishPlan, StagedFile, Step};
use crate::services::held_files::{HoldWhere, WriteStore, RECORDS_FILE};
use meedya_core::metadata::SaveSettings;
use std::cell::Cell;

const DAY: i64 = 86_400;
const SONG: &str = "A/B/01 S.m4a";
const WORDS: &str = "A/B/01 S.lrc";
const STAGING: &str = "lib/.MeedyaDL_temp.nosync";

struct Rig {
    dir: tempfile::TempDir,
    store: WriteStore,
    hold: HoldWhere,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for d in ["lib", "data", "records"] {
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
        Self { dir, store, hold }
    }

    fn at(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn write(&self, rel: &str, text: &str) -> PathBuf {
        let path = self.at(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.at(rel)).unwrap_or_default()
    }

    fn source(&self, rel: &str, text: &str) -> Source {
        let path = self.write(&format!("{STAGING}/run1/{rel}"), text);
        Source {
            len: path.metadata().unwrap().len(),
            sha256: fingerprint(&path).unwrap(),
            rel: PathBuf::from(rel),
            path,
        }
    }

    fn keep_files(&self, files: Vec<Source>) -> Vec<Result<PathBuf, String>> {
        keep(&Keep {
            data_dir: &self.at("data"),
            locks_dir: &self.at("records"),
            staging_root: &self.at(STAGING),
            id: "run1-0011".into(),
            library_root: &self.at("lib"),
            link: "https://music.apple.com/x".into(),
            song_id: Some("42".into()),
            now: 0,
            files,
        })
        .unwrap()
    }

    /// Keeps a song with lyrics.
    fn keep_song(&self) -> Vec<PathBuf> {
        let files = vec![self.source(SONG, "broken"), self.source(WORDS, "words")];
        self.keep_files(files)
            .into_iter()
            .map(Result::unwrap)
            .collect()
    }

    fn songs(&self) -> Vec<KeptSong> {
        list(&self.at("data")).unwrap()
    }

    fn publisher<T>(&self, data: Option<&Path>, f: impl FnOnce(&Publisher<'_>) -> T) -> T {
        let save = SaveSettings::default();
        f(&Publisher {
            store: &self.store,
            hold: &self.hold,
            journal_dir: &self.at("records"),
            machine_id: "m",
            save: &save,
            cancel: None,
            same_song: &|_, _| false,
            check_now: &|_| SavedVerdict::Passed,
            keep_failed: data,
        })
    }

    fn start_with(
        &self,
        now: i64,
        check: &dyn Fn(&KeptSong, &Path) -> Check,
        kind: pubs::TrashKind,
        trash_works: bool,
    ) -> StartReport {
        let search = AlbumSearch::from_templates(&[Some("{album_artist}/{album}")]);
        let stop = AtomicBool::new(false);
        let bin = self.at("bin");
        std::fs::create_dir_all(&bin).unwrap();
        self.publisher(None, |publisher| {
            at_start(
                &self.at("data"),
                now,
                &AtStart {
                    publisher,
                    search: &search,
                    stop: &stop,
                    check,
                    library_passes: &|_| false,
                    trash_kind: &|_| kind,
                    to_trash: &|p| {
                        if trash_works {
                            std::fs::rename(p, bin.join(p.file_name().unwrap()))
                        } else {
                            Err(io::Error::other("the Trash is full"))
                        }
                    },
                },
            )
            .unwrap()
        })
    }

    fn start(&self, now: i64, check: Check) -> StartReport {
        self.start_with(now, &|_, _| check.clone(), pubs::TrashKind::Available, true)
    }
}

#[test]
fn a_failed_song_and_its_sides_are_moved_into_the_hidden_folder_and_listed() {
    let r = Rig::new();
    let kept = r.keep_song();
    assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), "broken");
    assert_eq!(std::fs::read_to_string(&kept[1]).unwrap(), "words");
    assert!(!r.at(&format!("{STAGING}/run1/{SONG}")).exists());
    assert!(r.at(&format!("{STAGING}/kept/.ignore")).is_file());
    let song = &r.songs()[0];
    assert_eq!(song.files.len(), 2);
    assert_eq!(song.media, PathBuf::from(SONG));
    assert_eq!(song.runs_left, RETRIES);
    assert_eq!(song.song_id.as_deref(), Some("42"));
    assert_eq!(song.link, "https://music.apple.com/x");
}

#[test]
fn another_file_at_the_kept_name_is_never_overwritten() {
    let r = Rig::new();
    let kept = r.keep_song();
    let again = vec![r.source(SONG, "other bytes"), r.source(WORDS, "words")];
    let answers = r.keep_files(again);
    assert!(answers.iter().all(Result::is_err), "{answers:?}");
    assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), "broken");
    assert_eq!(r.read(&format!("{STAGING}/run1/{SONG}")), "other bytes");
    assert_eq!(r.songs().len(), 1);
}

#[test]
fn keeping_carries_on_after_a_stop_part_way() {
    let r = Rig::new();
    let files = vec![r.source(SONG, "broken"), r.source(WORDS, "words")];
    // The song alone had moved.
    let first = r.keep_files(files[..1].to_vec());
    let answers = r.keep_files(files);
    assert_eq!(answers[0], first[0]);
    assert!(answers[1].is_ok());
    assert_eq!(r.songs()[0].files.len(), 2);
}

#[test]
fn a_song_that_cannot_be_moved_leaves_its_sides_and_nothing_is_listed() {
    let r = Rig::new();
    let mut song = r.source(SONG, "broken");
    std::fs::remove_file(&song.path).unwrap();
    song.len = 6;
    let answers = r.keep_files(vec![song, r.source(WORDS, "words")]);
    assert!(answers.iter().all(Result::is_err));
    assert_eq!(r.read(&format!("{STAGING}/run1/{WORDS}")), "words");
    assert!(r.songs().is_empty());
}

#[test]
fn a_song_that_still_fails_is_checked_at_three_starts_only() {
    let r = Rig::new();
    r.keep_song();
    let looked = Cell::new(0);
    for expected in [2, 1, 0, 0] {
        r.start_with(
            DAY,
            &|_, _| {
                looked.set(looked.get() + 1);
                Check::Failed
            },
            pubs::TrashKind::Available,
            true,
        );
        assert_eq!(r.songs()[0].runs_left, expected);
    }
    assert_eq!(looked.get(), 3);
}

#[test]
fn a_check_that_cannot_run_uses_up_no_attempt() {
    let r = Rig::new();
    r.keep_song();
    for _ in 0..5 {
        let report = r.start(DAY, Check::Unavailable("no FFmpeg".into()));
        assert!(report.lines[0].contains("no FFmpeg"));
    }
    assert_eq!(r.songs()[0].runs_left, RETRIES);
}

#[test]
fn a_drive_away_for_three_starts_drops_nothing_and_uses_nothing() {
    let r = Rig::new();
    r.keep_song();
    let before = r.songs();
    std::fs::rename(r.at("lib"), r.at("unplugged")).unwrap();
    // An empty folder where the drive was is not the drive.
    std::fs::create_dir(r.at("lib")).unwrap();
    for _ in 0..3 {
        let report = r.start(100 * DAY, Check::Failed);
        assert!(report.trashed.is_empty());
        assert!(!report.lines.is_empty());
    }
    assert_eq!(r.songs(), before);
    std::fs::remove_dir(r.at("lib")).unwrap();
    r.start(100 * DAY, Check::Failed);
    assert_eq!(r.songs(), before);
    std::fs::rename(r.at("unplugged"), r.at("lib")).unwrap();
    r.start(DAY, Check::Failed);
    assert_eq!(r.songs()[0].runs_left, RETRIES - 1);
}

#[test]
fn an_unreadable_folder_drops_nothing_and_uses_nothing() {
    let r = Rig::new();
    let kept = r.keep_song();
    let before = r.songs();
    UNREADABLE.with(|u| u.borrow_mut().push(before[0].folder.clone()));
    for _ in 0..3 {
        r.start(100 * DAY, Check::Passed);
    }
    UNREADABLE.with(|u| u.borrow_mut().clear());
    assert_eq!(r.songs(), before);
    assert!(kept[0].is_file());
}

#[test]
fn a_file_gone_from_a_folder_that_is_there_is_taken_off_with_a_line() {
    let r = Rig::new();
    let kept = r.keep_song();
    std::fs::remove_file(&kept[0]).unwrap();
    let report = r.start(DAY, Check::Passed);
    assert_eq!(report.lines.len(), 1);
    // The lyrics are still tracked.
    assert_eq!(r.songs()[0].files.len(), 1);
    std::fs::remove_file(&kept[1]).unwrap();
    r.start(DAY, Check::Passed);
    assert!(r.songs().is_empty());
}

#[test]
fn a_song_that_passes_goes_in_with_its_sides_through_the_publisher() {
    let r = Rig::new();
    r.keep_song();
    let folder = r.songs()[0].folder.clone();
    let report = r.start(DAY, Check::Passed);
    assert_eq!(report.published, vec![PathBuf::from(SONG)]);
    assert_eq!(r.read(&format!("lib/{SONG}")), "broken");
    assert_eq!(r.read(&format!("lib/{WORDS}")), "words");
    assert!(r.songs().is_empty());
    assert!(!folder.exists());
}

#[test]
fn a_name_taken_since_numbers_the_song_and_its_sides_together() {
    let r = Rig::new();
    r.keep_song();
    r.write(&format!("lib/{SONG}"), "someone else's");
    let report = r.start(DAY, Check::Passed);
    assert_eq!(report.published, vec![PathBuf::from("A/B/01 S (2).m4a")]);
    assert_eq!(r.read(&format!("lib/{SONG}")), "someone else's");
    assert_eq!(r.read("lib/A/B/01 S (2).m4a"), "broken");
    assert_eq!(r.read("lib/A/B/01 S (2).lrc"), "words");
    assert!(r.songs().is_empty());
}

#[test]
fn a_move_into_the_library_that_stopped_is_finished_without_checking_again() {
    let r = Rig::new();
    r.keep_song();
    let song = r.songs()[0].clone();
    let staged: Vec<StagedFile> = song
        .files
        .iter()
        .map(|f| StagedFile {
            rel: f.rel.clone(),
            kind: Kind::Other,
            verdict: SavedVerdict::Passed,
        })
        .collect();
    let steps = (0..staged.len())
        .map(|i| Step::Set {
            media: i,
            sides: Vec::new(),
            wanted_media: staged[i].rel.clone(),
        })
        .collect();
    let mut record = RunJournal {
        version: RUN_JOURNAL_VERSION,
        run_id: song.id.clone(),
        machine_id: "m".into(),
        download_id: String::new(),
        links: Vec::new(),
        history_id: None,
        first_started_at: SystemTime::UNIX_EPOCH,
        staging_dir: song.folder.clone(),
        library_identity: identity_or_unknown(&r.at("lib")),
        same_drive: false,
        library_root: r.at("lib"),
        state: RunState::Processing,
        plan: None,
        files: Vec::new(),
        records_updated: false,
    };
    set_plan(&mut record, PublishPlan { steps, ask: None }, &staged).unwrap();
    record.save(&r.at("records")).unwrap();
    let report = r.start_with(
        DAY,
        &|_, _| panic!("checked again"),
        pubs::TrashKind::Available,
        true,
    );
    assert_eq!(report.published, vec![PathBuf::from(SONG)]);
    assert!(r.songs().is_empty());
}

#[test]
fn it_goes_to_the_trash_after_its_tries_and_thirty_days_and_not_before() {
    let r = Rig::new();
    let kept = r.keep_song();
    // Old enough, but not yet tried three times.
    r.start(40 * DAY, Check::Failed);
    r.start(40 * DAY, Check::Failed);
    assert!(kept[0].is_file());
    let report = r.start(29 * DAY, Check::Failed);
    assert!(report.trashed.is_empty() && kept[0].is_file());
    let report = r.start(30 * DAY, Check::Failed);
    assert_eq!(report.trashed, kept);
    assert!(!kept[0].exists() && !kept[1].exists());
    assert!(r.at("bin/01 S.m4a").is_file(), "moved, not deleted");
    assert!(r.songs().is_empty());
}

#[test]
fn with_no_trash_or_a_failing_one_the_file_is_kept_and_reported() {
    let r = Rig::new();
    let kept = r.keep_song();
    for _ in 0..3 {
        r.start(DAY, Check::Failed);
    }
    for (kind, works) in [
        (pubs::TrashKind::None, true),
        (pubs::TrashKind::Unknown, true),
        (pubs::TrashKind::Available, false),
    ] {
        let report = r.start_with(31 * DAY, &|_, _| Check::Failed, kind, works);
        assert_eq!(report.lines.len(), 2, "{kind:?}");
        assert!(report.trashed.is_empty());
        assert!(kept[0].is_file() && kept[1].is_file());
        assert_eq!(r.songs()[0].files.len(), 2);
    }
}

#[test]
fn a_list_that_cannot_be_read_is_never_written_over() {
    let r = Rig::new();
    r.write("data/failed-songs.json", "not a list");
    let file = r.source(SONG, "broken");
    let path = file.path.clone();
    let result = keep(&Keep {
        data_dir: &r.at("data"),
        locks_dir: &r.at("records"),
        staging_root: &r.at(STAGING),
        id: "run1-0011".into(),
        library_root: &r.at("lib"),
        link: String::new(),
        song_id: None,
        now: 0,
        files: vec![file],
    });
    assert!(result.is_err());
    assert!(path.is_file());
    assert_eq!(r.read("data/failed-songs.json"), "not a list");
}

/// A run with a failed song and its lyrics, and a second copy set aside.
fn run_with_a_failed_song(r: &Rig) -> RunJournal {
    let other = "A/B/02 T.m4a";
    let files = [(SONG, "broken"), (WORDS, "words"), (other, "spare")];
    for (rel, text) in files {
        r.write(&format!("{STAGING}/run1/{rel}"), text);
    }
    let media = |id: &str| Kind::Media {
        id: Some(id.into()),
        advisory: crate::services::download_queue::staging::plan::Advisory::None,
        format: "lossless".into(),
    };
    let staged = vec![
        StagedFile {
            rel: SONG.into(),
            kind: media("1"),
            verdict: SavedVerdict::Failed,
        },
        StagedFile {
            rel: WORDS.into(),
            kind: Kind::Side { of: SONG.into() },
            verdict: SavedVerdict::NotFullyChecked,
        },
        StagedFile {
            rel: other.into(),
            kind: media("2"),
            verdict: SavedVerdict::Passed,
        },
    ];
    let steps = vec![
        Step::KeepAside {
            files: vec![0, 1],
            why: "it failed its check".into(),
        },
        Step::KeepAside {
            files: vec![2],
            why: "another copy of the same song was downloaded".into(),
        },
    ];
    let mut record = RunJournal {
        version: RUN_JOURNAL_VERSION,
        run_id: "run1".into(),
        machine_id: "m".into(),
        download_id: String::new(),
        links: vec!["L".into()],
        history_id: None,
        first_started_at: SystemTime::UNIX_EPOCH,
        staging_dir: r.at(&format!("{STAGING}/run1")),
        library_identity: identity_or_unknown(&r.at("lib")),
        same_drive: false,
        library_root: r.at("lib"),
        state: RunState::Processing,
        plan: None,
        files: Vec::new(),
        records_updated: false,
    };
    set_plan(&mut record, PublishPlan { steps, ask: None }, &staged).unwrap();
    record
}

#[test]
fn the_publisher_hands_a_failed_song_and_its_sides_to_the_list() {
    let r = Rig::new();
    let mut record = run_with_a_failed_song(&r);
    let data = r.at("data");
    let lock = RunLock::try_take(&r.at("records"), "run1")
        .unwrap()
        .unwrap();
    let out = r.publisher(Some(&data), |p| p.run(&mut record, &lock).unwrap());
    let RunResult::Done(out) = out else {
        panic!("blocked")
    };
    assert_eq!(out.kept.len(), 2);
    let songs = r.songs();
    assert_eq!(songs.len(), 1);
    assert_eq!(songs[0].files.len(), 2);
    for (i, rel) in [SONG, WORDS].into_iter().enumerate() {
        let at = songs[0].folder.join(rel);
        assert_eq!(
            record.files[i].result,
            FileResult::KeptAside { at: at.clone() }
        );
        assert!(at.is_file());
    }
    // The spare copy is not a failed song: it stays in the run folder.
    assert_eq!(r.read(&format!("{STAGING}/run1/A/B/02 T.m4a")), "spare");
    assert_eq!(record.state, RunState::PublishedWithLeft);
    assert!(!r.at(&format!("lib/{SONG}")).exists());
}

#[test]
fn a_list_naming_something_outside_its_folders_is_not_acted_on() {
    let r = Rig::new();
    r.keep_song();
    let outside = r.write("mine.txt", "mine");
    let text = r
        .read("data/failed-songs.json")
        .replace(WORDS, "../../../../mine.txt");
    r.write("data/failed-songs.json", &text);
    assert!(list(&r.at("data")).is_err());
    assert!(outside.is_file());
}
