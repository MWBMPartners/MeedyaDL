# D-063 — No file is edited in place and no backup copy is made

- **Date:** 2026-11-30
- **Question:** How does MeedyaDL safely change a file that already exists?
- **Answer:** No file is ever edited in place, and no backup copies are made. Every file is saved safely: make a new copy, check its audio and tags, then swap it in; on failure delete the new copy. For a file with several names (hard links), find all its names in the output folder and the extra folders listed in Settings and point each at the checked new file; if any cannot be found, change nothing and say so. Temporary faults are retried at once (two more times by default) and then on later runs, a limited number of times: "three later runs" means three after the run that first failed. Permanent faults are not retried, and lack of space waits for the next run. Leftover temporary files are deleted, but never the last remaining name of anything. This is the standard for every MeedyaSuite app: the full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged), with the one implementation in MWBMPartners/MeedyaSuite-core (#125).
- **Rules out:** Editing any file in place, including a hard-linked one; keeping backup copies; changing only some of a file's names; retrying permanent faults.
- **Implemented in:** Not yet carried out. MeedyaSuite-core pull request #123 (saving existing files) is not merged.
- **Issue:** #1444, #1508; MWBMPartners/MeedyaSuite-core#123, #125
- **Supersedes:** D-060, only in saving hard-linked files in place; and D-062, only in saving in place and repairing automatically.
