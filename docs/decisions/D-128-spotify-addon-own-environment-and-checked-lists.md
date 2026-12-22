# D-128 — Spotify's add-on gets its own Python environment and a checked file list

- **Date:** 2026-12-21
- **Question:** How should votify be kept from changing GAMDL's checked files (#1584)?
- **Answer:** Both: a separate Python environment per engine first, then checked file lists for votify.
- **Rules out:** Installing votify into the shared environment unchecked.
- **Implemented in:** `src-tauri/src/services/engine_env/` (own environment per engine, `installed.json` switched last, start-up move and rebuild), `scripts/gamdl-lock/make_lock.py --package votify` and `src-tauri/engine-locks/votify/` (the lists; the committed index is a marked placeholder until the lists are made with network access). Branch `work/b5-isolation`.
- **Issue:** #1584
- **Supersedes:** No decision record.
