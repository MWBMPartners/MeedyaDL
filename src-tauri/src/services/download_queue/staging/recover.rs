// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Finishing, at the next start, what an earlier session left (#1448).
// ===================================================================
//
// A download that is put together in a working folder leaves a record of how
// far it got (`journal`). If MeedyaDL stopped part-way, this picks the record
// up at the next start:
//
//   - the plan was fixed, or files were moving: the move is finished;
//   - the files are in the library, but records that name them are not up to
//     date: they are brought up to date;
//   - it was still downloading or being tidied up: left alone while its queue
//     item will download it again. Once that item is gone, what is in the
//     folder is checked, and what passes is moved in. So an old folder is only
//     emptied after the newer download has ended;
//   - it was being thrown away: that is finished;
//   - files stayed behind on purpose: they stay, and the person is told. Only
//     those whose check did not finish are checked again, at three starts;
//   - the person had cancelled it: it is thrown away, wherever it had got to,
//     unless files had already been moved.
//
// Then the kept songs that had failed their check are looked at again
// (`failed_keep::at_start`): after the downloads, which may still be handing
// songs over.
//
// The rules:
//   - with no record and no kept song (every start while no download takes this
//     route) nothing is held up, waited for or written ([`look`]);
//   - it does not ask whether the working-folder setting is on: files left in
//     a hidden folder must not be stranded by switching it off;
//   - another computer's record, or one that cannot be read, is not touched;
//   - no download starts while this runs, and whatever goes wrong here the
//     queue carries on afterwards ([`with_queue_held`]);
//   - a drive that is away, or that does not answer within ten seconds, means
//     "try at the next start". Nothing is concluded from it, and no record is
//     forgotten because of it;
//   - work that stands still for fifteen minutes no longer holds the queue;
//   - no file is overwritten. A folder is removed only when it is empty, or
//     when its download had been cancelled before anything moved.
//
// It must run after `tag_save::start` has finished earlier saves (publishing
// is refused before that) and before `run_pending_repairs`, which reads the
// places this brings up to date.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use meedya_core::metadata::publish as pubs;
use tauri::{AppHandle, Emitter, Manager};

use super::super::repair::repair_depths;
use super::super::repair_app::ensure_ffmpeg;
use super::super::{
    load_settings_for_queue, process_queue, save_queue_to_disk, DownloadQueue, InstallWaiting,
    QueueHandle, ShutdownSignal,
};
use super::album_loudness::{self, Halt, Outcome};
use super::failed_keep::{self, AtStart, Check, KeptSong, KEPT_DIR_NAME};
use super::journal::{
    fingerprint, forget_cancelled, forget_loudness_unwanted, machine_id, records_dir, FileResult,
    Recovery, RunJournal, RunLock, RunState,
};
use super::live::{carry_out, check_at, discard_run, holds_no_file, make_plan, End, Tools};
use super::plan::{PublishPlan, SavedVerdict, StagedFile, Step};
use super::publish::{files_left, plan_left_files_again, remove_empty_tree, set_plan, Publisher};
use super::{after_publish, facts};
use crate::models::download::DownloadState;
use crate::services::download_check::expect_for;
use crate::services::held_files::{self, HoldWhere};
use crate::services::library_check::AlbumSearch;
use crate::utils::activity_log::emit_app_log;
use crate::utils::signs_of_life::counting;
use crate::utils::tag_save;

/// How long a drive may take to answer before it is left for the next start.
const PROBE_LIMIT: Duration = Duration::from_secs(10);

/// Work that takes longer than `say` is spoken of. Once it shows no sign of
/// life for `give_up`, the queue no longer waits for it.
const QUIET: Quiet = Quiet {
    say: Duration::from_secs(60),
    give_up: Duration::from_secs(15 * 60),
    poll: Duration::from_millis(200),
};

#[derive(Clone, Copy)]
struct Quiet {
    say: Duration,
    give_up: Duration,
    poll: Duration,
}

/// At how many later starts a file whose check did not finish is checked again.
const CHECK_TRIES: u32 = 3;

/// How often the queue is asked for its slot.
const SLOT_POLL: Duration = Duration::from_millis(500);

/// Why a file that was not fully checked stays behind. Also how a plan made
/// again after another stop knows that it had been held back.
const NOT_CHECKED: &str = "it could not be fully checked";

const AWAY: &str = "its music folder or working folder is not there just now, so nothing was \
     changed. MeedyaDL will try again the next time it starts.";
const SLOW: &str = "its drive did not answer, so nothing was changed. MeedyaDL will try again \
     the next time it starts.";
const NO_CHECKER: &str = "its files could not be checked yet because FFmpeg is missing, so they \
     were left where they are. MeedyaDL will try again the next time it starts.";
const CHECKED_AGAIN: &str = "MeedyaDL will check them again the next time it starts.";
const NOW_IN: &str = "its files are now in your library.";
const WAS_IN: &str = "its files were already in your library.";
const CANCELLED: &str = "it had been cancelled, so its unfinished files were removed.";
const STILL_WAITING: &str =
    "Still finishing a download of an earlier session. A drive may be slow \
     to answer. New downloads wait until it is done, or until it has stood still for a quarter of \
     an hour.";
const REST_LATER: &str = "Some of its files are not in your library yet. MeedyaDL will move them \
     the next time it starts.";
const NOT_WAITED_FOR: &str = "Finishing a download of an earlier session has stood still for too \
     long, so new downloads no longer wait for it. What is not finished is tried again the next \
     time MeedyaDL starts.";
