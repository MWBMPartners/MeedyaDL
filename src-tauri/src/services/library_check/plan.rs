// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// What to ask GAMDL for, from the library check's answers (#1448 step S3,
// #1437).
// ======================================================================
//
// Pure: a picture in, a plan out. Used only when the person chose to use the
// check (Settings > Advanced) and Overwrite is off.
//
// THE RULE. The one thing this ever leaves out of a request is a song that
// is proved (by its tags) to be in the library, in the format asked for,
// under a name GAMDL would NOT recognise — a file or folder MeedyaDL
// labelled (`[Explicit]`, `[Lossless]`, …) — so GAMDL would download it a
// second time. Songs under ordinary names are still asked for: GAMDL skips
// those itself, as it always has. Whenever anything is unsure, the whole
// link is asked for, exactly as without the check.

use std::path::{Path, PathBuf};

use super::judge::{Format, FoundFile, SongPicture};
use super::LibraryPicture;
use crate::models::gamdl_options::SongCodec;
use crate::services::duplicate_detector;

/// Which links to give GAMDL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Links {
    /// The link as the person gave it.
    All,
    /// Only these songs, one link each.
    Only(Vec<String>),
    /// Nothing at all: every file the download would make is already there.
    Nothing,
}

/// The plan for one download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestPlan {
    pub links: Links,
    /// A plain sentence for the activity log saying which route was taken.
    pub route_line: String,
    /// The existing labelled album folder to download into, when it is safe
    /// to.
    pub existing_folder: Option<PathBuf>,
    /// Songs already in the library under names GAMDL would not recognise:
    /// the format, disc and track of each, so the extra-format downloads can
    /// leave them out too. Empty unless `links` is `Only`, or `All` with an
    /// existing folder.
    pub already_labelled: Vec<(SongCodec, u32, u32)>,
}

impl RequestPlan {
    /// The whole link, with the reason.
    pub fn all(why: impl std::fmt::Display) -> Self {
        Self {
            links: Links::All,
            route_line: format!("Library check: asking for the whole link — {why}"),
            existing_folder: None,
            already_labelled: Vec::new(),
        }
    }
}

/// The library format a copy must be in to count for `codec`.
pub fn format_of(codec: &SongCodec) -> Format {
    match codec {
        SongCodec::Alac => Format::Lossless,
        SongCodec::Atmos => Format::Atmos,
        other => Format::Lossy(other.to_cli_string().to_string()),
    }
}

/// The codec a found copy's format stands for.
fn codec_of(format: &Format) -> Option<SongCodec> {
    match format {
        Format::Lossless => Some(SongCodec::Alac),
        Format::Atmos => Some(SongCodec::Atmos),
        Format::Lossy(name) => SongCodec::from_cli_string(name),
        Format::Unknown => None,
    }
}

/// Whether a file or folder name carries one of MeedyaDL's labels.
fn labelled(name: Option<&std::ffi::OsStr>) -> bool {
    name.and_then(|n| n.to_str())
        .is_some_and(crate::commands::gamdl::name_carries_meedyadl_label)
}

/// The candidate album folder `path` lies in.
fn album_dir_of<'a>(path: &Path, picture: &'a LibraryPicture) -> Option<&'a Path> {
    picture
        .album_dirs
        .iter()
        .map(PathBuf::as_path)
        .filter(|dir| path.starts_with(dir))
        .max_by_key(|dir| dir.components().count())
}

/// Whether GAMDL, writing into `target` (or where it normally would), cannot
/// see that this copy is there: its file name is labelled, or its album
/// folder is labelled and is not the folder being written into.
fn unseen_by_gamdl(file: &FoundFile, picture: &LibraryPicture, target: Option<&Path>) -> bool {
    if labelled(file.path.file_stem()) {
        return true;
    }
    album_dir_of(&file.path, picture)
        .is_some_and(|dir| labelled(dir.file_name()) && Some(dir) != target)
}

