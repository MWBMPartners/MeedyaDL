# D-129 — Remove the unreachable Spotify cover-art branch; fall back to Apple Music, then MusicBrainz

- **Date:** 2026-12-21
- **Question:** Should the Spotify cover-art source (#1173) be connected or removed?
- **Answer:** Remove it. Fall back instead to cover art from Apple Music by matching artist and album, including animated cover art in every available shape (square, landscape, portrait and so on), and as a further fallback MusicBrainz using a Spotify link lookup.
- **Rules out:** Connecting the song.link-based Spotify source.
- **Implemented in:** The removal is built in the enhancement pull request to alpha (branch `work/enhancements`); the Apple Music fallback is not built yet and is new work to scope.
- **Issue:** #1173
- **Supersedes:** No decision record.
