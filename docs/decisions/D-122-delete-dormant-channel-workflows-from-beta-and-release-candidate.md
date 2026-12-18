# D-122 — Delete the dormant nightly, weekly and monthly workflow files from beta and release-candidate

- **Date:** 2026-12-18
- **Question:** The retired nightly, weekly and monthly release files (and beta's old GAMDL watcher) still sit on the beta and release-candidate branches. They never run by themselves, but pressing Run on one would now give a broken build. Delete them?
- **Answer:** "Delete them (Recommended)". Beta: `nightly-release.yml`, `weekly-release.yml`, `monthly-release.yml`, `upstream-gamdl-watch.yml`. Release-candidate: the first three. Their history stays in git.
- **Rules out:** Leaving the files dormant. Deleting any other workflow file.
- **Implemented in:** Pull requests #1596 (beta) and #1597 (release-candidate).
- **Issue:** #879 (the retirement of those channels)
- **Supersedes:** No decision record.
