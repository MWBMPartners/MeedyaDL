# D-117 — GAMDL is installed from checked file lists, and a version with no list is never installed unchecked without asking

- **Date:** 2026-12-10
- **Question:** Should the verified installs (GAMDL and everything it needs installed from a list of exact files with their fingerprints) be part of this batch of work, and what happens for a version or a computer that has no list?
- **Answer:** The maintainer decided on 10 December 2026 that verified installs are part of this batch. A version with no list (or a Python the list does not cover) is never installed unchecked without asking: the person is told in plain words, "keep your current GAMDL" is the recommended answer, and only their yes installs it the usual way. Applied while building, for the maintainer to overrule: construct 2.8.8, which GAMDL needs and which is published only as source code, is shipped as a wheel made from the published source and compiled into MeedyaDL, so that nothing is ever built from source during a checked install.
- **Rules out:** Installing an unlisted version silently. Building a list at run time from PyPI's own fingerprints (they come from the same server as the files). Refusing unlisted versions outright (untested upgrades, downgrades and uncovered Pythons would be lost).
- **Implemented in:** `src-tauri/gamdl-locks/`, `scripts/gamdl-lock/`, `src-tauri/src/services/gamdl_install/`, on branch `work/verified-installs`. Design: `docs/plans/2026-12-10-verified-gamdl-installs-design.md`.
- **Issue:** #1582
- **Supersedes:** No decision record.
