_Plan note, 9 Dec 2026. Terminal line: still to be built; see .github/HANDOFF.md (the LATEST section) for its state. If shipped, replace this line with the commit that shipped it._

Design note for Bundle B4 (#1516 + #1524, #1517, #1515, #1514). I read the code and core only (`origin/alpha` 94b950c8; core `eb0c45da` read through `gh api`). Nothing was edited, committed or pushed, and nothing was built or run.

**1. #1516 + #1524: redo a failed save on a later run**

What exists today, in `src-tauri/src/utils/tag_save.rs`:
- `Store` keeps two files in `<app data>/saving/`. `records.json` holds the records of hard-link saves (`FileJournal`). `retries.json` is a `Vec<StoredRetry { pending: mm::PendingRetry, run }>`.
- Core's `PendingRetry` holds only the path, `runs_left`, the failure class and the last error. It does not hold the change, so nothing can be redone. That is D-100 point 3.
- `save()` hands `store.previous(path)` (a note from an earlier run only) to the library. `Store::after` clears the note on Ok or Final, and stores it on `RetryLater` (the classes Temporary, NoSpace and NamesNotFound).
- How many later runs: `save_retries_later_runs` (default 3, capped at 10).

What to store, with backward-compatible serde:
- Add to `StoredRetry`, each with `#[serde(default)]`:
  - `facts: Option<mm::FileFacts>` (already Serialize; taken AFTER the failure, under the caller's file lock);
  - `change_file: Option<String>`, the name of `<app data>/saving/changes/<uuid>.json`;
  - `link_folders: Vec<PathBuf>`, the folder list when the record was made;
  - `created: u64`, Unix seconds.
- An old record with none of these behaves exactly as today.
- The change file holds `StoredChange { mp4: Vec<Mp4Change>, common: Vec<(String, String)> }`:
  - `common` is the `CommonTag` name and the value;
  - `Mp4Change { set: Vec<(StoredIdent, Vec<StoredData>)>, remove: Vec<StoredIdent> }`;
  - `StoredIdent` is a four-character code or freeform (mean, name). `StoredData` is one entry per `mp4ameta::Data` kind, with bytes as base64.
- Keep change bodies out of `retries.json` so the list stays small (cover pictures can be megabytes). Write them with `write_json`, which keeps them private to this account.

How to capture the change, at no cost when the save works:
- Core's `edit_once` runs `edit` on the raw tag as found and moves old tag names afterwards, in `commit`. Our `edit` closures are FnMut and "start from scratch" by contract. So on `RetryLater` only:
  - `mp4ameta::Tag::read_from_path(path)` (the file is unchanged after such a failure);
  - clone it, run `edit` on the clone;
  - store `diff_tags(before, after)`.
- For `write_common`, store the tag list itself.
- Restructure `save()` so the caller sees the raw `Result<_, mm::SaveFailure>` before it becomes `NotSaved`. Then `edit_mp4_with` / `write_common_with` can capture, and `Store::note_with_change(path, pending, change, facts, folders)` writes everything.
- Several failures on one file: add the new change to the existing body in order, and only when the facts are equal. If they differ, replace the old body and write one debug line.
- **`note()` must carry existing change bodies across.** Today it builds a fresh `StoredRetry` every time.

How a redo runs. The rule "ChangedSinceChecked is final" applies throughout:
- Write the redo against a file only if `file_facts(path) == stored facts` and `changed.is_some()`.
- If the facts differ, or no change time is available: never write. Drop the record and its body, and count it for the summary line. Never take new facts in answer to a mismatch.
- If the file is missing:
  - parent folder also missing (a drive that is not connected): keep the record, no run used;
  - parent folder there: the file was moved or deleted; drop it with a debug line.
- A cloud-only file: keep the record, no run used.
- Records older than 90 days: drop them, with one line.
- To redo: one `mm::edit_tags_with(path, settings, previous, |tag| for c in mp4 { apply_change(tag, c) })`, then, if there is a common list, `mm::write_tags_with`.
  - Under the lock the caller already holds, the facts are re-taken after our own first save.
  - Ok on everything: clear the note and delete the body.
  - `RetryLater`: store the part that is left, with new facts.
  - `Final`: drop that part; `record_problem` / one line.
  - `Cancelled`: leave everything.
  - Pass `previous` exactly as today, so runs count once per run.

When a redo runs:
- **(a) At start.** Add `pub async fn run_pending_saves(app, queue, trigger)`, called from `run_pending_repairs` (`download_queue/repair_app.rs`) inside the same maintenance slot (`reserve_maintenance`):
  - extend the `nothing_to_do` test to "no repairs and no saves to redo";
  - run the redos AFTER the repairs: a repaired file has new facts, so its redo is dropped, never the repair;
  - for each record, one at a time, inside `spawn_blocking`: wait for the `tag_save` gate to open, `file_locks::global().lock_blocking(path)`, redo, drop the guard. Never hold two locks.
  - It reads local files only, so it works offline. Shutdown sets the `cancel` flag.
- **(b) Before any in-app save of the same path,** at the top of `save()`, under the per-file lock the caller already holds (it is not re-entrant: never take it again). Redo the stored change first, then do the new save. Skip NamesNotFound records whose `link_folders` equals the current list, because that redo would only fail again.
- **(c) When `save_link_folders` changes,** after a successful screen save in `commands/settings.rs`: spawn `run_pending_saves(.., FoldersChanged)` with no 10-second wait, only for NamesNotFound records. This makes the #1524 advice true: "MeedyaDL saves it by itself once it can."
- **(d) Follow renames.** Add `tag_save::moved(old, new, facts_before)` at the three `safe_rename` sites in `metadata_tag_service.rs` (lines 1873, 2006, 2127; `facts_before` taken just before the rename, under the lock). If the record's facts equal `facts_before`, set the path to `new` and the facts to `file_facts(new)`.
  - Add `moved_folder(old_dir, new_dir)` at the album-folder renames: rewrite the path prefix only, keep the facts (renaming a parent folder does not change a file's change time).
  - Without this, a Step 1 failure is lost when the file is renamed later in the same download.

What the person sees: at most one plain activity-log line per outcome from the start pass and from (c), never blaming anyone. Suggested wording:
- "MeedyaDL finished saving changes to N file(s) that could not be saved earlier."
- "Changes to N file(s) were not saved because the file changed since; they were left as they are."
- "N file(s) still could not be saved; MeedyaDL will try again next time it starts."
- "N file(s) could not be saved after several tries and were left as they are."

The tray notification is unchanged. B1 owns the log wording ("Possible corrupt or empty file: no sound found in "{filename}". MeedyaDL checks it and repairs it by itself where it can.") and the troubleshooting line. B4 makes those true: the help should say it is tried again at the next start, and straight away after a folder is added.

Records and docs:
- A new decision record, D-110 "failed saves are redone from a stored change", which supersedes D-100 only in point 3. It is not a new question: D-063 and the 30 November answer in #1516 already say "then on later runs".
- Update the `.claude/CLAUDE.md` saving bullet, its `.OpenAI` mirror and `help/troubleshooting.md`.

Pure tests to write:
1. `diff_tags` then `apply_change` on the "before" tag gives the "after" tag: set, remove, freeform, picture, several values in one tag.
2. `StoredData` survives a JSON round trip.
3. An old `retries.json` with no new fields still loads.
4. `note()` keeps change bodies; two failures in one run are added in order.
5. The facts rule: equal, different, and no change time.
6. A missing file versus a missing drive.
7. `moved()` updates the path only when the facts match.
8. 90-day expiry; leftover change files with no record are removed at start.
9. Using a `minimal_m4a` file: a NamesNotFound save is redone after the link folder is added (`edit_mp4_with` with a test `Store`).
10. A file touched after the failure is left byte-for-byte identical.

What the Opus reviewer must check:
- No path writes without a facts match.
- The lock is never taken twice, and never held across two files.
- `note()` and `after()` cannot drop a change body by accident.
- Runs are counted once per run.
- Redos come after repairs.
- (b) on an async thread never calls `lock_blocking`.
- A FLAC file with no room for tags (#1513) stays Final with no redo.
- Change files stay private.
- Every `edit_mp4` / `write_common` caller already holds `file_locks::global()` (source checks T1 to T8 in `tests.rs`).
- Not measured: whether sync tools such as Dropbox or iCloud change the attribute time. If they do, redos are dropped as "changed", which is the safe direction.

**2. #1517: the eight smaller findings**

Group A, reporting:
- **(1) Fix.** Add `at: Instant` to `SaveProblem`. Add `take_problems_under(roots)`; `processing.rs:5655` passes this download's album and run folders. Problems that nobody claims within 2 hours go out as `emit_app_log` lines at the next take.
- **(2) Fix.** Add a thread-local `IN_LIBRARY_SAVE`, set by `tag_save` around every `mm::` call. `install_panic_filter` swallows a panic only when it is set; otherwise it passes the panic to the earlier hook.
- **(7d) Fix.** `tell_the_person` sends its notice from `run_pending_saves`, after the 10-second wait, instead of from `start`.

Group B, speed and threads:
- **(3) Fix.** Run `remove_leftover_save_files` at most once every 7 days, keeping the time it last ran in `saving/last-cleanup`. That matches `LEFTOVER_AGE`.
- **(4) Fix.** The video cover-embed save (grep `SaveWhat::Cover`) goes through `file_locks::run_blocking_locked`.

Group C, settings and screen:
- **(7a) Fix.** Add `save_link_folders` to `preserve_local_only_settings`, like the other machine-specific paths.
- **(8) Fix.** In `AdvancedTab.tsx`, show a stored value outside the choices as an extra option, labelled with the value that is really used (backend `min(10)` / `min(5)`).

Group D, saving:
- **(7b) Fix.** `tag_tier_additions` in `companions.rs` stops when `is_no_space()`.
- **(7c) Fix.** Do not ask to save loudness to MKV, WebM or OGV (known limit, #329). Write one verbose line instead, so no warning appears.
- **(7e) Fix.** `write_json` loses the system error's kind through `io::Error::other(String)`. Core's journal write (`hard_links.rs`, around line 386) classifies by that kind, so a full disk counts as permanent. Write the private temporary file, flush, rename and sync with `?`, so a full disk comes back as `StorageFull` and is classed NoSpace.

Group E, docs:
- **(7f) Fix** in the B4 documentation sweep.

Leave:
- **(5)** Fragmented MP4 is refused by core. Ordinary downloads are not fragmented. Add it to the D-108 real-machine checks for GAMDL 4.x.
- **(6)** Busy retries with no pause are core behaviour. Open a core issue; the later-run redos now cover this case.

**3. #1515: library check**

Packages, in `read.rs` `never_holds_albums`:
- Skip only on macOS (`cfg(target_os = "macos")`), and only when the folder really is a package:
  - `.app` with `Contents/Info.plist` as a file;
  - `.photoslibrary` with a `database` folder;
  - `.musiclibrary` with a `Library.musicdb` file.
- That means a stat or two, only for folders with those suffixes. On Windows and Linux, never skip by suffix.
- `never_holds_albums` needs the path, not just the name.
- Tests: an artist folder `X.app` holding albums is entered; a real-looking package is skipped; on other systems neither is skipped.

Older folder templates. Smallest safe fix, no folder memory:
- In `library_check::picture_of` (`mod.rs`, around line 234), after `judge`: if any `SongPicture` is not `is_present()`, run one more `candidate_album_dirs` with `AlbumSearch::any(MAX_LEVELS)`.
- Same `stop` flag, same 30-second limit, same single-walk slot.
- Read only folders not already read, merge them, then judge again.
- The fast path stays the same when everything is found.
- A folder from the wrong artist with the same album name proves nothing: only tags prove a song.
- Limit to state in the record: an older template that NAMED the album folder differently (for example "{album} ({year})") is still missed.
- Record: D-111, applied from the maintainer's "prefer not skipping".
- Reviewer: in "use" mode, writing into a folder found this way must still meet every existing rule; check the 30-second limit on a large library.

**4. #1514: write the useful missing tags**

Comparison:
- Every API entry in core's `tags.toml` (album, track, itunes) is written by the automatic registry pass. The five `auto_write = false` entries (last modified date, album and song IDs and their former IDs) are written by MeedyaDL under #1446 and #1447.
- So the missing ones can only be in `[local.*]`. Of those, MeedyaDL does not write:
  - `replaygain_reference_loudness`;
  - `musicbrainz_recording_id` / `musicbrainz_release_id`;
  - `catalog_number`, `original_date`;
  - the play-history, genre-hierarchy, AI-content, stem, playback-point, Quick Tag and Mixed In Key entries;
  - `Vendor` (GAMDL's);
  - `iTunesFormer*Ids` (core adds those itself).

Write two now, both from data already in hand, with no new network calls:
- **ReplayGain reference loudness.** `(CommonTag::ReplayGainReferenceLoudness, "-18.00 LUFS")`, built from `DEFAULT_REFERENCE_LEVEL`, added to the same save in `replaygain_service::write_replaygain_tags`.
- **MusicBrainz Track Id.** `CommonTag::MusicBrainzRecordingId` from the AcoustID result, written in the same save as `Acoustid Id` in `acoustid_service.rs`, only when `recording_ids.len() == 1` (the score is already at least 0.5). Settled from "when unsure, change nothing": a wrong ID is worse than none.

Not now:
- The release ID, catalogue number and original date have no source in the data MeedyaDL fetches.
- The Step 6b ISRC lookup is a possible later source for the recording ID: raise a follow-up issue.
- The rest are user or other-program data.

Tests: the loudness list includes the reference; one AcoustID recording gives an ID; two give none.

**Decisions**

Nothing here needs a question to the maintainer. Each point is settled from recorded principles:
- D-063: redo on later runs.
- When unsure, change nothing: the facts rule, the single recording ID.
- The app does the work, no manual steps: the redo after a folder change.
- Prefer not skipping: #1515.
- The 90-day expiry is a safe default.

New records for the builder: D-110 (redo; supersedes D-100 point 3 only) and D-111 (package rule and second search for #1515). Add both to the decisions README index and to the issues.