const CLOSING: &str = "MeedyaDL is closing";
const BROKE_OFF: &str = "Finishing the downloads of an earlier session stopped unexpectedly. \
     Files that were not moved are still in their working folders, and MeedyaDL will try again \
     the next time it starts.";

// ============================================================
// In the app
// ============================================================

/// There is something to finish. While this lives, the queue starts nothing.
pub(crate) struct Unfinished {
    hold: InstallWaiting,
}

/// Looks, without writing anything, whether an earlier session left something.
/// Called before the saved queue is restored, so that no restored download can
/// start first. `None`, the answer at every ordinary start, changes nothing.
pub(crate) fn look(app: &AppHandle, queue: &QueueHandle) -> Option<Unfinished> {
    look_in(&crate::utils::platform::get_app_data_dir(app), queue)
}

fn look_in(data_dir: &Path, queue: &QueueHandle) -> Option<Unfinished> {
    let any = has_records(&records_dir(data_dir)) || data_dir.join(failed_keep::LIST_FILE).exists();
    any.then(|| Unfinished {
        hold: queue.blocking_lock().install_is_waiting(),
    })
}

fn has_records(records: &Path) -> bool {
    std::fs::read_dir(records).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|e| e.path().extension().is_some_and(|x| x == "json"))
    })
}

/// Finishes what [`look`] found, then lets the queue start.
pub(crate) async fn run_at_start(app: AppHandle, queue: QueueHandle, found: Unfinished) {
    let shutdown = app.state::<ShutdownSignal>().inner().clone();
    let work = finish_in_app(app.clone(), queue.clone(), shutdown.clone());
    let whole = with_queue_held(
        &queue,
        &shutdown,
        found,
        tag_save::wait_until_open(),
        SLOT_POLL,
        work,
    )
    .await;
    if shutdown.is_triggered() {
        return;
    }
    if !whole {
        emit_app_log(&app, BROKE_OFF);
    }
    process_queue(app, queue).await;
}

/// Runs `work` in the queue's maintenance slot once `ready` says yes. However
/// `work` ends, a fault included, the slot and the hold on the queue are given
/// back before this returns. `false` when it broke off.
async fn with_queue_held<W>(
    queue: &QueueHandle,
    shutdown: &ShutdownSignal,
    found: Unfinished,
    ready: impl Future<Output = bool>,
    poll: Duration,
    work: W,
) -> bool
where
    W: Future<Output = ()> + Send + 'static,
{
    // Given back when this function is left, whichever way that is.
    let _hold = found.hold;
    if !ready.await {
        return true;
    }
    let slot = loop {
        if shutdown.is_triggered() {
            return true;
        }
        if let Some(slot) = queue.lock().await.reserve_maintenance() {
            break slot;
        }
        tokio::time::sleep(poll).await;
    };
    // A task of its own, so that a fault in it ends here.
    let ended = tokio::spawn(work).await;
    queue.lock().await.release_maintenance(slot);
    if let Err(e) = &ended {
        log::error!("Finishing earlier downloads broke off: {e}");
    }
    ended.is_ok()
}

async fn finish_in_app(app: AppHandle, queue: QueueHandle, shutdown: ShutdownSignal) {
    let settings = load_settings_for_queue(&app);
    let data_dir = crate::utils::platform::get_app_data_dir(&app);
    if needs_checks(&data_dir, &queue).await {
        ensure_ffmpeg(&app, None).await;
    }
    // Its own, and not the app's: it is also set when the work is given up on.
    let stop = Arc::new(AtomicBool::new(false));
    let signs = Arc::new(AtomicUsize::new(0));
    let say_app = app.clone();
    let tools = Tools {
        data_dir,
        store: held_files::store(&app),
        notes: tag_save::notes_store(),
        say: Box::new(move |line| emit_app_log(&say_app, line)),
        still_busy: Box::new(|| {}),
        check: counted(
            check_at(
                &app,
                meedya_core::metadata::check::CheckDepths::STANDARD,
                Some(stop.clone()),
            ),
            &signs,
        ),
        loudness: album_loudness::AlbumGain::of(&app, &settings),
    };
    let depths = repair_depths(settings.download_check_depths);
    let finisher = Finisher {
        tools: Arc::new(tools),
        check_fully: Arc::from(counted(check_at(&app, depths, Some(stop.clone())), &signs)),
        can_check: crate::services::download_check::ffmpeg_checker(&app).is_some(),
        queue: queue.clone(),
        closing: shutdown.flag(),
        stop,
        signs,
        quiet: QUIET,
        search: Arc::new(AlbumSearch::from_templates(&[
            Some(&settings.album_folder_template),
            Some(&settings.compilation_folder_template),
        ])),
        probe: Arc::new(answers),
        probe_limit: PROBE_LIMIT,
        started: tokio::time::Instant::now(),
        said_waiting: Arc::default(),
        // Each time, and not once at the end: work that is no longer waited
        // for may still change the queue.
        queue_changed: Arc::new(move || {
            let (app, queue) = (app.clone(), queue.clone());
            tokio::spawn(async move {
                save_queue_to_disk(&app, &queue).await;
                let _ = app.emit("queue-updated", ());
            });
        }),
    };
    finisher.run().await;
}

type CheckFn = dyn Fn(&Path) -> SavedVerdict + Send + Sync;

/// `check`, counting each file as a sign that the work goes on.
fn counted(check: Box<CheckFn>, signs: &Arc<AtomicUsize>) -> Box<CheckFn> {
    let signs = signs.clone();
    Box::new(move |path| {
        signs.fetch_add(1, Ordering::Relaxed);
        let verdict = check(path);
        signs.fetch_add(1, Ordering::Relaxed);
        verdict
    })
}

