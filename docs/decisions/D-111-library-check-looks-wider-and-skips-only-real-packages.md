# D-111 — The library check skips only real packages, and looks everywhere for a song it did not find

- **Date:** 2026-12-10
- **Question:** When the library check could miss an album (an artist folder ending `.app` or `.photoslibrary`, or an album saved under an older folder template), should it keep the narrower, faster search or look further (#1515)?
- **Answer:** Look further. This is applied from the maintainer's stated preference ("prefer not skipping"), not a new question. On macOS a folder is left alone only when it really is a package (a program with `Contents/Info.plist`, a photo library with a `database` folder, a music library with a `Library.musicdb` file); on Windows and Linux no folder is left alone because of how its name ends. After judging, if any asked-for song was not found, the check looks once more in every folder (as deep as it ever looks) for folders with the album's name, reads the ones not already read, and judges again, with the same stop signal and 30-second limit. A folder that cannot be listed during that second look does not make the check less certain than the first look left it; an album folder it finds must be read in full. What proves a song is unchanged: only its tags.
- **Rules out:** Skipping a folder because of its name's ending alone; remembering past folders in a record of our own.
- **Limit:** An older template that NAMED the album folder differently (for example `{album} ({year})`) is still missed. On a very large library the second look can reach the 30-second limit, and the download then goes ahead as if the check had not run.
- **Implemented in:** `src-tauri/src/services/library_check/read.rs` (`is_package`), `src-tauri/src/services/library_check/mod.rs` (`picture_of`). Work branch `work/b4-tags`, not merged.
- **Issue:** #1515
- **Supersedes:** nothing.
