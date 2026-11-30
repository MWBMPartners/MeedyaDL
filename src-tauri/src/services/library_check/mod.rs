// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// The library check (#1448, #1437).
// =================================
//
// Before a download, looks at what the library already holds of the songs
// the link asks for. It takes the song list from Apple's public iTunes
// lookup (no developer key needed), finds the folders that could hold the
// album, and reads their files' tags (`read`); `judge` then gives one answer
// per song.
//
// A picture is `certain` only when the whole song list and the whole of the
// relevant part of the library could be read. Anything less and the caller
// behaves as if the check did not exist.
//
// By default the answers are only compared with GAMDL's own "already there"
// lines. When the person chooses to use them (Settings > Advanced), `plan`
// turns them into what GAMDL is asked for.

pub mod codec;
pub mod judge;
pub mod plan;
pub mod read;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub use judge::{Comparison, Format, FoundFile, SongPicture, SongVerdict, WantedAlbum, WantedSong};

use crate::services::apple_music_api::{self, ItunesTrackResult};

/// The iTunes lookup returns at most this many songs; an answer that long
/// may have been cut short.
const LOOKUP_LIMIT: usize = 200;

/// The longest the whole check (lookup and reading the library) may hold a
/// download back.
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);

/// In compare-only mode, the longest the work after a download waits for the
/// check that ran beside it.
pub const COMPARE_ONLY_WAIT: Duration = Duration::from_secs(2);

/// The song list the check fetched, kept so the tidying-up does not ask for
/// it a second time.
#[derive(Debug, Clone)]
pub struct Lookup {
    pub album_id: String,
    /// The country store it was asked in.
    pub storefront: String,
    pub tracks: Vec<ItunesTrackResult>,
}

