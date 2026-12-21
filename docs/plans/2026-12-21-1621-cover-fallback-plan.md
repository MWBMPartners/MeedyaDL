# Plan: cover art for albums that arrive without one (#1621, D-129)

Planner: Opus, High. Read-only on `work/enhancements`. Paths are repo-relative.

## What the code says today (checked, not assumed)
- The whole tidying-up pipeline (`download_queue/enrichment/mod.rs`) runs for Apple Music only; other services stop at the "not an Apple Music download" guard. Spotify items run in `run_spotify_dispatch_arm` (`processing.rs`) and get no tidying-up at all.
- votify embeds Spotify's cover in each file and writes no cover FILE (`VotifyOptions::from_settings` never sets `save_cover_file`). Spotify has no moving covers. Spotify is still a developer-only preview, so today this feature reaches developers only; YouTube Music is the next real user.
- Apple Music downloads already have their own rescue (#756, `cover_art_fallback.rs`) and the bigger-only swap (#1159, `best_cover_art_service.rs`, barcode-only, Deezer). Neither changes here.
- Moving covers: `animated_artwork_service.rs` saves `FrontCover.mp4` (square), `FrontCoverPortrait.mp4` (3:4), `AlbumSpotlightCover.mp4` (16:9 album), and Step 3b `ArtistSpotlightCover.mp4` (16:9 artist folder). It OVERWRITES an existing file today. It needs FFmpeg and a key from `premium_feature_token` (the person's MusicKit key, else the saved web-player sign-in).
- There is no Apple name-search code yet. `fetch_itunes_lookup` (public, no key, Safari identity) exists and returns an album's tracks.
- MusicBrainz: `browse_recording_id_by_resource` reads `/url?resource=…&inc=recording-rels`; all requests share `mb_rate_limit` (1.1 s). Nothing reads Cover Art Archive yet.
- song.link: needs a paid key; when present its answer includes the album's Apple Music link (an exact match).
- `album_names_match` (`metadata_tag_service.rs`, the #452 guard) already does the safe album-name comparison.

## When it runs
1. Only for downloads whose own service is NOT Apple Music (Spotify now; YouTube Music later), only after a successful run, and only for album folders this run added files to (paths listed before and after the run; at most 25 folders).
2. Static cover: only when the folder has no cover file (`<cover name>.jpg/.jpeg/.png` or `Cover.*`). If one exists, nothing is sent anywhere.
3. Moving covers: only when "Animated Artwork" is on, a key and FFmpeg are available, and an Apple album was matched (see rules). Each shape is fetched only if its file is missing.
4. Never for Apple Music items, playlists, artist links, or "Various Artists" albums by name.

## Matching rules (one album's picture must never land on another)
Order, stopping at the first confident answer:
- A. Barcode (a number that identifies one edition) from the files' tags -> public iTunes lookup by barcode. Exact.
- B. song.link's Apple Music link, only when the person already has a song.link key and lookup on; reuse its cache (no extra request if already asked). Exact.
- C. Name search (D-129): public iTunes album search, the person's store country, max 25 results. A result counts only if ALL hold:
  artist equal after case, Unicode form, quote style and spacing are evened out; album passes `album_names_match` (edition words like "Deluxe" still differ);
  same track count; explicit/clean agree where both are known; then a second check on the album's song list (`fetch_itunes_lookup`):
  every downloaded file's disc/track title matches (case-insensitive), or every file's ISRC is in the album when both sides have ISRCs.
  Exactly ONE result may pass. Two or more (clean + explicit, regional copies) = no match.
- A and B also run the album-name and track-count checks, as a guard against bad data.
- MusicBrainz (only if Apple gave no confident match, its switch is on, and a Spotify link is known): normalise the link (drop `?si=`, `intl-xx/`, keep `open.spotify.com/album|track/<id>`; bare `spotify:` refused);
  album link -> `/url?resource=…&inc=release-rels`; exactly one release, then `/release/<id>?inc=artist-credits+media` must pass the same name and track-count checks.
  Track link -> recording -> releases; accept only if exactly one release passes. Cover from Cover Art Archive `release/<id>`: the approved front image only. No release-group fallback (editions differ). No moving covers.
- Size: Apple with a key -> the catalogue's native size; without -> iTunes picture asked at the person's cover size. Every picture is measured after download (`image_info`); unreadable = nothing written.
- Never overwrite: re-check the target is absent immediately before writing, write with `write_cover_atomically` to a new name only. D-072..D-074 (holding replaced covers) do not apply, because nothing is replaced.
- Never reintroduce the Spotify cover source: no Spotify oEmbed or API call anywhere; a Spotify link is only a lookup key at MusicBrainz.

## Settings (Settings > Cover Art, new group "When an album arrives without a cover")
- `missing_cover_from_apple_music: bool` "Fill in missing cover art from Apple Music"
- `missing_cover_from_musicbrainz: bool` "…then from MusicBrainz"
- Both `#[serde(default)]` false (owner question 2). Default off needs no schema step; default on needs v18 -> v19 migration.
- Moving covers follow the existing "Animated Artwork" and "Hide" and resolution settings; no new switch.

## Credentials and privacy (what goes where)
- Apple, public, no key: artist + album name (or barcode), store country. Apple with key: album number only.
- song.link (only with the person's key): the download link, already sent if song.link lookup is on.
- MusicBrainz: the Spotify link, then a release number. Cover Art Archive (Internet Archive): release number. Same identifying app name as the existing MusicBrainz calls.
- Spotify: nothing. Help text and the setting description must list every company told, as #1173 asked.
- Terms checked from what the code already relies on: MusicBrainz asks for an identifying app name and 1 request a second (met by `mb_rate_limit`); its data is public-domain. Cover Art Archive needs no key; pictures stay their owners' (same as every cover source).
  Apple's public search is meant for linking to its catalogue; MeedyaDL already uses its lookup. Pace search at least 3 s apart app-wide. Re-check each service's terms page before release (NOT RUN here).

## Failure behaviour
Never fails or delays the item's result: every error becomes "no cover added". One plain activity-log line per folder ("Cover art: this album came without one; saved Apple Music's (3000x3000)" / "…from MusicBrainz" / "…no sure match, so none was added"); detail in the log file only. Time limit 2 min per folder for static, moving covers as Step 3; stopped by Cancel, Abort, quit and `should_keep_running`.

## Build steps (Sonnet unless marked; review on Opus plus Codex)
- S0 (person with Spotify developer access, real machine): download one album and one single song; record which tags votify writes (album artist, album, total tracks, disc/track, ISRC, barcode, any Spotify ID) and what `--save-cover-file` names its file. S5 and S6 wait on this.
- S1 (Haiku) settings: Rust fields, `src/types/index.ts`, `settingsStore.ts`, `CoverArtTab.tsx` two `Toggle`s, English i18n keys. Tests: old settings file loads with both false; store and `SettingsTabs.test.tsx` cases.
- S2 `apple_music_api.rs`: `itunes_album_by_upc`, `itunes_search_albums` (network) + pure parsers; one app-wide 3 s pacer. Tests: parsers on documented answer shapes (say in the test they are not recorded answers), empty and error answers.
- S3 new `services/missing_cover/match_rules.rs` (pure): `AlbumFacts`, `pick_apple_album`, `song_list_agrees`, `normalise_spotify_link`. Table tests: clean vs explicit pair -> none; deluxe vs standard -> none; track count off by one -> none; Various Artists by name -> none; titles in wrong order -> none; single exact -> picked.
- S4 `musicbrainz_service/mod.rs`: `browse_release_ids_by_resource` (through `RelationView`, `mb_rate_limit`), `release_summary`; new `services/cover_art_archive.rs` (parse + fetch, 404 = none). Tests: both url-entity shapes, two releases -> none, front-not-approved -> none, no front -> none.
- S5 `services/missing_cover/mod.rs` orchestrator `fill_missing_cover(app, dir, facts, settings, stop) -> Outcome`; `animated_artwork_service::download_missing_variants` that skips existing files and reuses `attempt_artwork_variant`, `hide_file`, the resolution setting. Make `find_existing_covers` `pub(crate)`. Tests: existing cover -> no request (injected fetcher); existing `FrontCover.mp4` -> that shape skipped; unreadable bytes -> nothing written; network error -> `Outcome::NothingAdded`.
- S6 hook in `run_spotify_dispatch_arm`: list audio paths before/after, group by folder, build facts from tags (shared library reader) plus the item link; call S5; one line per folder; item state never touched. Test: a failed lookup leaves the item Complete.
- S7 guards: a source test that no file calls Spotify oEmbed or names a Spotify cover source; `check_help_topics.py`, `check_i18n.py`, `check_polish.py` clean.
- S8 docs: help in `help/lyrics-and-metadata.md` (effect only: what is filled in, from which companies, that it is off by default; never how pictures or videos are fetched; do not reuse "cannot return another album's cover", that is true only of the barcode feature); new decision record (next free D- number) with the answers; `.claude/CLAUDE.md` cover bullet; #1621 comment; follow-up issues below.

## Needs a real machine
S0; Apple's search answers for 10 real albums (are clean/explicit pairs really told apart); whether the iTunes picture address really serves the asked size; moving covers for a matched album from another store country with the web-player sign-in; how many Spotify album links MusicBrainz knows (sample 20); one end-to-end Spotify download.

## Settled from the owner's principles (not asked)
- When unsure, add nothing: any doubt in matching means no picture. Track and playlist links get MusicBrainz only via the strict one-release rule; playlists skipped.
- Fill only, never replace. Letting the bigger-only swap (#1159) also replace Spotify's own smaller cover becomes a follow-up issue, not this work.
- No release-group pictures from Cover Art Archive.

## Questions for the owner (each stands alone)
1. Name matching. The earlier bigger-cover feature (#1159) deliberately matches only by barcode, a number that identifies exactly one edition, because a search by name can return another album's picture and you would never notice. D-129 asks to match by artist and album name.
   (a) Recommended: barcode or song.link's exact link first; name search last, only when every check above passes and exactly one album passes. Rarely wrong; some albums get no cover.
   (b) Barcode and exact links only. Never wrong; many Spotify albums get no cover.
   (c) Name search with looser checks. More covers; sometimes the wrong one, silently.
2. Default. Both switches send what you downloaded (artist and album names, or a Spotify link) to companies other than the one you downloaded from (Apple; MusicBrainz and the Internet Archive).
   (a) Recommended: off by default, like the bigger-cover switch; you turn them on in Settings > Cover Art. (b) On by default: covers appear with no setup, but those companies are told without you choosing it.
3. Spotify's own picture. Spotify puts its cover inside each file but saves no separate cover file.
   (a) Recommended: save Spotify's own cover as a file (following the existing "Save Cover Art" switch), and fill from Apple or MusicBrainz only when Spotify had none. Moving covers still come from Apple, since Spotify has none.
   (b) Treat "no cover file" as missing and fill from Apple even when Spotify had a picture: Apple's is usually bigger, but it replaces your own service's choice.
