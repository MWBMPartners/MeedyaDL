# D-062 — Fingerprint, loudness and link results are saved one by one

- **Date:** 2026-11-30
- **Question:** Does MeedyaDL gather its tag changes into one save, and what happens when a save of a hard-linked file fails?
- **Answer:** Fingerprint, loudness and link results are saved one by one, not gathered together. A failed in-place save (of a hard-linked file) warns clearly (the download finishes with a warning, a notification and a log entry) and is repaired automatically. Leftover temporary save files are deleted.
- **Rules out:** Gathering those three sets of results into one save.
- **Implemented in:** No change made for this decision: the three are already separate stages in the code. The warning and clean-up of temporary files are not carried out.
- **Issue:** #1444
- **Supersedes:** D-060, only in its statement that tag changes are gathered into one save per file, and only for these three result kinds.
- **Superseded in part by:** D-063 (saving in place and the automatic repair; saving results one by one was not withdrawn)
