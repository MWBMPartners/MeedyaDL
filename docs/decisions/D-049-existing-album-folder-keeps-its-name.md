# D-049 — An existing album folder is used under its existing name

- **Date:** 2026-11-30
- **Question:** When the library already has the album in a folder with a different name, such as `Album [Explicit]` where the download would write `Album`, and the files prove it is the same album, what happens?
- **Answer:** The new files go into the existing folder under its existing name. The person's folder is never renamed.
- **Rules out:** Renaming the existing folder to the new label before putting files in it.
- **Implemented in:** `src-tauri/src/services/library_check/plan.rs` (`existing_folder`) and the folder-rename skip in `download_queue/processing.rs` (commit `19761b0a`), only with the library check set to download only what is missing.
- **Issue:** #1448, #1437
- **Supersedes:** the 17 November 2026 comment on #1448 ("Album" vs "Album [Explicit]": rename and merge).
