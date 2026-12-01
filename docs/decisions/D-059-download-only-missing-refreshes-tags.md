# D-059 — Download only what is missing may refresh the tags of songs already there

- **Date:** 2026-11-30
- **Question:** In the testing mode "download only what is missing", may MeedyaDL refresh the tags of songs already in the folder?
- **Answer:** Yes. It is accepted, as for any re-download into an album folder.
- **Rules out:** Treating that tag refresh as a fault to prevent in this mode.
- **Implemented in:** The `next-alpha` branch (commit `19761b0a`, the setting that downloads only what is missing), not merged.
- **Issue:** #1437
- **Supersedes:** nothing.
