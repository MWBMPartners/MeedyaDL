# D-036 — Metadata language on album detail requests

- **Date:** 2026-11-30
- **Question:** Should MeedyaDL ask Apple Music for album and track details in the chosen metadata language, given the check that stops one album's details being written onto another's files?
- **Answer:** Yes. Send the metadata language, and keep the safety check.
- **Rules out:** Dropping or weakening the album safety check to make translated names pass; leaving the details in the country's default language.
- **Implemented in:** `src-tauri/src/services/apple_music_api.rs`, `metadata_tag_service.rs` (commit `c05afabc`), on a work branch, not merged. Not tried against a real country with several languages.
- **Issue:** #1252, #1508
- **Supersedes:** nothing.
