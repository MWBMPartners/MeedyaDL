# D-082 — A library in a synced folder: replaced files are held just outside it

- **Date:** 2026-11-30
- **Question:** Where are replaced files held for a music library inside Dropbox, OneDrive, Google Drive or similar?
- **Answer:** On the same disk, just outside the synced folder: nothing synced, no extra copy, no warning. Only where that is not possible are they held inside the library, in a folder marked not to sync, with a warning. This changed an answer given earlier the same day (hold inside the library), which has no record here. Applying it to iCloud Drive as well was applied from the principles, not separately decided. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/059-hold-just-outside-synced-folder.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 20:34 UTC.
- **Rules out:** Holding inside the synced library where a place just outside it on the same disk is possible.
- **Implemented in:** Not yet carried out.
- **Issue:** #1448, #1508; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** no record here.
