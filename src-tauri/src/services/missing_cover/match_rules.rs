// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See the LICENSE file in the project
// root for full licence text.
//
//! The rules that decide whether an album found elsewhere really is THE
//! album that was downloaded (#1621, D-144). Pure functions only: no
//! network, no files, so every rule can be tested with a table.
//!
//! The governing principle (owner, D-144): when unsure, add nothing. A
//! missing cover is a small annoyance; another album's cover, saved
//! without a word, is a silent error. So every function here answers
//! "no" at the slightest doubt, and the name search accepts an album only
//! when EXACTLY ONE candidate passes every check.

use crate::services::apple_music_api::ItunesAlbum;
use crate::services::metadata_tag_service::album_names_match;

/// One downloaded song, as its file's tags say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackFact {
    pub disc: u32,
    pub track: u32,
    pub title: String,
    pub isrc: Option<String>,
}

/// What the downloaded files say about their album.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumFacts {
    pub album_artist: String,
    pub album: String,
    /// The album's total number of songs, from the files' tags.
    pub track_count: u32,
    /// `Some(true)` explicit, `Some(false)` clean or no rating, `None` unknown.
    pub explicit: Option<bool>,
    /// The songs that were downloaded.
    pub tracks: Vec<TrackFact>,
}

/// One song of a candidate album, from the album's song list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumSong {
    pub disc: u32,
    pub track: u32,
    pub title: String,
    pub isrc: Option<String>,
}

/// Letters that can be written either as one character or as a base letter
/// plus a combining mark. Joined into the one-character form before names
/// are compared. (Only these; a form not listed stays as it is, and two
/// names that differ only in such a form then count as different, which is
/// the safe side.)
const COMPOSITIONS: &[(char, u32, char)] = &[
    ('a', 0x0300, 'à'),
    ('a', 0x0301, 'á'),
    ('a', 0x0302, 'â'),
    ('a', 0x0303, 'ã'),
    ('a', 0x0308, 'ä'),
    ('a', 0x030A, 'å'),
    ('c', 0x0327, 'ç'),
    ('e', 0x0300, 'è'),
    ('e', 0x0301, 'é'),
    ('e', 0x0302, 'ê'),
    ('e', 0x0308, 'ë'),
    ('i', 0x0300, 'ì'),
    ('i', 0x0301, 'í'),
    ('i', 0x0302, 'î'),
    ('i', 0x0308, 'ï'),
    ('n', 0x0303, 'ñ'),
    ('o', 0x0300, 'ò'),
    ('o', 0x0301, 'ó'),
    ('o', 0x0302, 'ô'),
    ('o', 0x0303, 'õ'),
    ('o', 0x0308, 'ö'),
    ('u', 0x0300, 'ù'),
    ('u', 0x0301, 'ú'),
    ('u', 0x0302, 'û'),
    ('u', 0x0308, 'ü'),
    ('y', 0x0301, 'ý'),
    ('y', 0x0308, 'ÿ'),
    ('c', 0x0301, 'ć'),
    ('c', 0x0302, 'ĉ'),
    ('c', 0x030C, 'č'),
    ('d', 0x030C, 'ď'),
    ('e', 0x030C, 'ě'),
    ('g', 0x0302, 'ĝ'),
    ('g', 0x0327, 'ģ'),
    ('h', 0x0302, 'ĥ'),
    ('i', 0x0303, 'ĩ'),
    ('j', 0x0302, 'ĵ'),
    ('k', 0x0327, 'ķ'),
    ('l', 0x0301, 'ĺ'),
    ('l', 0x0327, 'ļ'),
    ('l', 0x030C, 'ľ'),
    ('n', 0x0301, 'ń'),
    ('n', 0x0327, 'ņ'),
    ('n', 0x030C, 'ň'),
    ('r', 0x0301, 'ŕ'),
    ('r', 0x0327, 'ŗ'),
    ('r', 0x030C, 'ř'),
    ('s', 0x0301, 'ś'),
    ('s', 0x0302, 'ŝ'),
    ('s', 0x0327, 'ş'),
    ('s', 0x030C, 'š'),
    ('t', 0x0327, 'ţ'),
    ('t', 0x030C, 'ť'),
    ('u', 0x0303, 'ũ'),
    ('u', 0x030A, 'ů'),
    ('w', 0x0302, 'ŵ'),
    ('y', 0x0302, 'ŷ'),
    ('z', 0x0301, 'ź'),
    ('z', 0x030C, 'ž'),
];

