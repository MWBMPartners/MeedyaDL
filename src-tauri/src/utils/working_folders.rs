// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// MeedyaDL's own working folders (#1448).
// =======================================
//
// Two folders MeedyaDL may keep inside (or beside) the download folder hold
// files that are not part of the library yet, or no longer are:
//
//   - `.MeedyaDL_temp.nosync` — a download being put together
//   - `.MeedyaDL_held.nosync` — files a download replaced, kept for a while
//
// Every search through the download folder has to step over them: a file in
// either must never be counted, tagged, renamed, converted or reported as the
// person's own. `.nosync` asks cloud-sync services to leave them alone.
//
// The names live here and nowhere else. The shared walkers in `fs_walk` use
// [`is_working_folder`] already; a hand-written walker has to call it itself.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::sync_folders::{sync_service_of, SyncService};

/// The folder a download is put together in before it is moved into place.
pub const STAGING_DIR_NAME: &str = ".MeedyaDL_temp.nosync";

/// The folder holding files a download replaced.
pub const HELD_DIR_NAME: &str = ".MeedyaDL_held.nosync";

/// Whether `name` (one folder name, not a path) is one of MeedyaDL's working
/// folders. Letter case is ignored, because most Mac and Windows drives
/// ignore it too and a copied or renamed folder can come back in another case.
pub fn is_working_folder(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        name.eq_ignore_ascii_case(STAGING_DIR_NAME) || name.eq_ignore_ascii_case(HELD_DIR_NAME)
    })
}

/// [`is_working_folder`] for the last part of `path`.
pub fn is_working_folder_path(path: &Path) -> bool {
    path.file_name().is_some_and(is_working_folder)
}

/// Files that ask media servers and indexers to ignore a folder (Plex,
/// Jellyfin and Emby, Android). The first two hold the lines written inside.
pub const PLEX_IGNORE_FILE: &str = ".plexignore";
pub const GENERIC_IGNORE_FILE: &str = ".ignore";
pub const NOMEDIA_FILE: &str = ".nomedia";

/// A staged path longer than this (in characters) is not used on Windows
/// without long-path support (the plan's section 1).
pub const WINDOWS_SAFE_PATH_LEN: usize = 250;

/// Where the two working folders for one library live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaceKind {
    /// Inside the library: a move is a plain rename.
    InsideLibrary,
    /// Inside the app's own data folder (the library is synced, and the app
    /// data is on the same drive).
    AppData,
}

/// The chosen homes of the staging and hold folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagingPlace {
    /// Holds one sub-folder per run.
    pub staging_dir: PathBuf,
    /// Holds files a download replaced.
    pub held_dir: PathBuf,
    pub kind: PlaceKind,
    /// The sync service the library is in, if any.
    pub synced: Option<SyncService>,
    /// One plain sentence for the activity log when something about the
    /// place needs saying (empty when nothing does).
    pub note: String,
}

impl StagingPlace {
    /// Chooses where the working folders go (D-082). Pure: the facts are
    /// passed in, so tests fake them.
    ///
    /// - `same_volume(a, b)`: whether both paths are on one drive (judged by
    ///   the drive's own identity, never by the path text).
    /// - A library that is not in a sync folder: inside the library.
    /// - A synced library whose app data is on the same drive: app data.
    /// - A synced library otherwise: inside the library, `.nosync`, with a
    ///   warning when the service is not one that honours `.nosync`.
    pub fn choose(
        library: &Path,
        app_data: &Path,
        same_volume: impl Fn(&Path, &Path) -> bool,
    ) -> Self {
        let inside = |synced: Option<SyncService>, note: String| Self {
            staging_dir: library.join(STAGING_DIR_NAME),
            held_dir: library.join(HELD_DIR_NAME),
            kind: PlaceKind::InsideLibrary,
            synced,
            note,
        };
        let Some(service) = sync_service_of(library) else {
            return inside(None, String::new());
        };
        if same_volume(library, app_data) {
            return Self {
                staging_dir: app_data.join("staging"),
                held_dir: app_data.join("held"),
                kind: PlaceKind::AppData,
                synced: Some(service),
                note: format!(
                    "Your music folder is in {}, so downloads are put together in MeedyaDL's own folder instead.",
                    service.label()
                ),
            };
        }
        let note = if service.honours_nosync() {
            String::new()
        } else {
            format!(
                "Your music folder is in {} and MeedyaDL's own folder is on another drive, so downloads are put together inside it. {} may upload those hidden folders while a download runs.",
                service.label(),
                service.label()
            )
        };
        inside(Some(service), note)
    }

    /// The folder one run puts its files in.
    pub fn run_dir(&self, run_id: &str) -> PathBuf {
        self.staging_dir.join(run_id)
    }
}

