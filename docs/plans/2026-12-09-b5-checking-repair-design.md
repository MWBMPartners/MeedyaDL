_Plan note, 9 Dec 2026. Terminal line: still to be built; see .github/HANDOFF.md (the LATEST section) for its state. If shipped, replace this line with the commit that shipped it._

# B5: checking and repair follow-ups (#1518, #1519, #1520): triage and build design

Read from `origin/alpha` at `94b950c8` (core pin `eb0c45da`). Nothing here touches `utils/tag_save.rs` or
`library_check/read.rs`, which bundle B4 is changing. Rules in force: D-101, D-103 to D-106 (no manual steps for the person;
"changed", ChangedSinceChecked, is final; when unsure change nothing; a review is clean when nothing serious remains).

## Sorting
- **BUILD NOW:** #1520-2 (quitting or crashing during the check), #1520-9 (things dropped without a word), the #1520 09:43
  comment ("not fully checked" dropped with no line), the #1518 comment (changed file dropped from the pending list with no
  line), #1520-8 (a download stays Failed after a later repair), #1520-6 (playlist songs cannot be repaired), #1519-7
  (subtitle message tells the person to delete the video), #1519-8 (package update message says "Please run: sudo …").
- **BUILD IF CHEAP:** the four points of the #1520 06:42 comment (count only real answers; a comparison-tool failure means
  "try later"; an interrupted planning step; the AAC search drops a kind) and #1520-10 (untrue "not saved in this download").
- **NEEDS REAL MACHINE:** #1520-12 (OneDrive, iCloud Drive on Windows); identical packets (D-104); real music video repair.
- **OVERLAP:** #1519-2, 3, 4 = B4's failed-save redo (#1516, #1524); wrapper part of #1519-9 = B3.
- **NO LONGER APPLIES** (close with one line): #1518 body 1, 2, 6, 8, 9 (repair is automatic and its record survives a
  restart; Retry/"Check Again" gone; "took too long or could not be read" no longer used). Everything else: LEAVE LISTED.

## Commit 1: never lose track of a file still to be checked (#1520-2)
- **Problem:** if the person quits, MeedyaDL crashes, or the item is cancelled during the check, the files not yet checked are
  recorded nowhere. The restored download skips them as already there, so a damaged one stays damaged and nobody is told.
- **Where:** `download_queue/checking.rs` (`check_for_attempt`, `check_download`, `check_and_repair`) and `repair.rs`
  (`note_checks` made `pub(crate)`, `handle_check`).
- **New behaviour:** (1) Right after `check_for_attempt` reads each file's facts, and before any check starts, every listed
  file goes into `pending.checks` through `note_checks` (a hook argument passes the facts up; the entry carries the download
  id, links, overrides, root and `runs_left = save_retries_later_runs.min(10)`). (2) At the end of `handle_check`, in one
  `update` and before the existing `note_checks(waiting)`, remove from `pending.checks` every reported path whose outcome is
  not `Outcome::Cancelled`; the existing code then adds back could-not-run and cloud-only files, and a file that became a
  repair target is already moved to `repairs` by `note_repair`. (3) A file left `Cancelled` (quit, cancel, retry, removed)
  stays, so the existing start-up run (`run_pending` → `look_at`) checks it and repairs it if it fails. The same after a crash.
- **Stored data:** none new (`PendingCheck` is unchanged).
- **Tests (pure, the `World` harness in `repair_tests.rs`):** `handle` with Passed, Failed, Cancelled and could-not-run
  reports leaves exactly the cancelled and the could-not-run file in `pending().checks`. A file noted and then "crashed"
  (`handle` never called) is checked and repaired by `run_pending`.
- **Reviewer checks:** no media file is written. The stored facts are those taken just before the check, so a later change
  is "changed" (final, never re-read). An unreadable record is never overwritten (`update` already refuses). A cancelled
  item's files are only checked or repaired later; nothing is downloaded at the cancel. Quitting while the files are being
  listed still loses them; that gap stays listed.

## Commit 2: say what happened, every time (#1520-9, #1520 09:43 comment, #1518 changed-file comment, #1520-8)
- **a. Files dropped without a word (`repair.rs::run_pending`).** Split `Looked::Forget` into `Changed`, `Gone` and
  `Unsupported`, and work out the "last try" inside the existing `update` closure. One activity-log line each, file untouched:
  tries used up (`runs_left == 0`) or `recheck` returns `None`: `"\"{name}\" could not be checked after several tries, so
  MeedyaDL stopped trying. It was kept as it is."`; facts differ: `"\"{name}\" was changed after MeedyaDL saved it, so
  MeedyaDL did not check it."`; file gone: `"\"{name}\" is no longer there, so it was not checked."`
