# D-080 — A drive that can neither count a file's names nor lock files: files are left unchanged

- **Date:** 2026-11-30
- **Question:** What happens on a drive that can neither count how many names a file has nor lock files?
- **Answer:** Files are left unchanged and this is reported. This adds to the drive rules of D-070. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/047-no-counts-and-no-locks.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 20:10 UTC.
- **Rules out:** Saving such a file with only a warning.
- **Implemented in:** Not yet carried out.
- **Issue:** #1448; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** D-070, only in "save and warn" for a drive that can do neither of the two.
