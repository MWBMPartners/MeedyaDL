# D-156 — Links the app rewrote are not single-song links

- **Date:** 2026-12-21
- **Question:** When duplicate detection turns an album, playlist or artist link into per-song links (`album?i=`), should the after-download steps treat the download as a "single-song link" (D-139)?
- **Answer:** No. Applied from D-139's own words: it covers a link the person gave for one song. A download whose links were rewritten by duplicate detection (`DownloadRequest.urls_rewritten`) is handled like an album download: loudness gets album gain, fingerprinting and loudness are not limited by a single requested song, and every file this run wrote counts as this download's. A real single-song link keeps D-139's behaviour.
- **Rules out:** Treating a whole album as one song because the app split its link into songs; D-139 is not changed.
- **Implemented in:** `models/download.rs` (`urls_rewritten`), `commands/gamdl.rs` (the four places duplicate detection replaces links), `download_queue/enrichment/mod.rs` (`links_are_single_song`, tests in `single_song_tests`).
- **Issue:** #1210
- **Supersedes:** None (adds to D-139).