/// Evens out the differences that are only writing style: capital letters,
/// the way an accented letter is stored, curly versus straight quotes,
/// dash styles and runs of spaces. Nothing else is changed, so "Deluxe"
/// editions and different words stay different.
pub fn normalise_name(s: &str) -> String {
    let mut composed = String::with_capacity(s.len());
    for c in s.chars() {
        let mapped = match c {
            '\u{2018}' | '\u{2019}' | '\u{201B}' | '\u{2032}' | '\u{02BC}' => '\'',
            '\u{201C}' | '\u{201D}' | '\u{201F}' | '\u{2033}' => '"',
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' => '-',
            '\u{00A0}' | '\u{2009}' | '\u{200A}' | '\u{202F}' => ' ',
            other => other,
        };
        let mark = mapped as u32;
        if (0x0300..=0x036F).contains(&mark) {
            if let Some(prev) = composed.chars().last() {
                if let Some(&(_, _, joined)) = COMPOSITIONS
                    .iter()
                    .find(|(b, m, _)| *m == mark && prev.to_lowercase().next() == Some(*b))
                {
                    composed.pop();
                    composed.push(joined);
                    continue;
                }
            }
        }
        composed.push(mapped);
    }
    composed
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// "Various Artists" and its common spellings. A compilation's artist says
/// nothing about which release it is, so it is never name-matched.
fn is_various_artists(artist: &str) -> bool {
    matches!(
        normalise_name(artist).as_str(),
        "various artists"
            | "various"
            | "va"
            | "v.a."
            | "verschiedene interpreten"
            | "artistes divers"
    )
}

/// Do the explicit/clean flags agree? Unknown on either side agrees.
fn explicit_agrees(facts: Option<bool>, apple: Option<&str>) -> bool {
    match (facts, apple) {
        (Some(true), Some("explicit")) => true,
        (Some(false), Some("notExplicit" | "cleaned")) => true,
        (Some(_), Some("explicit" | "notExplicit" | "cleaned")) => false,
        _ => true,
    }
}

/// The checks every found album must pass, whichever way it was found:
/// the album name (the #452 rule, so "Deluxe" still differs) and the
/// number of songs. Used alone for a barcode or an exact link, as a guard
/// against bad data.
pub fn names_and_count_agree(facts: &AlbumFacts, apple: &ItunesAlbum) -> bool {
    apple.track_count == Some(facts.track_count)
        && album_names_match(
            &normalise_name(&facts.album),
            &normalise_name(&apple.collection_name),
        )
}

/// The first stage of the name search: which of the found albums are even
/// possible. All of these must hold: the artist is the same once style
/// differences are evened out; the album name passes [`names_and_count_agree`];
/// the explicit/clean flags agree. A "Various Artists" album gets none.
pub fn shortlist<'a>(facts: &AlbumFacts, found: &'a [ItunesAlbum]) -> Vec<&'a ItunesAlbum> {
    if is_various_artists(&facts.album_artist) || facts.album_artist.trim().is_empty() {
        return Vec::new();
    }
    let artist = normalise_name(&facts.album_artist);
    let mut seen = std::collections::HashSet::new();
    found
        .iter()
        .filter(|a| seen.insert(a.collection_id.clone()))
        .filter(|a| normalise_name(&a.artist_name) == artist)
        .filter(|a| names_and_count_agree(facts, a))
        .filter(|a| explicit_agrees(facts.explicit, a.explicitness.as_deref()))
        .collect()
}

/// Second stage: does the album's own song list agree with the files?
/// Either every downloaded song's disc, track number and title appear in
/// the list (titles compared the same way as names), or every downloaded
/// song carries an ISRC and every one of them is in the list. No songs
/// downloaded, or an empty list, never agrees.
pub fn song_list_agrees(facts: &AlbumFacts, songs: &[AlbumSong]) -> bool {
    if facts.tracks.is_empty() || songs.is_empty() {
        return false;
    }
    let titles_agree = facts.tracks.iter().all(|t| {
        songs.iter().any(|s| {
            s.disc == t.disc
                && s.track == t.track
                && normalise_name(&s.title) == normalise_name(&t.title)
        })
    });
    if titles_agree {
        return true;
    }
    let all_have_isrc =
        facts.tracks.iter().all(|t| t.isrc.is_some()) && songs.iter().all(|s| s.isrc.is_some());
    if !all_have_isrc {
        return false;
    }
    facts.tracks.iter().all(|t| {
        let want = t
            .isrc
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_ascii_uppercase();
        songs.iter().any(|s| {
            s.isrc
                .as_deref()
                .unwrap_or_default()
                .trim()
                .to_ascii_uppercase()
                == want
        })
    })
}

