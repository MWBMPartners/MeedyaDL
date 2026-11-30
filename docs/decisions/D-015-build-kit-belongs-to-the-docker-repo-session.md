# D-015 — Two sessions were changing the Docker build kit repository at once: which one looks after it

- **Date:** 2026-11-27
- **Question:** Two sessions were changing the Docker build kit repository at once: which one looks after it?
- **Answer:** The Docker repository's own session. The MeedyaDL session stops touching the kit, does not push it, and looks after only the MeedyaDL app.
- **Rules out:** The MeedyaDL session editing, reviewing or pushing the kit.
- **Implemented in:** Agreed between the two sessions; kit state is in that repository's `docs/HANDOFF.md`.
- **Issue:** #1483
- **Supersedes:** the part of D-014 that had this session push the Docker repository. D-014 still applies to MeedyaDL.