/// Whether anything will have to be checked, so that FFmpeg is wanted.
async fn needs_checks(data_dir: &Path, queue: &QueueHandle) -> bool {
    let dir = data_dir.to_path_buf();
    let read = tokio::task::spawn_blocking(move || {
        let songs = kept_list(&dir).unwrap_or_default();
        let kept = songs.iter().any(|s| s.runs_left > 0 && !s.published);
        let machine = machine_id(&dir).unwrap_or_default();
        let (runs, _) = RunJournal::load_all(&records_dir(&dir));
        (kept, machine, runs)
    })
    .await;
    let Ok((kept, machine, runs)) = read else {
        return false;
    };
    if kept {
        return true;
    }
    for run in runs.iter().filter(|r| !is_of_kept_song(r)) {
        match what_to_do(run, &records_dir(data_dir), &machine) {
            Recovery::FinishPublishing => return true,
            Recovery::LeftBehind if !steps_to_check_again(run).is_empty() => return true,
            Recovery::RunAgain if !downloads_again(queue, run).await => return true,
            _ => {}
        }
    }
    false
}

// ============================================================
// The work
// ============================================================

type ProbeFn = dyn Fn(&Path, &Path) -> bool + Send + Sync;

/// What finishing needs, passed in so that tests need no app.
#[derive(Clone)]
struct Finisher {
    /// Its `check` is the standard one, for files already in the library.
    tools: Arc<Tools>,
    /// The check of a file that is to go in: the person's depths, never below
    /// the standard.
    check_fully: Arc<CheckFn>,
    /// Whether there is anything to check files with.
    can_check: bool,
    queue: QueueHandle,
    /// MeedyaDL is closing.
    closing: Arc<AtomicBool>,
    /// Ends the work where it can still be ended: MeedyaDL is closing, or the
    /// work was given up on.
    stop: Arc<AtomicBool>,
    /// Goes up as files are read and checked, and folders looked through.
    signs: Arc<AtomicUsize>,
    quiet: Quiet,
    search: Arc<AlbumSearch>,
    /// Whether a library folder and a working folder can be looked at.
    probe: Arc<ProbeFn>,
    probe_limit: Duration,
    queue_changed: Arc<dyn Fn() + Send + Sync>,
    /// When the work began, and whether the person was told that new downloads
    /// wait for it.
    started: tokio::time::Instant,
    said_waiting: Arc<AtomicBool>,
}

/// Whether the library is there. Also touches the run's folder, which can be
/// on another drive, so that a drive that hangs does so here.
fn answers(library: &Path, folder: &Path) -> bool {
    let _ = folder.symlink_metadata();
    library.is_dir()
}

/// What start-up does with a run: what its record says, unless the person had
/// cancelled it.
fn what_to_do(run: &RunJournal, records: &Path, machine: &str) -> Recovery {
    match run.recovery(machine) {
        Recovery::RunAgain | Recovery::FinishPublishing if run.was_cancelled(records) => {
            Recovery::FinishDiscarding
        }
        what => what,
    }
}

/// The steps of a run that ended with files held back because their check did
/// not finish, while there are tries left.
fn steps_to_check_again(run: &RunJournal) -> Vec<usize> {
    let held = |i: &usize| {
        run.files
            .get(*i)
            .is_some_and(|f| matches!(&f.result, FileResult::Left { why } if why == NOT_CHECKED))
    };
    let steps = run.plan.iter().flat_map(|p| &p.steps).enumerate();
    steps
        .filter(|(_, step)| {
            run.check_tries < CHECK_TRIES
                && matches!(step, Step::KeepAside { files, why }
                    if why == NOT_CHECKED && files.first().is_some_and(held))
        })
        .map(|(at, _)| at)
        .collect()
}

/// `step`, made for a list of some of a run's files, with their places in the
/// whole list.
fn placed(step: Step, places: &[usize]) -> Step {
    let all = |files: Vec<usize>| files.into_iter().map(|i| places[i]).collect();
    match step {
        Step::Set {
            media,
            sides,
            wanted_media,
        } => Step::Set {
            media: places[media],
            sides: all(sides),
            wanted_media,
        },
        Step::Duplicate {
            file,
            sides,
            existing,
            wanted_media,
        } => Step::Duplicate {
            file: places[file],
            sides: all(sides),
            existing,
            wanted_media,
        },
        Step::ReplaceMedia { file, sides, to } => Step::ReplaceMedia {
            file: places[file],
            sides: all(sides),
            to,
        },
        Step::ReplaceCover { file, to } => Step::ReplaceCover {
            file: places[file],
            to,
        },
        Step::MergeRecord { file, to } => Step::MergeRecord {
            file: places[file],
            to,
        },
        Step::KeepAside { files, why } => Step::KeepAside {
            files: all(files),
            why,
        },
    }
}

/// The record of a kept song's own move, which `failed_keep` deals with.
fn is_of_kept_song(run: &RunJournal) -> bool {
    let parent = run.staging_dir.parent().and_then(Path::file_name);
    parent.is_some_and(|n| n == KEPT_DIR_NAME)
}

/// The kept songs. Makes no lock file when there has never been a list.
fn kept_list(data_dir: &Path) -> Result<Vec<KeptSong>, String> {
    if data_dir.join(failed_keep::LIST_FILE).exists() {
        failed_keep::list(data_dir)
    } else {
        Ok(Vec::new())
    }
}

