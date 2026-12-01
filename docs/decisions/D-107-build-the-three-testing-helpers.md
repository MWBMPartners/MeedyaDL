# D-107 — Build the three helpers for the real-machine checks

- **Date:** 2026-12-01
- **Question:** Should the three helpers suggested in #1521 be built: a script that damages newly downloaded files on purpose, a developer test that records file details, and a workflow that builds unsigned test installers from a branch?
- **Answer:** Yes, all three.
- **Sources:** The approval was passed on by the coordinating assistant session on 1 December 2026, with the design rules for each helper. The suggestion is #1521.
- **Applied while building, from the rules passed on:** test builds start from a push to a `test-build/**` branch, because a workflow run by hand only works once its file is on the default branch; they use no secrets or signing keys, produce no updater file, release or tag, and keep the installers as run downloads for 14 days; the Mac app is signed ad hoc; the damage helper waits for the extra formats to start before it damages a file.
- **Rules out:** A test build publishing anything or using a signing key; the damage helper working in a folder that holds files.
- **Implemented in:** `tools/real-machine/`, `src-tauri/src/services/download_queue/facts_record/tests.rs`, `.github/workflows/test-build.yml`; commits `b6a18c34`, `5d40deb5`, `9ef39285`, `2878fb3d`.
- **Issue:** #1521
- **Supersedes:** nothing.
