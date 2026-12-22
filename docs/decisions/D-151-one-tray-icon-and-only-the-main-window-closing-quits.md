# D-151 — Tray icon and window close (#1603): one icon, and only the main window quits the app

- **Date:** 2026-12-21
- **Question:** Reading Tauri's source showed the app builds a second tray icon beside the one its configuration already makes, and that closing any window starts the shutdown. What is done about it?
- **Answer:** Applied from principles, not asked. The tray reuses the configured icon (`main`) and puts the menu and handlers on it; a new icon is built, with the app's own picture, only if none exists. The shutdown and exit backup run only when the main window is destroyed, and that also closes the progress panel. Found by reading the code; nobody has seen the second icon on a real machine, so a real-machine check of "exactly one icon" is still owed.
- **Rules out:** Two MeedyaDL tray icons; any window other than the main one starting the shutdown.
- **Implemented in:** `src-tauri/src/lib.rs` (`setup_system_tray`, `is_main_window`).
- **Issue:** #1603
- **Supersedes:** No decision record.
