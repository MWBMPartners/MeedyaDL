# D-130 — Loudness tags are saved into MKV and MKA files

- **Date:** 2026-12-21
- **Question:** Should ReplayGain tags be saved into MKV/WebM/OGV video files (#329)?
- **Answer:** Build for MKV and MKA now (FFmpeg writes into a temporary copy, swapped in only on success, under the per-file lock). WebM and OGV come off the list until a service produces them.
- **Rules out:** Removing all three; building for WebM and OGV without real files to test.
- **Implemented in:** Not built yet.
- **Issue:** #329
- **Supersedes:** No decision record.
