# D-105 — An AAC kind is confirmed only by matching real sound

- **Date:** 2026-12-01
- **Question:** How much matching sound is needed before a new AAC copy counts as the same kind as the damaged file?
- **Answer:** A packet counts as real sound only if it is larger than 16 bytes and occurs only once in the damaged file. Every packet from the start up to and including the damaged file's 200th packet of real sound must be identical, at the same position, in the new copy; at least 95 in 100 of the packets both files hold must still match. With fewer than 200 packets of real sound in the damaged file, or within the part both files hold, the kind is not confirmed and the file is kept.
- **Why:** an independent review found that a damaged file cut off inside a silent start "matched" another encoding, because different encodings share their silent packets (measured with made-up files that start with three seconds of silence: the first 129 packets were shared, the silent ones 4 bytes each).
- **Whose decision:** Applied from the maintainer's principles (when unsure, change nothing) after that review. It is not the maintainer's own decision.
- **Not measured:** real Apple Music files, including how much real sound they need and whether two downloads send identical packets (D-104).
- **Rules out:** Confirming a kind from silence, from repeated packets, or from a file with less than 200 packets of real sound.
- **Implemented in:** `src-tauri/src/services/download_queue/repair.rs`, on the work branch `work/checking`, not merged.
- **Issue:** #1508, #1518
- **Supersedes:** D-104, only in how many packets must match (its "first 200 packets, all of them in a shorter file" and its note on files with very few packets).
