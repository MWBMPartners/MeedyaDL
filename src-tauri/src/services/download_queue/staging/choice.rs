// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// May this download be put together in a working folder? (#1448)
// ==============================================================
//
// One pure decision. The first version is deliberately narrow: one Apple
// Music album or song, with Overwrite off. Anything else keeps the ordinary
// route, and [`WhyNot`] says why in a sentence for the activity log.
//
// Pure: the facts about the folders are passed in. Nothing here reads a disk,
// and nothing calls it from the download path yet.

use std::path::PathBuf;

use crate::models::gamdl_options::GamdlOptions;
use crate::models::media_service::MediaServiceId;
use crate::models::settings::AppSettings;
use crate::services::apple_music_api::parse_apple_music_url;
use crate::utils::working_folders::{staged_path_fits_windows, StagingPlace};

/// The staged route is not finished (nothing moves the files in yet from the
/// download path). Until this is true the setting alone does nothing, so a
/// settings file edited by hand cannot use a half-built route.
pub(crate) const STAGING_ROUTE_READY: bool = false;

/// The longest path, in characters, a run is allowed for below its folder
/// when judging whether it fits on Windows.
pub(crate) const LONGEST_RELATIVE_ON_WINDOWS: usize = 180;

/// What is known about the folders, gathered by the caller.
#[derive(Debug, Clone)]
pub(crate) struct PlaceFacts {
    /// The library folder the files belong in.
    pub library: PathBuf,
    pub library_exists: bool,
    /// Where the working folders would go; `None` when none could be worked
    /// out.
    pub place: Option<StagingPlace>,
    pub windows: bool,
}

/// Where a staged run's folder goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunPlace {
    /// Holds one folder per run.
    pub staging_dir: PathBuf,
    /// The library the files are going to.
    pub library: PathBuf,
    /// One plain sentence about the place, empty when nothing needs saying.
    pub note: String,
}

/// Why a download keeps the ordinary route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WhyNot {
    /// The setting is off, or the route is not ready. Nothing is said.
    NotSwitchedOn,
    NotAppleMusic,
    NotOneAlbumOrSong,
    OverwriteOn,
    LyricsOnly,
    NoLibraryFolder,
    NoWorkingFolder,
    PathTooLong,
}

impl WhyNot {
    /// The activity-log line, or `None` when there is nothing to say.
    pub(crate) fn sentence(self) -> Option<&'static str> {
        let why = match self {
            Self::NotSwitchedOn => return None,
            Self::NotAppleMusic => "only Apple Music downloads can be put together first",
            Self::NotOneAlbumOrSong => "only a single album or song link can be put together first",
            Self::OverwriteOn => "\"Overwrite Existing Files\" is on",
            Self::LyricsOnly => "only lyrics are being downloaded",
            Self::NoLibraryFolder => "the music folder is not there yet",
            Self::NoWorkingFolder => "no working folder could be found for it",
            Self::PathTooLong => "the folder names would be too long for Windows",
        };
        Some(why)
    }
}

/// Whether this download may be put together in a working folder first, and
/// where. `options` are the merged options the download will run with.
#[allow(dead_code)] // Called by the download path once it is wired in.
pub(crate) fn staging_choice(
    settings: &AppSettings,
    options: &GamdlOptions,
    service: Option<&MediaServiceId>,
    urls: &[String],
    facts: &PlaceFacts,
) -> Result<RunPlace, WhyNot> {
    choice_when(STAGING_ROUTE_READY, settings, options, service, urls, facts)
}

