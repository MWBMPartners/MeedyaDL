// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// One download on the staged route, from start to end (#1448).
// ============================================================
//
// The download code calls this at a few marked places:
//
//   - `begin`, before GAMDL starts: may this download be put together in a
//     working folder, and if so make the folder (or, for an automatic retry,
//     take up the one it already has);
//   - `Run::mark_processing`, before the tidying-up;
//   - `Run::wait_for_writers`, then `Run::finish`, once the tidying-up ended;
//   - `finish_failed`, when the download itself failed: what did arrive, and
//     passes its check, is still moved in (D-048);
//   - `discard_dropped`, after a waiting item was cancelled or removed.
//
// Every other way a download can end (cancelled, retried, an early return, a
// fault) is covered by dropping the last [`Run`]: only a cancelled or removed
// download's folder is thrown away, and never once moving has begun. In every
// doubtful case the files stay where they are and the person is told.
//
// While `choice::STAGING_ROUTE_READY` is false `begin` returns before it looks
// at anything, so none of the rest is reached.
//
// What an unfinished run needs at the next start is NOT built yet: its record
// and its folder simply stay.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use tauri::AppHandle;

use super::super::checking::{check_and_repair, verdict_of, RunFiles};
use super::super::lyrics_steps::{new_in_flight_writes, InFlightWrites};
use super::super::run_folder::RunFolder;
use super::super::{
    find_owned, load_settings_for_queue, process_queue, save_queue_to_disk, wait_for_copies,
    ActiveSlotGuard, Attempt, AttemptWait, CompanionTaskHandle, DownloadQueue, EndedOutside,
    QueueHandle, ShutdownSignal,
};
use super::choice::{staging_choice, PlaceFacts, RunPlace, STAGING_ROUTE_READY};
use super::journal::{
    identity_or_unknown, machine_id, new_run_id, records_dir, Blocked, FileResult, RunJournal,
    RunLock, RunState, RUN_JOURNAL_VERSION,
};
use super::plan::{plan_publish, PlanInput, SavedVerdict, Step};
use super::publish::{set_plan, Publisher, RunResult};
use super::{after_publish, facts, writers};
use crate::models::gamdl_options::GamdlOptions;
use crate::models::media_service::MediaServiceId;
use crate::models::settings::AppSettings;
use crate::services::held_files::{self, HoldWhere, WriteStore};
use crate::services::library_check::AlbumSearch;
use crate::utils::activity_log::{emit_download_log, emit_verbose_download_log};
use crate::utils::process::GamdlOutputEvent;
use crate::utils::tag_save::{self, Store};
use crate::utils::working_folders::{write_markers, StagingPlace, STAGING_DIR_NAME};

/// How long a retry waits for the attempt before it to let go of the folder.
const LOCK_WAIT: Duration = Duration::from_secs(30);

/// While files move, something changes at least this often, so that a long
/// copy is not taken for a stuck download.
const BUSY_EVERY: Duration = Duration::from_secs(25);

const MOVING: &str = "Moving into your library…";

/// Said when something may still be writing a finished download's files.
pub(crate) const LATER_WRITING: &str = "Some files may still be being written, so nothing was \
     moved into your library. The files are kept in this download's working folder.";
const LATER_DRIVE: &str = "Your library or the working folder could not be reached, so nothing \
     more was moved. The files not yet in your library are kept in this download's working folder.";
const LATER_STUCK: &str = "This download had been marked as stuck. It ended after all, but its \
     files were not moved into your library. They are kept in its working folder.";
const KEPT_AFTER_CANCEL: &str =
    "This download was cancelled while its files were being moved into \
     your library. The move was finished, and the files were kept.";
const LEFT_BEHIND: &str = "The files this earlier attempt had downloaded are kept in its working \
     folder. Nothing was moved into your library or deleted.";
const THROWN_AWAY: &str =
    "The unfinished files of this cancelled download were removed. Your library was not changed.";
const FAILED_BUT_MOVED: &str =
    "The files that did arrive before this download failed were moved into your library.";

/// What a run needs from the app, passed in so that tests need no app.
pub(super) struct Tools {
    /// The app data folder.
    pub data_dir: PathBuf,
    pub store: &'static WriteStore,
    pub notes: &'static Store,
    /// Writes a line about this download in the activity log.
    pub say: Box<dyn Fn(&str) + Send + Sync>,
    /// Shows the stall check that work is going on.
    pub still_busy: Box<dyn Fn() + Send + Sync>,
    /// Checks one library file now, at the standard depth.
    pub check: Box<dyn Fn(&Path) -> SavedVerdict + Send + Sync>,
}

