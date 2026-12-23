// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Tests for reading the planner's facts (#1448, unit 3).

use super::*;
use crate::services::download_queue::staging::plan::{plan_publish, PlanInput, Step};
use crate::services::metadata_tag_service::test_support::{
    minimal_alac, minimal_m4a_with_codec, minimal_video,
};
use mp4ameta::{Data, Tag};

fn p(s: &str) -> PathBuf {
    PathBuf::from(s)
}

fn put(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

const CD: &str = "lossless-16bit-44100-2ch";

fn tag(path: &Path, name: &'static str, value: &str) {
    let mut tag = Tag::read_from_path(path).unwrap();
    tag.set_data(
        FreeformIdent::new_static("MeedyaMeta", name),
        Data::Utf8(value.to_string()),
    );
    tag.write_to_path(path).unwrap();
}

fn folder_for(root: &Path, rel: &str) -> PathBuf {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    path
}

/// A CD-quality lossless song with Apple Music number `id`.
fn song(root: &Path, rel: &str, id: &str) {
    let path = folder_for(root, rel);
    minimal_alac(&path, 16, 44_100);
    tag(&path, "AppleMusicSongId", id);
}

/// [`song`] that also says which album it is from.
fn song_of(root: &Path, rel: &str, id: &str, album: &str) {
    song(root, rel, id);
    tag(&root.join(rel), "AppleMusicAlbumId", album);
}

/// A video with Atmos sound and a picture of this size.
fn video(root: &Path, rel: &str, id: &str, width: u16, height: u16) {
    let path = folder_for(root, rel);
    minimal_video(&path, b"ec-3", width, height, u32::from(width) * 100);
    tag(&path, "AppleMusicSongId", id);
}

/// A whole PNG (header, data, end), each part with its check number.
fn png(side: u32) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        let mut crc = !0u32;
        for b in &out[start..] {
            crc ^= u32::from(*b);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
            }
        }
        out.extend_from_slice(&(!crc).to_be_bytes());
    }
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut header = side.to_be_bytes().to_vec();
    header.extend_from_slice(&side.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut v, b"IHDR", &header);
    chunk(&mut v, b"IDAT", &[1, 2, 3, 4]);
    chunk(&mut v, b"IEND", &[]);
    v
}

/// A PNG cut off part-way: its header still gives the size.
fn cut(side: u32) -> Vec<u8> {
    let mut v = png(side);
    v.truncate(v.len() - 15);
    v
}

fn go() -> AtomicBool {
    AtomicBool::new(false)
}

fn staged(run: &Path) -> Vec<StagedFile> {
    staged_files(run, &HashMap::new(), &go()).unwrap()
}

fn facts(library: &Path, run: &Path, staged: &[StagedFile]) -> Result<LibraryFacts, String> {
    library_files(library, run, staged, &AlbumSearch::any(2), &go(), &|_| true)
}

/// What the planner makes of `run` against `library`.
fn planned(library: &Path, run: &Path, passes: bool) -> (Vec<Step>, Vec<StagedFile>) {
    let new = staged(run);
    let found =
        library_files(library, run, &new, &AlbumSearch::any(2), &go(), &|_| passes).unwrap();
    let plan = plan_publish(&PlanInput {
        run_id: "r".into(),
        staged: new.clone(),
        library: found.files,
        existing_folders: found.existing_folders,
        overwrite: false,
    });
    (plan.steps, new)
}

/// The library folder staged `A/B` is given.
fn home(library: &Path, run: &Path) -> PathBuf {
    let found = facts(library, run, &staged(run)).unwrap();
    found
        .existing_folders
        .get(&p("A/B"))
        .cloned()
        .unwrap_or_else(|| p("A/B"))
}

