# D-083 — A Windows junction at a new file's final name is left alone

- **Date:** 2026-11-30
- **Question:** How is a Windows junction (a folder that stands for another folder) treated?
- **Answer:** One standing at a new file's final name is never replaced or written through: the new file is saved beside it with a number and this is reported. Junctions higher up the folder path are followed as ordinary folders. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged; its record `docs/decisions/038-windows-junctions.md`), with the one implementation in MWBMPartners/MeedyaSuite-core (#125). Source: the maintainer's answer on core #125 at 19:56 UTC.
- **Rules out:** Replacing or writing through a junction at a final name.
- **Implemented in:** Not yet carried out.
- **Issue:** #1448, #1508; MWBMPartners/MeedyaSuite-core#125
- **Supersedes:** nothing.
