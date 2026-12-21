# D-125 — CEA-608/708 caption creation belongs in MeedyaSuite-core; MeedyaMuxer is used if installed

- **Date:** 2026-12-21
- **Question:** Should MeedyaDL build CEA-608/708 captions itself or hand that to MeedyaMuxer?
- **Answer:** Caption creation should be a shared resource in MeedyaSuite-core, and MeedyaDL uses it. If a person has MeedyaMuxer installed it may be used, fairly transparently to them.
- **Rules out:** Building a separate caption writer inside MeedyaDL.
- **Implemented in:** Not built; waits for the shared core code (outside action in the core repository).
- **Issue:** #1323
- **Supersedes:** No decision record.
