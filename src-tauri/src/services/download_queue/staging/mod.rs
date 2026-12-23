// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Putting a download together in a hidden folder, then moving it in (#1448).
// =========================================================================
//
// Steps S4a to S4c of `docs/plans/2026-12-21-1448-holding-folder-plan.md`:
//
//   - `journal` — the record of one run and the lock that stops two copies of
//     the app acting on it;
//   - `plan` — the PURE planner: from the staged files and the facts read
//     once from the library it says what happens to each file. It reads no
//     disk and moves nothing.
//   - `facts` — reads what the planner is given: the files of a run folder
//     and what the library holds where they are going. Read only.
//
//   - `choice` — whether a download may take this route at all, and where
//     its working folder would be. Pure; it says no while
//     `STAGING_ROUTE_READY` is false.
//
//   - `writers` — whether anything is still writing a download's files.
//
// Also here: `publish` (carries a plan out), `after_publish` (S4e: brings the
// records that name the files up to date) and `failed_keep` (S4f: the list of
// songs that failed their check, which `publish` hands them to).
//
//   - `live` — takes a download from the queue through all of the above: makes
//     its working folder, and at the end moves it in, leaves it for later or
//     throws it away. The download code calls only this and `writers`.
//
//   - `album_loudness` — after songs were moved into an album that was already
//     there, measures the whole album again (D-146); tags only.
//
// `live::begin` returns at once while `STAGING_ROUTE_READY` is false (D-155),
// so no download takes this route yet.
//
//   - `recover` — at start-up, finishes what an earlier session left. It runs
//     whenever there are records, also with the route off, and does nothing at
//     all when there are none.
//
// The parts that move files
// (`publish`, `failed_keep`) are built on the shared library's publishing code
// (MeedyaSuite-core #125), and never overwrite. Where the folders live and their marker files are in
// `utils::working_folders`.

#![allow(dead_code)]

pub(crate) mod after_publish;
pub(crate) mod album_loudness;
pub(crate) mod choice;
pub(crate) mod facts;
pub(crate) mod failed_keep;
pub(crate) mod journal;
pub(crate) mod live;
pub(crate) mod plan;
pub(crate) mod publish;
pub(crate) mod recover;
pub(crate) mod writers;
