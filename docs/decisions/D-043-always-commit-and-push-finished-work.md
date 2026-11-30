# D-043 — Committing and pushing finished work

- **Date:** 2026-11-30
- **Question:** Should finished work be committed and pushed without asking each time?
- **Answer:** Yes, always, to a working branch, as a standing rule for every project on this machine (the owner's words: it helps minimise loss of work). Work not yet independently reviewed is still pushed, and its commit message says so.
- **Rules out:** Waiting for approval to push a working branch. It does not cover direct pushes to `main`, `alpha`, `beta` or `release-candidate`, force-pushes, pull requests, merges, tags or releases.
- **Implemented in:** The owner's machine-wide instructions (`~/.claude/CLAUDE.md`). `.claude/CLAUDE.md` here already says to push each finished piece to the working branch.
- **Issue:** #1508
- **Supersedes:** nothing. D-014 and D-016 were about single rounds of work.
