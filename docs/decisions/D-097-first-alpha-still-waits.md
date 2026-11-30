# D-097 — The first `alpha` release still waits for tag changes, safe saving and warn-only checking

- **Date:** 2026-11-30
- **Question:** May the first `alpha` release go ahead without the tag changes, safe saving and warn-only checking?
- **Answer:** No. The earlier two-release plan (D-067) stands. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/058-first-release-keeps-safe-saving.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 20:14 UTC.
- **Rules out:** Releasing the first `alpha` without those three.
- **Implemented in:** Not yet carried out.
- **Issue:** #1508; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** nothing. It confirms D-067.
