// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// The folder a GAMDL run writes into (#1448, step S1).
// ====================================================
//
// One source for that answer. Every GAMDL run is built from a [`RunFolder`],
// so a call site that forgets to say where it writes does not compile, and a
// test (`the_queue_never_reads_the_saved_download_folder_itself`) fails if
// the queue code reads the saved setting on its own again. A later step puts
// a download together in a folder of its own first; only this file will have
// to know.
//
// GAMDL 3 and 4 are both always named the folder (#1512).
//
// Every run writes straight into the library (`Route::InPlace`) while
// `staging::choice::STAGING_ROUTE_READY` is false.

use std::path::{Path, PathBuf};

use tauri::AppHandle;

use crate::models::gamdl_options::GamdlOptions;
use crate::models::settings::AppSettings;
use crate::services::config_service;
use crate::services::download_queue::staging::choice::{RunPlace, WhyNot};
use crate::services::gamdl_capabilities::GamdlCliGeneration;

/// Set once the old-default-folder line has been shown in this app run.
static NOTE_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The library folder the person's music belongs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LibraryRoot(pub PathBuf);

/// How a run's files get into the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Route {
    /// GAMDL writes straight into the library.
    InPlace,
    /// GAMDL writes into a private folder of MeedyaDL's own and nothing it
    /// writes there reaches the library by moving: a repair download, from
    /// which only the checked file is swapped in.
    Private {
        #[allow(dead_code)]
        run_id: String,
    },
    /// GAMDL writes into a working folder, and the finished files are moved
    /// into the library afterwards (#1448). Nothing takes this route while
    /// `staging::choice::STAGING_ROUTE_READY` is false.
    Staged {
        #[allow(dead_code)]
        run_id: String,
    },
}

/// Where the folder came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// Stated for this run (the download's own options, or a folder an
    /// earlier run of the same download recorded).
    Stated,
    /// The saved "download folder" setting.
    Saved,
    /// Nothing is set anywhere: the usual Music folder.
    Usual,
}

/// The folder one GAMDL run writes into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunFolder {
    /// Empty only when nothing is set and the usual Music folder cannot be
    /// found.
    pub dir: PathBuf,
    /// The library this run's files end up in (the same as `dir` in place).
    pub library: LibraryRoot,
    /// How the files get there.
    pub route: Route,
    source: Source,
}

impl RunFolder {
    /// Works out the folder for a run with `options`, at the moment it is
    /// about to start: the run's own folder if it has one, else the saved
    /// setting, else the usual Music folder.
    ///
    /// # Errors
    ///
    /// The folder that would be used is one MeedyaDL refuses (a ".." step);
    /// the message names it (#1419).
    pub(crate) fn resolve(app: &AppHandle, options: &GamdlOptions) -> Result<Self, String> {
        let own = non_blank(options.output_path.as_deref());
        let saved = if own.is_none() {
            match config_service::load_settings(app) {
                Ok(settings) => Some(settings.output_path),
                Err(e) => {
                    log::warn!("Could not read settings for the download folder: {e}");
                    None
                }
            }
        } else {
            None
        };
        Self::choose(own, saved.as_deref(), || {
            config_service::get_default_output_path().ok()
        })
    }

    /// A private folder of MeedyaDL's own, for repairing one damaged file
    /// (#1508). Nothing written there reaches the library.
    pub(crate) fn private(folder: &Path, run_id: &str) -> Self {
        Self {
            dir: folder.to_path_buf(),
            library: LibraryRoot(folder.to_path_buf()),
            route: Route::Private {
                run_id: run_id.to_string(),
            },
            source: Source::Stated,
        }
    }

    /// This run sent through the working folder `choice` names, for the run
    /// `run_id`; unchanged when `choice` says why not. The library stays the
    /// real one.
    pub(crate) fn staged(mut self, choice: &Result<RunPlace, WhyNot>, run_id: &str) -> Self {
        if let Ok(place) = choice {
            self.dir = place.staging_dir.join(run_id);
            self.route = Route::Staged {
                run_id: run_id.to_string(),
            };
            // Named to GAMDL whatever it was before.
            self.source = Source::Stated;
        }
        self
    }

