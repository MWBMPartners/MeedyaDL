# D-034 — Temporary subtitle files in a legacy-folder merge

- **Date:** 2026-11-30
- **Question:** When MeedyaDL merges a legacy album folder, what happens to unfinished (temporary) subtitle files?
- **Answer:** They are left behind in the old folder. Everything else moves.
- **Rules out:** Moving unfinished subtitle files into the merged folder.
- **Implemented in:** `src-tauri/src/services/legacy_folder_merge.rs` (commit `f245141c`), on a work branch, not merged.
- **Issue:** #1298, #1508
- **Supersedes:** nothing.
