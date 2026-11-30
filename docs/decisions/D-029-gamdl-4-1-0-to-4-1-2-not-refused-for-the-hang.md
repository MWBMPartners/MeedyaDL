# D-029 — Refuse GAMDL 4.1.0 to 4.1.2 for the wrapper-download hang

- **Date:** 2026-11-30
- **Question:** Should MeedyaDL refuse to install GAMDL 4.1.0 to 4.1.2 because they can hang for ever during a download that uses the wrapper (fixed in 4.1.3)?
- **Answer:** No. They stay allowed, and the fix is mentioned in the documents.
- **Rules out:** Adding 4.1.0, 4.1.1 or 4.1.2 to the refused list for this reason.
- **Implemented in:** `src-tauri/src/services/gamdl_capabilities.rs` (`KNOWN_BAD_VERSIONS` has none of them); `README.md`, `help/tools.md` and `.github/audits/gamdl-v4.1.3-audit.md` mention the fix.
- **Issue:** #1418
- **Supersedes:** nothing. It adds a new reason to D-012 and D-002.