- **b. Repairs waiting while repair is off (`run_pending(repair = false)`).** Each pending repair gets `off_message`, its
  record is removed (`note_repair(.., None)`) and its private folder removed (`remove_private`); the damaged file is
  untouched. Exception: a target whose `pending` is `Some` (a swap the library is part-way through retrying) is kept.
- **c. A download stays Failed after a later repair (#1520-8).**
  - New stored field `Pending.failed_items: Vec<FailedItem { download: String, url: String }>`, `#[serde(default)]`.
  - `Handled` gains `all_failures_pending: bool`: true when every report still `Failed` has a repair left pending (ended
    `Later` or `Stopped`) and no failed file got a final line (not ours, off, unidentified, changed, could not replace,
    gave up). `check_and_repair` adds `FailedItem { attempt.id, first url }` when `outcome.failure` is `Some` and it is true.
  - `run_pending`: a final non-`Done` ending for a file of download D removes D from `failed_items`. After `repair_all`, each
    D still listed with no repairs or checks left is returned in a new `PendingRun { lines, repaired: Vec<FailedItem> }` and
    removed from the list.
  - `repair_app::run_pending_repairs` then calls a new `DownloadQueue::mark_repaired_later(id) -> bool` (only when
    `failed_by_check(item)`: state Complete, error cleared, note "Its damaged files were repaired when MeedyaDL next
    started."; saved and shown as `finish_item` does) and a new `history_service::mark_repaired(app, url)` (only an entry for
    that link with `status == "failed"` and an error starting `ALL_FAILED_PREFIX`; set to `"success"`, error removed).
- **Tests:** one download whose only target ends Done is returned; Done plus GaveUp is not; a file without `failed_items`
  loads; `mark_repaired_later` refuses an item failed for another reason or retried/running; the history helper changes only
  a matching failed-by-check entry; the three new lines appear.
- **Reviewer checks:** the terminal-state guards (#661) are not weakened (the new method is the only way back to Complete, and
  only from failed-by-check); no running attempt changes (#1432); repair-off dropping never removes a folder a kept target owns.

## Commit 3: repair what can be repaired (#1520-6, #1520 06:42 comment)
- **a. Playlist songs (`repair.rs::item_link`).** No `AppleMusicAlbumId` tag and the link is not an album: ask for the song on
  its own, `https://music.apple.com/{storefront}/song/_/{song_id}`, in the store of the download's own link. Album links and
  videos are unchanged. *Test:* a playlist-link file with a song number and no album id gets the song link; an album-link one
  keeps `album/_/{id}?i=`. *Reviewer:* GAMDL 3.9.1 and 4.x both accept `/song/_/<id>` (read their link patterns); the new copy
  is still confirmed by song number, Clean or Explicit mark, and format before any swap.
- **b. Count only real answers.** In `new_copy`, `search.downloads += 1` happens only for `Ok` and `NotOffered`. A failed
  download still uses `tries` and `runs_left`, so the total stays limited. *Test:* a fetch failing three times, then
  answering, still gets four kinds tried.
- **c. Comparison-tool failure means "try later".** New `Copy::CompareFailed(String)` where the damaged file's or the new
  copy's packets are `None` ("too little sound" stays `Unconfirmed`, final). In `repair()`: `Later { used_a_try: true }`
  while `runs_left > 0`, else `Unconfirmed`. *Test:* `packets` returning `None` gives Later, then Unconfirmed once runs are
  used. *Reviewer:* cancel still wins (`stopped()` first); with FFmpeg missing it waits for the automatic install.
- **d. AAC search drops a kind (`aac_search`).** When the file's profile is read and the recorded kind is not in it, leave the
  recorded kind out and try the four kinds of the file's profile; otherwise the recorded kind goes first, as now. *Test
  (pure):* recorded `AacHe` on a low-complexity file gives all four low-complexity kinds.
- **e. Interrupted planning.** `NotRepairable::Stopped` comes only from a crash inside planning (a damaged file can crash the
  tag reader): show the `Unidentified::Tags` line, not "could not replace it". In `handle_check` and `run_pending`, look at
  `self.stopped()` before planning; when stopped, keep the file as a pending check (in `waiting`; not dropped in
  `run_pending`). *Test:* a stopped environment leaves the failed file in `pending.checks`.

## Commit 4: no instructions to the person in messages (#1519-7, #1519-8, #1520-10)
- **a. Subtitle not saved (`music_video_subtitle_service.rs::publish_extracted_subtitle`, caller in `companions.rs`).** Remove
  "delete the music video … download it again".
  - When the copy failed and no file was left at the name: say `"Subtitle \"{name}\" was not saved because the drive could
    not be written to. MeedyaDL will try again by itself next time it starts."`; `SubtitleExtraction` gains
    `retry_later: bool`; the caller records the video in a new `Pending.subtitles: Vec<PendingSubtitle { video: PathBuf,
    runs_left: u32 }>` (`#[serde(default)]`, a new `repair::note_subtitle`).
  - When a file was left at the name that MeedyaDL cannot confirm as its own: not recorded (a retry would only find the name
    taken); the message says so, with no instruction.
  - At start, inside the maintenance slot, `run_pending_repairs` runs `extract_subtitles_to_sidecars` for each recorded video
    that still exists: nothing failed, drop the record; something failed, `runs_left - 1`; at zero, `"MeedyaDL could not save
    the subtitle of \"{video}\" after several tries. The video itself is fine."`
  - *Tests:* a missing `subtitles` field loads; the record is used up and dropped; no message wording contains "delete".
    *Reviewer:* extraction only ever adds files, using the same no-replace publishing as now.
- **b. Package update (`dependency_manager.rs`, the `emit_app_log` after `pm.upgrade` fails; messages in
  `package_manager.rs`).** The activity-log line becomes `"MeedyaDL could not update {tool} with {manager}, so it kept the
  copy that works. It will offer the update again."`; the full error with the command goes only to `log::warn!` and
  `emit_verbose_app_log`. The Updates page's "Runs: …" stays (it says what MeedyaDL runs; not a step for the person).
  *Test:* the plain line contains no "run" or "sudo".
- **c. `repair.rs::not_ours_message`:** `"…MeedyaDL cannot show it saved this file in this download, so it kept it as it is."`
  *Reviewer, whole commit:* help pages match the new wording; none tells the person to delete a video.

**Every commit:** fresh Opus review; `cargo fmt`; the tests above plus `download_queue::tests`; lines pass `check_polish.py`.

## LEAVE LISTED
| Issue | Item | Reason | One line for the issue |
|---|---|---|---|
| #1518 | 3, and comment "failed for another reason / stuck" | Many exit paths; commit 1 covers files stopped during the check | Still open: files of a download that failed or stopped before its check are not checked; needs a record of saved files as they are reported |
| #1518 | 4 | Rare (no folder anywhere) | Left to #1512 |
| #1518 | 5 | Apple Music's listed length is not exact: false "damaged", pointless repairs | Needs a measured tolerance first |
| #1518 | 7 + comments "unreadable subfolder", "walked twice", "check-records.json only grows", "queue and manifest disagree" | Minor: speed, size or display; D-101(2) by design | Kept listed |
| #1518/#1520 | "tags / details cannot be read" | D-103(6) decided it; a change needs a new decision | Kept listed |
| #1518 + #1519 | "shared standard still has manual steps"; 5 (lock files) | Live in MeedyaSuite-core | Needs a core change |
| #1519 | 6; 9 (non-wrapper) | 6 deletes files (#1437's design); 9's step needs the person's own account | Kept listed (9 wrapper part: B3) |
| #1520 | 5, 7, 11, 13, "compare sound for other formats" | Low impact, rare (setting change, tiny race, same-number re-release) or enhancement | Kept listed |
| #1520 | 09:43 "picture's end could not be measured"; 06:57 (b) | Needs core #134 and a new pin; (b) already judged acceptable | At the next core pin; (b) nothing to do |

## Real maintainer decisions
None. Each is settled from the principles and recorded as "applied from principles" in one new decision record when built:
cancelled items' files are checked and, if damaged, repaired at the next start (the app does the work; checks only read);
turning repair off drops waiting repairs and says so (the setting means "leave files as they are"); a failed-by-check item
becomes Complete once every damaged file is repaired (say what is true).