    /// The library side of this run: what it already holds is looked for here.
    /// The same folder, unless the run is put together elsewhere first.
    pub(crate) fn library_side(&self) -> Self {
        if !self.is_staged() {
            return self.clone();
        }
        Self {
            dir: self.library.0.clone(),
            library: self.library.clone(),
            route: Route::InPlace,
            source: Source::Stated,
        }
    }

    /// Whether this run's files are put together in a working folder first.
    pub(crate) fn is_staged(&self) -> bool {
        matches!(self.route, Route::Staged { .. })
    }

    /// [`Self::resolve`] with the facts passed in.
    pub(crate) fn choose(
        own: Option<&str>,
        saved: Option<&str>,
        usual: impl FnOnce() -> Option<String>,
    ) -> Result<Self, String> {
        let (folder, source) = if let Some(own) = non_blank(own) {
            (own.to_string(), Source::Stated)
        } else if let Some(saved) = non_blank(saved) {
            // Refused as typed, so the message names what the person sees.
            if let Some(why) = config_service::download_folder_refusal(saved) {
                return Err(why);
            }
            (saved.trim().to_string(), Source::Saved)
        } else {
            (usual().unwrap_or_default(), Source::Usual)
        };
        if let Some(why) = config_service::download_folder_refusal(&folder) {
            return Err(why);
        }
        let dir = PathBuf::from(folder);
        Ok(Self {
            library: LibraryRoot(dir.clone()),
            dir,
            route: Route::InPlace,
            source,
        })
    }

    /// The folder as text, or `None` when it could not be worked out.
    pub(crate) fn dir_text(&self) -> Option<&str> {
        self.dir.to_str().filter(|d| !d.is_empty())
    }

    /// The same folder, to be named to GAMDL even if it was only the usual
    /// Music folder. For the follow-up runs that have always named the
    /// folder the main run recorded.
    pub(crate) fn stated(&self) -> Self {
        let mut folder = self.clone();
        folder.source = Source::Stated;
        folder
    }

    /// The folder GAMDL is told to use, which is also where its files can be
    /// looked for. Every GAMDL, version 3 and 4 alike, is always named the
    /// folder (maintainer's decision of 9 Dec 2026, #1512): MeedyaDL decides
    /// where files go, never the downloader's own default. `None` only when
    /// no folder at all could be worked out.
    pub(crate) fn folder_for_gamdl(&self, _generation: GamdlCliGeneration) -> Option<&str> {
        self.dir_text()
    }

    /// One plain line, at most once per app run, for a GAMDL 3 download whose
    /// folder was not set anywhere (so it is the usual Music folder) while
    /// GAMDL 3's own old default, a folder called `Apple Music` beside where
    /// the app was started, exists (#1512). Earlier downloads may sit there.
    /// `None` at any other time.
    pub(crate) fn old_default_folder_note(&self, generation: GamdlCliGeneration) -> Option<String> {
        let old = std::env::current_dir().ok()?.join("Apple Music");
        self.old_default_folder_note_for(generation, &old, &NOTE_SHOWN)
    }

    /// [`Self::old_default_folder_note`] with the old folder and the
    /// "already said" flag passed in.
    fn old_default_folder_note_for(
        &self,
        generation: GamdlCliGeneration,
        old_default: &Path,
        shown: &std::sync::atomic::AtomicBool,
    ) -> Option<String> {
        use std::sync::atomic::Ordering;
        // "Not 3": only GAMDL 3 had that old default folder.
        if generation != GamdlCliGeneration::V3
            || self.source != Source::Usual
            || !old_default.is_dir()
            || old_default == self.dir
        {
            return None;
        }
        if shown.swap(true, Ordering::SeqCst) {
            return None;
        }
        Some(format!(
            "Downloads now go to {}. Earlier downloads may be in the folder \"{}\"; \
             nothing there was moved or changed.",
            self.dir.display(),
            old_default.display()
        ))
    }