/// The name search's answer: the number of the ONE album whose song list
/// agrees. `shortlisted` pairs each album that passed [`shortlist`] with its
/// song list. Two or more passing (a clean and an explicit edition, regional
/// copies) is no answer.
pub fn pick_apple_album(
    facts: &AlbumFacts,
    shortlisted: &[(&ItunesAlbum, Vec<AlbumSong>)],
) -> Option<String> {
    let mut passing = shortlisted
        .iter()
        .filter(|(_, songs)| song_list_agrees(facts, songs));
    let first = passing.next()?;
    if passing.next().is_some() {
        return None;
    }
    Some(first.0.collection_id.clone())
}

/// Turns a Spotify link into the plain form MusicBrainz stores:
/// `https://open.spotify.com/album/<id>` or `/track/<id>`. Drops the
/// `?si=` part, a `intl-xx/` country folder and a trailing slash. A bare
/// `spotify:` address is refused (it is not a link anyone stores), as is
/// anything else that is not exactly an album or track on `open.spotify.com`.
/// Returns the plain link and whether it names an album (`true`) or a
/// track (`false`).
pub fn normalise_spotify_link(link: &str) -> Option<(String, bool)> {
    let link = link.trim();
    let rest = link
        .strip_prefix("https://open.spotify.com/")
        .or_else(|| link.strip_prefix("http://open.spotify.com/"))?;
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    let mut parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts
        .first()
        .is_some_and(|p| p.len() > 5 && p.starts_with("intl-"))
    {
        parts.remove(0);
    }
    let [kind, id] = parts.as_slice() else {
        return None;
    };
    let is_album = match *kind {
        "album" => true,
        "track" => false,
        _ => return None,
    };
    if id.len() != 22 || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some((
        format!(
            "https://open.spotify.com/{}/{id}",
            if is_album { "album" } else { "track" }
        ),
        is_album,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> AlbumFacts {
        AlbumFacts {
            album_artist: "Some Artist".into(),
            album: "Some Album".into(),
            track_count: 2,
            explicit: Some(false),
            tracks: vec![
                TrackFact {
                    disc: 1,
                    track: 1,
                    title: "One".into(),
                    isrc: None,
                },
                TrackFact {
                    disc: 1,
                    track: 2,
                    title: "Two".into(),
                    isrc: None,
                },
            ],
        }
    }

    fn apple(id: &str, artist: &str, name: &str, count: u32, ex: &str) -> ItunesAlbum {
        ItunesAlbum {
            collection_id: id.into(),
            artist_name: artist.into(),
            collection_name: name.into(),
            track_count: Some(count),
            explicitness: Some(ex.into()),
            artwork_url_100: None,
        }
    }

    fn songs(titles: &[&str]) -> Vec<AlbumSong> {
        titles
            .iter()
            .enumerate()
            .map(|(i, t)| AlbumSong {
                disc: 1,
                track: i as u32 + 1,
                title: (*t).into(),
                isrc: None,
            })
            .collect()
    }

    fn pick(f: &AlbumFacts, found: &[ItunesAlbum], list: &[&str]) -> Option<String> {
        let short = shortlist(f, found);
        let paired: Vec<_> = short.into_iter().map(|a| (a, songs(list))).collect();
        pick_apple_album(f, &paired)
    }

    #[test]
    fn a_single_exact_album_is_picked() {
        let found = [apple("1", "Some Artist", "Some Album", 2, "notExplicit")];
        assert_eq!(
            pick(&facts(), &found, &["One", "Two"]).as_deref(),
            Some("1")
        );
    }

    #[test]
    fn a_clean_and_an_explicit_edition_together_give_no_answer() {
        let mut f = facts();
        f.explicit = None; // the files do not say, so both editions stay possible
        let found = [
            apple("1", "Some Artist", "Some Album", 2, "explicit"),
            apple("2", "Some Artist", "Some Album", 2, "cleaned"),
        ];
        assert_eq!(pick(&f, &found, &["One", "Two"]), None);
    }

    #[test]
    fn explicit_files_choose_the_explicit_edition_only() {
        let mut f = facts();
        f.explicit = Some(true);
        let found = [
            apple("1", "Some Artist", "Some Album", 2, "explicit"),
            apple("2", "Some Artist", "Some Album", 2, "cleaned"),
        ];
        assert_eq!(pick(&f, &found, &["One", "Two"]).as_deref(), Some("1"));
    }

    #[test]
    fn a_deluxe_edition_is_not_the_standard_album() {
        let found = [apple(
            "1",
            "Some Artist",
            "Some Album (Deluxe)",
            2,
            "notExplicit",
        )];
        assert_eq!(pick(&facts(), &found, &["One", "Two"]), None);
    }

    #[test]
    fn a_track_count_off_by_one_is_not_the_album() {
        let found = [apple("1", "Some Artist", "Some Album", 3, "notExplicit")];
        assert_eq!(pick(&facts(), &found, &["One", "Two", "Three"]), None);
    }

    #[test]
    fn various_artists_are_never_matched_by_name() {
        let mut f = facts();
        f.album_artist = "Various Artists".into();
        let found = [apple(
            "1",
            "Various Artists",
            "Some Album",
            2,
            "notExplicit",
        )];
        assert_eq!(pick(&f, &found, &["One", "Two"]), None);
    }

    #[test]
    fn titles_in_the_wrong_order_do_not_agree() {
        let found = [apple("1", "Some Artist", "Some Album", 2, "notExplicit")];
        assert_eq!(pick(&facts(), &found, &["Two", "One"]), None);
    }

    #[test]
    fn a_different_artist_is_not_the_album() {
        let found = [apple("1", "Other Artist", "Some Album", 2, "notExplicit")];
        assert_eq!(pick(&facts(), &found, &["One", "Two"]), None);
    }

    #[test]
    fn the_same_album_listed_twice_still_counts_once() {
        let found = [
            apple("1", "Some Artist", "Some Album", 2, "notExplicit"),
            apple("1", "Some Artist", "Some Album", 2, "notExplicit"),
        ];
        assert_eq!(
            pick(&facts(), &found, &["One", "Two"]).as_deref(),
            Some("1")
        );
    }

    #[test]
    fn writing_style_differences_are_evened_out_but_words_are_not() {
        assert_eq!(normalise_name("  Don\u{2019}t   STOP "), "don't stop");
        // The accent written as a separate mark equals the one-piece letter.
        assert_eq!(
            normalise_name("Cafe\u{0301}"),
            normalise_name("Caf\u{00E9}")
        );
        assert_ne!(normalise_name("Cafe"), normalise_name("Caf\u{00E9}"));
        assert_ne!(normalise_name("Album"), normalise_name("Album (Deluxe)"));
    }

    #[test]
    fn matching_isrcs_agree_even_when_titles_differ() {
        let mut f = facts();
        f.tracks[0].title = "One (Remastered)".into();
        f.tracks[0].isrc = Some("usabc1234567".into());
        f.tracks[1].isrc = Some("USABC1234568".into());
        let list = vec![
            AlbumSong {
                disc: 1,
                track: 1,
                title: "One".into(),
                isrc: Some("USABC1234567".into()),
            },
            AlbumSong {
                disc: 1,
                track: 2,
                title: "Two".into(),
                isrc: Some("USABC1234568".into()),
            },
        ];
        assert!(song_list_agrees(&f, &list));
        // One side without ISRCs: titles decide, and they differ.
        let mut no_isrc = list.clone();
        no_isrc[1].isrc = None;
        assert!(!song_list_agrees(&f, &no_isrc));
    }

    #[test]
    fn nothing_downloaded_or_no_song_list_never_agrees() {
        let mut f = facts();
        assert!(!song_list_agrees(&f, &[]));
        f.tracks.clear();
        assert!(!song_list_agrees(&f, &songs(&["One"])));
    }

    #[test]
    fn a_barcode_hit_still_has_to_pass_the_name_and_count_guard() {
        assert!(names_and_count_agree(
            &facts(),
            &apple("1", "x", "Some Album", 2, "notExplicit")
        ));
        assert!(!names_and_count_agree(
            &facts(),
            &apple("1", "x", "Other Album", 2, "notExplicit")
        ));
        assert!(!names_and_count_agree(
            &facts(),
            &apple("1", "x", "Some Album", 9, "notExplicit")
        ));
    }

    #[test]
    fn spotify_links_are_made_plain() {
        let id = "4uLU6hMCjMI75M1A2tKUQC";
        let plain = format!("https://open.spotify.com/album/{id}");
        assert_eq!(
            normalise_spotify_link(&format!("{plain}?si=abc")),
            Some((plain.clone(), true))
        );
        assert_eq!(
            normalise_spotify_link(&format!("https://open.spotify.com/intl-de/album/{id}/")),
            Some((plain, true))
        );
        assert_eq!(
            normalise_spotify_link(&format!("https://open.spotify.com/track/{id}")),
            Some((format!("https://open.spotify.com/track/{id}"), false))
        );
    }

    #[test]
    fn other_spotify_shapes_are_refused() {
        let id = "4uLU6hMCjMI75M1A2tKUQC";
        assert_eq!(normalise_spotify_link(&format!("spotify:album:{id}")), None);
        assert_eq!(
            normalise_spotify_link(&format!("https://open.spotify.com/playlist/{id}")),
            None
        );
        assert_eq!(
            normalise_spotify_link("https://open.spotify.com/album/short"),
            None
        );
        assert_eq!(
            normalise_spotify_link("https://example.com/album/4uLU6hMCjMI75M1A2tKUQC"),
            None
        );
        assert_eq!(normalise_spotify_link(""), None);
    }
}
