// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// The library check's judgement (#1448, step S2).
// ===============================================
//
// Pure: the songs a download wants, and the files found in the library, in;
// one verdict per song out. Nothing here reads a file or asks the network.
//
// The rule that matters: a song counts as "already there" only when a file's
// own tags prove it is that song — Apple Music's song number (current or an
// earlier one), or, only for a file that carries no song number, the recording
// code (ISRC) together with the same disc and track number. A file name on its own never does. When it cannot be told,
// the answer says so, and the caller behaves as if the check did not exist.

use std::path::PathBuf;

/// The format a library file is in, as far as it can be told from its tags
/// and name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Format {
    Lossless,
    Atmos,
    /// A lossy format, by the name the codec list uses for it (`aac`,
    /// `aac-binaural`, `ac3`, …).
    Lossy(String),
    /// Not enough to tell.
    Unknown,
}

/// One music file found in a candidate album folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundFile {
    pub path: PathBuf,
    /// Apple Music's song number from the file, current first, then earlier
    /// ones. Empty when the file carries none.
    pub song_ids: Vec<String>,
    /// Recording codes from the file's tags.
    pub isrcs: Vec<String>,
    pub disc: Option<u32>,
    pub track: Option<u32>,
    pub format: Format,
    /// The file is only in the cloud. It is never opened, so nothing else
    /// about it is known.
    pub cloud_only: bool,
    /// The file could not be read.
    pub unreadable: bool,
}

/// One song the download wants.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WantedSong {
    pub song_id: String,
    pub disc: u32,
    pub track: u32,
    pub isrc: Option<String>,
    pub duration_ms: Option<u64>,
}

/// The songs a download wants, from one album.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WantedAlbum {
    pub album_id: String,
    pub storefront: String,
    pub artist: String,
    pub name: String,
    pub songs: Vec<WantedSong>,
}

/// What the library holds of one wanted song.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SongVerdict {
    /// A lossless or Dolby Atmos copy.
    Have { path: PathBuf, format: Format },
    /// Only lossy copies.
    HaveLossyOnly { path: PathBuf },
    /// No copy.
    Missing,
    /// It could not be told.
    CannotTell(String),
}

impl SongVerdict {
    /// Whether the check says some copy of the song is there.
    pub fn is_present(&self) -> bool {
        matches!(self, Self::Have { .. } | Self::HaveLossyOnly { .. })
    }
}

/// One wanted song with its verdict and the files proved to be it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SongPicture {
    pub song: WantedSong,
    pub verdict: SongVerdict,
    /// Every readable file proved to be this song.
    pub copies: Vec<FoundFile>,
}

/// Whether `file`'s own tags prove it is `song`.
pub fn proves_song(file: &FoundFile, song: &WantedSong) -> bool {
    if file.cloud_only || file.unreadable {
        return false;
    }
    // A file with a song number is judged by its numbers alone. The recording
    // code is only for files that carry none: the same recording is sold under
    // several song numbers (another edition, a clean version).
    if !file.song_ids.is_empty() {
        return !song.song_id.is_empty() && file.song_ids.contains(&song.song_id);
    }
    let same_place = file.disc == Some(song.disc) && file.track == Some(song.track);
    same_place
        && song.isrc.as_deref().is_some_and(|wanted| {
            !wanted.trim().is_empty()
                && file
                    .isrcs
                    .iter()
                    .any(|i| i.trim().eq_ignore_ascii_case(wanted.trim()))
        })
}

/// A verdict for each wanted song, in the album's order.
pub fn judge(wanted: &WantedAlbum, found: &[FoundFile]) -> Vec<SongPicture> {
    let cloud = found.iter().any(|f| f.cloud_only);
    wanted
        .songs
        .iter()
        .map(|song| {
            let copies: Vec<FoundFile> = found
                .iter()
                .filter(|f| proves_song(f, song))
                .cloned()
                .collect();
            let best = copies
                .iter()
                .find(|f| matches!(f.format, Format::Lossless | Format::Atmos));
            let verdict = if let Some(f) = best {
                SongVerdict::Have {
                    path: f.path.clone(),
                    format: f.format.clone(),
                }
            } else if let Some(f) = copies.iter().find(|f| matches!(f.format, Format::Lossy(_))) {
                SongVerdict::HaveLossyOnly {
                    path: f.path.clone(),
                }
            } else if !copies.is_empty() {
                SongVerdict::CannotTell("its format could not be told".to_string())
            } else if cloud {
                // A cloud-only file may be any of the songs.
                SongVerdict::CannotTell("some files are only in the cloud".to_string())
            } else if found.iter().any(|f| could_be_unproved(f, song)) {
                SongVerdict::CannotTell(
                    "a file at that track number could not be identified".to_string(),
                )
            } else {
                SongVerdict::Missing
            };
            SongPicture {
                song: song.clone(),
                verdict,
                copies,
            }
        })
        .collect()
}

