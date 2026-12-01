# D-104 — A damaged AAC song is repaired when the new copy's sound matches

- **Date:** 2026-12-01
- **Question:** May MeedyaDL repair a damaged song in one of the AAC formats (plain, binaural, downmix, high-efficiency, or the web form), when the file itself does not show which of these it is and MeedyaDL's own record of it can be wrong?
- **Answer:** Yes, only when the sound confirms it. MeedyaDL asks for the recorded kind alone, then, if needed, the other kinds of the same profile (low-complexity or high-efficiency), one each, at most four downloads for one file. A new copy is used only if it passes every existing check (same Apple Music number, same Clean or Explicit mark, same channels and sample rate, the full check) and also its encoded sound matches the damaged file's, compared packet by packet without decoding: the first 200 packets identical (all of them in a shorter file) and at least 95 in 100 of the packets both files have. If nothing matches, or the packets cannot be read, the file is kept as it is and the person is told why.
- **Whose decision:** Recommended by an independent review and applied from the maintainer's principles (no manual steps for the person; when unsure, change nothing). **It is not the maintainer's own decision** and is open to being changed.
- **Not measured:** whether Apple Music sends identical packets when the same song in the same kind is downloaded twice. If it does not, nothing is replaced (every AAC repair ends "cannot confirm"). A developer can check with two real downloads: the ignored test `compare_two_files_sound_packets` (see `DEV_NOTES.md`).
- **Known weakness:** in a file with very few packets, the comparison has little to go on; the other checks still apply.
- **Rules out:** Replacing an AAC file on the recorded kind alone; using the packet comparison in place of any other check; counting a mismatch as a damaged new copy.
- **Implemented in:** `src-tauri/src/services/download_queue/repair.rs` and `repair_app.rs`, on the work branch `work/checking`, not merged.
- **Issue:** #1508, #1518
- **Supersedes:** D-103, only in point (2) of what was applied from principles.
