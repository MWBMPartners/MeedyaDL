# D-076 — A file with several names on a drive that cannot lock files is left unchanged

- **Date:** 2026-11-30
- **Question:** What happens to a file with several names (hard links) on a drive that cannot lock files?
- **Answer:** It is left unchanged and reported. Saving with a warning still applies to files with one name.
- **Rules out:** Saving such a file with only a warning.
- **Implemented in:** Not yet carried out.
- **Issue:** #1508; MWBMPartners/MeedyaSuite-core#123, #125
- **Supersedes:** D-070, only in "save and warn" for files with several names on drives that cannot lock files.
