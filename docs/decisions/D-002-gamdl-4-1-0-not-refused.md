# D-002 — Should MeedyaDL refuse to install GAMDL 4.1.0 (put it on the refused list)

- **Date:** 2026-11-24
- **Question:** Should MeedyaDL refuse to install GAMDL 4.1.0 (put it on the refused list)?
- **Answer:** No. 4.1.0 stays allowed. It differs from 4.1.1 only in a built-in default address that MeedyaDL always overrides with its own.
- **Rules out:** Refusing 4.1.0 or telling people on it to move up.
- **Implemented in:** `src-tauri/src/services/gamdl_capabilities.rs` (`KNOWN_BAD_VERSIONS` has no 4.1.0 entry).
- **Issue:** #1459 (decision list item D1)
- **Supersedes:** nothing.
