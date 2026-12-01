# D-070 — Drives and saves with limits: carry on with a warning where it is safe

- **Date:** 2026-11-30
- **Question:** What happens on a drive that cannot do everything safe writing needs, or when a file's details cannot all be kept?
- **Answer:** If a drive cannot report how many names a file has, save as normal and warn once for that drive. If it cannot swap a file in one step, saving is allowed with a warning, using two steps that never edit in place and never lose a good copy. If it cannot lock files, save and warn. If some file details cannot be carried over to the new file, save and report it. The shared library's saving forms that take no settings refuse (leave unchanged) files on two-step drives. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged), with the one implementation in MWBMPartners/MeedyaSuite-core (#125).
- **Rules out:** Refusing to save merely because a drive cannot report name counts or lock files; saving on such a drive without saying so.
- **Implemented in:** Not yet carried out.
- **Issue:** #1444, #1448, #1508; MWBMPartners/MeedyaSuite-core#123, #125
- **Supersedes:** nothing.
- **Superseded in part by:** D-076 (a file with several names on a drive that cannot lock files)
- **Superseded in part by:** D-080 (a drive that can neither count names nor lock files)