/// The existing album folder to download into: the ONE folder holding any
/// copy of a wanted song, when it is labelled and EVERY music file in it is
/// labelled, readable and on this computer. A file under an ordinary name
/// there could make GAMDL skip a song that should be downloaded, or be
/// renamed by the tidying-up that follows; a cloud-only file would be opened
/// by it. So then there is no such folder, and the usual one is used.
pub fn existing_folder(picture: &LibraryPicture) -> Option<PathBuf> {
    let mut holding: Vec<&Path> = picture
        .songs
        .iter()
        .flat_map(|s| s.copies.iter())
        .filter_map(|c| album_dir_of(&c.path, picture))
        .collect();
    holding.sort();
    holding.dedup();
    let [dir] = holding.as_slice() else {
        return None;
    };
    if !labelled(dir.file_name()) {
        return None;
    }
    picture
        .files
        .iter()
        .filter(|f| f.path.starts_with(dir))
        .all(|f| !f.cloud_only && !f.unreadable && labelled(f.path.file_stem()))
        .then(|| dir.to_path_buf())
}

/// Whether no file in `dir` sits where a requested song would: none at the
/// same disc and track, and none whose place is unknown. Such a file could end
/// up with the same final name as the new download.
fn nothing_at(picture: &LibraryPicture, dir: &Path, requested: &[&SongPicture]) -> bool {
    picture
        .files
        .iter()
        .filter(|f| f.path.starts_with(dir))
        .all(|f| {
            let (Some(disc), Some(track)) = (f.disc, f.track) else {
                return false;
            };
            !requested
                .iter()
                .any(|s| (s.song.disc, s.song.track) == (disc, track))
        })
}

/// Whether a proved copy of the song in `codec`'s format is there, under any
/// name.
fn has_in(song: &SongPicture, codec: &SongCodec) -> bool {
    let format = format_of(codec);
    song.copies.iter().any(|c| c.format == format)
}

/// Works out what to ask GAMDL for.
///
/// `formats` is the format the main download asks for first, followed by the
/// first format of each extra-copy download. `folder_usable` says whether
/// the file templates and download folder allow writing into a given
/// existing folder.
pub fn plan_request(
    picture: &LibraryPicture,
    formats: &[SongCodec],
    folder_usable: impl Fn(&Path) -> bool,
) -> RequestPlan {
    if !picture.certain {
        return RequestPlan::all(
            picture
                .reason
                .as_deref()
                .unwrap_or("what is already there could not be told for sure"),
        );
    }
    let Some((primary, extra)) = formats.split_first() else {
        return RequestPlan::all("the format asked for is not known");
    };
    if picture.songs.is_empty() {
        return RequestPlan::all("there is no song list");
    }
    let wanted = format_of(primary);
    // Songs to leave out: there in the right format, only under names GAMDL
    // would not recognise. (A folder written into holds labelled names only,
    // so which folder that is does not change this.)
    let left_out = |song: &SongPicture| {
        song.copies
            .iter()
            .any(|c| c.format == wanted && unseen_by_gamdl(c, picture, None))
    };
    let omitted = picture.songs.iter().filter(|s| left_out(s)).count();
    let all_there = picture.songs.iter().all(|s| has_in(s, primary));
    // An existing folder is only worth writing into, and only safe, when
    // something really is left out and nothing asked for has a file there.
    let requested: Vec<&SongPicture> = picture.songs.iter().filter(|s| !left_out(s)).collect();
    let target = existing_folder(picture)
        .filter(|_| omitted > 0)
        .filter(|dir| nothing_at(picture, dir, &requested))
        .filter(|dir| folder_usable(dir));

    if all_there {
        if omitted == 0 {
            return RequestPlan::all(
                "every song is there under ordinary names, which GAMDL skips by itself",
            );
        }
        if !picture
            .songs
            .iter()
            .all(|s| extra.iter().all(|codec| has_in(s, codec)))
        {
            return RequestPlan::all("some extra format copies are missing");
        }
        return RequestPlan {
            links: Links::Nothing,
            route_line: format!(
                "Library check: all {} song(s) are already in your library, so nothing was downloaded. \
                 No files were changed: their details, lyrics, artwork and names were left as they are",
                picture.songs.len()
            ),
            existing_folder: None,
            already_labelled: Vec::new(),
        };
    }

    if omitted == 0 {
        // Nothing to leave out, so GAMDL is asked exactly as without the
        // check.
        return RequestPlan::all("nothing needs to be left out");
    }
    let mut already_labelled = Vec::new();
    for song in &picture.songs {
        for copy in &song.copies {
            if unseen_by_gamdl(copy, picture, target.as_deref()) {
                if let Some(codec) = codec_of(&copy.format) {
                    let entry = (codec, song.song.disc, song.song.track);
                    if !already_labelled.contains(&entry) {
                        already_labelled.push(entry);
                    }
                }
            }
        }
    }
    let into = target.as_ref().map_or(String::new(), |dir| {
        format!(
            " into the existing folder \"{}\"",
            dir.file_name().unwrap_or_default().to_string_lossy()
        )
    });
    let links: Option<Vec<String>> = picture
        .songs
        .iter()
        .filter(|s| !left_out(s))
        .map(|s| {
            duplicate_detector::build_track_url(
                &picture.wanted.storefront,
                &picture.wanted.album_id,
                &s.song.song_id,
            )
        })
        .collect();
    let Some(links) = links.filter(|l| !l.is_empty()) else {
        return RequestPlan::all("links to single songs could not be made");
    };
    RequestPlan {
        route_line: format!(
            "Library check: asking only for {} of {} song(s){into}; the other {omitted} are already there under labelled names",
            links.len(),
            picture.songs.len()
        ),
        links: Links::Only(links),
        existing_folder: target,
        already_labelled,
    }
}

