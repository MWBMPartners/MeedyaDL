# D-055 — Pressing Cancel on the question about saving keys in a file

- **Date:** 2026-11-30
- **Question:** On Linux with no desktop keyring, what does Cancel on the "save in a file?" question record?
- **Answer:** Nothing. The question is asked again next time.
- **Rules out:** Remembering Cancel as "no".
- **Implemented in:** The Linux key store work (commits `46600f99`, `be13da12`), on a work branch, not merged.
- **Issue:** #1506
- **Supersedes:** nothing (it adds detail to D-027).