/// The song list the tidying-up (Step 0) writes its country, disc-count and
/// store-link tags from. Always the link's own store (maintainer's decision,
/// D-056): the check's `kept` list when it is the answer to that same request,
/// else `fetch` asks that store. When it gives nothing (or fails), the United
/// States store is asked instead, so no download gets fewer tags than before;
/// the second value says that happened. Nothing here depends on whether the
/// library check is on, or had finished.
pub async fn song_list_for_tags<F, Fut>(
    kept: Option<&Lookup>,
    album_id: &str,
    storefront: &str,
    fetch: F,
) -> (Result<Option<Vec<ItunesTrackResult>>, String>, bool)
where
    F: Fn(Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<Option<Vec<ItunesTrackResult>>, String>>,
{
    if let Some(list) =
        kept.filter(|l| l.album_id == album_id && l.storefront.eq_ignore_ascii_case(storefront))
    {
        return (Ok(Some(list.tracks.clone())), false);
    }
    let own = fetch(Some(storefront.to_string())).await;
    if matches!(own, Ok(Some(_))) || storefront.eq_ignore_ascii_case("us") {
        return (own, false);
    }
    if let Err(e) = &own {
        log::debug!("iTunes Lookup in the {storefront} store failed: {e}");
    }
    (fetch(None).await, true)
}

/// What the library holds of one album's wanted songs.
#[derive(Debug, Clone, Default)]
pub struct LibraryPicture {
    pub wanted: WantedAlbum,
    /// The candidate album folders that were read.
    pub album_dirs: Vec<PathBuf>,
    /// Every music file found in them.
    pub files: Vec<FoundFile>,
    pub songs: Vec<SongPicture>,
    /// Whether the answers can be relied on.
    pub certain: bool,
    /// Why not, when not certain.
    pub reason: Option<String>,
    /// The song list fetched, whatever came of the check.
    pub lookup: Option<Lookup>,
}

impl LibraryPicture {
    /// A picture that says nothing, with the reason.
    pub fn unsure(reason: impl Into<String>) -> Self {
        Self {
            reason: Some(reason.into()),
            ..Default::default()
        }
    }
}

/// The album and storefront a link asks about, and the one song when the
/// link names one. `Err` says why the check cannot cover these links: only a
/// single album link (with or without `?i=`) can be.
pub fn checkable_link(urls: &[String]) -> Result<(String, String, Option<String>), String> {
    let [url] = urls else {
        return Err("it covers one link at a time".to_string());
    };
    if apple_music_api::is_library_url(url) {
        return Err("a link to your own Apple Music library cannot be looked up".to_string());
    }
    let parsed = apple_music_api::parse_apple_music_url(url)
        .filter(|p| p.content_type == "album")
        .ok_or_else(|| {
            "only album links and links to one song of an album can be checked".to_string()
        })?;
    // A song named further along the link (`?l=…&i=…`) is not picked up by
    // the parser; the link must not then be taken for the whole album.
    let names_a_song = url
        .split_once('?')
        .is_some_and(|(_, query)| query.split(['&', '#']).any(|part| part.starts_with("i=")));
    if names_a_song && parsed.song_id.is_none() {
        return Err("the link names a song in a form that cannot be checked".to_string());
    }
    Ok((parsed.storefront, parsed.album_id, parsed.song_id))
}

/// The wanted songs from the iTunes lookup's answer. `Err` when the list may
/// be incomplete: nothing, too many to be sure none were cut off, a song
/// without its number, disc or track, or a disc whose songs do not add up to
/// the count Apple gives for it.
pub fn wanted_from_lookup(
    album_id: &str,
    storefront: &str,
    only_song: Option<&str>,
    tracks: &[ItunesTrackResult],
) -> Result<WantedAlbum, String> {
    if tracks.is_empty() {
        return Err("Apple's song list for this album was empty".to_string());
    }
    // The answer's first entry is the album itself, so one fewer fits.
    if tracks.len() >= LOOKUP_LIMIT - 1 {
        return Err("the album has too many songs to be sure of the whole list".to_string());
    }
    let incomplete = || "Apple's song list for this album was incomplete".to_string();
    let mut songs = Vec::with_capacity(tracks.len());
    for track in tracks {
        let song = WantedSong {
            song_id: track.track_id.ok_or_else(incomplete)?.to_string(),
            disc: track.disc_number.ok_or_else(incomplete)?,
            track: track.track_number.ok_or_else(incomplete)?,
            isrc: track.isrc.clone(),
            duration_ms: track.track_time_millis,
        };
        if songs
            .iter()
            .any(|s: &WantedSong| (s.disc, s.track) == (song.disc, song.track))
        {
            return Err(incomplete());
        }
        songs.push(song);
    }
    let discs = tracks
        .iter()
        .filter_map(|t| t.disc_count.max(t.disc_number))
        .max()
        .unwrap_or(1);
    for disc in 1..=discs {
        let on_disc: Vec<&ItunesTrackResult> = tracks
            .iter()
            .filter(|t| t.disc_number == Some(disc))
            .collect();
        let expected = on_disc.first().and_then(|t| t.track_count);
        if expected.map(|n| n as usize) != Some(on_disc.len()) {
            return Err(incomplete());
        }
    }
    if let Some(only) = only_song {
        songs.retain(|s| s.song_id == only);
        if songs.is_empty() {
            return Err("the linked song was not in Apple's song list".to_string());
        }
    }
    let name = tracks
        .iter()
        .find_map(|t| t.collection_name.clone())
        .filter(|n| !n.trim().is_empty())
        .ok_or_else(incomplete)?;
    Ok(WantedAlbum {
        album_id: album_id.to_string(),
        storefront: storefront.to_string(),
        artist: tracks
            .iter()
            .find_map(|t| t.artist_name.clone())
            .unwrap_or_default(),
        name,
        songs,
    })
}

/// Reads the library under `library` for `wanted` and judges it, looking for
/// the album folder at most `levels` down. With `only`, files not in that list
/// are ignored: the list of files there before a download, so a reading taken
/// while GAMDL runs cannot count a new or half-written file. Does file work:
/// call it from a blocking thread.
pub fn picture_of(
    library: &Path,
    wanted: WantedAlbum,
    only: Option<&HashSet<PathBuf>>,
    levels: u32,
) -> LibraryPicture {
    let (album_dirs, mut complete) = read::candidate_album_dirs(library, &wanted.name, levels);
    let mut files = Vec::new();
    for dir in &album_dirs {
        let (paths, all_read) = read::album_files(dir);
        complete &= all_read;
        for path in paths {
            if only.is_none_or(|known| known.contains(&path)) {
                files.push(read::read_found_file(&path));
            }
        }
    }
    let songs = judge::judge(&wanted, &files);
    LibraryPicture {
        wanted,
        album_dirs,
        files,
        songs,
        certain: complete,
        reason: (!complete).then(|| "part of the download folder could not be read".to_string()),
        lookup: None,
    }
}

/// Asks Apple for the songs and reads the library (see [`picture_of`]). Never
/// fails: whatever goes wrong gives a picture that is not certain, with the
/// reason.
pub async fn look(
    library: PathBuf,
    urls: &[String],
    only: Option<Arc<HashSet<PathBuf>>>,
    levels: u32,
) -> LibraryPicture {
    let (storefront, album_id, only_song) = match checkable_link(urls) {
        Ok(link) => link,
        Err(why) => return LibraryPicture::unsure(why),
    };
    let work = async move {
        let tracks = match apple_music_api::fetch_itunes_lookup(&album_id, Some(&storefront)).await
        {
            Ok(Some(tracks)) => tracks,
            Ok(None) => {
                return LibraryPicture::unsure("Apple's song list for this album was empty")
            }
            Err(e) => {
                log::debug!("Library check: song list lookup failed: {e}");
                return LibraryPicture::unsure("Apple's song list could not be fetched");
            }
        };
        let wanted = wanted_from_lookup(&album_id, &storefront, only_song.as_deref(), &tracks);
        let lookup = Some(Lookup {
            album_id,
            storefront,
            tracks,
        });
        let mut picture = match wanted {
            Ok(wanted) => tokio::task::spawn_blocking(move || {
                picture_of(&library, wanted, only.as_deref(), levels)
            })
            .await
            .unwrap_or_else(|_| LibraryPicture::unsure("reading the download folder failed")),
            Err(why) => LibraryPicture::unsure(why),
        };
        picture.lookup = lookup;
        picture
    };
    tokio::time::timeout(CHECK_TIMEOUT, work)
        .await
        .unwrap_or_else(|_| LibraryPicture::unsure("the check took too long"))
}

/// The one activity-log line comparing the check with GAMDL's own skips.
pub fn comparison_line(c: &Comparison) -> String {
    let mut line = format!(
        "Library check agreed on {} of {} songs",
        c.agreed, c.compared
    );
    let mut notes = Vec::new();
    if !c.check_only.is_empty() {
        notes.push(format!(
            "already there according to the check but not skipped by GAMDL: {}",
            c.check_only.join(", ")
        ));
    }
    if !c.gamdl_only.is_empty() {
        notes.push(format!(
            "skipped by GAMDL but not found by the check: {}",
            c.gamdl_only.join(", ")
        ));
    }
    if c.cannot_tell > 0 {
        notes.push(format!("could not tell for {}", c.cannot_tell));
    }
    if c.unmatched_skips > 0 {
        notes.push(format!(
            "GAMDL skipped {} file(s) that match no song on the list",
            c.unmatched_skips
        ));
    }
    if !notes.is_empty() {
        line.push_str(" (");
        line.push_str(&notes.join("; "));
        line.push(')');
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(count: u32) -> Vec<ItunesTrackResult> {
        (1..=count)
            .map(|n| {
                serde_json::from_value(serde_json::json!({
                    "trackId": 1000 + n, "discNumber": 1, "discCount": 1,
                    "trackNumber": n, "trackCount": count,
                    "collectionName": "Album", "artistName": "Artist"
                }))
                .unwrap()
            })
            .collect()
    }

    #[test]
    fn a_whole_song_list_is_accepted_and_one_song_can_be_picked() {
        let all = wanted_from_lookup("9", "gb", None, &lookup(3)).unwrap();
        assert_eq!(all.songs.len(), 3);
        assert_eq!(
            (all.name.as_str(), all.storefront.as_str()),
            ("Album", "gb")
        );
        let one = wanted_from_lookup("9", "gb", Some("1002"), &lookup(3)).unwrap();
        assert_eq!(one.songs.len(), 1);
        assert!(wanted_from_lookup("9", "gb", Some("5"), &lookup(3)).is_err());
    }

    #[test]
    fn an_empty_long_or_incomplete_list_is_not_certain() {
        assert!(wanted_from_lookup("9", "gb", None, &[]).is_err());
        assert!(wanted_from_lookup("9", "gb", None, &lookup(198)).is_ok());
        assert!(wanted_from_lookup("9", "gb", None, &lookup(199)).is_err());
        assert!(wanted_from_lookup("9", "gb", None, &lookup(250)).is_err());
        // A song missing from the middle.
        let mut gap = lookup(3);
        gap.remove(1);
        assert!(wanted_from_lookup("9", "gb", None, &gap).is_err());
        // A whole disc missing.
        let mut two_discs = lookup(2);
        for t in &mut two_discs {
            t.disc_count = Some(2);
        }
        assert!(wanted_from_lookup("9", "gb", None, &two_discs).is_err());
        // A song with no number.
        let mut unnumbered = lookup(2);
        unnumbered[0].track_id = None;
        assert!(wanted_from_lookup("9", "gb", None, &unnumbered).is_err());
    }

    #[test]
    fn only_a_single_album_link_can_be_checked() {
        let url = |u: &str| vec![u.to_string()];
        assert_eq!(
            checkable_link(&url("https://music.apple.com/gb/album/x/123?i=456")).unwrap(),
            ("gb".to_string(), "123".to_string(), Some("456".to_string()))
        );
        for other in [
            "https://music.apple.com/gb/playlist/x/pl.abc",
            "https://music.apple.com/gb/artist/x/123",
            "https://music.apple.com/gb/song/x/456",
            "https://music.apple.com/library/albums/l.abc",
            "https://music.apple.com/gb/album/x/123?l=en-GB&i=456",
        ] {
            assert!(checkable_link(&url(other)).is_err(), "{other}");
        }
        assert!(checkable_link(&[]).is_err());
    }

    #[test]
    fn the_picture_reads_the_albums_folder_and_judges_each_song() {
        let library = tempfile::tempdir().unwrap();
        let dir = library.path().join("Artist").join("Album [Explicit]");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("01 Song [Lossless].m4a");
        crate::services::metadata_tag_service::test_support::minimal_m4a(&path, 1, 1, true);
        let mut tag = mp4ameta::Tag::read_from_path(&path).unwrap();
        tag.set_data(
            mp4ameta::FreeformIdent::new_static("MeedyaMeta", "AppleMusicSongId"),
            mp4ameta::Data::Utf8("1001".to_string()),
        );
        tag.write_to_path(&path).unwrap();

        let wanted = wanted_from_lookup("9", "gb", None, &lookup(2)).unwrap();
        let picture = picture_of(library.path(), wanted, None, 2);
        assert!(picture.certain, "{:?}", picture.reason);
        assert_eq!(picture.album_dirs, [dir]);
        assert!(matches!(picture.songs[0].verdict, SongVerdict::Have { .. }));
        assert_eq!(picture.songs[1].verdict, SongVerdict::Missing);
    }

    /// In compare-only mode the folder is read while GAMDL runs, so only the
    /// files that were there before it started are looked at.
    #[test]
    fn a_reading_during_a_download_ignores_files_that_were_not_there_before() {
        use crate::services::metadata_tag_service::test_support::minimal_m4a;
        let library = tempfile::tempdir().unwrap();
        let dir = library.path().join("Artist").join("Album");
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("01 Old.m4a");
        let new = dir.join("02 Half written.m4a");
        minimal_m4a(&old, 1, 1, false);
        std::fs::write(&new, b"half").unwrap();
        let before: std::collections::HashSet<_> = [old.clone()].into();
        let wanted = wanted_from_lookup("9", "gb", None, &lookup(2)).unwrap();
        let picture = picture_of(library.path(), wanted, Some(&before), 2);
        assert!(picture.certain);
        assert_eq!(picture.files.len(), 1);
        assert_eq!(picture.files[0].path, old);
    }

    /// Apple's answer for a store: the same songs, with that store's country
    /// and track addresses.
    fn from_store(store: &str) -> Vec<ItunesTrackResult> {
        let mut tracks = lookup(2);
        for t in &mut tracks {
            t.country = Some(store.to_uppercase());
            t.track_view_url = Some(format!("https://music.apple.com/{store}/{:?}", t.track_id));
        }
        tracks
    }

    /// The tags Step 0 writes from a song list, read back.
    fn tags_written(tracks: &[ItunesTrackResult]) -> Vec<Vec<String>> {
        use crate::services::metadata_tag_service as tags;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("02 Song.m4a");
        tags::test_support::minimal_m4a(&path, 2, 1, false);
        assert_eq!(
            tags::apply_itunes_supplementary_tags(&dir.path().to_string_lossy(), tracks),
            1
        );
        let tag = mp4ameta::Tag::read_from_path(&path).unwrap();
        ["Country", "DiscCount", "iTunesTrackURL"]
            .map(|name| {
                tag.strings_of(&mp4ameta::FreeformIdent::new_static(
                    "com.apple.iTunes",
                    name,
                ))
                .map(str::to_string)
                .collect()
            })
            .to_vec()
    }

    /// Step 0's song list for a `gb` link, and the stores Apple was asked.
    fn ask(
        kept: Option<&Lookup>,
        storefront: &str,
        empty: &[Option<&str>],
    ) -> (Vec<ItunesTrackResult>, Vec<Option<String>>, bool) {
        let asked = std::sync::Mutex::new(Vec::new());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let (answer, fell_back) = runtime.block_on(song_list_for_tags(
            kept,
            "9",
            storefront,
            |store: Option<String>| {
                asked.lock().unwrap().push(store.clone());
                let nothing = empty.contains(&store.as_deref());
                async move { Ok((!nothing).then(|| from_store(store.as_deref().unwrap_or("us")))) }
            },
        ));
        (
            answer.unwrap().unwrap_or_default(),
            asked.into_inner().unwrap(),
            fell_back,
        )
    }

    /// The tags are the same whether the check's list was there or Step 0 had
    /// to ask itself: both come from the link's own store.
    #[test]
    fn step_0_always_uses_the_links_own_store() {
        let kept = Lookup {
            album_id: "9".to_string(),
            storefront: "gb".to_string(),
            tracks: from_store("gb"),
        };
        let (reused, asked_with_list, _) = ask(Some(&kept), "gb", &[]);
        assert!(asked_with_list.is_empty(), "no second request");
        let (fetched, asked_without, fell_back) = ask(None, "gb", &[]);
        assert_eq!(asked_without, [Some("gb".to_string())]);
        assert!(!fell_back);
        assert_eq!(tags_written(&reused), tags_written(&fetched));
        assert_eq!(tags_written(&fetched)[0], ["GB"]);

        // A list for another album or another store is not that request's
        // answer.
        for other in [("8", "gb"), ("9", "de")] {
            let list = Lookup {
                album_id: other.0.to_string(),
                storefront: other.1.to_string(),
                tracks: from_store(other.1),
            };
            assert_eq!(ask(Some(&list), "gb", &[]).1, [Some("gb".to_string())]);
        }
    }

    #[test]
    fn step_0_falls_back_to_the_us_store_only_when_the_links_store_has_nothing() {
        let (tracks, asked, fell_back) = ask(None, "gb", &[Some("gb")]);
        assert_eq!(asked, [Some("gb".to_string()), None]);
        assert!(fell_back);
        assert_eq!(tags_written(&tracks)[0], ["US"]);
        // A US link is not asked twice.
        let (tracks, asked, fell_back) = ask(None, "us", &[Some("us")]);
        assert_eq!(asked, [Some("us".to_string())]);
        assert!(tracks.is_empty() && !fell_back);
    }

    #[test]
    fn the_comparison_line_says_how_many_agreed() {
        let c = Comparison {
            compared: 5,
            agreed: 4,
            gamdl_only: vec!["disc 1 track 2 (song 7)".to_string()],
            ..Default::default()
        };
        let line = comparison_line(&c);
        assert!(
            line.starts_with("Library check agreed on 4 of 5 songs ("),
            "{line}"
        );
        assert!(line.contains("disc 1 track 2"), "{line}");
    }
}