/// Whether the run's own queue item is still there and may use the folder or
/// download everything again. A failed item can still go on in a folder that
/// was only being downloaded into; once the tidying-up has begun no attempt
/// uses it again, so only an item that is to run holds it.
async fn downloads_again(queue: &QueueHandle, run: &RunJournal) -> bool {
    let q = queue.lock().await;
    q.items.iter().any(|i| {
        i.status.id == run.download_id
            && (run.state == RunState::Downloading
                || matches!(
                    i.status.state,
                    DownloadState::Queued | DownloadState::Downloading | DownloadState::Processing
                ))
    })
}

/// How a download is named in the activity log.
fn name_of(run: &RunJournal) -> String {
    let song = run.files.iter().find(|f| f.kind_is_song());
    let album = song.and_then(|f| f.staged.parent());
    let parts: Vec<_> = album
        .iter()
        .flat_map(|p| p.components())
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    match (parts.is_empty(), run.links.first()) {
        (false, _) => parts.join(" - "),
        (true, Some(link)) => link.clone(),
        (true, None) => run.run_id.clone(),
    }
}

fn not_finished(why: &str) -> String {
    format!(
        "it could not be finished ({why}). Files that were not moved are still in its working \
         folder, and MeedyaDL will try again the next time it starts."
    )
}

/// What became of planning a run again.
enum Planned {
    Ready,
    /// There is no file in its folder.
    Empty,
    /// Something has to be checked, and there is nothing to check it with.
    NoChecker,
}

