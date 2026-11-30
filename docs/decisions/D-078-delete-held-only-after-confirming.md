# D-078 — Without a Trash, a held file is deleted only after the new file is confirmed

- **Date:** 2026-11-30
- **Question:** On a drive with no Trash, when may a held old file be permanently deleted?
- **Answer:** Only after confirming that the new file is still there and passes its check. Otherwise the old file is kept and the person is warned. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/040-delete-held-only-after-confirming.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 19:56 UTC.
- **Rules out:** Deleting a held file when the new file is missing, fails its check or cannot be confirmed.
- **Implemented in:** Not yet carried out.
- **Issue:** #1448, #1508; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** D-068, only in deleting a held file after 30 days on a drive with no Trash without that confirmation.
