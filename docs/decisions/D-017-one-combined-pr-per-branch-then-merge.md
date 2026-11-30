# D-017 — How should the ten open pull requests be dealt with

- **Date:** 2026-11-30
- **Question:** How should the ten open pull requests (#1481 and #1485 to #1493) be dealt with?
- **Answer:** For each target branch (`alpha`, `beta`, `release-candidate`, `main`), combine its open pull requests into one new pull request, close the originals and delete their branches, merge it once its automatic checks pass, and watch every run that follows, fixing problems until all are green.
- **Rules out:** Merging the original pull requests one by one, or leaving the merge to the maintainer for this round.
- **Implemented in:** The four combined pull requests opened on 2026-11-30.
- **Issue:** #1483
- **Supersedes:** D-013 (pull request #1481 as the one combined pull request into `alpha`, merged by the owner).
