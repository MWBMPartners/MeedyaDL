# D-127 — Spotify downloads reuse the existing silence limit setting

- **Date:** 2026-12-21
- **Question:** Should Spotify downloads be stopped after a silent period like GAMDL downloads?
- **Answer:** Yes, reuse the existing setting (no new setting, consistent with D-109 point 11).
- **Rules out:** A separate Spotify setting; no limit.
- **Implemented in:** `src-tauri/src/services/engine_runner.rs` (`run_engine_with_queue`: silence timer, `engine_silence_limit`), built in the enhancement pull request to alpha (branch `work/enhancements`).
- **Issue:** #1581
- **Supersedes:** No decision record.