impl Tools {
    fn of(app: &AppHandle, download_id: &str) -> Self {
        let (say_app, say_id) = (app.clone(), download_id.to_string());
        let (busy_app, busy_id) = (app.clone(), download_id.to_string());
        let checker = crate::services::download_check::ffmpeg_checker(app);
        Self {
            data_dir: crate::utils::platform::get_app_data_dir(app),
            store: held_files::store(app),
            notes: tag_save::notes_store(),
            say: Box::new(move |line| emit_download_log(&say_app, &say_id, line)),
            still_busy: Box::new(move || {
                emit_verbose_download_log(&busy_app, &busy_id, "Still moving files…");
            }),
            check: Box::new(move |path| {
                let expect = crate::services::download_check::expect_for(path, None);
                let (Some(checker), Some(expect)) = (&checker, expect) else {
                    return SavedVerdict::NotFullyChecked;
                };
                verdict_of(&checker.check(&meedya_core::metadata::check::CheckRequest {
                    path,
                    expect,
                    depths: meedya_core::metadata::check::CheckDepths::STANDARD,
                    cancel: None,
                }))
            }),
        }
    }
}

/// The folders of the runs being worked on now. Empty while no download is
/// staged.
static OPEN_FOLDERS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// A GAMDL event as the page may see it: the path of a file in a working
/// folder is left out, because the file will not stay there.
pub(crate) fn for_the_page(event: GamdlOutputEvent) -> GamdlOutputEvent {
    match event {
        GamdlOutputEvent::Complete { path }
            if locked(&OPEN_FOLDERS)
                .iter()
                .any(|f| Path::new(&path).starts_with(f)) =>
        {
            GamdlOutputEvent::Complete {
                path: String::new(),
            }
        }
        other => other,
    }
}

/// The download as [`begin`] is given it.
pub(crate) struct Start<'a> {
    pub queue: &'a QueueHandle,
    pub attempt: &'a Attempt,
    pub shutdown: &'a ShutdownSignal,
    pub apple_music: bool,
    pub urls: &'a [String],
    /// The options the main download runs with, and those the extra formats
    /// start from. Both are pointed at the working folder.
    pub options: &'a mut GamdlOptions,
    pub companions: &'a mut GamdlOptions,
}

/// Decides the route of a download that is about to start. On the staged
/// route its working folder is there when this returns, and `options`, the
/// extra formats' options and the queue item all name it. Otherwise `folder`
/// comes back as it was.
pub(crate) async fn begin(
    app: &AppHandle,
    start: Start<'_>,
    folder: Result<RunFolder, String>,
) -> (Result<RunFolder, String>, Option<Arc<Run>>) {
    if !STAGING_ROUTE_READY {
        return (folder, None);
    }
    let settings = load_settings_for_queue(app);
    let tools = Tools::of(app, &start.attempt.id);
    begin_with(true, tools, &settings, start, folder, |asked| {
        RunFolder::resolve(app, asked)
    })
    .await
}

/// [`begin`] with "is the route ready?" and the app's side passed in.
/// `resolve` works out the folder for the options a download was asked for
/// with.
pub(super) async fn begin_with(
    ready: bool,
    tools: Tools,
    settings: &AppSettings,
    start: Start<'_>,
    folder: Result<RunFolder, String>,
    resolve: impl FnOnce(&GamdlOptions) -> Result<RunFolder, String>,
) -> (Result<RunFolder, String>, Option<Arc<Run>>) {
    let (earlier, asked) = {
        let q = start.queue.lock().await;
        let item = q.items.iter().find(|i| i.status.id == start.attempt.id);
        (
            item.and_then(|i| i.staging_run.clone()),
            item.and_then(|i| i.request.options.clone())
                .unwrap_or_default(),
        )
    };
    if earlier.is_none() && !(ready && settings.staging_enabled) {
        return (folder, None);
    }
    let records = records_dir(&tools.data_dir);
    // An automatic retry's options still name the working folder; the library
    // is what that run's own record says.
    let folder = match (&earlier, folder) {
        (Some(id), Ok(f)) if f.dir.file_name().is_some_and(|n| n == id.as_str()) => {
            match RunJournal::load(&records, id) {
                Ok(Some(j)) if j.staging_dir == f.dir => {
                    RunFolder::choose(j.library_root.to_str(), None, || None)
                }
                _ => resolve(&asked),
            }
        }
        (_, folder) => folder,
    };
    let folder = match folder {
        Ok(folder) => folder,
        Err(why) => return (Err(why), None),
    };

    let library = folder.library.0.clone();
    let data_dir = tools.data_dir.clone();
    let facts = tokio::task::spawn_blocking(move || PlaceFacts {
        library_exists: library.is_dir(),
        place: Some(StagingPlace::choose(
            &library,
            &data_dir,
            held_files::same_drive,
        )),
        library,
        windows: cfg!(windows),
    })
    .await;
    let service = start.apple_music.then_some(MediaServiceId::AppleMusic);
    let choice = match &facts {
        Ok(facts) => staging_choice(
            ready,
            settings,
            start.options,
            service.as_ref(),
            start.urls,
            facts,
        ),
        Err(_) => Err(super::choice::WhyNot::NoWorkingFolder),
    };
    let opened = match &choice {
        Ok(place) => open_run(&tools, &records, place, &start, earlier.as_deref()).await,
        Err(why) => Err(why.sentence().unwrap_or_default().to_string()),
    };
    let (journal, lock) = match opened {
        Ok(opened) => opened,
        Err(why) => {
            if !why.is_empty() {
                (tools.say)(&format!(
                    "This download goes straight into your music folder: {why}"
                ));
            }
            if earlier.is_some() {
                (tools.say)(LEFT_BEHIND);
                point_at(&start, &folder, None).await;
                let to = folder.dir_text().map(str::to_string);
                start.options.output_path.clone_from(&to);
                start.companions.output_path = to;
            }
            return (Ok(folder), None);
        }
    };

    let folder = folder.staged(&choice, &journal.run_id);
    if let Some(note) = choice.as_ref().ok().filter(|p| !p.note.is_empty()) {
        (tools.say)(&note.note);
    }
    point_at(&start, &folder, Some(&journal.run_id)).await;
    let to = folder.dir_text().map(str::to_string);
    start.options.output_path.clone_from(&to);
    start.companions.output_path = to;
    locked(&OPEN_FOLDERS).push(journal.staging_dir.clone());
    let run = Run {
        tools: Arc::new(tools),
        queue: start.queue.clone(),
        attempt: start.attempt.clone(),
        shutdown: start.shutdown.clone(),
        records,
        run_id: journal.run_id.clone(),
        run_dir: journal.staging_dir.clone(),
        first_started_at: journal.first_started_at,
        search: AlbumSearch::from_templates(&[
            start.options.album_folder_template.as_deref(),
            start.options.compilation_folder_template.as_deref(),
        ]),
        journal: Mutex::new(journal),
        lock: Mutex::new(Some(lock)),
        in_flight: Mutex::new(None),
        kept: AtomicBool::new(false),
    };
    (Ok(folder), Some(Arc::new(run)))
}

