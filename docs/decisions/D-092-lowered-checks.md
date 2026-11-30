# D-092 — Checking may be lowered or switched off, but then counts as not fully checked

- **Date:** 2026-11-30
- **Question:** May checking be lowered or switched off?
- **Answer:** Yes, but anything below the default counts as not fully checked: it never replaces a file and never permits deleting a held one. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/051-lowered-checks.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 20:11 UTC.
- **Rules out:** Replacing a file, or deleting a held one, on the strength of a lowered check.
- **Implemented in:** Not yet carried out.
- **Issue:** #1448; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** nothing. It adds to D-065.
