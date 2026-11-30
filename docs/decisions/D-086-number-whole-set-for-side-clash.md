# D-086 — A taken side-file name numbers the whole set

- **Date:** 2026-11-30
- **Question:** What happens when a song's name is free but one of its side files already exists as a different file and overwriting is off?
- **Answer:** The whole set, song and side files, is given a number. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/042-number-whole-set-for-side-clash.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 20:03 UTC.
- **Rules out:** Numbering only the side file; overwriting the existing one.
- **Implemented in:** Not yet carried out.
- **Issue:** #1448; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** nothing. It adds to D-064.
