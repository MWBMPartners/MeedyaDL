# D-146 — Holding folder (#1448): what happens to a song that fails its check and cannot be repaired, and to album loudness?

- **Date:** 2026-12-21
- **Question:** Holding folder (#1448): what happens to a song that fails its check and cannot be repaired, and to album loudness?
- **Answer:** A failed, unrepaired song stays in the hidden folder, is retried at the next three starts (no button, D-103), then is kept 30 days and listed in Settings > Diagnostics. Album loudness is measured over the whole album and the older songs' album-loudness tags are updated (tags only, through the safe save). Applied from principles, not asked: the hidden folder stays off by default until the real-machine list in the plan passes; a file is the same only with the same ID, version and format; a replacement takes the existing name; files move one at a time; the 17 Nov 'Try the move again' button becomes an automatic retry (D-103). The step that moves files waits for shared code in MeedyaSuite-core (issue #125); every other step can be built now.
- **Rules out:** Moving a damaged song into the library; deleting a failed song at once; leaving older songs' album gain unchanged.
- **Implemented in:** Not built. Plan: docs/plans/2026-12-21-1448-holding-folder-plan.md.
- **Issue:** #1448, #1444, #1437
- **Supersedes:** No decision record.
