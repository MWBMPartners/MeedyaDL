# D-085 — A numbered name must be free for the song and all its side files

- **Date:** 2026-11-30
- **Question:** Which number does a numbered file name take?
- **Answer:** The next number that is free for the song and all its side files (lyrics, subtitles and the like), so the names always match and nothing is overwritten. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/041-number-free-for-all-names.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 19:56 UTC.
- **Rules out:** Different numbers for a song and its side files; overwriting to keep names matching.
- **Implemented in:** Not yet carried out.
- **Issue:** #1448, #1508; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** nothing. It adds to D-064.
