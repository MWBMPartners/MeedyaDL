---
name: tags-safe-saving-download-checking
description: #1444, #1513, #1508, #1519 (30 Nov - 1 Dec 2026): the shared tag list, the one saver utils/tag_save.rs, checking and automatic repair of downloads, one running copy, settings v16 to v18, and what is not verified
type: project
---

Built on `next-alpha`, not yet in `alpha`. Reviewed by fresh Claude Opus agents (comments on #1508 and #1520); Codex has reviewed none of it. No real download or repair has been run and the app has not been launched.

The full descriptions are in `.claude/CLAUDE.md` ("Saving changes into files", "Checking and repairing downloaded files", "Deep links") and `DEV_NOTES.md` ("Checking and Repairing Downloaded Files", "Metadata Tag Registry").

**Rules to keep:**

- `utils/tag_save.rs` is the only code that saves into a music or video file. The tag list and names come from MeedyaSuite-core; this repository has no `tags.toml`.
- Never take a file's facts in answer to "it changed" during a repair; when anything is unsure, keep the file and say why.
- A new writer of `manifest.meedyadl` holds `lock_manifest_writes()`.
- A kept change is written only if the file's facts still match (D-110). A new shared-library save call goes inside `in_library`.
- Linux and Windows run one copy; macOS needs no plugin for that.
- Settings schema is **18** (v15 library check, v16 saving, v17 check depths, v18 automatic repair).

**Decisions:** `docs/decisions/D-057` onwards; checking and repair are D-101 and D-103 to D-105. No manual steps for the person: D-103.

**Not verified:** whether two downloads of one AAC song carry the same sound data (if not, AAC repair never replaces anything); real FFmpeg verdicts on real downloads (no false "damaged" results); real network or cloud drives; a real second launch on Linux or Windows.

**Shared library:** `meedya-core`, `meedya-fingerprint` and `meedya-lyrics` are pinned to `eb0c45da`, a merge commit on core `main`. Pull request #1526 into `alpha` is open and not merged; the real-machine checks (#1522) run on the published alpha build (D-108).

Follow-ups: #1518, #1520. #1516, #1517, #1524, #1515 and #1514 are built on `work/b4-tags` (10 Dec 2026), not merged and not yet independently reviewed.
