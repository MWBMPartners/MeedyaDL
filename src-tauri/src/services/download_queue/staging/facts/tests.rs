// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Tests for reading the planner's facts (#1448, unit 3).

use super::*;
use crate::services::download_queue::staging::plan::{plan_publish, PlanInput, Step};
use crate::services::metadata_tag_service::test_support::minimal_m4a_with_codec;
use mp4ameta::Data;

fn p(s: &str) -> PathBuf {
    PathBuf::from(s)
}

fn put(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// A lossless song with Apple Music number `id`.
fn song(root: &Path, rel: &str, id: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    minimal_m4a_with_codec(&path, b"alac");
    let mut tag = Tag::read_from_path(&path).unwrap();
    tag.set_data(
        FreeformIdent::new_static("MeedyaMeta", "AppleMusicSongId"),
        Data::Utf8(id.to_string()),
    );
    tag.write_to_path(&path).unwrap();
}

fn png(side: u32) -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    v.extend_from_slice(&13u32.to_be_bytes());
    v.extend_from_slice(b"IHDR");
    v.extend_from_slice(&side.to_be_bytes());
    v.extend_from_slice(&side.to_be_bytes());
    v.extend_from_slice(&[8, 6, 0, 0, 0]);
    v
}

fn go() -> AtomicBool {
    AtomicBool::new(false)
}

fn staged(run: &Path) -> Vec<StagedFile> {
    staged_files(run, &HashMap::new(), &go()).unwrap()
}

fn facts(library: &Path, staged: &[StagedFile]) -> Result<LibraryFacts, String> {
    library_files(library, staged, &AlbumSearch::any(2), &go(), &|_| true)
}

fn media(id: &str) -> Kind {
    Kind::Media {
        id: Some(id.into()),
        advisory: Advisory::None,
        format: "lossless".into(),
    }
}

/// Makes `dir` fail to be listed, even for the administrator.
struct Locked;
impl Locked {
    fn new(dir: PathBuf) -> Self {
        UNREADABLE.with(|u| u.borrow_mut().push(dir));
        Self
    }
}
impl Drop for Locked {
    fn drop(&mut self) {
        UNREADABLE.with(|u| u.borrow_mut().clear());
    }
}

#[test]
fn markers_locks_temporaries_and_working_folders_are_not_listed() {
    let run = tempfile::tempdir().unwrap();
    for name in [
        ".plexignore",
        ".ignore",
        ".nomedia",
        ".run.lock",
        ".DS_Store",
        "Thumbs.db",
        "desktop.ini",
        "A/B/._01 S.m4a",
        "A/B/.meedya-new-0123.tmp",
        "A/B/manifest.meedyadl.tmp",
        "A/B/01 S.part",
        "A/B/.meedyadl-partial-x.srt",
        ".MeedyaDL_temp.nosync/x.m4a",
        "A/.MeedyaDL_held.nosync/old.m4a",
    ] {
        put(run.path(), name, b"x");
    }
    put(run.path(), "A/B/01 S.m4a", b"x");
    put(run.path(), "A/B/manifest.meedyadl", b"x");
    assert_eq!(
        list_staged(run.path(), &go()).unwrap(),
        [p("A/B/01 S.m4a"), p("A/B/manifest.meedyadl")]
    );
}

#[test]
fn a_folder_that_cannot_be_read_is_an_error_not_an_empty_list() {
    let run = tempfile::tempdir().unwrap();
    put(run.path(), "A/B/01 S.m4a", b"x");
    {
        let _locked = Locked::new(run.path().join("A/B"));
        assert!(list_staged(run.path(), &go()).is_err());
        assert!(staged_files(run.path(), &HashMap::new(), &go()).is_err());
    }
    assert!(list_staged(&run.path().join("gone"), &go()).is_err());
    assert!(list_staged(run.path(), &AtomicBool::new(true)).is_err());

    let library = tempfile::tempdir().unwrap();
    let new = staged(run.path());
    assert!(facts(&library.path().join("gone"), &new).is_err());
    song(library.path(), "A/B/01 S.m4a", "1");
    for locked in ["", "A", "A/B"] {
        let _locked = Locked::new(library.path().join(locked));
        assert!(facts(library.path(), &new).is_err(), "{locked:?}");
    }
    assert!(facts(library.path(), &new).is_ok());
}

