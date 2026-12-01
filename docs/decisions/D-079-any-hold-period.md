# D-079 — The hold period may be any value, including zero

- **Date:** 2026-11-30
- **Question:** Is there a minimum time a replaced file is held?
- **Answer:** No: any value, including zero, on every drive. On a drive with no Trash, zero deletes at once, still only after the new file is confirmed. The default stays 30 days. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/053-any-hold-period.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 20:12 UTC.
- **Rules out:** Deleting on a drive with no Trash without confirming the new file.
- **Implemented in:** Not yet carried out.
- **Issue:** #1448; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** D-068, only in the period being fixed at 30 days: 30 days is now the default.
