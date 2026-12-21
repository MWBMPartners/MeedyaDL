# D-128 — Spotify's add-on gets its own Python environment and a checked file list

- **Date:** 2026-12-21
- **Question:** How should votify be kept from changing GAMDL's checked files (#1584)?
- **Answer:** Both: a separate Python environment per engine first, then checked file lists for votify.
- **Rules out:** Installing votify into the shared environment unchecked.
- **Implemented in:** Not built yet.
- **Issue:** #1584
- **Supersedes:** No decision record.
