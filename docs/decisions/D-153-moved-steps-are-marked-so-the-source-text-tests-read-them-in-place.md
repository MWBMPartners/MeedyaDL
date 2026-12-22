# D-153 — Moved steps carry marks so the source-text tests still read them in place

- **Date:** 2026-12-21
- **Question:** When more steps move out of the tidying-up task (#1209, D-143), how do the source-text tests keep reading one text in the old order without weakening them?
- **Answer:** Applied from D-143, which this builds on, not asked again. Each moved step sits in its own file under `download_queue/enrichment/` as a function whose body lies between `// [moved: begin]` and `// [moved: end]`. The task calls it between `// [moved: call FILE::FUNCTION]` and `// [moved: call end]`. The test helper `enrichment::processing_text()` puts each body back where its call stood, so every test still reads the same text in the same order. Steps that finish with a value (Step 0, Steps 6c and 6d) hand it back in a small result type. Steps whose "stop here" check can end the task (the shutdown checks between lyrics steps) keep that check in the task, not in the moved function. Moved functions take the task's values by reference and copy the few they must own; the body text is not edited.
- **Rules out:** Editing a moved body in the same commit as moving it; dropping or loosening a source-text test to fit a move.
- **Implemented in:** `enrichment/mod.rs` (`processing_source`), `itunes.rs`, `cover_art.rs`, `lyrics.rs`, `music_videos.rs`, `song_links.rs`, `media.rs`.
- **Issue:** #1209
- **Supersedes:** None.
