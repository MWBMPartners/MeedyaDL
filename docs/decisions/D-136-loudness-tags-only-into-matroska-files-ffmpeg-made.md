# D-136 — Loudness tags are written only into Matroska files that FFmpeg itself made

- **Date:** 2026-12-21
- **Question:** When MeedyaDL saves loudness values into an MKV or MKA file (D-130), may it rewrite a file that another program made?
- **Answer:** No. A Matroska file is rewritten only when its "writing program" name starts with `Lavf`, which is how FFmpeg signs the files it makes. Any other file is left exactly as it was, with a plain warning in the activity log and on the item. This was settled from the owner's principles (never lose the only good copy; when unsure, change nothing), not asked. The owner can overrule it.
- **Measured:** FFmpeg does not copy a file made by another program without loss. On a file made by mkvmerge, an attached cover picture became a video track, the language `en-GB` was cut to `eng`, chapter languages and flags were lost, and the time scale changed, so every packet time changed. A file FFmpeg made itself came back with identical packets, times, codec data, attachments and chapters. The new copy is also checked packet by packet and detail by detail before it replaces anything, and the replacement uses the usual safe save.
- **Rules out:** Rewriting files from other programs; adding MKVToolNix (`mkvpropedit`) for now, because it would be a new program to ship on six platforms. Revisit only if real files from a service are refused, and then as a question to the owner.
- **Implemented in:** `src-tauri/src/utils/matroska_tags.rs`, `src-tauri/src/utils/tag_save.rs` (`matroska_save`), `src-tauri/src/services/replaygain_service.rs`. Builds D-130.
- **Issue:** #329
- **Supersedes:** No decision record. It sets the rule inside D-130 (which said only that FFmpeg writes into a temporary copy).
