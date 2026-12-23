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

    fn keep_files(&self, files: Vec<Source>) -> Vec<Result<PathBuf, Refused>> {
        self.keep_recording(&self.store, files)
    }

    fn keep_recording(
        &self,
        records: &dyn pubs::WriteJournal,
        files: Vec<Source>,
    ) -> Vec<Result<PathBuf, Refused>> {
        keep(&Keep {
            data_dir: &self.at("data"),
            locks_dir: &self.at("records"),
            staging_root: &self.at(STAGING),
            records,
            id: "run1-0011".into(),
            run_id: "run1".into(),
            library_root: &self.at("lib"),
            link: "https://music.apple.com/x".into(),
            single_song: false,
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
                    skip: &|_| false,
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
    let song = r.source(SONG, "broken");
    std::fs::remove_file(&song.path).unwrap();
    std::fs::create_dir(&song.path).unwrap();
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

/// Keeps a song and leaves a record of a move into the library that had
/// not yet moved anything, as a stop would.
fn with_a_move_planned(r: &Rig) -> KeptSong {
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
        check_tries: 0,
        loudness_covered: 0,
        single_song: false,
        loudness_not_wanted: false,
    };
    set_plan(&mut record, PublishPlan { steps, ask: None }, &staged).unwrap();
    record.save(&r.at("records")).unwrap();
    song
}

#[test]
fn a_move_into_the_library_that_stopped_after_the_song_is_finished_without_a_check() {
    let r = Rig::new();
    let song = with_a_move_planned(&r);
    std::fs::create_dir_all(r.at("lib/A/B")).unwrap();
    std::fs::rename(song.folder.join(SONG), r.at(&format!("lib/{SONG}"))).unwrap();
    let report = r.start_with(
        DAY,
        &|_, _| panic!("checked again"),
        pubs::TrashKind::Available,
        true,
    );
    assert_eq!(report.published, vec![PathBuf::from(SONG)]);
    assert_eq!(r.read(&format!("lib/{WORDS}")), "words");
    assert!(r.songs().is_empty());
}

#[test]
fn a_song_that_now_fails_is_never_published_from_an_old_plan() {
    let r = Rig::new();
    let song = with_a_move_planned(&r);
    for left in [2, 1] {
        let report = r.start(DAY, Check::Failed);
        assert!(report.published.is_empty());
        assert_eq!(r.songs()[0].runs_left, left);
    }
    assert!(!r.at(&format!("lib/{SONG}")).exists());
    assert!(!RunJournal::path_in(&r.at("records"), &song.id).exists());
}

#[test]
fn a_move_that_does_not_happen_leaves_no_plan_behind() {
    let r = Rig::new();
    r.keep_song();
    let id = r.songs()[0].id.clone();
    // A file where the album's folder should go.
    r.write("lib/A", "in the way");
    let report = r.start(DAY, Check::Passed);
    assert!(report.published.is_empty());
    assert_eq!(r.songs()[0].files.len(), 2);
    assert!(!RunJournal::path_in(&r.at("records"), &id).exists());
}

#[test]
fn the_thirty_days_run_from_the_third_failed_try() {
    let r = Rig::new();
    let kept = r.keep_song();
    // Seldom opened: kept long before the tries are over.
    for day in [10, 20, 40] {
        let report = r.start(day * DAY, Check::Failed);
        assert!(report.trashed.is_empty(), "day {day}");
    }
    let report = r.start(69 * DAY, Check::Failed);
    assert!(report.trashed.is_empty() && kept[0].is_file());
    let report = r.start(70 * DAY, Check::Failed);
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
        records: &r.store,
        id: "run1-0011".into(),
        run_id: "run1".into(),
        library_root: &r.at("lib"),
        link: String::new(),
        single_song: false,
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
        check_tries: 0,
        loudness_covered: 0,
        single_song: false,
        loudness_not_wanted: false,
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

/// Records the publishes asked for, and keeps them like any record store.
struct Spy<'a>(&'a WriteStore, Cell<usize>);

impl pubs::WriteJournal for Spy<'_> {
    fn save(&self, record: &pubs::WriteRecord) -> io::Result<()> {
        self.1.set(self.1.get() + 1);
        self.0.save(record)
    }
    fn remove(&self, id: &str) -> io::Result<()> {
        self.0.remove(id)
    }
    fn records(&self) -> io::Result<Vec<pubs::WriteRecord>> {
        self.0.records()
    }
}

#[test]
fn keeping_is_given_the_record_store_a_limited_drive_needs() {
    let r = Rig::new();
    let spy = Spy(&r.store, Cell::new(0));
    let files = vec![r.source(SONG, "broken")];
    assert!(r.keep_recording(&spy, files)[0].is_ok());
    assert_eq!(spy.1.get(), 1);
}

#[test]
fn another_song_is_never_added_to_an_entry() {
    let r = Rig::new();
    r.keep_song();
    let other = r.source("A/B/02 T.m4a", "broken");
    let path = other.path.clone();
    let result = keep(&Keep {
        data_dir: &r.at("data"),
        locks_dir: &r.at("records"),
        staging_root: &r.at(STAGING),
        records: &r.store,
        id: "run1-0011".into(),
        run_id: "run1".into(),
        library_root: &r.at("lib"),
        link: String::new(),
        single_song: false,
        song_id: None,
        now: 0,
        files: vec![other],
    });
    assert!(result.is_err());
    assert!(path.is_file());
    assert_eq!(r.songs()[0].files.len(), 2);
}

#[test]
fn a_second_song_in_an_entry_is_never_published() {
    let r = Rig::new();
    r.keep_song();
    let folder = r.songs()[0].folder.clone();
    std::fs::write(folder.join("A/B/02 T.m4a"), "not checked").unwrap();
    change_list(&r.at("data"), |songs| {
        songs[0].files.push(KeptFile {
            rel: "A/B/02 T.m4a".into(),
            len: 11,
            sha256: String::new(),
        });
    })
    .unwrap();
    let report = r.start(DAY, Check::Passed);
    assert!(report.published.is_empty());
    assert!(!r.at("lib/A/B/02 T.m4a").exists());
    assert_eq!(r.songs()[0].files.len(), 3);
}

#[test]
fn keeping_again_never_delists_a_kept_file_that_changed_or_has_no_fingerprint() {
    for blank in [false, true] {
        let r = Rig::new();
        let mut files = vec![r.source(SONG, "broken"), r.source(WORDS, "words")];
        if blank {
            files[0].sha256 = String::new();
        }
        let first = r.keep_files(files.clone());
        if !blank {
            // A repair changed it where it is kept.
            std::fs::write(first[0].as_ref().unwrap(), "repaired").unwrap();
        }
        let again = r.keep_files(files);
        assert_eq!(again, first, "blank: {blank}");
        assert_eq!(r.songs()[0].files.len(), 2, "blank: {blank}");
    }
}

#[test]
fn what_is_listed_follows_a_repair() {
    let r = Rig::new();
    r.keep_song();
    r.start_with(
        DAY,
        &|_, path| {
            std::fs::write(path, "half repaired").unwrap();
            Check::Failed
        },
        pubs::TrashKind::Available,
        true,
    );
    let song = r.songs()[0].clone();
    assert_eq!(song.files[0].len, 13);
    assert_eq!(
        song.files[0].sha256,
        fingerprint(&song.folder.join(SONG)).unwrap()
    );
}

#[test]
fn side_files_are_still_kept_after_their_song_has_left_the_run_folder() {
    let r = Rig::new();
    let song = r.source(SONG, "broken");
    assert!(r.keep_files(vec![song.clone()])[0].is_ok());
    // It goes into the library before its side file was handed over.
    r.start(DAY, Check::Passed);
    assert!(r.songs().is_empty());
    let words = r.source(WORDS, "words");
    let answers = r.keep_files(vec![song, words]);
    assert!(answers[0].is_err());
    assert_eq!(
        std::fs::read_to_string(answers[1].as_ref().unwrap()).unwrap(),
        "words"
    );
    assert_eq!(r.songs()[0].files.len(), 1);
}

#[test]
fn a_refusal_that_would_not_change_is_left_and_not_tried_for_ever() {
    let r = Rig::new();
    let mut record = run_with_a_failed_song(&r);
    // The song's lyrics can never take their kept name.
    let data = r.at("data");
    let theirs: String = "another file".into();
    let lock = RunLock::try_take(&r.at("records"), "run1")
        .unwrap()
        .unwrap();
    let id = {
        use sha2::{Digest, Sha256};
        let hex: String = Sha256::digest(SONG.as_bytes())
            .iter()
            .take(4)
            .map(|b| format!("{b:02x}"))
            .collect();
        format!("run1-{hex}")
    };
    r.write(&format!("{STAGING}/kept/{id}/{WORDS}"), &theirs);
    r.publisher(Some(&data), |p| p.run(&mut record, &lock).unwrap());
    assert!(
        matches!(record.files[1].result, FileResult::Left { .. }),
        "{:?}",
        record.files[1].result
    );
    assert_eq!(record.state, RunState::PublishedWithLeft);
    assert_eq!(r.read(&format!("{STAGING}/kept/{id}/{WORDS}")), theirs);
    assert_eq!(r.read(&format!("{STAGING}/run1/{WORDS}")), "words");
}

#[test]
fn a_kept_song_waits_while_its_download_is_still_handing_files_over() {
    let r = Rig::new();
    r.keep_song();
    let mut run = waiting_run(&r);
    run.state = RunState::Publishing;
    run.save(&r.at("records")).unwrap();
    let report = r.start_with(
        DAY,
        &|_, _| panic!("looked at too soon"),
        pubs::TrashKind::Available,
        true,
    );
    assert_eq!(report.lines.len(), 1);
    assert!(!r.at(&format!("lib/{SONG}")).exists());
    run.state = RunState::PublishedWithLeft;
    run.save(&r.at("records")).unwrap();
    assert_eq!(r.start(DAY, Check::Passed).published.len(), 1);
}

/// A bare record of the run the kept song came from.
fn run_with_a_failed_song_record(r: &Rig) -> RunJournal {
    RunJournal {
        version: RUN_JOURNAL_VERSION,
        run_id: "run1".into(),
        machine_id: "m".into(),
        download_id: String::new(),
        links: Vec::new(),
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
        check_tries: 0,
        loudness_covered: 0,
        single_song: false,
        loudness_not_wanted: false,
    }
}

#[test]
fn two_failed_songs_with_the_same_bytes_are_kept_and_checked_apart() {
    let r = Rig::new();
    let songs = ["A/B/01 S.m4a", "A/B/02 T.m4a"];
    let staged: Vec<StagedFile> = songs
        .iter()
        .map(|rel| {
            r.write(&format!("{STAGING}/run1/{rel}"), "same damage");
            StagedFile {
                rel: rel.into(),
                kind: Kind::Media {
                    id: Some((*rel).to_string()),
                    advisory: crate::services::download_queue::staging::plan::Advisory::None,
                    format: "lossless".into(),
                },
                verdict: SavedVerdict::Failed,
            }
        })
        .collect();
    let steps = (0..2)
        .map(|i| Step::KeepAside {
            files: vec![i],
            why: "it failed its check".into(),
        })
        .collect();
    let mut record = run_with_a_failed_song_record(&r);
    set_plan(&mut record, PublishPlan { steps, ask: None }, &staged).unwrap();
    let data = r.at("data");
    let lock = RunLock::try_take(&r.at("records"), "run1")
        .unwrap()
        .unwrap();
    r.publisher(Some(&data), |p| p.run(&mut record, &lock).unwrap());
    assert_eq!(r.songs().len(), 2);
    r.start_with(
        DAY,
        &|song, _| {
            if song.media == Path::new(songs[0]) {
                Check::Passed
            } else {
                Check::Failed
            }
        },
        pubs::TrashKind::Available,
        true,
    );
    assert!(r.at(&format!("lib/{}", songs[0])).is_file());
    assert!(!r.at(&format!("lib/{}", songs[1])).exists());
    assert_eq!(r.songs().len(), 1);
}

#[test]
fn a_move_stopped_before_it_moved_anything_leaves_no_plan_behind() {
    let r = Rig::new();
    r.keep_song();
    let id = r.songs()[0].id.clone();
    crate::services::download_queue::staging::publish::stop_before_changes(true);
    let report = r.start(DAY, Check::Passed);
    crate::services::download_queue::staging::publish::stop_before_changes(false);
    assert!(report.published.is_empty());
    assert_eq!(r.songs()[0].files.len(), 2);
    assert!(!RunJournal::path_in(&r.at("records"), &id).exists());
}

#[test]
fn a_file_listed_earlier_stays_listed_even_when_nothing_is_found() {
    let r = Rig::new();
    let files = vec![r.source(SONG, "broken"), r.source(WORDS, "words")];
    for kept in r.keep_files(files.clone()) {
        std::fs::remove_file(kept.unwrap()).unwrap();
    }
    assert!(r.keep_files(files).iter().all(Result::is_err));
    assert_eq!(r.songs()[0].files.len(), 2);
}

#[test]
fn a_side_file_already_moved_does_not_carry_the_song_in_unchecked() {
    let r = Rig::new();
    let song = with_a_move_planned(&r);
    let mut record = RunJournal::load(&r.at("records"), &song.id)
        .unwrap()
        .unwrap();
    record.state = RunState::Publishing;
    let words = record
        .files
        .iter_mut()
        .find(|f| f.staged == Path::new(WORDS))
        .unwrap();
    words.result = FileResult::Moved { to: WORDS.into() };
    record.save(&r.at("records")).unwrap();
    std::fs::create_dir_all(r.at("lib/A/B")).unwrap();
    std::fs::rename(song.folder.join(WORDS), r.at(&format!("lib/{WORDS}"))).unwrap();
    let report = r.start(DAY, Check::Failed);
    assert!(report.published.is_empty());
    assert!(!r.at(&format!("lib/{SONG}")).exists());
    assert_eq!(r.songs()[0].files.len(), 1);
    assert_eq!(r.songs()[0].runs_left, 2);
}

/// A record of the run in which the kept song's file is still to be handed
/// over.
fn waiting_run(r: &Rig) -> RunJournal {
    let mut run = run_with_a_failed_song_record(r);
    r.write(&format!("{STAGING}/run1/{SONG}"), "broken");
    let staged = [StagedFile {
        rel: SONG.into(),
        kind: Kind::Other,
        verdict: SavedVerdict::Failed,
    }];
    let steps = vec![Step::KeepAside {
        files: vec![0],
        why: "it failed its check".into(),
    }];
    set_plan(&mut run, PublishPlan { steps, ask: None }, &staged).unwrap();
    std::fs::remove_file(r.at(&format!("{STAGING}/run1/{SONG}"))).unwrap();
    run
}

#[test]
fn a_record_that_will_never_change_does_not_hold_a_kept_song_back() {
    for case in ["damaged", "version", "machine", "settled"] {
        let r = Rig::new();
        r.keep_song();
        let mut run = waiting_run(&r);
        run.state = RunState::Publishing;
        match case {
            "version" => run.version += 1,
            "machine" => run.machine_id = "another".into(),
            // Held open by something else; these files are dealt with.
            "settled" => run.files[0].result = FileResult::KeptAside { at: SONG.into() },
            _ => {}
        }
        run.save(&r.at("records")).unwrap();
        if case == "damaged" {
            std::fs::write(RunJournal::path_in(&r.at("records"), "run1"), "{").unwrap();
        }
        assert_eq!(r.start(DAY, Check::Passed).published.len(), 1, "{case}");
    }
}

/// The record of a planned move, stopped with the song `started` and copied
/// into the library while still in the kept folder.
fn with_both_places(r: &Rig) -> KeptSong {
    let song = with_a_move_planned(r);
    let mut record = RunJournal::load(&r.at("records"), &song.id)
        .unwrap()
        .unwrap();
    record.state = RunState::Publishing;
    for file in &mut record.files {
        file.started = true;
    }
    record.save(&r.at("records")).unwrap();
    std::fs::create_dir_all(r.at("lib/A/B")).unwrap();
    std::fs::copy(song.folder.join(SONG), r.at(&format!("lib/{SONG}"))).unwrap();
    song
}

#[test]
fn a_song_already_copied_into_the_library_is_not_forgotten() {
    let r = Rig::new();
    let song = with_both_places(&r);
    let report = r.start_with(
        DAY,
        &|_, _| panic!("it is already in the library"),
        pubs::TrashKind::Available,
        true,
    );
    assert_eq!(report.published, vec![PathBuf::from(SONG)]);
    assert!(!song.folder.join(SONG).exists());
    assert!(!r.at("lib/A/B/01 S (2).m4a").exists());
}

#[test]
fn a_library_that_cannot_be_looked_at_keeps_the_old_record() {
    let r = Rig::new();
    let song = with_both_places(&r);
    // A file where the album's folder was: it cannot be listed.
    std::fs::remove_dir_all(r.at("lib/A/B")).unwrap();
    r.write("lib/A/B", "in the way");
    r.start_with(
        DAY,
        &|_, _| panic!("it may be in the library"),
        pubs::TrashKind::Available,
        true,
    );
    assert!(RunJournal::path_in(&r.at("records"), &song.id).exists());
    assert_eq!(r.songs()[0].runs_left, 3);
}

#[test]
fn a_publish_stopped_with_the_library_unreadable_keeps_its_record() {
    let r = Rig::new();
    r.keep_song();
    let id = r.songs()[0].id.clone();
    let album = r.at("lib/A/B");
    // As a failed move with the album folder gone bad: what reached the
    // library cannot be told.
    crate::services::download_queue::staging::publish::stop_before_a_change(move || {
        std::fs::remove_dir_all(&album).unwrap();
        std::fs::write(&album, "in the way").unwrap();
    });
    r.start(DAY, Check::Passed);
    crate::services::download_queue::staging::publish::stop_before_changes(false);
    assert!(RunJournal::path_in(&r.at("records"), &id).exists());
}

#[test]
fn another_file_at_the_kept_name_is_not_listed_as_ours() {
    let r = Rig::new();
    let files = vec![r.source(SONG, "broken"), r.source(WORDS, "words")];
    let words = format!("{STAGING}/kept/run1-0011/{WORDS}");
    r.write(&words, "somebody else's");
    let answers = r.keep_files(files);
    assert!(answers[1].is_err());
    assert_eq!(r.songs()[0].files.len(), 1);
    r.start(DAY, Check::Passed);
    assert!(!r.at(&format!("lib/{WORDS}")).exists());
    assert_eq!(r.read(&words), "somebody else's");
    assert_eq!(r.read(&format!("{STAGING}/run1/{WORDS}")), "words");
}

/// Writes the kept song's move record so that it cannot be read.
fn spoil(r: &Rig, song: &KeptSong, newer: bool) {
    let path = RunJournal::path_in(&r.at("records"), &song.id);
    let text = if newer {
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        value["version"] = (RUN_JOURNAL_VERSION + 1).into();
        value.to_string()
    } else {
        "{".to_string()
    };
    std::fs::write(path, text).unwrap();
}

#[test]
fn a_move_record_under_an_old_machine_name_is_taken_over() {
    let r = Rig::new();
    let song = with_both_places(&r);
    let mut record = RunJournal::load(&r.at("records"), &song.id)
        .unwrap()
        .unwrap();
    record.machine_id = "the old name".into();
    record.save(&r.at("records")).unwrap();
    let report = r.start_with(
        DAY,
        &|_, _| panic!("it is already in the library"),
        pubs::TrashKind::Available,
        true,
    );
    assert_eq!(report.published, vec![PathBuf::from(SONG)]);
    assert!(!song.folder.join(SONG).exists());
}

#[test]
fn an_unreadable_move_record_does_not_hold_back_a_song_not_in_the_library() {
    for newer in [false, true] {
        let r = Rig::new();
        let song = with_a_move_planned(&r);
        spoil(&r, &song, newer);
        let report = r.start(DAY, Check::Passed);
        assert_eq!(report.published.len(), 1, "newer: {newer}");
    }
}

#[test]
fn an_unreadable_move_record_with_the_song_in_the_library_counts_as_published() {
    let r = Rig::new();
    let song = with_both_places(&r);
    // Under a number, as a taken name would have given it.
    let there = r.at("lib/A/B/01 S (2).m4a");
    std::fs::rename(r.at(&format!("lib/{SONG}")), &there).unwrap();
    spoil(&r, &song, false);
    let never = |_: &KeptSong, _: &Path| -> Check { panic!("it is already in the library") };
    r.start_with(DAY, &never, pubs::TrashKind::Available, true);
    assert!(r.songs()[0].published);
    assert!(!r.at(&format!("lib/{SONG}")).exists());
    assert!(song.folder.join(SONG).is_file(), "nothing is removed");
    let report = r.start_with(31 * DAY, &never, pubs::TrashKind::Available, true);
    assert_eq!(report.trashed.len(), 2);
}

#[test]
fn an_unreadable_move_record_waits_while_the_library_cannot_be_looked_at() {
    let r = Rig::new();
    let song = with_a_move_planned(&r);
    spoil(&r, &song, false);
    std::fs::create_dir_all(r.at("lib/A")).unwrap();
    r.write("lib/A/B", "in the way");
    r.start_with(
        DAY,
        &|_, _| panic!("it may be in the library"),
        pubs::TrashKind::Available,
        true,
    );
    assert!(RunJournal::path_in(&r.at("records"), &song.id).exists());
    assert_eq!(r.songs()[0].runs_left, 3);
}

#[test]
fn a_temporary_copy_or_another_kind_of_file_is_not_the_song() {
    for name in [".meedya-save-0a1b-2c3d.tmp", "._01 S.m4a", "01 S.m4a.part"] {
        let r = Rig::new();
        let song = with_a_move_planned(&r);
        std::fs::create_dir_all(r.at("lib/A/B")).unwrap();
        std::fs::copy(song.folder.join(SONG), r.at("lib/A/B").join(name)).unwrap();
        spoil(&r, &song, false);
        let report = r.start(DAY, Check::Passed);
        assert_eq!(report.published.len(), 1, "{name}");
        assert!(r.at(&format!("lib/{SONG}")).is_file(), "{name}");
    }
}

#[test]
fn a_cloud_only_file_of_the_same_size_does_not_hold_the_song() {
    for gone_from_kept in [false, true] {
        let r = Rig::new();
        let song = with_both_places(&r);
        spoil(&r, &song, false);
        if gone_from_kept {
            std::fs::remove_file(song.folder.join(SONG)).unwrap();
        }
        CLOUD_ONLY.with(|c| {
            c.borrow_mut()
                .push(r.at("lib").join("A/B").join("01 S.m4a"))
        });
        r.start(DAY, Check::Failed);
        CLOUD_ONLY.with(|c| c.borrow_mut().clear());
        assert!(
            !RunJournal::path_in(&r.at("records"), &song.id).exists(),
            "gone: {gone_from_kept}"
        );
        if !gone_from_kept {
            assert_eq!(r.songs()[0].runs_left, 2);
        }
    }
}

#[test]
fn a_song_gone_without_a_fingerprint_does_not_wait_on_its_record() {
    let r = Rig::new();
    let song = with_a_move_planned(&r);
    spoil(&r, &song, false);
    change_list(&r.at("data"), |songs| songs[0].files[0].sha256.clear()).unwrap();
    std::fs::remove_file(song.folder.join(SONG)).unwrap();
    r.start(DAY, Check::Failed);
    assert!(r.songs()[0].files.iter().all(|f| f.rel != Path::new(SONG)));
}