/// [`staging_choice`] with "is the route ready?" passed in, for tests.
fn choice_when(
    ready: bool,
    settings: &AppSettings,
    options: &GamdlOptions,
    service: Option<&MediaServiceId>,
    urls: &[String],
    facts: &PlaceFacts,
) -> Result<RunPlace, WhyNot> {
    if !ready || !settings.staging_enabled {
        return Err(WhyNot::NotSwitchedOn);
    }
    if service != Some(&MediaServiceId::AppleMusic) {
        return Err(WhyNot::NotAppleMusic);
    }
    let [url] = urls else {
        return Err(WhyNot::NotOneAlbumOrSong);
    };
    // The host is checked as well: the link reader would find an Apple Music
    // address anywhere inside another site's link.
    if MediaServiceId::from_url(url) != Some(MediaServiceId::AppleMusic) {
        return Err(WhyNot::NotAppleMusic);
    }
    if !parse_apple_music_url(url)
        .is_some_and(|p| matches!(p.content_type.as_str(), "album" | "song"))
    {
        return Err(WhyNot::NotOneAlbumOrSong);
    }
    if options.overwrite == Some(true) {
        return Err(WhyNot::OverwriteOn);
    }
    if options.synced_lyrics_only == Some(true) {
        return Err(WhyNot::LyricsOnly);
    }
    if !facts.library_exists {
        return Err(WhyNot::NoLibraryFolder);
    }
    let Some(place) = &facts.place else {
        return Err(WhyNot::NoWorkingFolder);
    };
    // Every run name is eight characters (`short_run_id`).
    if facts.windows
        && !staged_path_fits_windows(&place.run_dir("00000000"), LONGEST_RELATIVE_ON_WINDOWS)
    {
        return Err(WhyNot::PathTooLong);
    }
    Ok(RunPlace {
        staging_dir: place.staging_dir.clone(),
        library: facts.library.clone(),
        note: place.note.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const ALBUM: &str = "https://music.apple.com/us/album/x/1649434004";

    struct Case {
        settings: AppSettings,
        options: GamdlOptions,
        service: Option<MediaServiceId>,
        urls: Vec<String>,
        facts: PlaceFacts,
    }

    /// A download that may be staged.
    fn good() -> Case {
        let library = PathBuf::from("/music");
        Case {
            settings: AppSettings {
                staging_enabled: true,
                ..Default::default()
            },
            options: GamdlOptions {
                overwrite: Some(false),
                synced_lyrics_only: Some(false),
                ..Default::default()
            },
            service: Some(MediaServiceId::AppleMusic),
            urls: vec![ALBUM.to_string()],
            facts: PlaceFacts {
                place: Some(StagingPlace::choose(&library, Path::new("/app"), |_, _| {
                    true
                })),
                library,
                library_exists: true,
                windows: false,
            },
        }
    }

    fn ask(case: &Case) -> Result<RunPlace, WhyNot> {
        choice_when(
            true,
            &case.settings,
            &case.options,
            case.service.as_ref(),
            &case.urls,
            &case.facts,
        )
    }

    #[test]
    fn one_album_or_song_with_overwrite_off_may_be_staged() {
        for url in [
            ALBUM,
            "https://music.apple.com/gb/album/x/1649434004?i=1649434005",
            "https://music.apple.com/us/song/x/1649434005",
        ] {
            let mut case = good();
            case.urls = vec![url.to_string()];
            let place = ask(&case).unwrap_or_else(|e| panic!("{url}: {e:?}"));
            assert_eq!(place.library, PathBuf::from("/music"));
            assert_eq!(
                place.staging_dir,
                PathBuf::from("/music/.MeedyaDL_temp.nosync")
            );
        }
    }

    #[test]
    fn every_reason_for_keeping_the_ordinary_route() {
        type Change = fn(&mut Case);
        let one = |url: &'static str| -> Vec<String> { vec![url.to_string()] };
        let table: &[(&str, Change, WhyNot)] = &[
            (
                "setting off",
                |c| c.settings.staging_enabled = false,
                WhyNot::NotSwitchedOn,
            ),
            (
                "another service",
                |c| c.service = Some(MediaServiceId::Spotify),
                WhyNot::NotAppleMusic,
            ),
            (
                "unknown service",
                |c| c.service = None,
                WhyNot::NotAppleMusic,
            ),
            (
                "another site naming an Apple link",
                |c| {
                    c.urls = vec![format!("https://example.com/?u={ALBUM}")];
                },
                WhyNot::NotAppleMusic,
            ),
            ("no link", |c| c.urls.clear(), WhyNot::NotOneAlbumOrSong),
            (
                "two links",
                |c| c.urls.push(ALBUM.to_string()),
                WhyNot::NotOneAlbumOrSong,
            ),
            (
                "overwrite on",
                |c| c.options.overwrite = Some(true),
                WhyNot::OverwriteOn,
            ),
            (
                "lyrics only",
                |c| c.options.synced_lyrics_only = Some(true),
                WhyNot::LyricsOnly,
            ),
            (
                "no library",
                |c| c.facts.library_exists = false,
                WhyNot::NoLibraryFolder,
            ),
            (
                "no working folder",
                |c| c.facts.place = None,
                WhyNot::NoWorkingFolder,
            ),
            (
                "too long for Windows",
                |c| {
                    c.facts.windows = true;
                    let long = PathBuf::from(format!("/{}", "m".repeat(60)));
                    c.facts.place =
                        Some(StagingPlace::choose(&long, Path::new("/app"), |_, _| true));
                },
                WhyNot::PathTooLong,
            ),
        ];
        for (name, change, expected) in table {
            let mut case = good();
            change(&mut case);
            assert_eq!(ask(&case), Err(*expected), "{name}");
        }
        for url in [
            "https://music.apple.com/us/artist/x/368433979",
            "https://music.apple.com/us/playlist/x/pl.abc123",
            "https://music.apple.com/us/music-video/x/1649434005",
            "https://music.apple.com/library/albums/l.AbC",
        ] {
            let mut case = good();
            case.urls = one(url);
            assert_eq!(ask(&case), Err(WhyNot::NotOneAlbumOrSong), "{url}");
        }
    }

    #[test]
    fn a_short_folder_fits_on_windows() {
        let mut case = good();
        case.facts.windows = true;
        assert!(ask(&case).is_ok());
    }

    #[test]
    fn the_route_is_not_ready_so_the_setting_alone_does_nothing() {
        let case = good();
        const { assert!(!STAGING_ROUTE_READY) };
        let answer = staging_choice(
            &case.settings,
            &case.options,
            case.service.as_ref(),
            &case.urls,
            &case.facts,
        );
        assert_eq!(answer, Err(WhyNot::NotSwitchedOn));
        assert_eq!(WhyNot::NotSwitchedOn.sentence(), None);
        assert!(WhyNot::OverwriteOn.sentence().is_some());
    }
}
