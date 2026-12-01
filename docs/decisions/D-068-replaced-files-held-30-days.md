# D-068 — A file replaced by Overwrite is held 30 days, then sent to the Trash

- **Date:** 2026-11-30
- **Question:** What happens to the old file when Overwrite replaces it through the holding folder?
- **Answer:** It is held for 30 days, then sent to the Trash. This is the agreed exception to "no backup copies": it is the original moved, not a copy. An original is never copied to another drive to hold it. Where there is no Trash, a held file is permanently deleted after 30 days. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged), with the one implementation in MWBMPartners/MeedyaSuite-core (#125).
- **Rules out:** Discarding the old file at once; keeping a copy of it; copying it to another drive to hold it.
- **Implemented in:** Not yet carried out: it belongs to the holding folder in the second `alpha` release.
- **Issue:** #1448, #1508; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** nothing.
- **Superseded in part by:** D-077 (never copying an original to another drive to hold it)
- **Superseded in part by:** D-078 (deleting without confirming the new file on a drive with no Trash)
- **Superseded in part by:** D-079 (30 days is the default, not a fixed period)
