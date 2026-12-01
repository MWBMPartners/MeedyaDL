---
name: library-check-and-staging-first-steps
description: #1448 steps S0-S3 and #1437 (30 Nov 2026): working folders, run folder, library check modes, the rules that keep it from skipping or overwriting a file, and what is not verified
type: project
---

Built on `next-alpha` (commits `2bf1c8e8`, `4de754ac`, `f83212d6`, `19761b0a`), reviewed by fresh Claude Opus agents (not by Codex), never run against a real download. Decisions D-047 to D-051. Plan steps S4 onwards (moving files) are not built.

The full description is the "Library check, working folders and the run folder" bullet in `.claude/CLAUDE.md`.

Review fixes the same day (`1a5f4584` to the following commits): format tags are only believed when they agree with the name label or the sound track; an existing folder only when something is left out; ISRC only for files with no song number; compare only runs beside the download. See the commit messages.

**The rule to keep:** the check may leave a song out only when its tags prove it is there, in the format asked for first, under a name GAMDL would not recognise. Anything unsure behaves as without the check. A name alone never proves presence. Cloud-only files are never opened.

**Not verified:** that the public lookup's song IDs match Apple Music's; per-song links landing under the expected names; GAMDL 3's "already exists" wording; cloud-only detection on a real cloud folder; the 50-album comparison the default must wait for.

Related: #1437, #1448, #1512.