#[test]
fn each_file_is_told_apart_and_has_its_verdict() {
    let run = tempfile::tempdir().unwrap();
    let dir = run.path();
    song(dir, "A/B/01 S.m4a", "1");
    put(dir, "A/B/01 S.ttml", b"x");
    put(dir, "A/B/01 S.en.lrc", b"x");
    put(dir, "A/B/09 Gone.lrc", b"x");
    put(dir, "A/B/FrontCover.png", &png(10));
    put(dir, "A/B/Folder.jpg", b"not a picture");
    put(dir, "A/B/FrontCover.mp4", b"x");
    put(dir, "A/.ArtistSpotlightCover.mp4", b"x");
    put(dir, "A/B/notes.pdf", b"x");
    let verdicts = HashMap::from([(p("A/B/01 S.m4a"), SavedVerdict::Passed)]);
    let found = staged_files(dir, &verdicts, &go()).unwrap();
    let kind = |rel: &str| found.iter().find(|f| f.rel == p(rel)).unwrap().kind.clone();
    let side = Kind::Side {
        of: p("A/B/01 S.m4a"),
    };
    assert_eq!(kind("A/B/01 S.m4a"), media("1"));
    assert_eq!(kind("A/B/01 S.ttml"), side);
    assert_eq!(kind("A/B/01 S.en.lrc"), side);
    assert_eq!(kind("A/B/09 Gone.lrc"), Kind::Other);
    assert_eq!(kind("A/B/FrontCover.png"), Kind::Cover { pixels: 100 });
    assert_eq!(kind("A/B/Folder.jpg"), Kind::Other);
    assert_eq!(kind("A/B/FrontCover.mp4"), Kind::Other);
    assert_eq!(kind("A/.ArtistSpotlightCover.mp4"), Kind::ArtistLevel);
    assert_eq!(kind("A/B/notes.pdf"), Kind::Other);
    for f in &found {
        let passed = f.rel == p("A/B/01 S.m4a");
        assert_eq!(f.verdict == SavedVerdict::Passed, passed, "{:?}", f.rel);
    }
}

#[test]
fn a_format_that_cannot_be_told_is_left_unsure() {
    let run = tempfile::tempdir().unwrap();
    let path = run.path().join("01 S.m4a");
    // AAC with no label in its name: which AAC it is cannot be told.
    minimal_m4a_with_codec(&path, b"mp4a");
    let found = staged(run.path());
    assert!(matches!(&found[0].kind, Kind::Media { format, .. } if format.is_empty()));
}

#[test]
fn letter_case_and_accent_form_count_as_the_folder_that_is_there() {
    let run = tempfile::tempdir().unwrap();
    song(run.path(), "Beyonc\u{e9}/ALBUM/01 S.m4a", "1");
    let library = tempfile::tempdir().unwrap();
    put(library.path(), "Beyonce\u{301}/Album/other.txt", b"x");
    let found = facts(library.path(), &staged(run.path())).unwrap();
    assert_eq!(
        found.existing_folders[&p("Beyonc\u{e9}/ALBUM")],
        p("Beyonce\u{301}/Album")
    );
    assert_eq!(found.files[0].rel, p("Beyonce\u{301}/Album/other.txt"));
}

#[test]
fn an_album_under_another_name_keeps_it_and_two_of_them_give_the_usual_one() {
    let run = tempfile::tempdir().unwrap();
    song(run.path(), "A/B/01 S.m4a", "1");
    let new = staged(run.path());
    let library = tempfile::tempdir().unwrap();
    song(library.path(), "A/B (2020)/Disc 1/01 S.m4a", "1");
    song(library.path(), "A/Unrelated/01 T.m4a", "7");
    let found = facts(library.path(), &new).unwrap();
    assert_eq!(found.existing_folders[&p("A/B")], p("A/B (2020)"));

    song(library.path(), "A/B [Explicit]/01 S.m4a", "1");
    let found = facts(library.path(), &new).unwrap();
    assert!(found.existing_folders.is_empty(), "{found:?}");
    assert!(found.files.is_empty());
}

