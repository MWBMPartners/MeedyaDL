# D-004 — When a GAMDL update needs a different wrapper version from the one in use, what should MeedyaDL do

- **Date:** 2026-11-24
- **Question:** When a GAMDL update needs a different wrapper version from the one in use, what should MeedyaDL do?
- **Answer:** Warn in plain English and ask before going ahead. Nothing is blocked.
- **Rules out:** Blocking the update; saying nothing.
- **Implemented in:** `src/components/updates/GamdlUpgradeButton.tsx`, `update_checker.rs` (`wrapper_note_for`). The explicit version picker and Settings > Tools do not warn yet (#1465, #1467).
- **Issue:** #1459 (decision list item D3)
- **Supersedes:** nothing.
