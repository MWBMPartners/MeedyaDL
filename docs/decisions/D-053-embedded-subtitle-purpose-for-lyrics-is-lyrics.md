# D-053 — The purpose recorded for embedded song lyrics

- **Date:** 2026-11-30
- **Question:** When MeedyaDL records what embedded subtitle text is for, what does it write for song lyrics?
- **Answer:** "lyrics".
- **Rules out:** Recording song lyrics as captions or subtitles.
- **Implemented in:** `rich_srt_service.rs`, `utils/language.rs` (commit `1744fd3c`), on a work branch, not merged.
- **Issue:** #1253
- **Supersedes:** nothing (it adds detail to D-037).
