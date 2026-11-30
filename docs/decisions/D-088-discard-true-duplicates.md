# D-088 — With overwriting off, a true duplicate is discarded and reported

- **Date:** 2026-11-30
- **Question:** What happens to a download that is already there when overwriting is off?
- **Answer:** A true duplicate (the same song in the same or a lower quality) is discarded and reported; anything different is kept with a number. How "same song" and "lower quality" are defined is not part of this decision (MWBMPartners/MeedyaSuite-core#126). The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/045-discard-true-duplicates.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 20:10 UTC.
- **Rules out:** Numbering a true duplicate; discarding anything different; discarding without saying so.
- **Implemented in:** Not yet carried out.
- **Issue:** #1448; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** D-064, only in keeping every new file whose name is taken: a true duplicate is discarded instead.
