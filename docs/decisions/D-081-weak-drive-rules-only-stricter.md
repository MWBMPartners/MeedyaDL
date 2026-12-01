# D-081 — The name-count and file-lock rules may only be made stricter

- **Date:** 2026-11-30
- **Question:** May a person change the rules for drives that cannot count a file's names or cannot lock files?
- **Answer:** Only to make them stricter ("leave unchanged"). Nobody can force saving a file with several names on a drive that cannot lock files. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/054-weak-drive-rules-only-stricter.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 20:12 UTC.
- **Rules out:** A setting that relaxes either rule.
- **Implemented in:** Not yet carried out.
- **Issue:** #1448, #1508; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** nothing. It adds to D-070 and D-076.
