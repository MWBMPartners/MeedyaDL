# D-067 — Two `alpha` releases: warn-only checking first, the holding folder second

- **Date:** 2026-11-30
- **Question:** What goes into the next `alpha` release, and what into the one after?
- **Answer:** Two `alpha` releases. First: the finished work, the tag changes, safe saving, and full checking of downloads that only warns. Second: the holding folder (#1448 step four onwards, with the shared library's new-file publishing), switched off by default and marked testing until tests on real drives pass. With the holding folder off, every download is still fully checked, warning only; Retry asks for that song again, and nothing is deleted.
- **Rules out:** Putting the holding folder in the first release; checking that blocks or deletes downloads while the holding folder is off; switching the holding folder on by default before real-drive tests pass.
- **Implemented in:** Not yet carried out. The handoff (`.github/HANDOFF.md`) and #1508 track it.
- **Issue:** #1448, #1508
- **Supersedes:** D-066 (the file-moving steps in this release); and D-058, only in its single `alpha` release.
