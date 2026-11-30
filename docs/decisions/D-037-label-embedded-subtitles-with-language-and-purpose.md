# D-037 — Language and purpose labels for embedded subtitles

- **Date:** 2026-11-30
- **Question:** Subtitle text stored inside media files records no language and no purpose: what should be done?
- **Answer:** Add language and purpose tags beside the stored text.
- **Rules out:** Leaving the stored text unlabelled. Writing a real subtitle track was not chosen.
- **Implemented in:** `src-tauri/src/services/rich_srt_service.rs`, `utils/language.rs` (commit `1744fd3c`), on a work branch, not merged. The new tag names still have to reach the shared MeedyaSuite list (D-039).
- **Issue:** #1253, #1508
- **Supersedes:** nothing.
