# D-093 — Tag changes are checked by comparing the audio and video data byte for byte

- **Date:** 2026-11-30
- **Question:** How is a change to tags only checked before the new copy replaces the file?
- **Answer:** By comparing the audio and video data byte for byte; a file that cannot be compared is left unchanged. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/052-byte-comparison-for-tag-edits.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 20:12 UTC.
- **Rules out:** Swapping in a tag change whose data was not compared.
- **Implemented in:** Not yet carried out.
- **Issue:** #1444, #1508; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** nothing. It adds to D-063.