impl Finisher {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.closing.load(Ordering::Relaxed)
    }

    fn say(&self, run: &RunJournal, line: &str) {
        (self.tools.say)(&format!("Unfinished download ({}): {line}", name_of(run)));
    }

    /// Runs `job` on a thread of its own. A job that stands still (a drive that
    /// answered and then hung) is given up on after a while: it is asked to
    /// stop, and nothing waits for it any longer. It keeps its run's lock.
    async fn blocking<T: Send + 'static>(
        &self,
        job: impl FnOnce(&Self) -> T + Send + 'static,
    ) -> Result<T, String> {
        let me = self.clone();
        let mut job = tokio::task::spawn_blocking(move || counting(&me.signs, || job(&me)));
        let (mut seen, mut since) = (self.sign_of_life(), tokio::time::Instant::now());
        loop {
            tokio::select! {
                done = &mut job => return done.map_err(|e| e.to_string()),
                () = tokio::time::sleep(self.quiet.poll) => {}
            }
            if self.closing.load(Ordering::Relaxed) {
                self.stop.store(true, Ordering::SeqCst);
            }
            let now = self.sign_of_life();
            if now != seen {
                (seen, since) = (now, tokio::time::Instant::now());
            } else if since.elapsed() >= self.quiet.give_up {
                self.stop.store(true, Ordering::SeqCst);
                (self.tools.say)(NOT_WAITED_FOR);
                return Err("it stood still for too long".into());
            }
            // Said once, whether the work goes on slowly or stands still.
            if self.started.elapsed() >= self.quiet.say
                && !self.said_waiting.swap(true, Ordering::Relaxed)
            {
                (self.tools.say)(STILL_WAITING);
            }
        }
    }

    /// Changes whenever a file or folder is read or checked, or a record is
    /// saved, which happens after every file that is moved. Looks only at the app's own folder.
    fn sign_of_life(&self) -> (usize, Option<std::time::SystemTime>) {
        let saved = records_dir(&self.tools.data_dir).metadata();
        (
            self.signs.load(Ordering::Relaxed),
            saved.and_then(|m| m.modified()).ok(),
        )
    }

    async fn run(&self) {
        let read = self
            .blocking(|me| {
                let data_dir = &me.tools.data_dir;
                let (runs, unreadable) = RunJournal::load_all(&records_dir(data_dir));
                (machine_id(data_dir), runs, unreadable, kept_list(data_dir))
            })
            .await;
        let (machine, runs, unreadable, songs) = match read {
            Ok((Ok(machine), runs, unreadable, songs)) => (machine, runs, unreadable, songs),
            Ok((Err(why), ..)) | Err(why) => {
                (self.tools.say)(&format!(
                    "Downloads of an earlier session could not be finished: {why}"
                ));
                return;
            }
        };
        if unreadable > 0 {
            (self.tools.say)(&format!(
                "{unreadable} record(s) of unfinished downloads could not be read. They and the \
                 files they are about were left as they are."
            ));
        }
        let mut slow = HashSet::new();
        for run in runs.into_iter().filter(|r| !is_of_kept_song(r)) {
            if self.stopped() {
                return;
            }
            self.deal_with(run, &machine, &mut slow).await;
        }
        match songs {
            // Songs handed over just now are not in this list: they were
            // checked a moment ago, and the next start is their first try.
            Ok(songs) => self.kept_songs(songs, machine, &mut slow).await,
            Err(why) => (self.tools.say)(&why),
        }
    }

    /// Whether the folders can be looked at within the time allowed. A library
    /// that did not answer once is not asked again.
    async fn reach(
        &self,
        library: &Path,
        folder: &Path,
        slow: &mut HashSet<PathBuf>,
    ) -> Result<(), &'static str> {
        if slow.contains(library) {
            return Err(SLOW);
        }
        let (probe, lib, dir) = (
            self.probe.clone(),
            library.to_path_buf(),
            folder.to_path_buf(),
        );
        // A drive that hangs keeps this thread, and nothing else.
        let job = tokio::task::spawn_blocking(move || probe(&lib, &dir));
        match tokio::time::timeout(self.probe_limit, job).await {
            Ok(Ok(true)) => Ok(()),
            Ok(_) => Err(AWAY),
            Err(_) => {
                slow.insert(library.to_path_buf());
                Err(SLOW)
            }
        }
    }

    async fn deal_with(&self, run: RunJournal, machine: &str, slow: &mut HashSet<PathBuf>) {
        let records = records_dir(&self.tools.data_dir);
        let what = what_to_do(&run, &records, machine);
        if what == Recovery::NotOurs {
            log::info!("Staged run {} is another computer's", run.run_id);
            return;
        }
        if what == Recovery::RunAgain && downloads_again(&self.queue, &run).await {
            return;
        }
        if let Err(why) = self.reach(&run.library_root, &run.staging_dir, slow).await {
            if what != Recovery::Tidy {
                self.say(&run, why);
            }
            self.tell(&mut *self.queue.lock().await, &run, &[why.into()]);
            return;
        }
        let (id, machine) = (run.run_id.clone(), machine.to_string());
        let done = self
            .blocking(move |me| me.finish_run(&id, &machine, what))
            .await
            .and_then(|done| done);
        let not_finished = |why: &str| match what {
            // Not said to be kept: they are to go.
            Recovery::FinishDiscarding => format!(
                "it had been cancelled, but its unfinished files could not be removed yet ({why}). \
                 MeedyaDL will try again the next time it starts."
            ),
            _ => not_finished(why),
        };
        if let Err(why) = &done {
            // Some of it may be in the library by now.
            let now = RunJournal::load(&records, &run.run_id).ok().flatten();
            let now = now.as_ref().unwrap_or(&run);
            self.tell(&mut *self.queue.lock().await, now, &[not_finished(why)]);
        }
        if self.stopped() {
            return;
        }
        match done {
            Ok(lines) => lines.iter().for_each(|line| self.say(&run, line)),
            Err(why) => self.say(&run, &not_finished(&why)),
        }
    }

    /// Does `what` for one run, and answers what to tell the person. Blocks.
    fn finish_run(&self, id: &str, machine: &str, what: Recovery) -> Result<Vec<String>, String> {
        let records = records_dir(&self.tools.data_dir);
        let Some(lock) = RunLock::try_take(&records, id)? else {
            log::info!("Staged run {id} is in use");
            return Ok(Vec::new());
        };
        // Read again now that nobody else can change it.
        let Some(mut run) =
            RunJournal::load(&records, id)?.filter(|r| what_to_do(r, &records, machine) == what)
        else {
            return Ok(Vec::new());
        };
        let mut lines = Vec::new();
        match what {
            Recovery::NotOurs => return Ok(lines),
            Recovery::FinishDiscarding => {
                let empty = holds_no_file(&run.staging_dir);
                discard_run(&self.tools.data_dir, &records, &lock)?;
                if !empty {
                    lines.push(CANCELLED.into());
                }
                return Ok(lines);
            }
            Recovery::RunAgain | Recovery::FinishPublishing => {
                if run.nothing_moved() && run.run_folder_gone_from(&self.tools.data_dir) {
                    // Someone removed the folder, so there is nothing to move.
                    forget(&records, lock)?;
                    return Ok(lines);
                }
                if !run.can_look() {
                    lines.push(AWAY.into());
                    self.tell(&mut self.queue.blocking_lock(), &run, &lines);
                    return Ok(lines);
                }
                // With nothing moved the library may have changed since, so
                // the plan is made again.
                if run.nothing_moved() {
                    match self.plan_again(&records, &mut run)? {
                        Planned::Ready => {}
                        Planned::NoChecker => return Ok(vec![NO_CHECKER.into()]),
                        Planned::Empty => {
                            discard_run(&self.tools.data_dir, &records, &lock)?;
                            return Ok(lines);
                        }
                    }
                } else {
                    self.look_for_waiting_songs(&mut run)?;
                }
                lines = self.move_in(&records, &mut run, &lock)?;
            }
            Recovery::ApplyUpdates => lines.extend(self.apply(&records, machine, &mut run, &lock)?),
            Recovery::Tidy => {}
            Recovery::LeftBehind => {
                if !run.staging_dir.is_dir() && !run.run_folder_gone_from(&self.tools.data_dir) {
                    return Ok(vec![AWAY.into()]);
                }
                if self.check_held_again(&records, &mut run)? {
                    lines = self.move_in(&records, &mut run, &lock)?;
                }
                if !holds_no_file(&run.staging_dir) && run.state == RunState::PublishedWithLeft {
                    lines.push(format!(
                        "some of its files were not moved into your library and are still in {}",
                        run.staging_dir.display()
                    ));
                    if !steps_to_check_again(&run).is_empty() {
                        lines.push(CHECKED_AGAIN.into());
                    }
                }
            }
        }
        let loudness = self.album_loudness(&records, &mut run, &lock);
        lines.extend(loudness.lines);
        self.tell(&mut self.queue.blocking_lock(), &run, &lines);
        // The record is what says it is still owed.
        if !loudness.unfinished {
            tidy(&self.tools.data_dir, &records, &run, machine, lock)?;
        }
        Ok(lines)
    }

    /// The album loudness still owed for `run`, if its move ended before that
    /// was looked at.
    fn album_loudness(&self, records: &Path, run: &mut RunJournal, lock: &RunLock) -> Outcome {
        album_loudness::run(&self.tools, records, run, lock, &|| self.halt_loudness())
    }

    fn halt_loudness(&self) -> Halt {
        if self.stopped() {
            Halt::Later
        } else {
            Halt::No
        }
    }

    /// Carries out the plan of `run`, and answers what to tell the person.
    fn move_in(
        &self,
        records: &Path,
        run: &mut RunJournal,
        lock: &RunLock,
    ) -> Result<Vec<String>, String> {
        let settled = |run: &RunJournal, want: fn(&FileResult) -> bool| {
            let songs = run.files.iter().filter(|f| f.kind_is_song());
            songs.filter(|f| want(&f.result)).count()
        };
        let moved = |r: &FileResult| matches!(r, FileResult::Moved { .. });
        let discarded = |r: &FileResult| matches!(r, FileResult::Discarded { .. });
        let mut lines = Vec::new();
        let halt = || self.halt_loudness();
        let end = carry_out(&self.tools, records, run, lock, Some(&self.stop), &halt)?;
        if end.end == End::Moved {
            if settled(run, moved) > 0 {
                lines.push(NOW_IN.into());
            } else if settled(run, discarded) > 0 {
                lines.push(WAS_IN.into());
            }
        }
        lines.extend(end.warnings);
        // Stopped part-way: the item may be marked complete, so it must say so.
        if end.end == End::Quitting && settled(run, moved) + settled(run, discarded) > 0 {
            lines.push(REST_LATER.into());
        }
        Ok(lines)
    }

    /// Part of `run` was moved in earlier, so its plan stays. The songs still
    /// to be moved may have been downloaded again since then: those the library
    /// has by now are planned as already there, not beside it under a number.
    /// Publishing compares the two again before it takes one for the other.
    fn look_for_waiting_songs(&self, run: &mut RunJournal) -> Result<(), String> {
        let waiting: Vec<(usize, usize)> = run
            .plan
            .iter()
            .flat_map(|p| p.steps.iter().enumerate())
            .filter_map(|(at, step)| match step {
                Step::Set { media, .. } => Some((at, *media)),
                _ => None,
            })
            .filter(|(_, i)| {
                run.files.get(*i).is_some_and(|f| {
                    f.kind_is_song()
                        && matches!(f.result, FileResult::Waiting | FileResult::Retry { .. })
                        && run.staging_dir.join(&f.staged).is_file()
                })
            })
            .collect();
        if waiting.is_empty() {
            return Ok(());
        }
        let places: Vec<usize> = waiting.iter().map(|(_, i)| *i).collect();
        let found = self.plan_some(run, &places)?;
        let Some(plan) = run.plan.as_mut() else {
            return Ok(());
        };
        for step in found {
            let Step::Duplicate { file, existing, .. } = step else {
                continue;
            };
            let Some((at, _)) = waiting.iter().find(|(_, i)| *i == file) else {
                continue;
            };
            if let Step::Set {
                media,
                sides,
                wanted_media,
            } = plan.steps[*at].clone()
            {
                plan.steps[*at] = Step::Duplicate {
                    file: media,
                    sides,
                    existing,
                    wanted_media,
                };
            }
        }
        Ok(())
    }

    /// The steps for only the files at `places`, from fresh library facts.
    fn plan_some(&self, run: &RunJournal, places: &[usize]) -> Result<Vec<Step>, String> {
        let staged: Vec<StagedFile> = places
            .iter()
            .map(|&i| StagedFile {
                rel: run.files[i].staged.clone(),
                kind: run.files[i].kind.clone(),
                verdict: run.files[i].verdict,
            })
            .collect();
        let plan = make_plan(&self.tools, run, &staged, &self.search, &self.stop)?;
        let steps = plan.steps.into_iter();
        Ok(steps.map(|step| placed(step, places)).collect())
    }

    /// Checks again the files held back only because their check did not
    /// finish. `true` when at least one has an answer now and is planned: one
    /// that passes goes in, one that fails goes to the kept songs.
    fn check_held_again(&self, records: &Path, run: &mut RunJournal) -> Result<bool, String> {
        let steps = steps_to_check_again(run);
        if steps.is_empty() || !self.can_check || !run.drives_present() {
            return Ok(false);
        }
        // Counted first, so that a check that brings MeedyaDL down is not
        // begun again for ever.
        run.check_tries += 1;
        run.save(records)?;
        let (mut settled, mut places) = (Vec::new(), Vec::new());
        for at in steps {
            if self.stopped() {
                break;
            }
            let files = run.plan.as_ref().map(|p| p.steps[at].files());
            let Some(files) = files.filter(|f| f.iter().all(|&i| i < run.files.len())) else {
                continue;
            };
            let song = &run.files[files[0]];
            let path = run.staging_dir.join(&song.staged);
            let unchanged = || fingerprint(&path).is_ok_and(|now| now == song.sha256);
            if !unchanged() {
                continue;
            }
            let verdict = (self.check_fully)(&path);
            if verdict == SavedVerdict::NotFullyChecked || !unchanged() {
                continue;
            }
            run.files[files[0]].verdict = verdict;
            settled.push(at);
            places.extend(files);
        }
        if self.stopped() {
            // Not a fair try.
            run.check_tries -= 1;
            run.save(records)?;
            return Err(CLOSING.into());
        }
        if settled.is_empty() {
            return Ok(false);
        }
        let new = self.plan_some(run, &places)?;
        plan_left_files_again(run, &settled, new)?;
        run.save(records)?;
        Ok(true)
    }

    /// Makes the plan again from what is on disk now, and saves it. A file
    /// whose check is on record and that has not changed keeps that result;
    /// any other song or video is checked now, and held back unless it passes.
    fn plan_again(&self, records: &Path, run: &mut RunJournal) -> Result<Planned, String> {
        if holds_no_file(&run.staging_dir) {
            return Ok(Planned::Empty);
        }
        let mut staged = facts::staged_files(&run.staging_dir, &HashMap::new(), &self.stop)
            .map_err(|e| format!("the working folder could not be read: {e}"))?;
        let mut held = HashSet::new();
        for (i, file) in staged.iter_mut().enumerate() {
            if self.stopped() {
                return Err(CLOSING.into());
            }
            let path = run.staging_dir.join(&file.rel);
            if expect_for(&path, None).is_none() {
                continue;
            }
            let known = run.files.iter().position(|f| {
                f.staged == file.rel
                    && !f.sha256.is_empty()
                    && path.metadata().is_ok_and(|m| m.len() == f.len)
                    && fingerprint(&path).is_ok_and(|now| now == f.sha256)
            });
            file.verdict = match known {
                Some(k) => run.files[k].verdict,
                None => (self.check_fully)(&path),
            };
            let may_go_in = known.is_some_and(|k| !was_held_back(run.plan.as_ref(), k));
            if file.verdict == SavedVerdict::NotFullyChecked && !may_go_in {
                if !self.can_check {
                    return Ok(Planned::NoChecker);
                }
                held.insert(i);
            }
        }
        if self.stopped() {
            return Err(CLOSING.into());
        }
        let mut plan = make_plan(&self.tools, run, &staged, &self.search, &self.stop)?;
        for step in &mut plan.steps {
            let files = step.files();
            if files.first().is_some_and(|i| held.contains(i)) {
                *step = Step::KeepAside {
                    files,
                    why: NOT_CHECKED.into(),
                };
            }
        }
        set_plan(run, plan, &staged)?;
        run.save(records)?;
        Ok(Planned::Ready)
    }

    /// Brings the records that name a run's files up to date. Blocks.
    fn apply(
        &self,
        records: &Path,
        machine: &str,
        run: &mut RunJournal,
        lock: &RunLock,
    ) -> Result<Vec<String>, String> {
        let context = after_publish::Context {
            data_dir: &self.tools.data_dir,
            journal_dir: records,
            machine_id: machine,
            notes: self.tools.notes,
        };
        let report = after_publish::run(&context, run, lock)?;
        if report.blocked.is_some() {
            return Ok(vec![AWAY.into()]);
        }
        let mut lines = report.left;
        lines.extend(report.notes);
        if !report.retry.is_empty() {
            log::warn!("Staged run {}: {:?}", run.run_id, report.retry);
            lines.push(
                "its files are in your library, but some of MeedyaDL's own records about them \
                 could not be brought up to date yet."
                    .into(),
            );
        }
        Ok(lines)
    }

    /// Marks the restored queue item complete when this run was the whole of
    /// its download and only the move was still to come, so that it is not
    /// downloaded a second time. Also when songs are still to be moved, as
    /// during the download itself: this run is tried again at the next start.
    fn tell(&self, q: &mut DownloadQueue, run: &RunJournal, lines: &[String]) {
        let finished = matches!(
            run.state,
            RunState::Published | RunState::PublishedWithLeft | RunState::Updating
        );
        let settled = finished || run.state == RunState::Publishing;
        let song_in = run.files.iter().any(|f| {
            f.kind_is_song()
                && matches!(
                    f.result,
                    FileResult::Moved { .. } | FileResult::Discarded { .. }
                )
        });
        // A download that failed, and whose arrived files were moved in all
        // the same, has no history entry of its own here.
        if !settled || !song_in || run.history_id.is_none() {
            return;
        }
        if !q.staged_runs.was_named_last_time(&run.run_id) {
            return;
        }
        let Some(item) = q
            .items
            .iter_mut()
            .find(|i| i.status.id == run.download_id && i.status.state == DownloadState::Queued)
        else {
            return;
        };
        item.status.state = DownloadState::Complete;
        item.status.progress = 100.0;
        item.status.warnings.extend(lines.iter().cloned());
        item.staging_run = None;
        let place = after_publish::published_place(run).filter(|_| finished);
        if let Some((place, is_dir)) = place {
            q.set_published_output(&run.download_id, &run.staging_dir, &place, is_dir);
        }
        (self.queue_changed)();
    }

    /// Looks at each of `songs` once more.
    async fn kept_songs(&self, songs: Vec<KeptSong>, machine: String, slow: &mut HashSet<PathBuf>) {
        let mut look_at = HashSet::new();
        for song in &songs {
            if self.stopped() {
                return;
            }
            // One that is away is still given to `at_start`, which says so and
            // uses up no try. One that hangs must not be touched.
            match self.reach(&song.library_root, &song.folder, slow).await {
                Err(SLOW) => (self.tools.say)(&format!(
                    "{} is kept on a drive that did not answer. MeedyaDL will try again the next \
                     time it starts.",
                    song.media.display()
                )),
                _ => {
                    look_at.insert(song.id.clone());
                }
            }
        }
        let library = songs.first().map(|s| s.library_root.clone());
        let slow = slow.clone();
        let done = self
            .blocking(move |me| {
                if let Some(library) = library {
                    me.try_kept_songs(&library, &machine, &look_at)?;
                }
                me.finish_kept_records(&machine, &slow)
            })
            .await
            .and_then(|done| done);
        if let Err(why) = done {
            (self.tools.say)(&format!("Kept songs could not be looked at: {why}"));
        }
    }

    fn try_kept_songs(
        &self,
        library: &Path,
        machine: &str,
        look_at: &HashSet<String>,
    ) -> Result<(), String> {
        let data_dir = self.tools.data_dir.as_path();
        // Only replacing a picture uses it, which a kept song never does.
        let hold = HoldWhere::for_library(library, data_dir);
        let records = records_dir(data_dir);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
        let report = tag_save::with_publish_save_settings(|save| {
            let publisher = Publisher {
                store: self.tools.store,
                hold: &hold,
                journal_dir: &records,
                machine_id: machine,
                save,
                cancel: Some(&self.stop),
                same_song: &facts::same_song,
                check_now: &|path| (self.tools.check)(path),
                keep_failed: None,
            };
            failed_keep::at_start(
                data_dir,
                now,
                &AtStart {
                    publisher: &publisher,
                    search: &self.search,
                    stop: &self.stop,
                    check: &|_, path| match (self.check_fully)(path) {
                        SavedVerdict::Passed => Check::Passed,
                        SavedVerdict::Failed => Check::Failed,
                        SavedVerdict::NotFullyChecked => {
                            Check::Unavailable("the check did not finish".into())
                        }
                    },
                    library_passes: &|path| (self.tools.check)(path) == SavedVerdict::Passed,
                    trash_kind: &pubs::trash_kind,
                    to_trash: &to_trash,
                    skip: &|song| !look_at.contains(&song.id),
                },
            )
        })?;
        for song in &report.published {
            (self.tools.say)(&format!(
                "A song that was kept because it had failed its check passes now and is in your \
                 library: {}",
                song.display()
            ));
        }
        for file in &report.trashed {
            (self.tools.say)(&format!(
                "A file that failed its check and was kept for {} days was moved to the Trash: {}",
                failed_keep::KEEP_DAYS,
                file.display()
            ));
        }
        report.lines.iter().for_each(|line| (self.tools.say)(line));
        Ok(())
    }

    /// Brings the records up to date of kept songs that have left the list,
    /// and forgets their moves.
    fn finish_kept_records(&self, machine: &str, slow: &HashSet<PathBuf>) -> Result<(), String> {
        let records = records_dir(&self.tools.data_dir);
        let listed: HashSet<String> = kept_list(&self.tools.data_dir)?
            .into_iter()
            .map(|s| s.id)
            .collect();
        let (runs, _) = RunJournal::load_all(&records);
        for mut run in runs {
            if !is_of_kept_song(&run)
                || listed.contains(&run.run_id)
                || slow.contains(&run.library_root)
                || !matches!(
                    run.recovery(machine),
                    Recovery::ApplyUpdates | Recovery::Tidy
                )
            {
                continue;
            }
            let Some(lock) = RunLock::try_take(&records, &run.run_id)? else {
                continue;
            };
            if run.recovery(machine) == Recovery::ApplyUpdates {
                self.apply(&records, machine, &mut run, &lock)?;
            }
            let loudness = self.album_loudness(&records, &mut run, &lock);
            for line in &loudness.lines {
                self.say(&run, line);
            }
            if !loudness.unfinished {
                tidy(&self.tools.data_dir, &records, &run, machine, lock)?;
            }
        }
        Ok(())
    }
}

