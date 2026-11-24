# D-003 — Should an empty 'Wrapper URL' setting mean automatic, and should the settings upgrade clear the old untouched pre-filled value

- **Date:** 2026-11-24
- **Question:** Should an empty 'Wrapper URL' setting mean automatic, and should the settings upgrade clear the old untouched pre-filled value?
- **Answer:** Yes. Empty means automatic: port 80 for older GAMDL, port 8080 for 4.1 and later. The v13 to v14 settings upgrade clears the old untouched default; anything a person typed is kept.
- **Rules out:** A fixed default address that is wrong for one GAMDL generation; sending an empty address to GAMDL.
- **Implemented in:** `src-tauri/src/utils/wrapper_address.rs` (`effective_wrapper_url`), `src/lib/wrapperUrl.ts`, `config_service.rs` (settings v14).
- **Issue:** #1459 (decision list item D2)
- **Supersedes:** nothing.
