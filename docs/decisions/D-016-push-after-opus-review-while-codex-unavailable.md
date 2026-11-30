# D-016 — Codex reached its usage limit before checking the last fixes: wait for it, or push after the Opus review alone

- **Date:** 2026-11-27
- **Question:** Codex reached its usage limit before checking the last fixes: wait for it, or push after the Opus review alone?
- **Answer:** Push once the Opus review finds nothing, and say clearly in the pull request that Codex has not checked the last fixes.
- **Rules out:** Holding this push for Codex, or presenting the last fixes as checked by both reviewers.
- **Implemented in:** The push of `work-in-progress` and the description of pull request #1481.
- **Issue:** #1483
- **Supersedes:** nothing. It says what "reviews come back clean" in D-014 means for this round.