/// Points the queue item at the folder its files go to.
async fn point_at(start: &Start<'_>, folder: &RunFolder, run_id: Option<&str>) {
    let mut q = start.queue.lock().await;
    if let Some(item) = find_owned(&mut q.items, start.attempt) {
        item.staging_run = run_id.map(str::to_string);
        item.run_output = None;
        item.merged_options.output_path = folder.dir_text().map(str::to_string);
    }
}

/// Whether `path` is a folder itself, not a shortcut to one.
fn is_real_folder(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// The record and lock of the run this download goes on in: the one an
/// automatic retry already has, if it was still downloading, else a new one.
/// The record is saved before the folder is made.
async fn open_run(
    tools: &Tools,
    records: &Path,
    place: &RunPlace,
    start: &Start<'_>,
    earlier: Option<&str>,
) -> Result<(RunJournal, RunLock), String> {
    let machine_id = machine_id(&tools.data_dir)?;
    if let Some(id) = earlier {
        let usable = || {
            RunJournal::load(records, id).ok().flatten().filter(|j| {
                j.state == RunState::Downloading
                    && j.machine_id == machine_id
                    && j.download_id == start.attempt.id
                    && j.staging_dir == place.staging_dir.join(id)
                    && j.library_root == place.library
                    && j.library_identity == identity_or_unknown(&place.library)
                    && is_real_folder(&j.staging_dir)
            })
        };
        if usable().is_some() {
            if let Some(lock) = take_lock(records, id, start.shutdown).await? {
                // Read again now that nobody else can change it.
                if let Some(journal) = usable() {
                    return Ok((journal, lock));
                }
            }
        }
        (tools.say)(LEFT_BEHIND);
    }

    let run_id = new_run_id(records, &place.staging_dir)?;
    let lock = RunLock::try_take(records, &run_id)?
        .ok_or("another copy of MeedyaDL is using the same working folder")?;
    let journal = RunJournal {
        version: RUN_JOURNAL_VERSION,
        machine_id,
        download_id: start.attempt.id.clone(),
        links: start.urls.to_vec(),
        history_id: None,
        first_started_at: SystemTime::now(),
        staging_dir: place.staging_dir.join(&run_id),
        library_root: place.library.clone(),
        library_identity: identity_or_unknown(&place.library),
        same_drive: false,
        state: RunState::Downloading,
        plan: None,
        files: Vec::new(),
        records_updated: false,
        run_id,
    };
    journal.save(records)?;
    let made = write_markers(&place.staging_dir).and_then(|()| {
        if !is_real_folder(&place.staging_dir) {
            return Err("the working folder is a shortcut to somewhere else".to_string());
        }
        std::fs::create_dir(&journal.staging_dir)
            .map_err(|e| format!("the working folder could not be made: {e}"))
    });
    if let Err(why) = made {
        // Nothing was put anywhere, so the record says nothing of use.
        let _ = std::fs::remove_file(RunJournal::path_in(records, &journal.run_id));
        return Err(why);
    }
    Ok((journal, lock))
}

/// Waits a short while for the lock of a run that is just being let go of.
async fn take_lock(
    records: &Path,
    run_id: &str,
    shutdown: &ShutdownSignal,
) -> Result<Option<RunLock>, String> {
    let deadline = tokio::time::Instant::now() + LOCK_WAIT;
    loop {
        if let Some(lock) = RunLock::try_take(records, run_id)? {
            return Ok(Some(lock));
        }
        if shutdown.is_triggered() || tokio::time::Instant::now() >= deadline {
            return Ok(None);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// How the staged part of a download ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    /// The plan was carried out. Anything that stayed behind is in the
    /// warnings.
    Moved,
    /// Files are still in the working folder and nothing more happens to them
    /// now.
    Later,
    /// The item was cancelled, retried or removed before anything moved.
    EndedOutside,
    /// MeedyaDL is closing: leave the queue item as it is, as after a crash.
    Quitting,
}

/// [`End`], with the lines the item keeps as warnings. Each has already been
/// written in the activity log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StagedEnd {
    pub end: End,
    pub warnings: Vec<String>,
}

impl StagedEnd {
    fn plain(end: End) -> Self {
        Self {
            end,
            warnings: Vec::new(),
        }
    }
}

/// One download that is being put together in a working folder. Its lock is
/// held until the last holder drops it.
pub(crate) struct Run {
    tools: Arc<Tools>,
    queue: QueueHandle,
    attempt: Attempt,
    shutdown: ShutdownSignal,
    records: PathBuf,
    run_id: String,
    run_dir: PathBuf,
    first_started_at: SystemTime,
    search: AlbumSearch,
    journal: Mutex<RunJournal>,
    /// `None` only while the run is being dropped.
    lock: Mutex<Option<RunLock>>,
    in_flight: Mutex<Option<InFlightWrites>>,
    /// Moving has begun, or the files were left on purpose: whatever happens
    /// to the queue item from here on, the folder is not thrown away.
    kept: AtomicBool,
}

impl Run {
    /// What tells this run's files from others: everything in its folder is
    /// its own, whichever attempt saved it.
    pub(crate) fn run_files(&self) -> RunFiles {
        RunFiles {
            folder: Some(self.run_dir.to_string_lossy().into_owned()),
            music_before: Some(Arc::new(HashSet::new())),
            videos_before: Some(HashSet::new()),
            since: Some(self.first_started_at),
            overwrite: false,
        }
    }

    /// When the first attempt that used this folder started, as the download
    /// code writes times.
    pub(crate) fn started_at(&self) -> String {
        crate::utils::time_compat::to_stored_rfc3339(self.first_started_at.into())
    }

    /// Notes that GAMDL is done and the tidying-up begins. From here on the
    /// folder is not used again by a retry.
    pub(crate) fn mark_processing(&self, history_id: Option<&str>) {
        let mut journal = locked(&self.journal);
        journal.state = RunState::Processing;
        if history_id.is_some() {
            journal.history_id = history_id.map(str::to_string);
        }
        if let Err(e) = journal.save(&self.records) {
            log::warn!("Staged run {}: {e}", self.run_id);
        }
    }

    /// Waits until nothing is writing this run's files. `Some` when they must
    /// be left: then nothing may be checked, repaired or moved.
    pub(crate) async fn wait_for_writers(
        &self,
        in_flight: &InFlightWrites,
        cut_short: bool,
        limit: Duration,
    ) -> Option<StagedEnd> {
        *locked(&self.in_flight) = Some(in_flight.clone());
        let answer = writers::wait_for_writers(
            &self.queue,
            &self.attempt,
            in_flight,
            cut_short,
            &self.shutdown,
            limit,
        )
        .await;
        match answer {
            writers::Writers::Finished => None,
            writers::Writers::LeaveForLater => Some(self.leave_for_later(LATER_WRITING).await),
        }
    }

    /// Leaves everything in the working folder, unless the item was cancelled,
    /// retried or removed.
    async fn leave_for_later(&self, why: &str) -> StagedEnd {
        if self.shutdown.is_triggered() {
            self.kept.store(true, Ordering::SeqCst);
            return StagedEnd::plain(End::Quitting);
        }
        {
            let q = self.queue.lock().await;
            if !matches!(
                q.ended_outside(&self.attempt),
                None | Some(EndedOutside::StoppedAsStuck)
            ) {
                return StagedEnd::plain(End::EndedOutside);
            }
            self.kept.store(true, Ordering::SeqCst);
        }
        log::warn!(
            "Staged run {} left in {}",
            self.run_id,
            self.run_dir.display()
        );
        (self.tools.say)(why);
        StagedEnd {
            end: End::Later,
            warnings: vec![why.to_string()],
        }
    }

    /// The last step of a staged download: works out where each file goes and
    /// moves them in. `verdicts` is what the checks found, by path; a file not
    /// named there was not fully checked. Nothing may be writing the files any
    /// more ([`Self::wait_for_writers`]).
    pub(crate) async fn finish(
        self: &Arc<Self>,
        verdicts: HashMap<PathBuf, SavedVerdict>,
    ) -> StagedEnd {
        if self.shutdown.is_triggered() {
            return self.leave_for_later(LATER_WRITING).await;
        }
        let stuck = {
            let mut q = self.queue.lock().await;
            match q.ended_outside(&self.attempt) {
                None => {
                    q.set_processing_label_for(&self.attempt, MOVING);
                    false
                }
                Some(EndedOutside::StoppedAsStuck) => true,
                Some(_) => return StagedEnd::plain(End::EndedOutside),
            }
        };

        // Reading and planning changes no file, so it stops for a cancel.
        let stop = Arc::new(AtomicBool::new(false));
        let mut job = {
            let (me, stop) = (self.clone(), stop.clone());
            tokio::task::spawn_blocking(move || me.prepare(&verdicts, &stop))
        };
        let mut quiet_since = tokio::time::Instant::now();
        let planned = loop {
            tokio::select! {
                done = &mut job => break done,
                () = tokio::time::sleep(Duration::from_millis(250)) => {
                    if self.shutdown.is_triggered()
                        || !self.queue.lock().await.should_keep_running(&self.attempt)
                    {
                        stop.store(true, Ordering::Relaxed);
                    }
                    if quiet_since.elapsed() >= BUSY_EVERY {
                        quiet_since = tokio::time::Instant::now();
                        (self.tools.still_busy)();
                    }
                }
            }
        };
        match planned {
            Ok(Ok(())) => {}
            Ok(Err(why)) => return self.leave_for_later(&not_moved(&why)).await,
            Err(e) => return self.leave_for_later(&not_moved(&e.to_string())).await,
        }
        if stuck {
            // Its slot is gone, so another download may be running.
            return self.leave_for_later(LATER_STUCK).await;
        }
        if self.shutdown.is_triggered() {
            return self.leave_for_later(LATER_WRITING).await;
        }
        if !self.may_start_moving().await {
            return self.leave_for_later(LATER_STUCK).await;
        }

        let moved = self.move_in_showing_progress().await;
        let mut end = match moved {
            Ok(Ok(end)) => end,
            Ok(Err(why)) => later(&not_all_moved(&why)),
            Err(e) => later(&not_all_moved(&e.to_string())),
        };
        for line in &end.warnings {
            (self.tools.say)(line);
        }
        let ended = {
            let q = self.queue.lock().await;
            q.ended_outside(&self.attempt)
        };
        if ended.is_some_and(|e| e != EndedOutside::StoppedAsStuck) {
            (self.tools.say)(KEPT_AFTER_CANCEL);
        }
        if self.shutdown.is_triggered() && end.end == End::Later {
            end = StagedEnd::plain(End::Quitting);
        }
        end
    }

    /// The point of no return: `false` when the item ended from outside, else
    /// the files are moved whatever happens to the item afterwards.
    async fn may_start_moving(&self) -> bool {
        let q = self.queue.lock().await;
        if q.ended_outside(&self.attempt).is_some() {
            return false;
        }
        self.kept.store(true, Ordering::SeqCst);
        true
    }

    /// Reads the run folder and the library, makes the plan and saves it.
    fn prepare(
        &self,
        verdicts: &HashMap<PathBuf, SavedVerdict>,
        stop: &AtomicBool,
    ) -> Result<(), String> {
        let mut journal = locked(&self.journal);
        let by_rel: HashMap<PathBuf, SavedVerdict> = verdicts
            .iter()
            .filter_map(|(path, verdict)| {
                let rel = path.strip_prefix(&self.run_dir).ok()?;
                Some((rel.to_path_buf(), *verdict))
            })
            .collect();
        let staged = facts::staged_files(&self.run_dir, &by_rel, stop)
            .map_err(|e| format!("the working folder could not be read: {e}"))?;
        let library = facts::library_files(
            &journal.library_root,
            &self.run_dir,
            &staged,
            &self.search,
            stop,
            &|path| (self.tools.check)(path) == SavedVerdict::Passed,
        );
        if stop.load(Ordering::Relaxed) {
            return Err("it was stopped".into());
        }
        let library = library.unwrap_or_else(|e| {
            // Not "the library is empty": every file then goes in beside
            // whatever is there, and nothing is replaced.
            log::warn!("Staged run {}: {e}", self.run_id);
            Default::default()
        });
        let plan = plan_publish(&PlanInput {
            run_id: self.run_id.clone(),
            staged: staged.clone(),
            library: library.files,
            existing_folders: library.existing_folders,
            overwrite: false,
        });
        set_plan(&mut journal, plan, &staged)?;
        journal.save(&self.records)
    }

    /// [`Self::move_in`] on a thread of its own, showing how far it got.
    async fn move_in_showing_progress(
        self: &Arc<Self>,
    ) -> Result<Result<StagedEnd, String>, tokio::task::JoinError> {
        let me = self.clone();
        let mut job = tokio::task::spawn_blocking(move || me.move_in());
        let mut shown = None;
        let mut quiet_since = tokio::time::Instant::now();
        let result = loop {
            tokio::select! {
                done = &mut job => break done,
                () = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
            // The record is saved after every file.
            let now = RunJournal::load(&self.records, &self.run_id)
                .ok()
                .flatten()
                .map(|j| {
                    let waiting =
                        |f: &&super::journal::FileProgress| f.result == FileResult::Waiting;
                    (
                        j.files.len() - j.files.iter().filter(waiting).count(),
                        j.files.len(),
                    )
                });
            if let Some((done, total)) = now.filter(|n| shown != Some(*n) && n.1 > 0) {
                shown = now;
                quiet_since = tokio::time::Instant::now();
                self.queue.lock().await.set_processing_label_for(
                    &self.attempt,
                    &format!("{MOVING} ({done} of {total})"),
                );
            }
            if quiet_since.elapsed() >= BUSY_EVERY {
                quiet_since = tokio::time::Instant::now();
                (self.tools.still_busy)();
            }
        };
        if matches!(&result, Ok(Ok(_))) {
            self.tell_the_queue().await;
        }
        result
    }

    /// Carries out the saved plan, then brings the records that name the files
    /// up to date. Blocks.
    fn move_in(&self) -> Result<StagedEnd, String> {
        let mut journal = locked(&self.journal);
        let lock = locked(&self.lock);
        let lock = lock.as_ref().ok_or("its lock is gone")?;
        let data_dir = self.tools.data_dir.as_path();
        let hold = HoldWhere::for_library(&journal.library_root, data_dir);
        let replaces = journal.plan.as_ref().is_some_and(|p| {
            p.steps
                .iter()
                .any(|s| matches!(s, Step::ReplaceCover { .. }))
        });
        if replaces {
            if let Err(e) = hold.make() {
                // Then the cover is not replaced; everything else goes in.
                log::warn!("Staged run {}: {e}", self.run_id);
            }
        }
        let machine = machine_id(data_dir)?;
        let result = tag_save::with_publish_save_settings(|save| {
            Publisher {
                store: self.tools.store,
                hold: &hold,
                journal_dir: &self.records,
                machine_id: &machine,
                save,
                cancel: None,
                same_song: &facts::same_song,
                check_now: &|path| (self.tools.check)(path),
                keep_failed: Some(data_dir),
            }
            .run(&mut journal, lock)
        })?;
        let done = match result {
            RunResult::Done(done) => done,
            RunResult::Blocked(Blocked::DriveAway) => return Ok(later(LATER_DRIVE)),
            RunResult::Blocked(why) => return Err(format!("it could not be carried on ({why:?})")),
        };
        let context = after_publish::Context {
            data_dir,
            journal_dir: &self.records,
            machine_id: &machine,
            notes: self.tools.notes,
        };
        let mut warnings = done.kept;
        match after_publish::run(&context, &mut journal, lock) {
            Ok(report) => {
                warnings.extend(report.left);
                warnings.extend(report.notes);
                if !report.retry.is_empty() || report.blocked.is_some() {
                    log::warn!("Staged run {}: {:?}", self.run_id, report.retry);
                    warnings.push(
                        "The files are in your library, but some of MeedyaDL's own records \
                         about them could not be brought up to date."
                            .to_string(),
                    );
                }
            }
            Err(e) => {
                warnings.extend(done.left);
                warnings.push(format!(
                    "The files are in your library, but MeedyaDL's own records about them could \
                     not be brought up to date: {e}"
                ));
            }
        }
        if journal.state == RunState::Publishing {
            warnings.push(
                "Some files could not be moved into your library yet. They are kept in this \
                 download's working folder."
                    .to_string(),
            );
        }
        Ok(StagedEnd {
            end: End::Moved,
            warnings,
        })
    }

    /// Points the queue item at the published files, if it is still this run's
    /// (a retry since then has a working folder of its own).
    async fn tell_the_queue(&self) {
        let place = {
            let journal = locked(&self.journal);
            after_publish::published_place(&journal).map(|p| (p, journal.clone()))
        };
        let mut q = self.queue.lock().await;
        let ours = q.items.iter().any(|i| {
            i.status.id == self.attempt.id && i.staging_run.as_deref() == Some(&*self.run_id)
        });
        if !ours {
            return;
        }
        let finished = place.as_ref().is_some_and(|(_, j)| {
            !matches!(j.state, RunState::ReadyToPublish | RunState::Publishing)
        });
        if let Some(((place, is_dir), journal)) = place.filter(|_| finished) {
            q.set_published_output(&journal.download_id, &journal.staging_dir, &place, is_dir);
        }
        if finished {
            if let Some(item) = q.items.iter_mut().find(|i| i.status.id == self.attempt.id) {
                item.staging_run = None;
                item.run_output = None;
            }
        }
    }

    /// What is done with the files of a download that failed: once nothing is
    /// writing them they are checked like any other, and what passes is moved
    /// in (D-048).
    async fn after_failure<F>(
        self: &Arc<Self>,
        cut_short: bool,
        limit: Duration,
        check: impl FnOnce(RunFiles) -> F,
    ) -> StagedEnd
    where
        F: std::future::Future<Output = HashMap<PathBuf, SavedVerdict>>,
    {
        self.mark_processing(None);
        let in_flight = new_in_flight_writes();
        if let Some(end) = self.wait_for_writers(&in_flight, cut_short, limit).await {
            return end;
        }
        if holds_no_file(&self.run_dir) {
            // Dropping the run removes the empty folder.
            return StagedEnd::plain(End::EndedOutside);
        }
        let verdicts = check(self.run_files()).await;
        let end = self.finish(verdicts).await;
        if end.end == End::Moved {
            (self.tools.say)(FAILED_BUT_MOVED);
        }
        end
    }
}

fn later(why: &str) -> StagedEnd {
    StagedEnd {
        end: End::Later,
        warnings: vec![why.to_string()],
    }
}

fn not_moved(why: &str) -> String {
    format!(
        "Nothing was moved into your library: {why}. The files are kept in this download's working \
         folder."
    )
}

fn not_all_moved(why: &str) -> String {
    format!(
        "Not everything was moved into your library: {why}. The rest is kept in this download's \
         working folder."
    )
}

/// The end of a staged download whose main run failed. As for any failed
/// download the slot is held until its extra formats end (#1432), and here
/// also until what did arrive has been dealt with.
pub(crate) fn finish_failed(
    app: AppHandle,
    run: Arc<Run>,
    guard: Option<ActiveSlotGuard>,
    companions: Option<CompanionTaskHandle>,
) {
    tokio::spawn(async move {
        let (queue, attempt) = (run.queue.clone(), run.attempt.clone());
        let mut cut_short = false;
        if let Some(mut handle) = companions {
            cut_short = wait_for_copies(&queue, &attempt, &mut handle).await != AttemptWait::Done;
        }
        let end = run
            .after_failure(cut_short, writers::WRITERS_WAIT, |files| async {
                check_and_repair(&app, &queue, &attempt, &run.shutdown, files)
                    .await
                    .verdicts
            })
            .await;
        if let Some(guard) = guard {
            guard.disarm();
        }
        if end.end == End::Quitting {
            // The slot stays taken, so nothing else starts.
            return;
        }
        {
            let mut q = queue.lock().await;
            q.add_warnings(&attempt, &end.warnings);
            q.release_slot(&attempt);
        }
        save_queue_to_disk(&app, &queue).await;
        process_queue(app, queue).await;
    });
}

// ============================================================
// Letting go of a run, and throwing one away
// ============================================================

/// What happens to the folder of a run nothing holds any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AtEnd {
    /// An automatic retry carries on in it.
    UsedAgain,
    ThrowAway,
    /// Keep it and say so (an empty one is simply removed).
    Leave,
}

fn at_end(q: &DownloadQueue, attempt: &Attempt, run_id: &str) -> AtEnd {
    match q.ended_outside(attempt) {
        Some(EndedOutside::Cancelled | EndedOutside::Removed) => AtEnd::ThrowAway,
        Some(EndedOutside::Replaced)
            if q.items
                .iter()
                .any(|i| i.status.id == attempt.id && i.staging_run.as_deref() == Some(run_id)) =>
        {
            AtEnd::UsedAgain
        }
        _ => AtEnd::Leave,
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        {
            let mut open = locked(&OPEN_FOLDERS);
            if let Some(at) = open.iter().position(|f| *f == self.run_dir) {
                open.swap_remove(at);
            }
        }
        if self.kept.load(Ordering::SeqCst) || self.shutdown.is_triggered() {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (queue, attempt, shutdown) = (
            self.queue.clone(),
            self.attempt.clone(),
            self.shutdown.clone(),
        );
        let (tools, records) = (self.tools.clone(), self.records.clone());
        let (run_id, run_dir) = (self.run_id.clone(), self.run_dir.clone());
        let lock = locked(&self.lock).take();
        let in_flight = locked(&self.in_flight).take();
        runtime.spawn(async move {
            let Some(lock) = lock else { return };
            let what = at_end(&*queue.lock().await, &attempt, &run_id);
            let empty = holds_no_file(&run_dir);
            match what {
                AtEnd::UsedAgain => return,
                AtEnd::Leave if !empty => {
                    log::warn!("Staged run {run_id} left in {}", run_dir.display());
                    (tools.say)(LEFT_BEHIND);
                    return;
                }
                AtEnd::Leave | AtEnd::ThrowAway => {}
            }
            // GAMDL has exited; anything else that may still be writing goes
            // first.
            let deadline = tokio::time::Instant::now() + writers::WRITERS_WAIT;
            while writers::writers_of(&attempt) > 0
                || in_flight.as_ref().is_some_and(|w| w.try_write().is_err())
            {
                if shutdown.is_triggered() || tokio::time::Instant::now() >= deadline {
                    log::warn!("Staged run {run_id} not removed: something is still writing in it");
                    return;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            if shutdown.is_triggered() {
                return;
            }
            let data_dir = tools.data_dir.clone();
            let only_if_empty = what == AtEnd::Leave;
            let done = tokio::task::spawn_blocking(move || {
                if only_if_empty && !holds_no_file(&run_dir) {
                    return Err("a file appeared in it".to_string());
                }
                discard_run(&data_dir, &records, &lock)
            })
            .await;
            match done {
                Ok(Ok(())) => {
                    if !empty {
                        (tools.say)(THROWN_AWAY);
                    }
                    let mut q = queue.lock().await;
                    if let Some(item) = q.items.iter_mut().find(|i| {
                        i.status.id == attempt.id && i.staging_run.as_deref() == Some(&*run_id)
                    }) {
                        item.staging_run = None;
                        item.run_output = None;
                    }
                }
                Ok(Err(why)) => could_not_discard(&tools, &run_id, &why),
                Err(e) => could_not_discard(&tools, &run_id, &e.to_string()),
            }
        });
    }
}

fn could_not_discard(tools: &Tools, run_id: &str, why: &str) {
    log::warn!("Staged run {run_id} not removed: {why}");
    (tools.say)(&format!(
        "The working folder of this download was not removed: {why}"
    ));
}

/// Whether `dir` holds no file at all. A folder that cannot be read counts as
/// holding one; one that is not there does not.
fn holds_no_file(dir: &Path) -> bool {
    match facts::list_staged(dir, &AtomicBool::new(false)) {
        Ok(files) => files.is_empty(),
        Err(_) => matches!(
            dir.symlink_metadata(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound
        ),
    }
}

/// Throws away the run `lock` is for: its folder with everything in it, then
/// its record. Refused, with nothing changed, unless the record is this
/// computer's, nothing has been moved yet, and the folder is a real folder
/// (not a shortcut) standing directly in one of MeedyaDL's working folders
/// under the run's own name. Can be done again after a stop. Blocks.
fn discard_run(data_dir: &Path, records: &Path, lock: &RunLock) -> Result<(), String> {
    let run_id = lock.run_id();
    let Some(mut journal) = RunJournal::load(records, run_id)? else {
        return Ok(());
    };
    if journal.run_id != run_id || journal.machine_id != machine_id(data_dir)? {
        return Err("it belongs to another copy of MeedyaDL".into());
    }
    let too_late = !matches!(
        journal.state,
        RunState::Downloading
            | RunState::Processing
            | RunState::ReadyToPublish
            | RunState::Discarding
    );
    if too_late || !journal.nothing_moved() {
        return Err("some of its files have already been moved".into());
    }
    let folder = journal.staging_dir.clone();
    let root = [
        journal.library_root.join(STAGING_DIR_NAME),
        data_dir.join("staging"),
    ]
    .into_iter()
    .find(|root| folder.parent() == Some(root.as_path()));
    let Some(root) = root.filter(|_| folder.file_name().is_some_and(|n| n == run_id)) else {
        return Err("its record does not name one of MeedyaDL's working folders".into());
    };
    let there = match folder.symlink_metadata() {
        Ok(meta) if meta.is_dir() && is_real_folder(&root) => true,
        Ok(_) => return Err("its folder is a shortcut to somewhere else".into()),
        // Gone, not only out of reach.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && root.is_dir() => false,
        Err(e) => return Err(format!("its folder could not be reached: {e}")),
    };
    journal.state = RunState::Discarding;
    journal.save(records)?;
    if there {
        // Does not follow shortcuts inside the folder.
        std::fs::remove_dir_all(&folder).map_err(|e| e.to_string())?;
    }
    std::fs::remove_file(RunJournal::path_in(records, run_id)).map_err(|e| e.to_string())
}

/// Throws away the working folders of waiting items that were cancelled or
/// removed ([`DownloadQueue::dropped_runs`]).
pub(crate) async fn discard_dropped(app: &AppHandle, queue: &QueueHandle) {
    let runs = std::mem::take(&mut queue.lock().await.dropped_runs);
    if runs.is_empty() {
        return;
    }
    let shutdown = tauri::Manager::state::<ShutdownSignal>(app).inner().clone();
    let data_dir = crate::utils::platform::get_app_data_dir(app);
    discard_all(&data_dir, runs, &shutdown).await;
}

async fn discard_all(data_dir: &Path, runs: Vec<String>, shutdown: &ShutdownSignal) {
    let records = records_dir(data_dir);
    for run_id in runs {
        let result = match take_lock(&records, &run_id, shutdown).await {
            Ok(Some(lock)) => {
                let (data_dir, records) = (data_dir.to_path_buf(), records.clone());
                tokio::task::spawn_blocking(move || discard_run(&data_dir, &records, &lock))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()))
            }
            Ok(None) => Err("it is still in use".to_string()),
            Err(e) => Err(e),
        };
        if let Err(why) = result {
            log::warn!("Staged run {run_id} not removed: {why}");
        }
    }
}

#[cfg(test)]
mod tests;
