# D-061 — How the shared tag names are made up

- **Date:** 2026-11-30
- **Question:** How are the tag names that MeedyaDL writes made up?
- **Answer:** Our group stays `MeedyaMeta`, spelled out, with no abbreviations anywhere. A platform's tags sit in that one group with the platform at the start of the name (`AppleMusic…`, `iTunes…`, Spotify, YouTube, BBC iPlayer), checked automatically. Where a platform has an official tag group or atom, both it and our equivalent are written. Everything from Apple Music uses `AppleMusic` and iTunes Store information uses `iTunes`; both are written when each store confirms the item. Names we invented that sit in `com.apple.iTunes` stay there as well as in our group. song.link results are named `MeedyaMeta:SongLink<Platform>Url`, and earlier names move. A list of earlier iTunes Store ID numbers is kept, as for Apple Music. The neutral names `LastModified` and `SourceStore`, `AppleMusicDigitalMaster` and the `AppleMusic` animated cover names are agreed. The Explicit/Clean mark and the track totals: check real Apple-supplied files first, then write both with the confirmed coding (this does not block MeedyaSuite-core #123). The full list is in that pull request and is not copied here.
- **Rules out:** The abbreviations `mm:` and `it:`; a separate group for each platform; writing only the official tag or only ours where both exist; writing the Explicit/Clean mark or track totals before their coding is confirmed on real files.
- **Implemented in:** Not yet carried out. MeedyaSuite-core pull request #123 is not merged.
- **Issue:** #1444, #1508; MWBMPartners/MeedyaSuite-core#123, #125
- **Supersedes:** nothing.