#[test]
fn disc_folders_follow_their_album() {
    let run = tempfile::tempdir().unwrap();
    song(run.path(), "A/B/Disc 2/01 S.m4a", "1");
    put(run.path(), "A/B/Cover.png", &png(10));
    let library = tempfile::tempdir().unwrap();
    song(library.path(), "A/B old/disc 2/01 S.m4a", "1");
    let found = facts(library.path(), &staged(run.path())).unwrap();
    assert_eq!(found.existing_folders[&p("A/B")], p("A/B old"));
    assert_eq!(
        found.existing_folders[&p("A/B/Disc 2")],
        p("A/B old/disc 2")
    );
    assert!(found
        .files
        .iter()
        .any(|f| f.rel == p("A/B old/disc 2/01 S.m4a")));
}

#[test]
fn a_cloud_only_file_is_never_opened_and_its_name_is_taken() {
    let run = tempfile::tempdir().unwrap();
    song(run.path(), "A/B/01 S.m4a", "1");
    put(run.path(), "A/B/Cover.png", &png(20));
    let library = tempfile::tempdir().unwrap();
    // Real, tagged files: if they were opened, they would be told apart.
    song(library.path(), "A/B/01 S.m4a", "1");
    put(library.path(), "A/B/Cover.png", &png(10));
    let new = staged(run.path());
    let found = library_files_with(
        library.path(),
        &new,
        &AlbumSearch::any(2),
        &go(),
        &|_| panic!("a cloud-only file was checked"),
        &|_| true,
    )
    .unwrap();
    assert_eq!(found.files.len(), 2);
    assert!(found.files.iter().all(|f| f.cloud_only && !f.passes_check));
    assert!(matches!(&found.files[0].kind, Kind::Media { id: None, .. }));
    assert_eq!(found.files[1].kind, Kind::Other);

    // Neither is a staged one.
    let unread = staged_files_with(run.path(), &HashMap::new(), &go(), &|_| true).unwrap();
    assert!(matches!(&unread[0].kind, Kind::Media { id: None, .. }));
}

#[test]
fn only_a_possible_duplicate_is_checked_and_the_plan_follows() {
    let run = tempfile::tempdir().unwrap();
    song(run.path(), "A/B/01 S.m4a", "1");
    let library = tempfile::tempdir().unwrap();
    song(library.path(), "A/B/01 S.m4a", "1");
    song(library.path(), "A/B/02 T.m4a", "2");
    let new = staged(run.path());
    for passes in [true, false] {
        let asked = std::cell::RefCell::new(Vec::new());
        let found = library_files(library.path(), &new, &AlbumSearch::any(2), &go(), &|path| {
            asked.borrow_mut().push(path.to_path_buf());
            passes
        })
        .unwrap();
        assert_eq!(*asked.borrow(), [library.path().join("A/B/01 S.m4a")]);
        let plan = plan_publish(&PlanInput {
            run_id: "r".into(),
            staged: new.clone(),
            library: found.files,
            existing_folders: found.existing_folders,
            overwrite: false,
        });
        assert_eq!(matches!(plan.steps[0], Step::Duplicate { .. }), passes);
    }
}

#[cfg(unix)]
#[test]
fn a_shortcut_is_listed_but_never_followed() {
    let elsewhere = tempfile::tempdir().unwrap();
    song(elsewhere.path(), "01 S.m4a", "1");
    let run = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), run.path().join("folder")).unwrap();
    std::os::unix::fs::symlink(
        elsewhere.path().join("01 S.m4a"),
        run.path().join("01 S.m4a"),
    )
    .unwrap();
    let found = staged(run.path());
    assert_eq!(found.len(), 2);
    assert!(matches!(&found[0].kind, Kind::Media { id: None, .. }));
    assert_eq!(found[1].kind, Kind::Other);
}
