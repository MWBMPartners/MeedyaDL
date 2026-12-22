# D-145 — Menu-bar progress phase 1 (#1603): what is built and how?

- **Date:** 2026-12-21
- **Question:** Menu-bar progress phase 1 (#1603): what is built and how?
- **Answer:** Built as docs/plans/2026-12-21-1603-menubar-progress-plan.md: a macOS-only menu-bar figure (off, percent, or percent and count) and an optional small progress panel, both off by default. Applied from principles, not asked: the percentage is worked out the same way as the in-app strip (a separate issue will look at 'current run only' everywhere); no Abort button in the panel; a plain rectangle (no see-through rounded panel, which would block a future App Store version); Mac only, nothing on Linux. Two faults found by reading the code are fixed in the first step: a possible second tray icon, and closing any window shutting the app down.
- **Rules out:** An Abort button in the panel; a see-through panel; a Linux menu-bar figure; native Live Activities (they come with the native Swift port, D-124).
- **Implemented in:** Not built.
- **Issue:** #1603
- **Supersedes:** No decision record.
