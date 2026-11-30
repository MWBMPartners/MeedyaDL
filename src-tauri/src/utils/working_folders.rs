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
use std::path::Path;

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
}