/// A short run name (8 characters, so Windows paths stay short) from any
/// text that is unique per run, such as a UUID. Non-alphanumerics are skipped.
pub fn short_run_id(unique: &str) -> String {
    unique
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Whether a staged file would get a path too long for Windows without
/// long-path support. `longest_relative` is the longest path (in characters)
/// the run is expected to write below the run folder. The caller uses the
/// in-place route when this is false on Windows (one log line).
pub fn staged_path_fits_windows(run_dir: &Path, longest_relative: usize) -> bool {
    run_dir.to_string_lossy().chars().count() + 1 + longest_relative <= WINDOWS_SAFE_PATH_LEN
}

/// The marker files a working folder gets BEFORE anything is written into it
/// (name, contents).
pub fn marker_files() -> [(&'static str, &'static str); 3] {
    [
        (PLEX_IGNORE_FILE, "*\n"),
        (GENERIC_IGNORE_FILE, "*\n"),
        (NOMEDIA_FILE, ""),
    ]
}

/// Creates `dir` (and parents) and writes the marker files into it, never
/// replacing one that is there. On Windows the folder is also marked hidden.
/// Called before any download writes into the folder.
///
/// # Errors
///
/// A plain message when the folder or a marker cannot be created.
pub fn write_markers(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("Could not create the working folder {}: {e}", dir.display()))?;
    for (name, text) in marker_files() {
        let path = dir.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                use std::io::Write;
                file.write_all(text.as_bytes())
                    .map_err(|e| format!("Could not write the marker {}: {e}", path.display()))?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => {
                return Err(format!(
                    "Could not write the marker {}: {e}",
                    path.display()
                ))
            }
        }
    }
    hide_on_windows(dir);
    Ok(())
}

/// Sets the "hidden" attribute on Windows; the leading dot already hides the
/// folder elsewhere. A failure is ignored: the markers still work.
fn hide_on_windows(dir: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("attrib")
            .arg("+H")
            .arg(dir)
            .creation_flags(0x0800_0000) // no console window
            .status();
    }
    #[cfg(not(windows))]
    let _ = dir;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_working_folder_names_match_in_any_case() {
        for name in [
            ".MeedyaDL_temp.nosync",
            ".MeedyaDL_held.nosync",
            ".meedyadl_TEMP.NOSYNC",
        ] {
            assert!(is_working_folder(OsStr::new(name)), "{name}");
        }
        for name in [
            "MeedyaDL_temp.nosync",
            ".MeedyaDL_temp",
            ".MeedyaDL_temp.nosync copy",
            "Album",
            "",
        ] {
            assert!(!is_working_folder(OsStr::new(name)), "{name}");
        }
        assert!(is_working_folder_path(Path::new(
            "/lib/.MeedyaDL_held.nosync"
        )));
        // Only the last part counts: a walk started inside one still works.
        assert!(!is_working_folder_path(Path::new(
            "/lib/.MeedyaDL_temp.nosync/run/Artist"
        )));
    }

    fn never_same(_: &Path, _: &Path) -> bool {
        false
    }
    fn always_same(_: &Path, _: &Path) -> bool {
        true
    }

    #[test]
    fn a_plain_library_keeps_both_folders_inside_it() {
        let p = StagingPlace::choose(Path::new("/Users/a/Music"), Path::new("/app"), never_same);
        assert_eq!(p.kind, PlaceKind::InsideLibrary);
        assert_eq!(
            p.staging_dir,
            Path::new("/Users/a/Music/.MeedyaDL_temp.nosync")
        );
        assert_eq!(
            p.held_dir,
            Path::new("/Users/a/Music/.MeedyaDL_held.nosync")
        );
        assert_eq!(p.synced, None);
        assert!(p.note.is_empty());
    }

    #[test]
    fn a_synced_library_on_the_app_data_drive_uses_app_data() {
        let p = StagingPlace::choose(
            Path::new("/Users/a/Dropbox/Music"),
            Path::new("/Users/a/Library/Application Support/MeedyaDL"),
            always_same,
        );
        assert_eq!(p.kind, PlaceKind::AppData);
        assert!(p.staging_dir.ends_with("MeedyaDL/staging"));
        assert!(p.held_dir.ends_with("MeedyaDL/held"));
        assert_eq!(p.synced, Some(SyncService::Dropbox));
        assert!(!p.note.is_empty());
        // The place is never inside the synced library.
        assert!(!p.staging_dir.starts_with("/Users/a/Dropbox"));
    }

    #[test]
    fn a_synced_library_on_another_drive_stays_inside_with_a_warning_unless_icloud() {
        let d = StagingPlace::choose(
            Path::new("/Volumes/X/Dropbox/Music"),
            Path::new("/app"),
            never_same,
        );
        assert_eq!(d.kind, PlaceKind::InsideLibrary);
        assert!(d.note.contains("Dropbox"), "{}", d.note);
        let i = StagingPlace::choose(
            Path::new("/Users/a/iCloud Drive/Music"),
            Path::new("/app"),
            never_same,
        );
        assert_eq!(i.kind, PlaceKind::InsideLibrary);
        assert!(i.note.is_empty(), "iCloud honours .nosync");
    }

    #[test]
    fn the_run_id_is_eight_plain_characters() {
        assert_eq!(short_run_id("A1b2-C3d4-e5f6"), "a1b2c3d4");
        assert_eq!(short_run_id("ab"), "ab");
        assert_eq!(short_run_id("").len(), 0);
    }

    #[test]
    fn windows_path_length_is_judged_with_the_run_folder() {
        let run = Path::new("C:\\Music\\.MeedyaDL_temp.nosync\\abcd1234");
        assert!(staged_path_fits_windows(run, 100));
        assert!(!staged_path_fits_windows(run, 240));
    }

    #[test]
    fn markers_are_written_first_and_never_replace_existing_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(STAGING_DIR_NAME).join("run1");
        write_markers(&dir).unwrap();
        for (name, text) in marker_files() {
            assert_eq!(
                std::fs::read_to_string(dir.join(name)).unwrap(),
                text,
                "{name}"
            );
        }
        std::fs::write(dir.join(NOMEDIA_FILE), "mine").unwrap();
        write_markers(&dir).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join(NOMEDIA_FILE)).unwrap(),
            "mine"
        );
    }
}