/// The album folder holding the most of the wanted songs, for "Open Folder"
/// when nothing is downloaded.
pub fn folder_holding_songs(picture: &LibraryPicture) -> Option<PathBuf> {
    let songs_in = |dir: &PathBuf| {
        picture
            .songs
            .iter()
            .filter(|s| {
                s.copies
                    .iter()
                    .any(|c| album_dir_of(&c.path, picture) == Some(dir.as_path()))
            })
            .count()
    };
    picture
        .album_dirs
        .iter()
        .map(|dir| (songs_in(dir), dir))
        .filter(|(count, _)| *count > 0)
        .max_by_key(|(count, _)| *count)
        .map(|(_, dir)| dir.clone())
}

/// What a download makes besides the songs, as switched on for it.
#[derive(Debug, Clone, Default)]
pub struct Extras {
    pub music_videos: bool,
    pub extra_lyrics_formats: bool,
    pub animated_artwork: bool,
    pub artist_video: bool,
    /// The cover file's name without extension, when a cover is saved.
    pub cover_stem: Option<String>,
}

/// Why a download that would fetch no song must still run: something it is
/// set to fetch is not there, or cannot be checked. Empty when nothing would
/// be missed. Only looks at which files exist.
pub fn extras_that_could_be_missing(
    picture: &LibraryPicture,
    extras: &Extras,
) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if extras.music_videos {
        missing.push("music video downloads are switched on");
    }
    if extras.extra_lyrics_formats {
        missing.push("extra lyrics formats are switched on");
    }
    let mut dirs: Vec<&Path> = picture
        .songs
        .iter()
        .flat_map(|s| s.copies.iter())
        .filter_map(|c| album_dir_of(&c.path, picture))
        .collect();
    dirs.sort();
    dirs.dedup();
    let any_of = |folder: &Path, names: &[String]| {
        names.iter().any(|n| {
            // Hidden artwork is renamed with a leading dot on Linux.
            folder.join(n).is_file() || folder.join(format!(".{n}")).is_file()
        })
    };
    if extras.animated_artwork {
        let names = [
            "FrontCover.mp4".to_string(),
            "FrontCoverPortrait.mp4".to_string(),
        ];
        if !dirs.iter().all(|d| any_of(d, &names)) {
            missing.push("the animated cover is not there");
        }
    }
    if extras.artist_video {
        let names = ["ArtistSpotlightCover.mp4".to_string()];
        if !dirs
            .iter()
            .all(|d| d.parent().is_some_and(|artist| any_of(artist, &names)))
        {
            missing.push("the artist video is not there");
        }
    }
    if let Some(stem) = &extras.cover_stem {
        let names: Vec<String> = [stem.as_str(), "Cover"]
            .iter()
            .flat_map(|s| ["jpg", "jpeg", "png"].map(|e| format!("{s}.{e}")))
            .collect();
        if !dirs.iter().all(|d| any_of(d, &names)) {
            missing.push("the cover picture is not there");
        }
    }
    missing
}

