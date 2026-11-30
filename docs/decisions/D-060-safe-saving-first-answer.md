# D-060 — Saving tag changes: copy, check, replace, with hard-linked files saved in place

- **Date:** 2026-11-30
- **Question:** How is a file saved when its tags change, including a file that has several names on the drive (hard links)?
- **Answer:** Save by copying the file, checking the copy and replacing the original. A file with several hard links is saved in place instead. When MeedyaDL takes up the change, it gathers its tag changes so each file is safe-saved once per download where possible.
- **Rules out:** Editing a file with only one name in place.
- **Implemented in:** Not carried out; replaced the same day.
- **Issue:** #1444; MWBMPartners/MeedyaSuite-core#123
- **Supersedes:** nothing.
- **Superseded in part by:** D-062 (only for fingerprint, loudness and link results, which are saved one by one; gathering other tag changes into one save stands) and D-063 (saving hard-linked files in place)
