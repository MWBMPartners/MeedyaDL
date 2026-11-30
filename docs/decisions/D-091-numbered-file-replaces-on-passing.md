# D-091 — A numbered file that later passes its check replaces the original

- **Date:** 2026-11-30
- **Question:** With overwriting on, what happens when a numbered file kept beside an original later passes its check?
- **Answer:** It replaces the original automatically: it takes the original name with its side files, the old file is held 30 days, and the person is told. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/050-numbered-file-replaces-on-passing.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 20:11 UTC.
- **Rules out:** Leaving it numbered; replacing without holding or telling.
- **Implemented in:** Not yet carried out.
- **Issue:** #1448; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** nothing. It adds to D-064.