#[cfg(test)]
mod tests {
    use super::super::judge::{self, tests::album, tests::file};
    use super::*;

    const ALBUM: &str = "/lib/Artist/Album";
    const LABELLED: &str = "/lib/Artist/Album [Explicit]";

    /// A certain picture of a three-song album holding `files`.
    fn picture(dirs: &[&str], files: Vec<FoundFile>) -> LibraryPicture {
        let wanted = album(&[("1", 1, 1), ("2", 1, 2), ("3", 1, 3)]);
        let songs = judge::judge(&wanted, &files);
        LibraryPicture {
            wanted,
            album_dirs: dirs.iter().map(PathBuf::from).collect(),
            files,
            songs,
            certain: true,
            reason: None,
            lookup: None,
            skipped_busy: false,
        }
    }

    fn alac(dir: &str, name: &str, id: u32) -> FoundFile {
        file(
            &format!("{dir}/{name}.m4a"),
            &[&id.to_string()],
            id,
            Format::Lossless,
        )
    }

    fn song_link(id: u32) -> String {
        format!("https://music.apple.com/gb/album/_/900?i={id}")
    }

    fn plan(p: &LibraryPicture, formats: &[SongCodec]) -> RequestPlan {
        plan_request(p, formats, |_| true)
    }

    const ALAC: &[SongCodec] = &[SongCodec::Alac];

    #[test]
    fn labelled_songs_are_left_out_and_the_rest_asked_for_one_by_one() {
        let p = picture(&[ALBUM], vec![alac(ALBUM, "01 A [Lossless]", 1)]);
        let plan = plan(&p, ALAC);
        assert_eq!(plan.links, Links::Only(vec![song_link(2), song_link(3)]));
        assert_eq!(plan.existing_folder, None);
        assert_eq!(plan.already_labelled, [(SongCodec::Alac, 1, 1)]);
        assert!(plan.route_line.contains("2 of 3"), "{}", plan.route_line);
    }

    #[test]
    fn a_labelled_folder_is_downloaded_into_under_its_existing_name() {
        let p = picture(
            &[LABELLED],
            vec![
                alac(LABELLED, "01 A [Explicit] [Lossless]", 1),
                alac(LABELLED, "02 B [Explicit] [Lossless]", 2),
            ],
        );
        let planned = plan(&p, ALAC);
        assert_eq!(planned.links, Links::Only(vec![song_link(3)]));
        assert_eq!(planned.existing_folder, Some(PathBuf::from(LABELLED)));
    }

    /// With nothing to leave out, the whole link is asked for into the usual
    /// folder: pointing GAMDL at the person's folder would download the
    /// album again right beside their files.
    #[test]
    fn with_nothing_left_out_no_existing_folder_is_chosen() {
        let aac = Format::Lossy(super::super::read::UNLABELLED_LOSSY.to_string());
        for (format, asked) in [(aac, SongCodec::Aac), (Format::Lossless, SongCodec::Atmos)] {
            let files = (1..=3)
                .map(|n| {
                    file(
                        &format!("{LABELLED}/0{n} S [Explicit].m4a"),
                        &[&n.to_string()],
                        n,
                        format.clone(),
                    )
                })
                .collect();
            let planned = plan(&picture(&[LABELLED], files), &[asked]);
            assert_eq!(planned.links, Links::All);
            assert_eq!(planned.existing_folder, None);
            assert!(planned.already_labelled.is_empty());
        }
    }

    /// A song that is asked for must not end up with the same final name as a
    /// file already in the folder written into.
    #[test]
    fn no_existing_folder_when_a_requested_song_has_a_file_there() {
        let atmos_copy = file(
            &format!("{LABELLED}/02 B [Dolby Atmos].m4a"),
            &["2"],
            2,
            Format::Atmos,
        );
        // Not proved to be any song, but at a requested song's place.
        let unproved = file(
            &format!("{LABELLED}/03 C [Lossless].m4a"),
            &["77"],
            3,
            Format::Lossless,
        );
        let mut unplaced = unproved.clone();
        unplaced.track = None;
        for other in [atmos_copy, unproved, unplaced] {
            let p = picture(
                &[LABELLED],
                vec![alac(LABELLED, "01 A [Lossless]", 1), other],
            );
            let planned = plan(&p, ALAC);
            assert!(matches!(planned.links, Links::Only(_)));
            assert_eq!(planned.existing_folder, None);
        }
    }

