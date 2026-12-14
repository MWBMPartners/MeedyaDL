# B7 design: one stuck / late-finish / retry rule for every service (#1451, D-109 point 11)

Read from `origin/work/consolidated-2026-12-09`. Settled (D-109): one rule; stuck runs left running; Spotify marked complete; 20 min / 1 hour fixed; one decision place. Build: Sonnet, medium. Review: Opus.

## What differs today
- Stall check (`queue_watchdog.rs::poll_once`/`escalate_to_error` -> `mod.rs::fail_stalled_attempt`): already service-neutral; only its wording ("⚠ Watchdog:", "⛔ Watchdog:", `STALLED_MESSAGE` "Queue watchdog detected ...") is jargon.
- Late finish, Apple Music: `helpers.rs::finish_ended_outside` -> `mod.rs::on_late_finish` -> `retry_after_late_finish`.
  "Finished" is a bare `bool` worked out differently at 8 call sites in `processing.rs` (lines ~1312, 1426, 1557, 1592,
  1813, 2020, 5712, 5853, 6284): `false`, `stalled_run_saved_files`, `true`, `tidying_up_finished(..)`.
  Result: `LateFinish::{Nothing, QueuedAgain, NotQueuedAgain}`; lines `LATE_FINISH_LINE` / `LATE_FINISH_NOT_AGAIN_LINE`.
- Late finish, Spotify: its own branch in `processing.rs::run_spotify_dispatch_arm` (~6989-7039) ->
  `mod.rs::finish_stalled_spotify_run` (`SpotifyLateFinish`), its own "finished" test `spotify_late_run_finished`, its
  own counting (withdraw + count now), History row (`finished_history_entry`), line `SPOTIFY_LATE_FINISH_LINE`.
- Fault found while reading: at ~5712 an Apple Music item stalled DURING tidying-up whose tidying-up then reached its
  normal end is still downloaded again, and the line says "they were not tidied up", which is untrue there.
- YouTube / BBC: no dispatch arm yet (links refused at submission); only the seam to use.

## The one rule (new module `services/download_queue/stuck_runs.rs`, the one decision place)
A run the stall check marked failed that later ends: if it did not really finish, nothing happens (it stays failed). If it
really finished and NOTHING is left to do, the item is marked complete. If finishing work is left, it is queued again once;
if it was already that automatic retry, it stays failed and the person is told to use Retry. Services differ only in
the facts they report, never in the rule. Also holds `STALL_WARN_SECS`, `STALL_HARD_SECS`, `STALLED_RUN_WAIT` (moved,
unchanged values) and every on-screen line below.

