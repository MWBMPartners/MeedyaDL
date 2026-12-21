# D-134 — All the enhancement work goes into a single pull request to alpha

- **Date:** 2026-12-21
- **Question:** May several enhancement pull requests be opened to alpha one after another?
- **Answer:** No. After the dependency pull requests merged, one single pull request holds all of this work, to avoid stacked pull requests and merge races. Work accumulates on one working branch (work/enhancements) and the pull request is opened when it is finished and reviewed clean.
- **Rules out:** Opening several pull requests in turn.
- **Implemented in:** In force.
- **Issue:** all issues in the enhancement list
- **Supersedes:** No decision record.
