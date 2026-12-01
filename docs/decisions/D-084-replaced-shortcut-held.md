# D-084 — A shortcut replaced by an overwrite is held 30 days

- **Date:** 2026-11-30
- **Question:** Is a shortcut that an overwrite replaces kept for a while?
- **Answer:** Yes, 30 days, like a replaced file. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/039-replaced-shortcut-held.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 19:56 UTC.
- **Rules out:** Discarding the replaced shortcut at once.
- **Implemented in:** Not yet carried out.
- **Issue:** #1448, #1508; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** nothing. It adds to D-064.
