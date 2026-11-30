# D-071 — What the clean-up of temporary files may delete

- **Date:** 2026-11-30
- **Question:** Which leftover files may the clean-up delete?
- **Answer:** Leftover temporary files are deleted, never the last remaining name of anything. A half-written temporary copy may be deleted when its original is intact, and so may a whole spare copy whose audio or video data is identical to the intact original. Anything that might be the only good copy is kept. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged), with the one implementation in MWBMPartners/MeedyaSuite-core (#125).
- **Rules out:** Deleting anything that might be the only good copy.
- **Implemented in:** Not yet carried out.
- **Issue:** #1444, #1448, #1508; MWBMPartners/MeedyaSuite-core#123, #125
- **Supersedes:** nothing.
