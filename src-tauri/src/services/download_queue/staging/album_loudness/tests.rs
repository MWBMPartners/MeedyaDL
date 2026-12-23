// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Paths are compared as paths, never as text: Windows joins with "\".

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use meedya_core::metadata::{publish as pubs, SaveSettings};

use super::*;
use crate::services::download_queue::staging::journal::{
    records_dir, FileProgress, RUN_JOURNAL_VERSION,
};
use crate::services::download_queue::staging::plan::{Advisory, Kind, SavedVerdict};
use crate::services::held_files::{self, WriteStore, RECORDS_FILE};
use crate::services::metadata_tag_service::test_support::minimal_alac;

const ALBUM: &str = "100";

struct Rig {
    dir: tempfile::TempDir,
    tools: Tools,
    /// Songs measured, by file name.
    measured: Arc<Mutex<Vec<String>>>,
    single_song: bool,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        for d in ["lib", "data"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        let store: &'static WriteStore =
            Box::leak(Box::new(WriteStore::new(data.join(RECORDS_FILE))));
        let _ = pubs::recover_all(
            &SaveSettings::default(),
            store,
            &held_files::recovery_settings(store),
        );
        let notes = Box::leak(Box::new(tag_save::Store::at(&dir.path().join("notes"))));
        let measured: Arc<Mutex<Vec<String>>> = Arc::default();
        let seen = measured.clone();
        // Set by measuring a song named "moves": the songs named "later" are
        // in the cloud from then on.
        let moved = Arc::new(AtomicBool::new(false));
        let gone = moved.clone();
        let tools = Tools {
            data_dir: data,
            store,
            notes,
            say: Box::new(|_| {}),
            still_busy: Box::new(|| {}),
            check: Box::new(|_| SavedVerdict::Passed),
            loudness: Some(AlbumGain {
                reference_level: -18.0,
                prevent_clipping: false,
                measure: Box::new(move |path, _| {
                    seen.lock().unwrap().push(name(path));
                    if name(path).contains("moves") {
                        moved.store(true, Ordering::SeqCst);
                    }
                    if name(path).contains("broken") {
                        return Err("no sound".into());
                    }
                    Ok((-12.0, 0.5))
                }),
                cloud_only: Box::new(move |path| {
                    name(path).contains("cloud")
                        || (name(path).contains("later") && gone.load(Ordering::SeqCst))
                }),
            }),
        };
        Self {
            dir,
            tools,
            measured,
            single_song: false,
        }
    }

    fn lib(&self) -> PathBuf {
        self.dir.path().join("lib")
    }

    /// A song of the album numbered `album` (none when empty), at `rel`.
    fn song(&self, rel: &str, album: &str) -> PathBuf {
        let path = rel.split('/').fold(self.lib(), |p, part| p.join(part));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        minimal_alac(&path, 16, 44_100);
        if !album.is_empty() {
            set(&path, "MeedyaMeta", "AppleMusicAlbumId", album);
        }
        path
    }

    /// The loudness step for a run that moved `songs` in.
    fn run(&self, songs: &[&PathBuf], covered: u32) -> (Vec<String>, RunJournal) {
        let (outcome, journal) = self.run_halting(songs, covered, &|| Halt::No);
        (outcome.lines, journal)
    }

    fn run_halting(
        &self,
        songs: &[&PathBuf],
        covered: u32,
        halt: &dyn Fn() -> Halt,
    ) -> (Outcome, RunJournal) {
        let records = records_dir(&self.tools.data_dir);
        let files = songs
            .iter()
            .map(|to| {
                let to = to.strip_prefix(self.lib()).unwrap().to_path_buf();
                FileProgress {
                    staged: to.clone(),
                    len: 0,
                    identity: (0, 0),
                    sha256: String::new(),
                    facts: None,
                    verdict: SavedVerdict::Passed,
                    kind: Kind::Media {
                        id: None,
                        advisory: Advisory::None,
                        format: String::new(),
                    },
                    wanted: to.clone(),
                    replaces: None,
                    started: true,
                    discarding: None,
                    result: FileResult::Moved { to },
                }
            })
            .collect();
        let mut journal = RunJournal {
            version: RUN_JOURNAL_VERSION,
            run_id: "aaaa1111".into(),
            machine_id: "m".into(),
            download_id: "d".into(),
            links: Vec::new(),
            history_id: None,
            first_started_at: SystemTime::now(),
            staging_dir: self.dir.path().join("run"),
            library_root: self.lib(),
            library_identity: (0, 0),
            same_drive: true,
            state: RunState::Published,
            plan: None,
            files,
            records_updated: true,
            check_tries: 0,
            loudness_covered: covered,
            single_song: self.single_song,
        };
        let lock = RunLock::try_take(&records, "aaaa1111").unwrap().unwrap();
        let outcome = run(&self.tools, &records, &mut journal, &lock, halt);
        (outcome, journal)
    }
}

fn set(path: &Path, mean: &'static str, key: &'static str, value: &str) {
    let mut tag = Tag::read_from_path(path).unwrap();
    tag.set_data(
        FreeformIdent::new_static(mean, key),
        Data::Utf8(value.to_string()),
    );
    tag.write_to_path(path).unwrap();
}

