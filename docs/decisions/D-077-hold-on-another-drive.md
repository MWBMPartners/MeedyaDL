# D-077 — When holding needs another drive, the old file is copied there and confirmed first

- **Date:** 2026-11-30
- **Question:** What happens when the only place to hold an old file is on another drive?
- **Answer:** The old file is copied there, the copy is confirmed identical, and only then is the old file replaced. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/044-hold-on-another-drive.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 20:10 UTC.
- **Rules out:** Replacing before the copy is confirmed identical.
- **Implemented in:** Not yet carried out.
- **Issue:** #1448; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** D-068, only in "an original is never copied to another drive to hold it".
