# D-006 — Should the 0.0.2 and 1.0.0 Docker lines be kept separate, with 'latest' left on 0.0.2

- **Date:** 2026-11-24
- **Question:** Should the 0.0.2 and 1.0.0 Docker lines be kept separate, with 'latest' left on 0.0.2?
- **Answer:** Yes. Two separate lines; 'latest' stays on 0.0.2 so nobody on an older GAMDL is moved to an incompatible wrapper by accident.
- **Rules out:** Moving 'latest' to 1.0.0; one combined line.
- **Implemented in:** Docker repo proposal (not yet applied there).
- **Issue:** #1459 (decision list item D5)
- **Supersedes:** nothing.