fn read(path: &Path, key: &'static str) -> Option<String> {
    let tag = Tag::read_from_path(path).unwrap();
    let found = tag
        .strings_of(&FreeformIdent::new_static("com.apple.iTunes", key))
        .next()
        .map(str::to_string);
    found
}

fn album_gain(path: &Path) -> Option<String> {
    read(path, "replaygain_album_gain")
}

/// -18 minus -12.
const NEW_GAIN: &str = "-6.00 dB";

#[test]
fn one_new_song_in_an_album_updates_the_whole_of_it() {
    let rig = Rig::new();
    let old = rig.song("A/B/Disc 1/01.m4a", ALBUM);
    set(
        &old,
        "com.apple.iTunes",
        "replaygain_track_gain",
        "-1.00 dB",
    );
    set(
        &old,
        "com.apple.iTunes",
        "replaygain_album_gain",
        "-1.00 dB",
    );
    // Proven by the engine's own album number only.
    let engine = rig.song("A/B/Disc 1/02.m4a", "");
    let mut tag = Tag::read_from_path(&engine).unwrap();
    tag.set_data(mp4ameta::Fourcc(*b"plID"), Data::BeSigned(vec![0, 100]));
    tag.write_to_path(&engine).unwrap();
    let new = rig.song("A/B/Disc 2/01.m4a", ALBUM);
    let other = rig.song("A/B/Disc 1/09.m4a", "200");
    let before = std::fs::read(&other).unwrap();

    let (lines, journal) = rig.run(&[&new], 0);

    assert_eq!(lines, Vec::<String>::new());
    for song in [&old, &engine, &new] {
        assert_eq!(album_gain(song).as_deref(), Some(NEW_GAIN));
        assert_eq!(
            read(song, "replaygain_album_peak").as_deref(),
            Some("0.500000")
        );
    }
    // Album values only.
    assert_eq!(
        read(&old, "replaygain_track_gain").as_deref(),
        Some("-1.00 dB")
    );
    assert_eq!(read(&new, "replaygain_track_gain"), None);
    assert_eq!(std::fs::read(&other).unwrap(), before);
    assert_eq!(rig.measured.lock().unwrap().len(), 3);
    assert_eq!(journal.loudness_covered, 1);
}

