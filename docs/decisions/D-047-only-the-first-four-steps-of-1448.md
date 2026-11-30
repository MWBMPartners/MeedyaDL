# D-047 — Only the first four steps of #1448 go into this pull request

- **Date:** 2026-11-30
- **Question:** How much of #1448 (download into a holding folder, move files only when finished) goes into the next pull request into `alpha`?
- **Answer:** Only the first four steps of the new plan: hide the working folders from every search, one source for the folder a run writes into, a library check running alongside downloads, and asking only for missing songs. The steps that move files follow in a later pull request.
- **Rules out:** Building any file-moving step (holding folder, move planner, recovery) in this pull request.
- **Implemented in:** Commits `2bf1c8e8`, `4de754ac`, `f83212d6`, `19761b0a` on `next-alpha`, not merged.
- **Issue:** #1448, #1508
- **Supersedes:** D-040, only in its statement that #1448 as a whole goes into this pull request.
- **Superseded in part by:** D-066 (the file-moving steps following in a later pull request). No longer in effect: D-067 replaced D-066, so this record is in force again, with those steps in the following `alpha` release.