    /// [`Self::folder_for_gamdl`] for the installed GAMDL.
    pub(crate) fn folder_for_installed_gamdl(&self) -> Option<&Path> {
        self.folder_for_gamdl(crate::services::gamdl_capabilities::detected_cli_generation())
            .map(Path::new)
    }

    /// `options` as this run must be built: the folder always comes from
    /// here, whatever the options say.
    pub(crate) fn apply(
        &self,
        options: &GamdlOptions,
        generation: GamdlCliGeneration,
    ) -> GamdlOptions {
        GamdlOptions {
            output_path: self.folder_for_gamdl(generation).map(str::to_string),
            ..options.clone()
        }
    }
}

/// `Some` unless the text is missing, empty or only spaces.
fn non_blank(folder: Option<&str>) -> Option<&str> {
    folder.filter(|f| !f.trim().is_empty())
}

/// The folder the queue-wide "can the download folder be written to?" check
/// looks at: the saved setting, else the usual Music folder. A folder
/// MeedyaDL refuses is still looked at, as before; the download itself
/// refuses it by name.
pub(crate) fn folder_for_write_check(settings: &AppSettings) -> Option<String> {
    if settings.output_path.is_empty() {
        config_service::get_default_output_path().ok()
    } else {
        Some(settings.output_path.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use GamdlCliGeneration::{V3, V4};

    fn usual() -> Option<String> {
        Some("/Users/x/Music/Apple Music".to_string())
    }

    #[test]
    fn the_runs_own_folder_wins() {
        let f = RunFolder::choose(Some("/own"), Some("/saved"), usual).unwrap();
        assert_eq!(f.dir, PathBuf::from("/own"));
        assert_eq!(f.library, LibraryRoot(PathBuf::from("/own")));
        assert_eq!(f.route, Route::InPlace);
        assert_eq!(f.folder_for_gamdl(V3), Some("/own"));
        assert_eq!(f.folder_for_gamdl(V4), Some("/own"));
    }

    #[test]
    fn the_saved_setting_is_next_with_outer_spaces_removed() {
        for own in [None, Some(""), Some("   ")] {
            let f = RunFolder::choose(own, Some(" /saved "), usual).unwrap();
            assert_eq!(f.folder_for_gamdl(V3), Some("/saved"), "{own:?}");
        }
    }

    #[test]
    fn with_nothing_set_both_gamdl_generations_are_given_the_usual_folder() {
        let f = RunFolder::choose(None, Some("  "), usual).unwrap();
        assert_eq!(f.dir_text(), Some("/Users/x/Music/Apple Music"));
        assert_eq!(f.folder_for_gamdl(V3), Some("/Users/x/Music/Apple Music"));
        assert_eq!(f.folder_for_gamdl(V4), Some("/Users/x/Music/Apple Music"));
    }

    #[test]
    fn gamdl_3_always_gets_the_folder_through_its_own_flag() {
        let f = RunFolder::choose(None, None, usual).unwrap();
        let args = f.apply(&GamdlOptions::default(), V3).to_cli_args();
        let at = args
            .iter()
            .position(|a| a == "--output-path")
            .expect("flag");
        assert_eq!(args[at + 1], "/Users/x/Music/Apple Music");
        assert_eq!(args.iter().filter(|a| *a == "--output-path").count(), 1);
    }

    #[test]
    fn old_default_folder_line_is_said_once_and_only_when_it_applies() {
        use std::sync::atomic::AtomicBool;
        let dir = std::env::temp_dir().join(format!("meedya-old-default-{}", std::process::id()));
        let old = dir.join("Apple Music");
        std::fs::create_dir_all(&old).unwrap();
        let usual_folder = RunFolder::choose(None, None, usual).unwrap();
        let saved = RunFolder::choose(None, Some("/saved"), usual).unwrap();

        let shown = AtomicBool::new(false);
        // Not for a saved folder, not for GAMDL 4, not for a missing folder.
        assert!(saved
            .old_default_folder_note_for(V3, &old, &shown)
            .is_none());
        assert!(usual_folder
            .old_default_folder_note_for(V4, &old, &shown)
            .is_none());
        assert!(usual_folder
            .old_default_folder_note_for(V3, &dir.join("nope"), &shown)
            .is_none());
        let line = usual_folder
            .old_default_folder_note_for(V3, &old, &shown)
            .unwrap();
        assert!(line.contains("Earlier downloads"), "{line}");
        // Only once.
        assert!(usual_folder
            .old_default_folder_note_for(V3, &old, &shown)
            .is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_usual_folder_leaves_it_unknown() {
        let f = RunFolder::choose(None, None, || None).unwrap();
        assert_eq!(f.dir_text(), None);
        assert_eq!(f.folder_for_gamdl(V4), None);
        assert_eq!(f.stated().folder_for_gamdl(V3), None);
    }

    #[test]
    fn a_folder_with_a_parent_step_is_refused_by_name() {
        for (own, saved) in [
            (Some("/Volumes/X/../Music"), None),
            (None, Some("/Volumes/X/../Music")),
            (Some("  "), Some("/Volumes/X/../Music")),
        ] {
            let err = RunFolder::choose(own, saved, usual).unwrap_err();
            assert!(err.contains("/Volumes/X/../Music"), "{err}");
        }
        // A refused saved setting does not matter when the run has its own.
        assert!(RunFolder::choose(Some("/own"), Some("/a/../b"), usual).is_ok());
    }

    #[test]
    fn repairs_use_the_private_route_which_is_not_staged() {
        let f = RunFolder::private(Path::new("/cache/repairs/abc"), "abc");
        assert_eq!(f.dir, PathBuf::from("/cache/repairs/abc"));
        assert_eq!(f.library, LibraryRoot(f.dir.clone()));
        assert_eq!(
            f.route,
            Route::Private {
                run_id: "abc".to_string()
            }
        );
        assert!(!f.is_staged());
        for generation in [V3, V4] {
            assert_eq!(f.folder_for_gamdl(generation), Some("/cache/repairs/abc"));
        }
    }

    #[test]
    fn a_refused_choice_leaves_the_run_exactly_as_it_was() {
        let options = GamdlOptions::default();
        for plain in [
            RunFolder::choose(Some("/own"), None, usual).unwrap(),
            RunFolder::choose(None, None, usual).unwrap(),
        ] {
            let after = plain
                .clone()
                .staged(&Err(WhyNot::NotSwitchedOn), "ab12cd34");
            assert_eq!(after, plain);
            assert!(!after.is_staged());
            assert_eq!(
                after.apply(&options, V3).to_cli_args(),
                plain.apply(&options, V3).to_cli_args()
            );
            let urls = vec!["https://music.apple.com/us/album/x/1".to_string()];
            let v4 = |f: &RunFolder| {
                crate::services::gamdl_service::gamdl_v4_args(&urls, &f.apply(&options, V4))
                    .unwrap()
            };
            assert_eq!(v4(&after), v4(&plain));
        }
    }

    #[test]
    fn a_staged_run_writes_in_its_own_folder_and_keeps_the_real_library() {
        let plain = RunFolder::choose(None, Some("/music"), usual).unwrap();
        let place = RunPlace {
            staging_dir: PathBuf::from("/music/.MeedyaDL_temp.nosync"),
            library: PathBuf::from("/music"),
            note: String::new(),
        };
        let staged = plain.clone().staged(&Ok(place), "ab12cd34");
        assert!(staged.is_staged());
        assert_eq!(
            staged.dir,
            PathBuf::from("/music/.MeedyaDL_temp.nosync/ab12cd34")
        );
        assert_eq!(staged.library, plain.library);
        // By its parts: Windows joins folder names with a backslash.
        assert_eq!(
            staged.folder_for_gamdl(V4).map(std::path::Path::new),
            Some(std::path::Path::new(
                "/music/.MeedyaDL_temp.nosync/ab12cd34"
            ))
        );
    }

    #[test]
    fn both_builders_send_the_run_folder_whatever_the_options_say() {
        let folder = RunFolder::choose(Some("/run"), None, usual).unwrap();
        let options = GamdlOptions {
            output_path: Some("/other".to_string()),
            ..Default::default()
        };
        let urls = vec!["https://music.apple.com/us/album/x/1".to_string()];

        let v3 = folder.apply(&options, V3).to_cli_args();
        let v4 = crate::services::gamdl_service::gamdl_v4_args(&urls, &folder.apply(&options, V4))
            .unwrap();
        for (args, flag) in [(v3, "--output-path"), (v4, "--output-dir")] {
            let at = args.iter().position(|a| a == flag).expect(flag);
            assert_eq!(args[at + 1], "/run", "{args:?}");
            assert!(!args.iter().any(|a| a == "/other"), "{args:?}");
        }
        // And the one builder both go through uses `apply`.
        let service = include_str!("../gamdl_service.rs");
        assert!(service.contains("folder.apply(options, generation)"));
        assert!(
            !service.contains("settings.output_path"),
            "the builder must not read the saved folder itself"
        );
    }

    /// The queue's own code never reads the saved download folder: it asks
    /// this file. Allowed: `options.rs` (which merges the setting into a
    /// new download's options) and `notifications.rs` ("open the download
    /// folder", which is not a run).
    #[test]
    fn the_queue_never_reads_the_saved_download_folder_itself() {
        let sources = [
            ("checking.rs", include_str!("checking.rs")),
            ("checking_tests.rs", include_str!("checking_tests.rs")),
            ("repair.rs", include_str!("repair.rs")),
            ("repair_app.rs", include_str!("repair_app.rs")),
            ("repair_tests.rs", include_str!("repair_tests.rs")),
            ("companion_lyrics.rs", include_str!("companion_lyrics.rs")),
            ("companions.rs", include_str!("companions.rs")),
            ("helpers.rs", include_str!("helpers.rs")),
            ("lyrics_pass.rs", include_str!("lyrics_pass.rs")),
            ("lyrics_steps.rs", include_str!("lyrics_steps.rs")),
            ("mod.rs", include_str!("mod.rs")),
            ("persistence.rs", include_str!("persistence.rs")),
            (
                "processing.rs",
                crate::services::download_queue::enrichment::processing_text(),
            ),
            ("stuck_runs.rs", include_str!("stuck_runs.rs")),
        ];
        for (name, source) in sources {
            // Tests inside a file may build settings as they like.
            let code = source.split("\nmod tests {").next().unwrap_or(source);
            let packed: String = code.chars().filter(|c| !c.is_whitespace()).collect();
            assert!(
                !packed.contains("settings.output_path"),
                "{name} reads the saved download folder; use run_folder"
            );
            // Nor straight off a settings load, e.g.
            // `load_settings(app).ok().map(|s| s.output_path)`.
            for (at, _) in packed.match_indices("load_settings") {
                let next: String = packed[at..].chars().take(120).collect();
                assert!(
                    !next.contains(".output_path"),
                    "{name} reads the saved download folder; use run_folder"
                );
            }
        }
        // A new file in the folder must be added to the list above.
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/services/download_queue");
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".rs")
                && ![
                    "options.rs",
                    "notifications.rs",
                    "run_folder.rs",
                    "tests.rs",
                ]
                .contains(&name.as_str())
            {
                assert!(
                    sources.iter().any(|(n, _)| *n == name),
                    "{name} is not checked"
                );
            }
        }
    }
}