fn media(id: &str) -> Kind {
    Kind::Media {
        id: Some(id.into()),
        advisory: Advisory::None,
        format: CD.into(),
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
    assert!(facts(&library.path().join("gone"), run.path(), &new).is_err());
    song(library.path(), "A/B/01 S.m4a", "1");
    for locked in ["", "A", "A/B"] {
        let _locked = Locked::new(library.path().join(locked));
        assert!(
            facts(library.path(), run.path(), &new).is_err(),
            "{locked:?}"
        );
    }
    assert!(facts(library.path(), run.path(), &new).is_ok());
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
        // The whole cover passes its own check.
        let passed = f.rel == p("A/B/01 S.m4a") || f.rel == p("A/B/FrontCover.png");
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
    let found = facts(library.path(), run.path(), &staged(run.path())).unwrap();
    assert_eq!(
        found.existing_folders[&p("Beyonc\u{e9}/ALBUM")],
        p("Beyonce\u{301}/Album")
    );
    assert_eq!(found.files[0].rel, p("Beyonce\u{301}/Album/other.txt"));
}

#[test]
fn an_album_under_another_name_keeps_it_and_two_of_them_give_the_usual_one() {
    let run = tempfile::tempdir().unwrap();
    song_of(run.path(), "A/B/01 S.m4a", "1", "900");
    let library = tempfile::tempdir().unwrap();
    song_of(library.path(), "A/B (2020)/Disc 1/01 S.m4a", "1", "900");
    song_of(library.path(), "A/Unrelated/01 T.m4a", "7", "800");
    assert_eq!(home(library.path(), run.path()), p("A/B (2020)"));

    song_of(library.path(), "A/B [Explicit]/01 S.m4a", "1", "900");
    assert_eq!(home(library.path(), run.path()), p("A/B"));
}

#[test]
fn disc_folders_follow_their_album() {
    let run = tempfile::tempdir().unwrap();
    song_of(run.path(), "A/B/Disc 2/01 S.m4a", "1", "900");
    put(run.path(), "A/B/Cover.png", &png(10));
    let library = tempfile::tempdir().unwrap();
    song_of(library.path(), "A/B (old)/disc 2/01 S.m4a", "1", "900");
    let found = facts(library.path(), run.path(), &staged(run.path())).unwrap();
    assert_eq!(found.existing_folders[&p("A/B")], p("A/B (old)"));
    assert_eq!(
        found.existing_folders[&p("A/B/Disc 2")],
        p("A/B (old)/disc 2")
    );
    assert!(found
        .files
        .iter()
        .any(|f| f.rel == p("A/B (old)/disc 2/01 S.m4a")));
}

#[test]
fn a_better_quality_download_is_never_a_duplicate() {
    let run = tempfile::tempdir().unwrap();
    let library = tempfile::tempdir().unwrap();
    let (new, old) = (
        run.path().join("A/B/01 S.m4a"),
        library.path().join("A/B/01 S.m4a"),
    );
    song(run.path(), "A/B/01 S.m4a", "1");
    song(library.path(), "A/B/01 S.m4a", "1");
    assert!(same_song(&new, &old));
    assert!(matches!(
        planned(library.path(), run.path(), true).0[0],
        Step::Duplicate { .. }
    ));
    // Hi-res over CD quality, then a file whose quality cannot be read.
    for hi_res in [true, false] {
        if hi_res {
            minimal_alac(&new, 24, 96_000);
        } else {
            minimal_m4a_with_codec(&new, b"alac");
        }
        tag(&new, "AppleMusicSongId", "1");
        assert!(!same_song(&new, &old));
        assert!(matches!(
            planned(library.path(), run.path(), true).0[0],
            Step::Set { .. }
        ));
    }
}

#[test]
fn a_video_with_another_picture_is_never_a_duplicate() {
    let run = tempfile::tempdir().unwrap();
    let library = tempfile::tempdir().unwrap();
    let (new, old) = (
        run.path().join("A/B/V.m4v"),
        library.path().join("A/B/V.m4v"),
    );
    video(library.path(), "A/B/V.m4v", "1", 1280, 720);
    video(run.path(), "A/B/V.m4v", "1", 3840, 2160);
    assert!(!same_song(&new, &old));
    assert!(matches!(
        planned(library.path(), run.path(), true).0[0],
        Step::Set { .. }
    ));
    video(run.path(), "A/B/V.m4v", "1", 1280, 720);
    assert!(same_song(&new, &old));
    // A video whose picture cannot be read is like no other.
    minimal_m4a_with_codec(&new, b"ec-3");
    minimal_m4a_with_codec(&old, b"ec-3");
    tag(&new, "AppleMusicSongId", "1");
    tag(&old, "AppleMusicSongId", "1");
    assert!(!same_song(&new, &old));
}

#[test]
fn one_stray_copy_does_not_pull_an_album_into_its_folder() {
    let run = tempfile::tempdir().unwrap();
    song_of(run.path(), "A/B/01 S.m4a", "1", "900");
    song_of(run.path(), "A/B/02 T.m4a", "2", "900");

    // The usual folder has music that cannot be identified.
    let library = tempfile::tempdir().unwrap();
    minimal_alac(&folder_for(library.path(), "A/B/09 X.m4a"), 16, 44_100);
    song_of(library.path(), "A/Favourites/01 S.m4a", "1", "900");
    assert_eq!(home(library.path(), run.path()), p("A/B"));
    let (steps, _) = planned(library.path(), run.path(), true);
    assert!(
        steps.iter().all(|s| matches!(s, Step::Set { .. })),
        "{steps:?}"
    );

    // No usual folder: a copy of one song in a folder of another name, with no
    // album number, proves nothing.
    let library = tempfile::tempdir().unwrap();
    song(library.path(), "A/Favourites/01 S.m4a", "1");
    assert_eq!(home(library.path(), run.path()), p("A/B"));

    // Nor does a folder that holds other albums' songs too.
    song_of(library.path(), "A/Favourites/01 S.m4a", "1", "900");
    song_of(library.path(), "A/Favourites/02 U.m4a", "8", "800");
    assert_eq!(home(library.path(), run.path()), p("A/B"));
}

#[test]
fn a_usual_folder_that_already_holds_music_is_kept() {
    let run = tempfile::tempdir().unwrap();
    song_of(run.path(), "A/B/01 S.m4a", "1", "900");
    let library = tempfile::tempdir().unwrap();
    song_of(library.path(), "A/B/07 T.m4a", "7", "800");
    song_of(library.path(), "A/B (2020)/01 S.m4a", "1", "900");
    assert_eq!(home(library.path(), run.path()), p("A/B"));
}

#[test]
fn music_that_cannot_be_told_apart_leaves_the_usual_folder() {
    let run = tempfile::tempdir().unwrap();
    song_of(run.path(), "A/B/01 S.m4a", "1", "900");
    let library = tempfile::tempdir().unwrap();
    song_of(library.path(), "A/B (2020)/01 S.m4a", "1", "900");
    assert_eq!(home(library.path(), run.path()), p("A/B (2020)"));
    // Any candidate might be the album: one that cannot be read leaves doubt.
    put(library.path(), "A/B [Live]/01 Y.m4a", b"not a song");
    assert_eq!(home(library.path(), run.path()), p("A/B"));

    // And the same when the files are only in the cloud.
    std::fs::remove_dir_all(library.path().join("A/B [Live]")).unwrap();
    let found = library_files_with(
        library.path(),
        run.path(),
        &staged(run.path()),
        &AlbumSearch::any(2),
        &go(),
        &|_| false,
        &|path| path.starts_with(library.path()),
    )
    .unwrap();
    assert!(found.existing_folders.is_empty());
}

#[test]
fn a_shared_folder_is_never_moved() {
    let run = tempfile::tempdir().unwrap();
    video(run.path(), "A/Music Videos/V.m4v", "1", 640, 360);
    video(run.path(), "A/Music Videos/W.m4v", "2", 640, 360);
    for file in ["V", "W"] {
        tag(
            &run.path().join(format!("A/Music Videos/{file}.m4v")),
            "AppleMusicAlbumId",
            "900",
        );
    }
    let library = tempfile::tempdir().unwrap();
    song_of(library.path(), "A/Album X/01 S.m4a", "1", "900");
    let found = facts(library.path(), run.path(), &staged(run.path())).unwrap();
    assert!(found.existing_folders.is_empty(), "{found:?}");
}

#[test]
fn a_gap_is_filled_in_the_album_folder_that_is_there() {
    let run = tempfile::tempdir().unwrap();
    song_of(run.path(), "A/B/02 T.m4a", "2", "900");
    let library = tempfile::tempdir().unwrap();
    song_of(library.path(), "A/B [Explicit]/01 S.m4a", "1", "900");
    assert_eq!(home(library.path(), run.path()), p("A/B [Explicit]"));

    // An earlier album number counts too.
    let library = tempfile::tempdir().unwrap();
    song_of(library.path(), "A/B (old)/01 S.m4a", "1", "500");
    assert_eq!(home(library.path(), run.path()), p("A/B"));
    tag(
        &library.path().join("A/B (old)/01 S.m4a"),
        "AppleMusicFormerAlbumIds",
        "900",
    );
    assert_eq!(home(library.path(), run.path()), p("A/B (old)"));
}

#[test]
fn a_folder_of_another_name_is_never_used_however_well_it_matches() {
    let run = tempfile::tempdir().unwrap();
    song_of(run.path(), "A/B/01 S.m4a", "1", "900");
    song_of(run.path(), "A/B/02 T.m4a", "2", "900");
    let library = tempfile::tempdir().unwrap();
    song_of(library.path(), "A/Favourites/01 S.m4a", "1", "900");
    assert_eq!(home(library.path(), run.path()), p("A/B"));
    let (steps, _) = planned(library.path(), run.path(), true);
    assert!(
        steps.iter().all(|s| matches!(s, Step::Set { .. })),
        "{steps:?}"
    );
    // Nor a name that only begins the same way.
    song_of(library.path(), "A/B Sides/01 S.m4a", "1", "900");
    assert_eq!(home(library.path(), run.path()), p("A/B"));
}

#[test]
fn a_related_name_without_the_album_number_is_not_proof() {
    let run = tempfile::tempdir().unwrap();
    song_of(run.path(), "A/B/01 S.m4a", "1", "900");
    let library = tempfile::tempdir().unwrap();
    song(library.path(), "A/B (2020)/01 S.m4a", "1");
    assert_eq!(home(library.path(), run.path()), p("A/B"));
}

#[test]
fn a_folder_of_songs_from_several_albums_is_never_moved() {
    let run = tempfile::tempdir().unwrap();
    for (n, album) in [("1", "900"), ("2", "901"), ("3", "902")] {
        song_of(run.path(), &format!("A/B/0{n} S.m4a"), n, album);
    }
    let library = tempfile::tempdir().unwrap();
    song_of(library.path(), "A/B (2020)/07 T.m4a", "7", "900");
    song_of(library.path(), "A/B (2020)/08 U.m4a", "8", "901");
    assert_eq!(home(library.path(), run.path()), p("A/B"));
}

#[test]
fn a_file_that_crashes_the_tag_reader_is_only_unreadable() {
    let run = tempfile::tempdir().unwrap();
    song_of(run.path(), "A/B/01 S.m4a", "1", "900");
    let library = tempfile::tempdir().unwrap();
    song_of(library.path(), "A/B (2020)/01 S.m4a", "1", "900");
    // A time scale of nought: the tag library divides by it.
    let broken = library.path().join("A/B (2020)/01 S.m4a");
    let mut bytes = std::fs::read(&broken).unwrap();
    let at = bytes.windows(4).position(|w| w == b"mvhd").unwrap() + 4 + 12;
    bytes[at..at + 4].fill(0);
    std::fs::write(&broken, bytes).unwrap();
    assert!(
        std::panic::catch_unwind(|| Tag::read_from_path(&broken).is_ok()).is_err(),
        "the fixture no longer crashes the tag library"
    );
    assert_eq!(home(library.path(), run.path()), p("A/B"));
    assert!(read::read_found_file(&broken).unreadable);
    // The same file in the usual place, and among the new ones.
    std::fs::create_dir_all(library.path().join("A/B")).unwrap();
    std::fs::copy(&broken, library.path().join("A/B/01 S.m4a")).unwrap();
    assert!(facts(library.path(), run.path(), &staged(run.path())).is_ok());
    std::fs::copy(&broken, run.path().join("A/B/01 S.m4a")).unwrap();
    assert!(facts(library.path(), run.path(), &staged(run.path())).is_ok());
}

#[test]
fn a_cover_that_is_not_cut_short_is_never_failed() {
    let run = tempfile::tempdir().unwrap();
    let mut trailing = png(10);
    trailing.push(7);
    put(run.path(), "A/B/Cover.png", &trailing);
    put(run.path(), "A/C/Cover.jpg", b"RIFF\0\0\0\0WEBPVP8 ");
    let found = staged(run.path());
    assert_eq!(found[0].verdict, SavedVerdict::Passed);
    assert_eq!(found[1].verdict, SavedVerdict::NotFullyChecked);
    let library = tempfile::tempdir().unwrap();
    let (steps, _) = planned(library.path(), run.path(), true);
    assert!(
        steps.iter().all(|s| matches!(s, Step::Set { .. })),
        "{steps:?}"
    );
}

#[test]
fn a_whole_cover_passes_and_a_cut_off_one_fails() {
    let run = tempfile::tempdir().unwrap();
    put(run.path(), "A/B/Cover.png", &png(400));
    put(run.path(), "A/C/Cover.png", &cut(400));
    let found = staged(run.path());
    assert_eq!(found[0].verdict, SavedVerdict::Passed);
    assert_eq!(found[1].verdict, SavedVerdict::Failed);
    // What the download check said still counts.
    let said = HashMap::from([(p("A/B/Cover.png"), SavedVerdict::Failed)]);
    let found = staged_files(run.path(), &said, &go()).unwrap();
    assert_eq!(found[0].verdict, SavedVerdict::Failed);
}

#[test]
fn a_damaged_cover_or_artist_video_in_the_library_makes_nothing_unneeded() {
    let run = tempfile::tempdir().unwrap();
    put(run.path(), "A/ArtistSpotlightCover.mp4", b"new video");
    put(run.path(), "A/B/Cover.png", &png(10));
    let library = tempfile::tempdir().unwrap();
    put(library.path(), "A/ArtistSpotlightCover.mp4", b"half a vid");
    put(library.path(), "A/B/Cover.png", &cut(10));
    let (steps, _) = planned(library.path(), run.path(), false);
    assert!(
        steps.iter().all(|s| matches!(s, Step::Set { .. })),
        "{steps:?}"
    );

    put(library.path(), "A/B/Cover.png", &png(10));
    let (steps, _) = planned(library.path(), run.path(), true);
    assert!(
        steps.iter().all(|s| matches!(s, Step::Duplicate { .. })),
        "{steps:?}"
    );
}

#[test]
fn lyrics_go_with_the_song_not_the_video_of_the_same_name() {
    let run = tempfile::tempdir().unwrap();
    for name in ["01 S.m4a", "01 S.m4v", "01 S.ttml", "01 S.lrc"] {
        put(run.path(), name, b"x");
    }
    let found = staged(run.path());
    for side in ["01 S.ttml", "01 S.lrc"] {
        let file = found.iter().find(|f| f.rel == p(side)).unwrap();
        assert_eq!(file.kind, Kind::Side { of: p("01 S.m4a") }, "{side}");
    }
}

#[test]
fn a_library_that_goes_away_during_the_look_is_an_error() {
    let run = tempfile::tempdir().unwrap();
    song(run.path(), "A/B/01 S.m4a", "1");
    let new = staged(run.path());
    let holder = tempfile::tempdir().unwrap();
    let library = holder.path().join("Music");
    std::fs::create_dir(&library).unwrap();
    let away = holder.path().join("away");
    let found = library_files_with(
        &library,
        run.path(),
        &new,
        &AlbumSearch::any(2),
        &go(),
        &|_| false,
        // Asked about a staged file first: the drive goes at that moment.
        &|_| {
            let _ = std::fs::rename(&library, &away);
            false
        },
    );
    assert!(found.is_err(), "{found:?}");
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
        run.path(),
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
        let found = library_files(
            library.path(),
            run.path(),
            &new,
            &AlbumSearch::any(2),
            &go(),
            &|path| {
                asked.borrow_mut().push(path.to_path_buf());
                passes
            },
        )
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
