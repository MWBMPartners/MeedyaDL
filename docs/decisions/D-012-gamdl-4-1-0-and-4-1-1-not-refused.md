# D-012 — Should MeedyaDL label GAMDL 4.1.0 and 4.1.1 as having a known problem and refuse new installs, because they cannot use wrapper 1.0.1

- **Date:** 2026-11-26
- **Question:** Should MeedyaDL label GAMDL 4.1.0 and 4.1.1 as having a known problem and refuse new installs, because they cannot use wrapper 1.0.1?
- **Answer:** No. Both stay allowed; the update to 4.1.2 is offered and messages point to it.
- **Rules out:** Adding 4.1.0 or 4.1.1 to the refused list for this reason.
- **Implemented in:** `src-tauri/src/services/gamdl_capabilities.rs` (`KNOWN_BAD_VERSIONS` has neither).
- **Issue:** #1483
- **Supersedes:** nothing. It agrees with D-002 and adds 4.1.1 and a new reason.