    #[test]
    fn a_folder_with_anything_else_in_it_is_not_downloaded_into() {
        let mut cloud = alac(LABELLED, "02 B [Lossless]", 2);
        cloud.cloud_only = true;
        for other in [
            // Ordinary names, whether proved or not.
            alac(LABELLED, "02 B", 2),
            file(&format!("{LABELLED}/03 C.m4a"), &[], 3, Format::Unknown),
            // Opening a cloud-only file would download it.
            cloud,
        ] {
            let p = picture(
                &[LABELLED],
                vec![alac(LABELLED, "01 A [Lossless]", 1), other],
            );
            assert_eq!(existing_folder(&p), None);
        }
        // Two folders hold copies: neither is chosen.
        let p = picture(
            &[ALBUM, LABELLED],
            vec![
                alac(ALBUM, "01 A [Lossless]", 1),
                alac(LABELLED, "02 B [Lossless]", 2),
            ],
        );
        assert_eq!(existing_folder(&p), None);
        // Unusable templates: not chosen.
        let p = picture(&[LABELLED], vec![alac(LABELLED, "01 A [Lossless]", 1)]);
        assert_eq!(plan_request(&p, ALAC, |_| false).existing_folder, None);
    }

    #[test]
    fn an_ordinary_name_in_a_labelled_folder_not_downloaded_into_is_left_out() {
        let p = picture(&[LABELLED], vec![alac(LABELLED, "01 A", 1)]);
        let planned = plan(&p, ALAC);
        assert_eq!(planned.links, Links::Only(vec![song_link(2), song_link(3)]));
        assert_eq!(planned.existing_folder, None);
    }

    #[test]
    fn another_format_or_an_ordinary_name_is_never_left_out() {
        // Asked for Atmos; only a labelled lossless copy is there.
        let p = picture(&[ALBUM], vec![alac(ALBUM, "01 A [Lossless]", 1)]);
        assert_eq!(plan(&p, &[SongCodec::Atmos]).links, Links::All);
        // A lossy copy of unknown kind is not a copy in any format asked for.
        let unknown_kind = Format::Lossy(super::super::read::UNLABELLED_LOSSY.to_string());
        let p = picture(
            &[ALBUM],
            vec![file(
                &format!("{ALBUM}/01 A [Explicit].m4a"),
                &["1"],
                1,
                unknown_kind,
            )],
        );
        assert_eq!(plan(&p, &[SongCodec::Aac]).links, Links::All);
        // Ordinary name in the ordinary folder: GAMDL skips it itself.
        let p = picture(&[ALBUM], vec![alac(ALBUM, "01 A", 1)]);
        assert_eq!(plan(&p, ALAC).links, Links::All);
    }

    #[test]
    fn anything_unsure_asks_for_the_whole_link() {
        let mut unsure = picture(&[ALBUM], vec![alac(ALBUM, "01 A [Lossless]", 1)]);
        unsure.certain = false;
        unsure.reason = Some("only album links can be checked".to_string());
        let plan_unsure = plan(&unsure, ALAC);
        assert_eq!(plan_unsure.links, Links::All);
        assert!(plan_unsure.route_line.contains("only album links"));
        assert_eq!(plan_unsure.existing_folder, None);
        // A playlist or artist link gives an unsure picture, hence All and a
        // route line.
        let why = super::super::checkable_link(&[
            "https://music.apple.com/gb/playlist/x/pl.1".to_string()
        ])
        .unwrap_err();
        assert_eq!(plan(&LibraryPicture::unsure(why), ALAC).links, Links::All);
        assert_eq!(plan(&picture(&[ALBUM], vec![]), &[]).links, Links::All);
    }

