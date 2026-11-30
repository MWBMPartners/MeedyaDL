# D-051 — How the second-copy fault is fixed while the holding folder does not exist yet

- **Date:** 2026-11-30
- **Question:** Is the second-copy fault (#1437) fixed only once downloads go through a holding folder, or sooner?
- **Answer:** Sooner: the ordinary download also asks only for the missing songs, but only when the library check is certain, and only once the check has proved reliable in `alpha`. It starts as compare-only (the default), with "download only what is missing" selectable in Settings > Advanced and marked as testing. A file name alone never proves a song is there.
- **Rules out:** Waiting for the holding folder; switching the narrowing on by default now.
- **Implemented in:** Setting `library_check_mode` (off, shadow, use; default shadow), commits `f83212d6` and `19761b0a`.
- **Issue:** #1437, #1448
- **Supersedes:** nothing
