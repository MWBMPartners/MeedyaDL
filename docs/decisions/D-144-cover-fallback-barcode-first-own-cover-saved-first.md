# D-144 — Cover art fallback (#1621): how is the album found, and is the service's own cover saved first?

- **Date:** 2026-12-21
- **Question:** Cover art fallback (#1621): how is the album found, and is the service's own cover saved first?
- **Answer:** Matching order: barcode, then song.link's exact Apple Music link (only with a key), then a strict name search (artist, album name, track count and song list must agree; exactly one album may pass; any doubt adds no picture), then MusicBrainz via the Spotify link. The service's own cover (Spotify's) is saved as a picture file first, following 'Save Cover Art'; other services are asked only when there is no cover at all. Applied from principles, not asked: both new switches off by default (they send data to other companies); playlists skipped; no covers from a MusicBrainz release group; the help text of #1159 is updated to describe the strict name search.
- **Rules out:** A name-only match without the other checks; overwriting an existing cover; any Spotify oEmbed or Spotify API call; turning the switches on by default.
- **Implemented in:** Not built. Plan: docs/plans/2026-12-21-1621-cover-fallback-plan.md. Step S0 needs someone with Spotify developer access on a real machine (S5 and S6 wait on it).
- **Issue:** #1621, #1173, #1159
- **Supersedes:** No decision record.