/// A file that might be `song` but carries nothing to prove or disprove it:
/// unreadable, or no song number and the same (or an unknown) place.
fn could_be_unproved(file: &FoundFile, song: &WantedSong) -> bool {
    if file.unreadable {
        return true;
    }
    file.song_ids.is_empty()
        && file.disc.is_none_or(|d| d == song.disc)
        && file.track.is_none_or(|t| t == song.track)
}

/// How the check compared with what GAMDL itself skipped as already there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Comparison {
    /// Songs the check gave a definite answer for.
    pub compared: usize,
    /// Of those, how many GAMDL answered the same way.
    pub agreed: usize,
    /// Songs the check says are there that GAMDL did not skip.
    pub check_only: Vec<String>,
    /// Songs GAMDL skipped that the check says are missing.
    pub gamdl_only: Vec<String>,
    /// Songs the check could not tell.
    pub cannot_tell: usize,
    /// Files GAMDL skipped that match no wanted song.
    pub unmatched_skips: usize,
}

/// Compares the picture taken before a run with the files GAMDL then said it
/// skipped as already there (`skipped`, each read like any library file).
pub fn compare(songs: &[SongPicture], skipped: &[FoundFile]) -> Comparison {
    let mut result = Comparison {
        unmatched_skips: skipped
            .iter()
            .filter(|f| !songs.iter().any(|s| is_this_song(f, s)))
            .count(),
        ..Default::default()
    };
    for picture in songs {
        if matches!(picture.verdict, SongVerdict::CannotTell(_)) {
            result.cannot_tell += 1;
            continue;
        }
        let gamdl_has = skipped.iter().any(|f| is_this_song(f, picture));
        let check_has = picture.verdict.is_present();
        result.compared += 1;
        if gamdl_has == check_has {
            result.agreed += 1;
        } else if check_has {
            result.check_only.push(song_label(&picture.song));
        } else {
            result.gamdl_only.push(song_label(&picture.song));
        }
    }
    result
}

/// A skipped file is a song when it is one of the files proved to be it, or
/// its own tags prove it.
fn is_this_song(file: &FoundFile, picture: &SongPicture) -> bool {
    picture.copies.iter().any(|c| c.path == file.path) || proves_song(file, &picture.song)
}

