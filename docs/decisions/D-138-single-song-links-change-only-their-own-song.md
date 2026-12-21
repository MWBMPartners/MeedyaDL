# D-138 — A single-song link changes only its own song

- **Date:** 2026-12-21
- **Question:** What should the after-download steps do for a link to one song (`/album/X?i=Y`, or a stand-alone `/song/Y`) (#1210)?
- **Answer:** Applied from the maintainer's existing principle that only this download's files change (not asked again). (1) A stand-alone `/song/Y` link gets its album found from the public lookup (no developer key), so the album details, the iTunes details, tagging and the other album-based steps work as they do for a song inside an album; GAMDL is still given the original link. (2) Word lyrics (Step 1b), the music-video lookup and the MusicBrainz lookup ask about the requested song only, never every track of the album. (3) Fingerprinting (AcoustID) and loudness (ReplayGain) handle this download's own files only, and ReplayGain writes track gain only (one song says nothing about the album's loudness). Album and playlist links keep their folder-wide behaviour unchanged. If the album cannot be found, the `/song/` link behaves as before.
- **Rules out:** Rewriting the album's other songs because one song was downloaded; writing an album gain from a single song.
- **Implemented in:** `apple_music_api::{fetch_song_album, enrichment_link, requested_song_ids}`, `download_queue/processing.rs` (enrichment start, MusicBrainz track list, AcoustID/ReplayGain scope), `download_queue/lyrics_pass.rs::track_is_requested`, `companions.rs`, `acoustid_service::process_acoustid_for_scope`, `replaygain_service::process_replaygain_for_scope`. Tests in `download_queue/tests.rs` (`song_links_*`, `a_song_link_gets_its_album_*`) and `apple_music_api` tests.
- **Issue:** #1210
- **Supersedes:** None.
