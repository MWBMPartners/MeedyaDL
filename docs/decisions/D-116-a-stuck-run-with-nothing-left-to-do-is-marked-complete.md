# D-116 — A stuck download whose finishing work had already ended is marked complete, not downloaded again

- **Date:** 2026-12-10
- **Question:** An Apple Music download is marked as stuck while MeedyaDL is tidying it up (tags, lyrics, file names), and the tidying-up then reaches its normal end. Should it be downloaded again, as the rule for late finishes says, or marked complete?
- **Answer:** Marked complete. The automatic retry exists so that the tidying-up still happens; when it has already happened there is nothing left to do. This is applied from the recorded reason of the 17 November rule (D-109 point 11), not a new answer from the maintainer, who can overrule it.
- **Rules out:** Downloading it again in this case (a needless re-download, a risk of a second copy, and an on-screen line saying the files were not tidied up when they were). Changing anything else about the retry: a run whose finishing work is left is still queued again once.
- **Implemented in:** `src-tauri/src/services/download_queue/stuck_runs.rs`, on branch `work/b7-stuck`.
- **Issue:** #1451
- **Supersedes:** No decision record. It refines the 17 November rule quoted in D-109 point 11.
