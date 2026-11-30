# D-057 — Old tag names are moved to the new names

- **Date:** 2026-11-30
- **Question:** Which list is the master list of tag names, and what happens to older names already in people's files?
- **Answer:** The master list is the official one on MeedyaSuite-core's `main` branch. When an app writes to a file anyway, older names in it are moved to the new names: the new name is written with the old value, and the old name is removed once the new one is confirmed. Other files are not touched. No app writes the old names any more, in every MeedyaSuite app. Another program's possibly shared old name is moved only when the file shows a MeedyaSuite app wrote it; unclear names are never guessed; old long editorial write-ups are left in place. The three names that matter to music players (album artist sort, BARCODE, lower-case ReplayGain) are fixed, and only `BARCODE` is written (`Barcode` becomes an old name). The names and the rule are defined in MWBMPartners/MeedyaSuite-core pull request #123.
- **Rules out:** Changing files only to rename tags; removing an old name before the new one is confirmed; guessing an unclear name. For these renames only, it overrides MeedyaDL's earlier rule of never removing a tag.
- **Implemented in:** Not yet carried out. MeedyaSuite-core pull request #123 is not merged.
- **Issue:** #1444; MWBMPartners/MeedyaSuite-core#123
- **Supersedes:** no record here. It overrides, for these renames only, the earlier never-remove-a-tag rule, which has no record in this register.