/// A song named for the activity log.
fn song_label(song: &WantedSong) -> String {
    format!(
        "disc {} track {} (song {})",
        song.disc, song.track, song.song_id
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn album(songs: &[(&str, u32, u32)]) -> WantedAlbum {
        WantedAlbum {
            album_id: "900".to_string(),
            storefront: "gb".to_string(),
            artist: "Artist".to_string(),
            name: "Album".to_string(),
            songs: songs
                .iter()
                .map(|(id, disc, track)| WantedSong {
                    song_id: (*id).to_string(),
                    disc: *disc,
                    track: *track,
                    isrc: None,
                    duration_ms: None,
                })
                .collect(),
        }
    }

    pub(crate) fn file(path: &str, ids: &[&str], track: u32, format: Format) -> FoundFile {
        FoundFile {
            path: PathBuf::from(path),
            song_ids: ids.iter().map(|s| (*s).to_string()).collect(),
            isrcs: Vec::new(),
            disc: Some(1),
            track: Some(track),
            format,
            cloud_only: false,
            unreadable: false,
        }
    }

    fn verdict(wanted: &WantedAlbum, found: &[FoundFile]) -> SongVerdict {
        judge(wanted, found)[0].verdict.clone()
    }

    #[test]
    fn a_current_song_number_proves_the_song() {
        let v = verdict(
            &album(&[("1", 1, 1)]),
            &[file("/a.m4a", &["1"], 7, Format::Lossless)],
        );
        assert_eq!(
            v,
            SongVerdict::Have {
                path: "/a.m4a".into(),
                format: Format::Lossless
            }
        );
    }

    #[test]
    fn an_earlier_song_number_proves_the_song() {
        let v = verdict(
            &album(&[("1", 1, 1)]),
            &[file("/a.m4a", &["55", "1"], 1, Format::Atmos)],
        );
        assert!(matches!(v, SongVerdict::Have { .. }), "{v:?}");
    }

    #[test]
    fn a_recording_code_needs_the_same_disc_and_track() {
        let mut wanted = album(&[("1", 1, 3)]);
        wanted.songs[0].isrc = Some("GBAAA0000001".to_string());
        let mut f = file("/a.m4a", &[], 3, Format::Lossless);
        f.isrcs = vec!["gbaaa0000001".to_string()];
        assert!(matches!(
            verdict(&wanted, std::slice::from_ref(&f)),
            SongVerdict::Have { .. }
        ));
        // A file that carries a song number of its own is judged by that
        // number alone: the code does not make it this song.
        let mut numbered = f.clone();
        numbered.song_ids = vec!["2".to_string()];
        assert_eq!(verdict(&wanted, &[numbered]), SongVerdict::Missing);
        f.track = Some(4);
        assert_eq!(verdict(&wanted, &[f]), SongVerdict::Missing);
    }

    #[test]
    fn a_name_alone_never_counts() {
        // Right name and track number, nothing in its tags to prove it.
        let f = file("/Album/01 Song.m4a", &[], 1, Format::Unknown);
        let v = verdict(&album(&[("1", 1, 1)]), &[f]);
        assert!(matches!(v, SongVerdict::CannotTell(_)), "{v:?}");
        // Proved to be another song: this one is missing.
        let other = file("/Album/01 Song.m4a", &["2"], 1, Format::Lossless);
        assert_eq!(
            verdict(&album(&[("1", 1, 1)]), &[other]),
            SongVerdict::Missing
        );
    }

    #[test]
    fn only_a_lossy_copy_is_said_to_be_lossy_only() {
        let f = file("/a.m4a", &["1"], 1, Format::Lossy("aac".to_string()));
        assert_eq!(
            verdict(&album(&[("1", 1, 1)]), &[f]),
            SongVerdict::HaveLossyOnly {
                path: "/a.m4a".into()
            }
        );
    }

    #[test]
    fn a_cloud_only_file_means_it_cannot_be_told() {
        let mut f = file("/cloud.m4a", &["1"], 1, Format::Lossless);
        f.cloud_only = true;
        let v = verdict(&album(&[("1", 1, 1)]), &[f.clone()]);
        assert!(matches!(v, SongVerdict::CannotTell(_)), "{v:?}");
        // A song proved by another, local file is still there.
        let local = file("/local.m4a", &["1"], 1, Format::Lossless);
        let v = verdict(&album(&[("1", 1, 1)]), &[f, local]);
        assert!(matches!(v, SongVerdict::Have { .. }), "{v:?}");
    }

    #[test]
    fn comparing_with_gamdls_skips_counts_each_side() {
        let wanted = album(&[("1", 1, 1), ("2", 1, 2), ("3", 1, 3), ("4", 1, 4)]);
        let found = [
            file("/1.m4a", &["1"], 1, Format::Lossless),
            file("/2.m4a", &["2"], 2, Format::Lossless),
            file("/4.m4a", &[], 4, Format::Unknown),
        ];
        let songs = judge(&wanted, &found);
        // GAMDL skipped song 1 and something unknown; it did not skip song 2.
        let skipped = [
            found[0].clone(),
            file("/other.m4a", &["99"], 9, Format::Unknown),
        ];
        let c = compare(&songs, &skipped);
        assert_eq!((c.compared, c.agreed, c.cannot_tell), (3, 2, 1), "{c:?}");
        assert_eq!(c.check_only.len(), 1);
        assert!(c.gamdl_only.is_empty());
        assert_eq!(c.unmatched_skips, 1);
    }
}