Pure signatures:
```rust
pub(crate) struct RunEnd { pub clean_exit: bool, pub saved_files: bool, pub cut_short: bool,
                           pub work_left: bool, pub warnings: Vec<String> }
pub(crate) const fn really_finished(e: &RunEnd) -> bool  // clean_exit && saved_files && !cut_short
pub(crate) struct LateFacts { pub stopped_as_stuck: bool, pub really_finished: bool, pub work_left: bool,
                              pub still_this_runs_failure: bool, pub already_auto_retried: bool, pub summarised: bool }
pub(crate) enum LateAction { Nothing, MarkComplete { summarised: bool, with_warnings: bool },
                             QueueAgain { summarised: bool }, LeaveFailed }
pub(crate) fn decide_late_finish(f: &LateFacts) -> LateAction
```
`still_this_runs_failure` = item.attempt == n && stalled_attempt == Some(n) && state == Error (today's guard in both).
`DownloadQueue::on_late_finish(&mut self, attempt, ended, &RunEnd, settings) -> LateAction` (replaces today's
`on_late_finish`, `retry_after_late_finish`'s caller path and `finish_stalled_spotify_run`): in ONE lock step takes the run
off `live_stalled_runs`, builds `LateFacts`, calls `decide_late_finish`, applies it (MarkComplete = today's Spotify body
plus `warnings` added; QueueAgain = today's `retry_after_late_finish` body, flags unchanged).
`helpers.rs::finish_ended_outside(app, queue, attempt, ended, run: RunEnd, on_marked_complete: impl FnOnce() + Send)`
does every effect by action, the same for all services: MarkComplete -> (unless summarised) withdraw the counted
failure and count Complete/Warnings, write the "success" History row (`finished_history_entry`, moved to
`stuck_runs.rs`), line `LATE_DONE_LINE`, run `on_marked_complete`, `notify_item_complete`; QueueAgain -> `LATE_AGAIN_LINE`
+ "download-queued"; LeaveFailed -> `LATE_NOT_AGAIN_LINE`. Then save the queue and `process_queue`, always last.

## What each service supplies
1. A `RunEnd` at every "ended from outside" point. Apple Music: `work_left = true` until its tidying-up has reached its
   normal end (all call sites before ~5712), `false` at ~5712 when `!tidy_up_cut_short`; `saved_files` from
   `stalled_run_saved_files`; `cut_short` from the tidying-up; `warnings` = save problems + check lines. Spotify:
   `work_left = false` always, `saved_files = new_files > 0`, `cut_short = false`.
2. An `on_marked_complete` closure for its own extras (Spotify: not-checked line, daily cap, manifest; Apple: none). Sync,
   run before the queue moves on, so the daily cap is counted before the next Spotify item's gate reads it.
3. Its run goes through `engine_runner::run_engine_with_queue` (cancel poll + progress for the stall check) and calls
   `stop_if_ended_outside` before each state change. YouTube/BBC arms must follow 1-3; nothing else to add.

## Wording (applied from the plain-English rule; one set for every service, no service name, no emoji, no "watchdog")
- Warn (10 min): "No progress for {m} minutes. If nothing changes, this download will be marked as failed after 20 minutes."
- Hard / item error / History (`STALLED_MESSAGE`): "This download made no progress for 20 minutes, so it was marked as
  failed to let the queue carry on. It may still finish by itself. Files already saved are kept. You can retry it."
- `LATE_DONE_LINE`: "This download had been marked as stuck, but it finished after all. Its files are on disk and it is now
  marked as complete." `LATE_AGAIN_LINE` / `LATE_NOT_AGAIN_LINE`: today's two lines, unchanged.
- `notification_service.rs` "stalled" line kept ("It stopped making progress. You can retry it from History.").

## Files
New `download_queue/stuck_runs.rs`; `mod.rs` (delete `SpotifyLateFinish`, `spotify_late_run_finished`, `finish_stalled_spotify_run`, `LateFinish`); `helpers.rs` (`finish_ended_outside`; drop `tidying_up_finished`; lines move out); `processing.rs` (9 call sites; Spotify late branch -> `finish_ended_outside` + closure; delete `SPOTIFY_LATE_FINISH_LINE`); `queue_watchdog.rs` (constants, lines from `stuck_runs.rs`); `tests.rs`. Docs: CLAUDE.md "Serial queue processing", `project_queue_attempts.md` (+ `.OpenAI` mirror), `help/troubleshooting.md` if it quotes old text, new decision record, handoff, #1451.

## Tests to write FIRST (red/green order)
1. Pin today, same expectations, ported to the new API (pass before and after): `late_finish_after_stall_queues_a_retry_once`, `stalled_run_that_timed_out_is_not_queued_again`, `second_stall_of_the_automatic_retry_is_not_retried_again`, `automatic_retry_takes_back_the_stall_failure_once`, `late_retry_after_the_queue_finished_keeps_the_next_runs_counts`, `stalled_spotify_run_completes_only_when_it_really_finished`, and the idle / one-hour / abort / cancel / delete tests in `tests.rs`.
2. Table test of `decide_late_finish` over all 64 fact combinations (each named outcome listed).
3. The one changed case: Apple Music stalled during tidying-up, tidying-up then reached its end -> MarkComplete, success
   History row, counted once, warnings kept, NOT queued again.
4. Same facts from an Apple and a Spotify run give the same `LateAction` (one rule, by construction).
5. Source checks: `EndedOutside::StoppedAsStuck` is matched only in `stuck_runs.rs` / `mod.rs`; the removed names never
   return; the shared lines contain no service name, emoji or "atchdog"; process_queue is the last call in
   `finish_ended_outside` (accept Windows line endings, use `end_of_function`).

## What the Opus reviewer must check
- Slots: nothing releases a slot it does not own; the Spotify late branch disarms its guard exactly once; MarkComplete frees nothing (the stall already did).
- Double finishing: MarkComplete only when `still_this_runs_failure`; Retry/Cancel/Delete between stall and late end gives Nothing; one History row per outcome; counts net to one per item, also when the auto-retry stalls again.
- Loops: QueueAgain only with `!already_auto_retried`; MarkComplete and LeaveFailed never queue.
- Idle and stop: the run leaves `live_stalled_runs` in the same lock as the decision; Cancel/Abort/shutdown still retire a stuck run (`retire_running_attempt`) and a late end after them gives Nothing; the Spotify daily cap is counted before `process_queue`.
- Out of scope, unchanged: GAMDL's own silence limit (`gamdl_idle_timeout_minutes` kills GAMDL; votify has none) is an engine failure path, not the stall rule; raise a follow-up issue.

## Maintainer decisions
None open. One point applied from the recorded reason (record as new D-1xx, superseding nothing; it refines the 17 Nov
rule quoted in D-109 point 11): the Apple Music retry exists "so its tidying-up still happens"; when the tidying-up has
already finished, the download is marked complete instead of being downloaded again (no needless re-download, no risk of
a second copy, no untrue line). Recommendation: keep it; the maintainer can overrule by saying so.