    #[test]
    fn nothing_is_asked_for_only_when_every_song_and_extra_copy_is_there() {
        let all = || {
            (1..=3)
                .map(|n| alac(ALBUM, &format!("0{n} S [Lossless]"), n))
                .collect::<Vec<_>>()
        };
        let p = picture(&[ALBUM], all());
        assert_eq!(plan(&p, ALAC).links, Links::Nothing);
        // An extra AAC copy is set up and missing: everything as before.
        let with_extra = plan(&p, &[SongCodec::Alac, SongCodec::Aac]);
        assert_eq!(with_extra.links, Links::All);
        assert!(with_extra.route_line.contains("extra format"));
        // One song only lossy: it is asked for.
        let mut files = all();
        files[2].format = Format::Lossy("aac".into());
        assert_eq!(
            plan(&picture(&[ALBUM], files), ALAC).links,
            Links::Only(vec![song_link(3)])
        );
    }

    /// Files whose format could not be believed (a stale tag) count for
    /// nothing: nothing is left out, listed, or called complete.
    #[test]
    fn a_copy_of_unknown_format_is_never_relied_on() {
        let files: Vec<FoundFile> = (1..=3)
            .map(|n| {
                file(
                    &format!("{ALBUM}/0{n} S [Binaural].m4a"),
                    &[&n.to_string()],
                    n,
                    Format::Unknown,
                )
            })
            .collect();
        for formats in [ALAC, &[SongCodec::AacBinaural]] {
            let planned = plan(&picture(&[ALBUM], files.clone()), formats);
            assert_eq!(planned.links, Links::All);
            assert!(planned.already_labelled.is_empty());
        }
    }

    #[test]
    fn a_cloud_only_file_never_leaves_a_song_out() {
        let mut cloud = alac(ALBUM, "01 A [Lossless]", 1);
        cloud.cloud_only = true;
        let p = picture(&[ALBUM], vec![cloud]);
        assert_eq!(plan(&p, ALAC).links, Links::All);
    }

    /// "Open Folder" for a download with nothing to fetch opens the folder
    /// that holds the songs, not merely the first one with the album's name.
    #[test]
    fn the_folder_holding_the_songs_is_the_one_with_the_most_of_them() {
        let p = picture(
            &[ALBUM, LABELLED],
            vec![
                alac(LABELLED, "01 A [Lossless]", 1),
                alac(LABELLED, "02 B [Lossless]", 2),
                alac(ALBUM, "03 C [Lossless]", 3),
            ],
        );
        assert_eq!(folder_holding_songs(&p), Some(PathBuf::from(LABELLED)));
        let empty = picture(&[ALBUM], vec![]);
        assert_eq!(folder_holding_songs(&empty), None);
        let planned = plan(
            &picture(
                &[ALBUM],
                (1..=3)
                    .map(|n| alac(ALBUM, &format!("0{n} S [Lossless]"), n))
                    .collect(),
            ),
            ALAC,
        );
        assert!(
            planned.route_line.contains("left as they are"),
            "{}",
            planned.route_line
        );
    }

    #[test]
    fn a_missing_extra_file_keeps_the_download_running() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Artist").join("Album");
        std::fs::create_dir_all(&dir).unwrap();
        let dir_text = dir.to_string_lossy().into_owned();
        let p = picture(&[&dir_text], vec![alac(&dir_text, "01 A [Lossless]", 1)]);
        let extras = Extras {
            animated_artwork: true,
            artist_video: true,
            cover_stem: Some("FrontCover".to_string()),
            ..Default::default()
        };
        assert_eq!(extras_that_could_be_missing(&p, &extras).len(), 3);
        std::fs::write(dir.join("FrontCover.jpg"), b"x").unwrap();
        std::fs::write(dir.join(".FrontCover.mp4"), b"x").unwrap();
        std::fs::write(dir.parent().unwrap().join("ArtistSpotlightCover.mp4"), b"x").unwrap();
        assert!(extras_that_could_be_missing(&p, &extras).is_empty());
        let videos = Extras {
            music_videos: true,
            extra_lyrics_formats: true,
            ..Default::default()
        };
        assert_eq!(extras_that_could_be_missing(&p, &videos).len(), 2);
    }
}
