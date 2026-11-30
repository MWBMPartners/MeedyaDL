# D-050 — Files that are only in the cloud

- **Date:** 2026-11-30
- **Question:** When a file in the library is only in the cloud (not stored on this computer), may MeedyaDL open it to read its details?
- **Answer:** No. It is never opened and never replaced; the library check answers "cannot tell" for it.
- **Rules out:** Letting a check download a cloud-only file; replacing one.
- **Implemented in:** `src-tauri/src/services/library_check/read.rs` and `judge.rs` (commit `f83212d6`). The later tidying-up after a download is not covered: it still reads every music file in the folder a download wrote into, as before.
- **Issue:** #1448
- **Supersedes:** nothing
- **Superseded in part by:** D-075 (never opening or replacing cloud-only files is now the default of a setting, not a fixed rule)
