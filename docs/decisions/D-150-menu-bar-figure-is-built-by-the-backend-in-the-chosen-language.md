# D-150 — Menu-bar figure (#1603 step A): who builds the text, and in which language?

- **Date:** 2026-12-21
- **Question:** The figure beside the menu-bar icon is set by the Rust side, which cannot read the language files. How does it say "left" and "Paused" in the person's language, and how is it kept the same as the in-app progress strip?
- **Answer:** Applied from principles (D-145), not asked. The Rust side builds the text (`services/live_progress.rs`); the page sends the two words from the language files at start-up and after every language change (`set_live_progress_words`). The whole-queue percentage is worked out by one rule written twice, in Rust and in `computeQueueProgress`, and both are tested against the one case file `tests/fixtures/live-progress-cases.json`. The worker is woken by a no-wait `kick()`, rebuilds at most once a second, sets the text only when it changed, and runs nothing but one wait while the setting is off or the system is not a Mac. Settings schema v18 to v19 adds `menu_bar_progress` (off, percent, percent and count; default off) and `progress_panel` (default off; used by step B).
- **Rules out:** Putting English words in the figure for every language; a second, separate copy of the percentage rule that is not checked against the first; a timer that runs while the figure is off.
- **Implemented in:** `src-tauri/src/services/live_progress.rs`, `src/lib/progress-percent.ts`, `src/lib/liveProgressWords.ts`, `src/components/settings/tabs/ProgressOutsideSection.tsx`.
- **Issue:** #1603
- **Supersedes:** No decision record. Builds the first half of D-145.
