# D-007 — May MeedyaDL's checks ask the wrapper to restore its saved sign-in

- **Date:** 2026-11-24
- **Question:** May MeedyaDL's checks ask the wrapper to restore its saved sign-in?
- **Answer:** Yes, but only in the check just before a download. The Settings status screen only reads status and never restores it, so signing out on purpose sticks.
- **Rules out:** Restoring the sign-in from Settings status checks or after a deliberate sign-out.
- **Implemented in:** `src-tauri/src/services/health_check_service.rs` (`check_wrapper_session`, `wrapper_session_state`).
- **Issue:** #1459 (decision list item D6)
- **Supersedes:** nothing.
