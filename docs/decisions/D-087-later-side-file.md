# D-087 — A side file added later replaces another only when overwriting is on

- **Date:** 2026-11-30
- **Question:** What happens when a side file added later has the name of an existing, different file?
- **Answer:** It replaces that file only when overwriting is on, and the old one is held 30 days. Otherwise both are kept and this is reported. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/043-later-side-file.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 20:03 UTC.
- **Rules out:** Replacing with overwriting off; replacing without holding the old one.
- **Implemented in:** Not yet carried out.
- **Issue:** #1448; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** nothing. It adds to D-064.
