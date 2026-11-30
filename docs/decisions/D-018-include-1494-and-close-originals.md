# D-018 — Include the late pull request #1494, and close the originals

- **Date:** 2026-11-30
- **Question:** Pull request #1494 (Rust build tools 1.100.0 to 1.100.1 on `alpha`) appeared after the list was given: should it go into the combined `alpha` pull request? And, after the step closing the original pull requests was refused permission, how should that be done?
- **Answer:** Add #1494 to the combined pull request #1495. Run the closing step again: close each original with a note naming its replacement and delete its branch on GitHub.
- **Rules out:** Leaving #1494 open for this round, or keeping the old branches.
- **Implemented in:** Pull request #1495 and the closing of the originals on 2026-11-30.
- **Issue:** #1483
- **Supersedes:** nothing. It adds to D-017.
