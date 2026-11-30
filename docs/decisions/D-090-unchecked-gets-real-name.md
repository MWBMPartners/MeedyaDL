# D-090 — A new file whose check could not run gets its real name

- **Date:** 2026-11-30
- **Question:** Is a new file whose check could not run given its real name, or made to wait?
- **Answer:** It gets its real name, recorded as not fully checked with the reason. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/049-unchecked-gets-real-name.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 20:11 UTC.
- **Rules out:** Keeping it waiting; losing the reason.
- **Implemented in:** Not yet carried out.
- **Issue:** #1448; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** nothing. It adds to D-064 and D-065.
