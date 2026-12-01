# D-069 — Which writing rules are fixed, what they cover, and what people can change

- **Date:** 2026-11-30
- **Question:** Which file-writing rules can never be switched off, which files do they cover, and what may a person change?
- **Answer:** Never switchable in any app: no editing in place; publishing in one step wherever the drive can (otherwise a safe two-step method); never deleting the last good copy. The standard covers media files and files kept beside them; an app's other files use a temporary name and then a rename. People get flexibility with a safe default: a changed file's modification date is set to now, with a setting to keep the old one; standard tags that another program or the person set are kept, with a setting to replace them. The full rule is in the shared Safe file writing standard (MeedyaSuite/MeedyaSuite-specs pull request #8, `standards/file-writing/SAFE-FILE-WRITING.md`, not merged), with the one implementation in MWBMPartners/MeedyaSuite-core (#125).
- **Rules out:** A setting that switches off any of the three fixed rules; replacing standard tags set by others unless the person chooses it.
- **Implemented in:** Not yet carried out.
- **Issue:** #1444; MWBMPartners/MeedyaSuite-core#123, #125
- **Supersedes:** nothing.
- **Superseded in part by:** D-089 (deletions the person asks for)
