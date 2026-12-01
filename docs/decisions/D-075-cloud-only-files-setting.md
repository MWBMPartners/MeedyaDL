# D-075 — Opening or replacing cloud-only files becomes a setting, off by default

- **Date:** 2026-11-30
- **Question:** Is "cloud-only files are never opened or replaced" a fixed rule or a setting?
- **Answer:** A setting, off by default, so the safe behaviour stays unless the person turns it on.
- **Rules out:** Opening or replacing cloud-only files by default.
- **Implemented in:** Not yet carried out. The library check on the `next-alpha` branch never opens them (commit `f83212d6`) and has no such setting.
- **Issue:** #1444, #1448, #1508; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** D-050, only in the rule being fixed: it holds unless the person turns the setting on.
