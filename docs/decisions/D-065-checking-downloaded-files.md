# D-065 — How deeply files are checked, and what happens when a check cannot run

- **Date:** 2026-11-30
- **Question:** How thoroughly is a file checked, and what happens when the check cannot run?
- **Answer:** Checking depth can be configured and overridden case by case. Defaults: audio gets a full check (played through), video a quick check (structure, tracks, length), and the sound inside a video gets the full check. If a full check cannot run (no FFmpeg, unsupported format, timed out), the file is kept, marked "not fully checked" with a clear warning, and every check failure is recorded with its reason in the `.meedyadl` manifest, so it can be checked again later and is not lost if the warning is missed. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged), with the one implementation in MWBMPartners/MeedyaSuite-core (#125).
- **Rules out:** Deleting a file because its check could not run; reporting a check failure only in a warning that can be missed.
- **Implemented in:** Not yet carried out.
- **Issue:** #1448, #1508; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** nothing.