/// Whether the plan had held back the file at place `i` because it could not
/// be fully checked.
fn was_held_back(plan: Option<&PublishPlan>, i: usize) -> bool {
    plan.is_some_and(|p| {
        p.steps.iter().any(|s| {
            matches!(s, Step::KeepAside { files, why } if why == NOT_CHECKED && files.contains(&i))
        })
    })
}

/// Removes the record of a run that is over, once its folder is shown to be
/// gone or can be removed as empty. Never removes a file of the run. When
/// anything is left, or may be on a drive that is away, record and folder stay.
fn tidy(
    data_dir: &Path,
    records: &Path,
    run: &RunJournal,
    machine: &str,
    lock: RunLock,
) -> Result<(), String> {
    if !matches!(run.recovery(machine), Recovery::Tidy | Recovery::LeftBehind) {
        return Ok(());
    }
    let mut left = Vec::new();
    files_left(&run.staging_dir, &run.staging_dir, &mut left);
    if !left.is_empty() {
        return Ok(());
    }
    match run.staging_dir.symlink_metadata() {
        Ok(m) if m.is_dir() => {
            if let Err(e) = remove_empty_tree(&run.staging_dir) {
                log::warn!("{} stays: {e}", run.staging_dir.display());
                return Ok(());
            }
        }
        // Everything had left it, or it is shown to be gone.
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && (run.state == RunState::Published || run.run_folder_gone_from(data_dir)) => {}
        _ => return Ok(()),
    }
    forget(records, lock)
}

/// Removes a run's record, then its lock file.
fn forget(records: &Path, lock: RunLock) -> Result<(), String> {
    let id = lock.run_id().to_string();
    std::fs::remove_file(RunJournal::path_in(records, &id)).map_err(|e| e.to_string())?;
    forget_cancelled(records, &id);
    forget_loudness_unwanted(records, &id);
    drop(lock);
    let _ = std::fs::remove_file(records.join(format!("{id}.lock")));
    Ok(())
}

/// Moves a file to the system's Trash, the way the shared library does.
fn to_trash(path: &Path) -> std::io::Result<()> {
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut context = trash::TrashContext::default();
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        // Finder through a script would ask the person for a permission.
        context.set_delete_method(DeleteMethod::NsFileManager);
    }
    context.delete(path).map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests;