#[test]
fn a_cloud_only_song_leaves_the_whole_album_as_it_was() {
    let rig = Rig::new();
    let old = rig.song("A/01.m4a", ALBUM);
    let cloud = rig.song("A/02 cloud.m4a", ALBUM);
    let new = rig.song("A/03.m4a", ALBUM);
    let before: Vec<_> = [&old, &cloud, &new]
        .map(|p| std::fs::read(p).unwrap())
        .into();
    let (lines, _) = rig.run(&[&new], 0);
    assert_eq!(lines.len(), 1);
    assert!(rig.measured.lock().unwrap().is_empty());
    for (path, bytes) in [&old, &cloud, &new].into_iter().zip(before) {
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn nothing_is_changed_when_the_album_cannot_be_told_or_measured() {
    for (name, album) in [("A/00.m4a", ""), ("A/00 broken.m4a", ALBUM)] {
        let rig = Rig::new();
        let odd = rig.song(name, album);
        let new = rig.song("A/03.m4a", ALBUM);
        let (lines, _) = rig.run(&[&new], 0);
        assert_eq!(lines.len(), 1, "{name}");
        assert_eq!((album_gain(&odd), album_gain(&new)), (None, None), "{name}");
    }
}

#[test]
fn switched_off_or_all_new_changes_nothing() {
    let mut rig = Rig::new();
    let a = rig.song("A/01.m4a", ALBUM);
    let b = rig.song("A/02.m4a", ALBUM);
    let (lines, journal) = rig.run(&[&a, &b], 0);
    assert!(lines.is_empty() && rig.measured.lock().unwrap().is_empty());
    assert_eq!(journal.loudness_covered, 2);

    rig.tools.loudness = None;
    let (lines, journal) = rig.run(&[&b], 0);
    assert!(lines.is_empty());
    assert_eq!(journal.loudness_covered, 0);
    assert_eq!((album_gain(&a), album_gain(&b)), (None, None));
}

#[test]
fn a_song_that_waits_or_was_made_for_another_target_is_left() {
    let rig = Rig::new();
    let other_target = rig.song("A/01.m4a", ALBUM);
    set(
        &other_target,
        "com.apple.iTunes",
        "replaygain_reference_loudness",
        "-23.00 LUFS",
    );
    let waiting = rig.song("A/02.m4a", ALBUM);
    let new = rig.song("A/03.m4a", ALBUM);
    let pending = serde_json::json!({ "checks": [{
        "download": "x", "path": waiting, "root": rig.lib(), "urls": [],
        "facts": tag_save::file_facts(&waiting).unwrap(), "runs_left": 1,
    }]});
    std::fs::write(
        rig.tools.data_dir.join("pending-repairs.json"),
        pending.to_string(),
    )
    .unwrap();
    let (lines, _) = rig.run(&[&new], 0);
    assert_eq!(lines.len(), 1);
    assert_eq!(
        (album_gain(&other_target), album_gain(&waiting)),
        (None, None)
    );
    assert_eq!(album_gain(&new).as_deref(), Some(NEW_GAIN));
}

#[test]
fn it_is_done_once_and_again_only_when_more_songs_arrive() {
    let rig = Rig::new();
    let a = rig.song("A/01.m4a", ALBUM);
    let b = rig.song("A/02.m4a", ALBUM);
    let (_, journal) = rig.run(&[&a], 1);
    assert!(rig.measured.lock().unwrap().is_empty());
    assert_eq!(journal.loudness_covered, 1);
    // A second song of the same download, moved in at a later try.
    rig.run(&[&a, &b], 1);
    assert_eq!(album_gain(&a).as_deref(), Some(NEW_GAIN));
    assert_eq!(album_gain(&b).as_deref(), Some(NEW_GAIN));
}

#[test]
fn a_link_to_one_song_changes_no_other_song() {
    let mut rig = Rig::new();
    let old = rig.song("A/01.m4a", ALBUM);
    let new = rig.song("A/02.m4a", ALBUM);
    rig.single_song = true;
    let (lines, _) = rig.run(&[&new], 0);
    assert!(lines.is_empty() && rig.measured.lock().unwrap().is_empty());
    assert_eq!((album_gain(&old), album_gain(&new)), (None, None));
}

#[test]
fn stopped_while_measuring_is_owed_later_or_dropped_for_a_cancel() {
    for (answer, unfinished, covered) in [(Halt::Later, true, 0), (Halt::Never, false, 1)] {
        let rig = Rig::new();
        let old = rig.song("A/01.m4a", ALBUM);
        let new = rig.song("A/02.m4a", ALBUM);
        let measured = rig.measured.clone();
        let halt = move || {
            if measured.lock().unwrap().is_empty() {
                Halt::No
            } else {
                answer
            }
        };
        let (outcome, journal) = rig.run_halting(&[&new], 0, &halt);
        assert_eq!(
            (outcome.unfinished, journal.loudness_covered),
            (unfinished, covered)
        );
        assert!(outcome.lines.is_empty());
        assert_eq!(rig.measured.lock().unwrap().len(), 1);
        assert_eq!((album_gain(&old), album_gain(&new)), (None, None));
    }
}

#[test]
fn the_target_loudness_is_named_only_where_none_was() {
    let rig = Rig::new();
    let named = rig.song("A/01.m4a", ALBUM);
    set(
        &named,
        "com.apple.iTunes",
        "REPLAYGAIN_REFERENCE_LOUDNESS",
        "-18.0 LUFS",
    );
    let new = rig.song("A/02.m4a", ALBUM);
    rig.run(&[&new], 0);
    assert_eq!(album_gain(&named).as_deref(), Some(NEW_GAIN));
    assert_eq!(read(&named, "replaygain_reference_loudness"), None);
    assert_eq!(
        read(&new, "replaygain_reference_loudness").as_deref(),
        Some("-18.00 LUFS")
    );
}

#[test]
fn one_album_that_cannot_be_measured_says_nothing_about_another() {
    let rig = Rig::new();
    let a_old = rig.song("A/01.m4a", ALBUM);
    let a_new = rig.song("A/02.m4a", ALBUM);
    let b_old = rig.song("A/03 broken.m4a", "200");
    let b_new = rig.song("A/04.m4a", "200");
    let (lines, _) = rig.run(&[&a_new, &b_new], 0);
    assert_eq!(album_gain(&a_old).as_deref(), Some(NEW_GAIN));
    assert_eq!((album_gain(&b_old), album_gain(&b_new)), (None, None));
    assert_eq!(lines.len(), 1);
    assert!(!lines[0].contains("No song there"), "{}", lines[0]);
}

#[test]
fn a_song_moved_to_the_cloud_while_measuring_is_not_opened() {
    let rig = Rig::new();
    let first = rig.song("A/01 moves.m4a", ALBUM);
    let second = rig.song("A/02 later.m4a", ALBUM);
    let (lines, _) = rig.run(&[&second], 0);
    assert_eq!(*rig.measured.lock().unwrap(), ["01 moves.m4a"]);
    assert_eq!(lines.len(), 1);
    assert_eq!((album_gain(&first), album_gain(&second)), (None, None));
}

/// As a start that finishes the move of a cancelled download finds it.
#[test]
fn a_run_marked_as_not_wanted_is_never_measured() {
    let rig = Rig::new();
    let old = rig.song("A/01.m4a", ALBUM);
    let new = rig.song("A/02.m4a", ALBUM);
    let records = records_dir(&rig.tools.data_dir);
    std::fs::create_dir_all(&records).unwrap();
    crate::services::download_queue::staging::journal::note_loudness_unwanted(&records, "aaaa1111")
        .unwrap();
    let (lines, _) = rig.run(&[&new], 0);
    assert!(lines.is_empty() && rig.measured.lock().unwrap().is_empty());
    assert_eq!((album_gain(&old), album_gain(&new)), (None, None));
}
