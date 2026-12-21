# D-124 — The Mac live progress display starts as a menu-bar figure, then a small window

- **Date:** 2026-12-21
- **Question:** How should the macOS Live Activity / Dynamic Island style progress display (#1603) be built?
- **Answer:** Option A: first a progress figure beside the menu-bar icon, then a small borderless always-on-top Tauri window near the notch, off by default. The owner added: the aim is to port MeedyaDL to native Swift for macOS later, and native Live Activities can be supported then.
- **Rules out:** Building a native Swift panel now.
- **Implemented in:** Not built yet.
- **Issue:** #1603
- **Supersedes:** No decision record.
