# D-154 — Moved steps take one shared-values argument, may be plain functions, and hand values back

- **Date:** 2026-12-21
- **Question:** The second round of moves out of the tidying-up task (#1209) needs steps that change values the task keeps using (the album folder, the file lists) and steps with no waiting in them. Does the D-153 mark convention still hold?
- **Answer:** Yes, with three additions, applied from D-143 and D-153 and not asked again. (1) A small `Shared` struct in `enrichment/mod.rs` (app handle, download id, links, settings, shutdown signal, queue, in-flight hold, album folder, album details) is the one first argument of a moved step, made fresh at each call so it always holds the current album folder; the step unpacks it under the old names above its `[moved: begin]` line, so the body text is unchanged. (2) A moved step may be a plain function: the test helper finds it by `fn NAME(`. (3) A step that changes a value the task still needs (the album folder, this download's file list) gets it in, and hands it back at its end, outside the marks; where the old text needed an owned copy of a borrowed value, the copy is made outside the marks too. Steps that must start together (Steps 4, 5 and the MusicBrainz lookup) move as one unit with their join.
- **Rules out:** Editing a moved body in the same commit as moving it; splitting the join of the three parallel steps; weakening a source-text test.
- **Implemented in:** `enrichment/mod.rs` (`Shared`, `processing_source`), `word_lyrics.rs`, `tagging.rs`, `renames.rs`, `lookups.rs`, `finish.rs`.
- **Issue:** #1209
- **Supersedes:** None.
