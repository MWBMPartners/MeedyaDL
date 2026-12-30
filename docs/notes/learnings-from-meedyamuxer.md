# Learnings from MeedyaMuxer for MeedyaDL

Written 26 December 2026, updated 30 December 2026. MeedyaMuxer (our proof-of-concept app, public since late December 2026) is where new MeedyaSuite ideas are tried first, and what it learns is passed on (its decision D-306). "D-" numbers below are MeedyaMuxer decision numbers. Full list: https://github.com/MeedyaSuite/MeedyaMuxer/blob/wip/docs/notes/learnings-for-the-meedyasuite.md

**Not verified.** Everything below passes MeedyaMuxer's automated tests, mostly on made-up files. Nobody has yet tried the new screens by hand, HDR10+ or Dolby Vision on real films, the media-server apps (Plex, Jellyfin, Synology) with its output, or a real disc saved end to end. Treat it as a strong starting point, not proof.

## What to reuse
- **Check a finished download against what was expected**, using the packet-fingerprint idea (D-044, D-093).
- **Safe publishing:** keep old files aside until the new ones work, Trash last, and keep finished work in a "(not published)" folder if publishing fails (D-395, D-399).
- **Option order** (D-518) and, for pictures beside music videos, the names in "File names and picture safety" below (D-616).

## Watch
Its audience differs. Album folders follow music players' rules, so do not apply the film names to them without a decision. The never-reset build number rule (D-225) came from MeedyaDL.

## New since 26 December 2026

From internal test builds; not tried on real players yet.

- **An index at the front of an MP4 is not enough.** Subtitles, captions and chapters stored in one block at the end make a player jump there for nearly every line. Store every track in playing order (on a simulated 100 Mbit/s link, a 100-second clip went from 168 requests and 5.5 s to 1 request and 1.7 s) (D-594, MeedyaMuxer issue 747).
- **Offer a repair for existing files:** check many, say which need it, rewrite only the layout, compare every packet, then swap (D-596, D-600, MeedyaMuxer issue 749).
- **Apple's AAC encoder can leave speakers silent and still report success** (quad, 4.0, 6.0, hexagonal, 6.1, octagonal). Use FFmpeg's own encoder there, and choose after any mix-down (D-593, D-595, D-599, MeedyaMuxer issue 748).
- **Test each speaker, not only the result code:** encode a tone in each channel, decode it and measure it.
- **Trimmed sound may still be in an MP4 or MOV file,** only hidden. Tell the person before they share it (D-614, MeedyaMuxer issue 756).
- **A check that finds nothing to check must fail** (D-610).
- **Replacing a file on a network drive:** set the original aside under a clear name, put the new one in place, read it back, and only then remove the original. After an error, look at the drive. Skip hard-linked and not-downloaded cloud files (D-606, D-609, MeedyaMuxer issue 750, MeedyaMuxer issue 754).
- **Test the contract between the app and its worker program** by feeding the worker's real lines to the app's reader (D-570).
- **A log people can use:** version and settings at the top, each line once, the result at the end, the failure reason also in the status line (D-560, D-561, D-575).
- **A repository that becomes public needs its protections checked:** private vulnerability reporting, secret scanning, push protection and branch rules may not switch themselves on.

## File names and picture safety (30 December 2026)

Newer than our latest internal build; not tried on real players.

- **Sidecar names follow each player's documents (D-616).** Films `<name>-poster.jpg`, episodes `<name>-thumb.jpg` (Kodi, Jellyfin, Emby), and the same picture as `<name>.jpg` (Plex, Infuse); `<name>-fanart`, `<name>-clearlogo`, `<name>.nfo`. This replaces the plain names we passed on before. Emby documents backgrounds only under plain names. Researched, not yet tried in the players.
- **One poster name does not suit every player, above all for seasons:** `Season01.jpg` in the season folder (Plex), `season01-poster.jpg` in the show folder (Kodi, Jellyfin, Emby), `<season folder name>-poster.jpg` in the show folder (Infuse). `folder.jpg` only in a folder of one title or season (D-616).
- **`.plexmatch` has no prefix;** Plex does not read `<name>.plexmatch` (D-616).
- **A list of files made is not proof you made them.** Record a checksum, and count a file as yours only while it matches (D-619).
- **Without a fresh lookup, never replace, rename or bin an existing picture; only add missing ones** (D-621).
- **Never replace a picture with a smaller one** (D-620).

## Ways of working that paid off
- One file per decision, searched before asking the owner anything (D-215).
- A strong model plans and reviews; a cheaper model builds.
- Hand over internal test builds first and run the long full checks afterwards (never for a published build).
- Compile with the real build options; a plain type check misses some errors.
- Build numbers only go up and never reset for a new version (D-225); update checkers depend on it.
- One order for every option: the choice for this file, then app Settings, then the built-in default (D-518). A privacy permission is the exception: Settings is a limit one file cannot override (D-548).
- Publish in one safe step: keep old files aside until everything has worked, then move them to the Trash last (D-395, D-399).
- Replace a file only when it is provably ours: a manifest naming this video, or a folder with no manifest and no other video. A similar file name proves nothing. If in doubt keep both and say so (D-555, D-556).
- Refuse early: find name clashes and lack of space before the long copy starts (D-142).
- One grouped pull request for dependency updates per target (D-406).
- Tag blocked work `blocked: no decoder or encoder` or `blocked: licence or patent` (D-308).

## Mistakes to avoid
- Checking a large MP4 searched the whole index again for every chunk; an 11 GB file took over 90 minutes. Walk the index once and keep a speed test with a file that has very many chunks.
- Never take "finished without error" as proof. FFmpeg once reported success for Eclipsa Audio with the sound in the wrong order, and kept a lone late chapter's own length. Read the file back and compare with the plan (D-558).
- A file rule that works with one title in a folder can destroy files when several titles share it. Test every file rule both ways (D-376, D-553, D-555).
- A subtitle file was trashed because a later run did not make it, and it was the only copy. Trash a file only after its replacement is published (D-556).
- Re-runs added another numbered copy of the same subtitle, and a hidden working folder was counted as another title. Compare contents before numbering; skip hidden folders (D-557).
- A new module left out of the app's copy list stopped the worker starting. Test by loading the program from a folder made only from that list.
- Running Python inside a signed app left a cache folder and broke the signature. Use `python3 -B` there and check the signature last.
- Helpers compiled on first use fail on a Mac without developer tools. Build and sign every helper into the app.
- Remembering every option froze old Settings values into new batches. Remember only what the person changed.
- Test builds quietly took an old FFmpeg by default. Print which tool was used and fail if it lacks a needed part.
