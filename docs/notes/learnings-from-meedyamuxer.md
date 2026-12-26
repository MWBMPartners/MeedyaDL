# Learnings from MeedyaMuxer for MeedyaDL

Written 26 December 2026. MeedyaMuxer (our private proof-of-concept app) is where new MeedyaSuite ideas are tried first, and what it learns is passed on (its decision D-306). "D-" numbers below are MeedyaMuxer decision numbers.

**Not verified.** Everything below passes MeedyaMuxer's automated tests, mostly on made-up files. Nobody has yet tried the new screens by hand, HDR10+ or Dolby Vision on real films, the media-server apps (Plex, Jellyfin, Synology) with its output, or a real disc saved end to end. Treat it as a strong starting point, not proof.

## What to reuse
- **Check a finished download against what was expected**, using the packet-fingerprint idea (D-044, D-093).
- **Safe publishing:** keep old files aside until the new ones work, Trash last, and keep finished work in a "(not published)" folder if publishing fails (D-395, D-399).
- **Option order** (D-518) and plain names for music-video pictures (D-553).

## Watch
Its audience differs. Album folders follow music players' rules, so do not apply the film names to them without a decision. The never-reset build number rule (D-225) came from MeedyaDL.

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
