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
// What an unfinished run needs at the next start is in `recover`, which shares
// [`make_plan`], [`carry_out`] and [`discard_run`] with this file.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use meedya_core::metadata::check::{CheckDepths, CheckRequest};
use tauri::AppHandle;

use super::super::checking::{check_and_repair, verdict_of, RunFiles};
use super::super::enrichment::links_are_single_song;
use super::super::lyrics_steps::{new_in_flight_writes, InFlightWrites};
use super::super::run_folder::RunFolder;
use super::super::{
    find_owned, load_settings_for_queue, process_queue, save_queue_to_disk, wait_for_copies,
    ActiveSlotGuard, Attempt, AttemptWait, CompanionTaskHandle, DownloadQueue, EndedOutside,
    QueueHandle, QueueItem, ShutdownSignal,
};
use super::album_loudness::{self, Halt};
use super::choice::{staging_choice, PlaceFacts, RunPlace, STAGING_ROUTE_READY};
use super::journal::{
    forget_cancelled, forget_loudness_unwanted, identity_or_unknown, machine_id, new_run_id,
    note_cancelled, note_loudness_unwanted, records_dir, Blocked, FileResult, RunJournal, RunLock,
    RunState, RUN_JOURNAL_VERSION,
};
use super::plan::{plan_publish, PlanInput, PublishPlan, SavedVerdict, StagedFile, Step};
use super::publish::{set_plan, Publisher, RunResult};
use super::{after_publish, facts, writers};
use crate::models::download::DownloadState;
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
const PART_KEPT_AFTER_CANCEL: &str =
    "This download was cancelled while its files were being moved \
     into your library. The files that had already been moved were kept.";
const LEFT_BEHIND: &str = "The files this earlier attempt had downloaded are kept in its working \
     folder. Nothing was moved into your library or deleted.";
const LEFT_BEHIND_PART: &str = "An earlier attempt at this download had begun moving its files \
     into your library. Any it had not moved yet are kept in its working folder.";
const LEFT_BEHIND_CANCELLED: &str = "An earlier attempt at this download was cancelled. Some of \
     its unfinished files may still be in its working folder.";
const LEFT_BEHIND_UNKNOWN: &str = "Any files an earlier attempt at this download had saved are \
     kept in its working folder.";
const THROWN_AWAY: &str =
    "The unfinished files of this cancelled download were removed. Your library was not changed.";
const FAILED_BUT_MOVED: &str =
    "Files that arrived before this download failed were moved into your library.";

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
    /// `None` while album loudness is switched off.
    pub loudness: Option<album_loudness::AlbumGain>,
}

impl Tools {
    fn of(app: &AppHandle, download_id: &str) -> Self {
        let (say_app, say_id) = (app.clone(), download_id.to_string());
        let (busy_app, busy_id) = (app.clone(), download_id.to_string());
        Self {
            data_dir: crate::utils::platform::get_app_data_dir(app),
            store: held_files::store(app),
            notes: tag_save::notes_store(),
            say: Box::new(move |line| emit_download_log(&say_app, &say_id, line)),
            still_busy: Box::new(move || {
                emit_verbose_download_log(&busy_app, &busy_id, "Still moving files…");
            }),
            check: check_at(app, CheckDepths::STANDARD, None),
            loudness: album_loudness::AlbumGain::of(app, &load_settings_for_queue(app)),
        }
    }
}

/// A check of one file at `depths`. Without FFmpeg nothing is fully checked.
/// `cancel` ends a check that is going on.
pub(super) fn check_at(
    app: &AppHandle,
    depths: CheckDepths,
    cancel: Option<Arc<AtomicBool>>,
) -> Box<dyn Fn(&Path) -> SavedVerdict + Send + Sync> {
    let checker = crate::services::download_check::ffmpeg_checker(app);
    Box::new(move |path| {
        let expect = crate::services::download_check::expect_for(path, None);
        let (Some(checker), Some(expect)) = (&checker, expect) else {
            return SavedVerdict::NotFullyChecked;
        };
        verdict_of(&checker.check(&CheckRequest {
            path,
            expect,
            depths,
            cancel: cancel.as_deref(),
        }))
    })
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
    let windows = cfg!(windows);
    begin_with(true, windows, tools, &settings, start, folder, |asked| {
        RunFolder::resolve(app, asked)
    })
    .await
}

/// [`begin`] with "is the route ready?", "do Windows' limits on the length of
/// a path apply?" and the app's side passed in.
/// `resolve` works out the folder for the options a download was asked for
/// with.
pub(super) async fn begin_with(
    ready: bool,
    windows: bool,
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
        windows,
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
            if let Some(id) = &earlier {
                say_left_behind(&tools, &records, id).await;
                point_at(&start, &records, &folder, None).await;
                let to = folder.dir_text().map(str::to_string);
                start.options.output_path.clone_from(&to);
                start.companions.output_path = to;
            }
            return (Ok(folder), None);
        }
    };

    if let Some(id) = earlier.filter(|id| *id != journal.run_id) {
        say_left_behind(&tools, &records, &id).await;
    }
    let folder = folder.staged(&choice, &journal.run_id);
    if let Some(note) = choice.as_ref().ok().filter(|p| !p.note.is_empty()) {
        (tools.say)(&note.note);
    }
    point_at(&start, &records, &folder, Some(&journal.run_id)).await;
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
async fn point_at(start: &Start<'_>, records: &Path, folder: &RunFolder, run_id: Option<&str>) {
    let mut q = start.queue.lock().await;
    q.staged_runs.records = Some(records.to_path_buf());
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

/// Says what became of an earlier attempt's files that this one does not use.
async fn say_left_behind(tools: &Tools, records: &Path, run_id: &str) {
    let (records, run_id) = (records.to_path_buf(), run_id.to_string());
    let record = tokio::task::spawn_blocking(move || RunJournal::load(&records, &run_id)).await;
    let record = record.ok().and_then(Result::ok).flatten();
    if let Some(line) = left_behind_line(record.as_ref()) {
        (tools.say)(line);
    }
}

/// What can truly be said of a run left behind, by its record. `None` when
/// everything went into the library.
fn left_behind_line(record: Option<&RunJournal>) -> Option<&'static str> {
    let Some(record) = record else {
        return Some(LEFT_BEHIND_UNKNOWN);
    };
    match record.state {
        RunState::Published => None,
        RunState::Discarding => Some(LEFT_BEHIND_CANCELLED),
        RunState::Downloading | RunState::Processing | RunState::ReadyToPublish
            if record.nothing_moved() =>
        {
            Some(LEFT_BEHIND)
        }
        _ => Some(LEFT_BEHIND_PART),
    }
}

/// The record and lock of the run this download goes on in: the one an
/// automatic retry already has, if it was still downloading, else a new one.
async fn open_run(
    tools: &Tools,
    records: &Path,
    place: &RunPlace,
    start: &Start<'_>,
    earlier: Option<&str>,
) -> Result<(RunJournal, RunLock), String> {
    let rewritten = {
        let q = start.queue.lock().await;
        let item = q.items.iter().find(|i| i.status.id == start.attempt.id);
        item.is_some_and(|i| i.request.urls_rewritten)
    };
    let wanted = NewRun {
        data_dir: tools.data_dir.clone(),
        records: records.to_path_buf(),
        staging_dir: place.staging_dir.clone(),
        library: place.library.clone(),
        download_id: start.attempt.id.clone(),
        links: start.urls.to_vec(),
        single_song: links_are_single_song(start.urls, rewritten),
    };
    if let Some(id) = earlier {
        if wanted.usable(id).await?.is_some() {
            if let Some(lock) = take_lock(records, id, start.shutdown).await? {
                // Read again now that nobody else can change it.
                if let Some(journal) = wanted.usable(id).await? {
                    return Ok((journal, lock));
                }
            }
        }
    }
    tokio::task::spawn_blocking(move || wanted.make())
        .await
        .map_err(|e| e.to_string())?
}

/// What a new run is made from. Its disk work runs on a blocking thread, as
/// the library may be on a slow network drive.
#[derive(Clone)]
struct NewRun {
    data_dir: PathBuf,
    records: PathBuf,
    staging_dir: PathBuf,
    library: PathBuf,
    download_id: String,
    links: Vec<String>,
    single_song: bool,
}

impl NewRun {
    /// The record of the earlier run `id`, if this download can go on in it.
    async fn usable(&self, id: &str) -> Result<Option<RunJournal>, String> {
        let (me, id) = (self.clone(), id.to_string());
        tokio::task::spawn_blocking(move || {
            let machine_id = machine_id(&me.data_dir)?;
            let record = RunJournal::load(&me.records, &id).ok().flatten();
            Ok(record.filter(|j| {
                j.state == RunState::Downloading
                    && j.machine_id == machine_id
                    && j.download_id == me.download_id
                    && j.staging_dir == me.staging_dir.join(&id)
                    && j.library_root == me.library
                    && j.library_identity == identity_or_unknown(&me.library)
                    && is_real_folder(&j.staging_dir)
            }))
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Makes the run. The record is saved before the folder is made. Blocks.
    fn make(self) -> Result<(RunJournal, RunLock), String> {
        let machine_id = machine_id(&self.data_dir)?;
        let run_id = new_run_id(&self.records, &self.staging_dir)?;
        let lock = RunLock::try_take(&self.records, &run_id)?
            .ok_or("another copy of MeedyaDL is using the same working folder")?;
        let mut journal = RunJournal {
            version: RUN_JOURNAL_VERSION,
            machine_id,
            download_id: self.download_id,
            links: self.links,
            single_song: self.single_song,
            history_id: None,
            first_started_at: SystemTime::now(),
            staging_dir: self.staging_dir.join(&run_id),
            library_identity: identity_or_unknown(&self.library),
            library_root: self.library,
            same_drive: false,
            state: RunState::Downloading,
            plan: None,
            files: Vec::new(),
            records_updated: false,
            check_tries: 0,
            loudness_covered: 0,
            run_id,
        };
        journal.save(&self.records)?;
        let made = write_markers(&self.staging_dir).and_then(|()| {
            if !is_real_folder(&self.staging_dir) {
                return Err("the working folder is a shortcut to somewhere else".to_string());
            }
            std::fs::create_dir(&journal.staging_dir)
                .map_err(|e| format!("the working folder could not be made: {e}"))
        });
        if let Err(why) = made {
            // Nothing was put anywhere, so the record says nothing of use.
            let _ = std::fs::remove_file(RunJournal::path_in(&self.records, &journal.run_id));
            return Err(why);
        }
        // What this tells is wanted at a later start, if the drive has another
        // number by then.
        journal.same_drive = journal.library_identity != (0, 0)
            && identity_or_unknown(&journal.staging_dir).0 == journal.library_identity.0;
        if journal.same_drive {
            journal.save(&self.records)?;
        }
        Ok((journal, lock))
    }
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
    pub(crate) async fn mark_processing(self: &Arc<Self>, history_id: Option<&str>) {
        let (me, history_id) = (self.clone(), history_id.map(str::to_string));
        let saved = tokio::task::spawn_blocking(move || {
            let mut journal = locked(&me.journal);
            journal.state = RunState::Processing;
            if history_id.is_some() {
                journal.history_id = history_id;
            }
            journal.save(&me.records)
        })
        .await;
        if let Err(e) = saved.map_err(|e| e.to_string()).and_then(|saved| saved) {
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
            let mut q = self.queue.lock().await;
            if !matches!(
                q.ended_outside(&self.attempt),
                None | Some(EndedOutside::StoppedAsStuck)
            ) {
                return StagedEnd::plain(End::EndedOutside);
            }
            self.keep(&mut q);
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

        self.move_and_tell().await
    }

    /// The move itself, and what the person is told of it.
    async fn move_and_tell(self: &Arc<Self>) -> StagedEnd {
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
            let whole = end.end == End::Moved && self.everything_moved();
            (self.tools.say)(if whole {
                KEPT_AFTER_CANCEL
            } else {
                PART_KEPT_AFTER_CANCEL
            });
        }
        if self.shutdown.is_triggered() && end.end == End::Later {
            end = StagedEnd::plain(End::Quitting);
        }
        end
    }

    /// Whether the whole plan was carried out.
    fn everything_moved(&self) -> bool {
        let state = locked(&self.journal).state;
        !matches!(state, RunState::ReadyToPublish | RunState::Publishing)
    }

    /// Whether any file of this run went into the library.
    fn something_moved(&self) -> bool {
        let journal = locked(&self.journal);
        let mut files = journal.files.iter();
        files.any(|f| matches!(f.result, FileResult::Moved { .. }))
    }

    /// The point of no return: `false` when the item ended from outside, else
    /// the files are moved whatever happens to the item afterwards.
    async fn may_start_moving(&self) -> bool {
        let mut q = self.queue.lock().await;
        if q.ended_outside(&self.attempt).is_some() {
            return false;
        }
        self.keep(&mut q);
        true
    }

    /// From here on the files are kept, whatever happens to the item. Under
    /// the queue's lock, so that no cancel can come in between.
    fn keep(&self, q: &mut DownloadQueue) {
        self.kept.store(true, Ordering::SeqCst);
        q.staged_runs.kept.insert(self.run_id.clone());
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
        let plan = make_plan(&self.tools, &journal, &staged, &self.search, stop)?;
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
        carry_out(
            &self.tools,
            &self.records,
            &mut journal,
            lock,
            None,
            &|| self.halt_loudness(),
        )
    }

    /// The files are moved whatever happens to the item, but no older song is
    /// measured and rewritten for a download the person stopped.
    fn halt_loudness(&self) -> Halt {
        // The queue is asked first: closing does not undo a cancel.
        let mut ended = None;
        // Not `blocking_lock`: this is also asked from inside the runtime.
        for _ in 0..200 {
            if let Ok(q) = self.queue.try_lock() {
                ended = q.ended_outside(&self.attempt);
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        match ended {
            Some(EndedOutside::Cancelled | EndedOutside::Removed) => Halt::Never,
            // A retry of a stuck item does not take back what was asked for.
            // A cancel that reads as replaced here (of a stuck item, or with a
            // retry after it) is known by its note, which `album_loudness`
            // reads.
            Some(EndedOutside::Replaced | EndedOutside::StoppedAsStuck) => Halt::Later,
            None if self.shutdown.is_triggered() => Halt::Later,
            None => Halt::No,
        }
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
        self.mark_processing(None).await;
        let in_flight = new_in_flight_writes();
        if let Some(end) = self.wait_for_writers(&in_flight, cut_short, limit).await {
            return end;
        }
        if holds_no_file_now(&self.run_dir).await {
            // Dropping the run removes the empty folder.
            return StagedEnd::plain(End::EndedOutside);
        }
        let verdicts = check(self.run_files()).await;
        let end = self.finish(verdicts).await;
        if end.end == End::Moved && self.something_moved() {
            (self.tools.say)(FAILED_BUT_MOVED);
        }
        end
    }
}

/// The plan for `staged`, from fresh facts of the library. Blocks.
pub(super) fn make_plan(
    tools: &Tools,
    journal: &RunJournal,
    staged: &[StagedFile],
    search: &AlbumSearch,
    stop: &AtomicBool,
) -> Result<PublishPlan, String> {
    let library = facts::library_files(
        &journal.library_root,
        &journal.staging_dir,
        staged,
        search,
        stop,
        &|path| (tools.check)(path) == SavedVerdict::Passed,
    );
    if stop.load(Ordering::Relaxed) {
        return Err("it was stopped".into());
    }
    let library = library.unwrap_or_else(|e| {
        // Not "the library is empty": every file then goes in beside
        // whatever is there, and nothing is replaced.
        log::warn!("Staged run {}: {e}", journal.run_id);
        Default::default()
    });
    Ok(plan_publish(&PlanInput {
        run_id: journal.run_id.clone(),
        staged: staged.to_vec(),
        library: library.files,
        existing_folders: library.existing_folders,
        overwrite: false,
    }))
}

/// Carries out the saved plan, then brings the records that name the files up
/// to date. Once `cancel` is set no other file is begun. Blocks.
pub(super) fn carry_out(
    tools: &Tools,
    records: &Path,
    journal: &mut RunJournal,
    lock: &RunLock,
    cancel: Option<&AtomicBool>,
    halt_loudness: &dyn Fn() -> Halt,
) -> Result<StagedEnd, String> {
    let data_dir = tools.data_dir.as_path();
    let hold = HoldWhere::for_library(&journal.library_root, data_dir);
    let replaces = journal.plan.as_ref().is_some_and(|p| {
        p.steps
            .iter()
            .any(|s| matches!(s, Step::ReplaceCover { .. }))
    });
    if replaces {
        if let Err(e) = hold.make() {
            // Then the cover is not replaced; everything else goes in.
            log::warn!("Staged run {}: {e}", journal.run_id);
        }
    }
    let machine = machine_id(data_dir)?;
    let result = tag_save::with_publish_save_settings(|save| {
        Publisher {
            store: tools.store,
            hold: &hold,
            journal_dir: records,
            machine_id: &machine,
            save,
            cancel,
            same_song: &facts::same_song,
            check_now: &|path| (tools.check)(path),
            keep_failed: Some(data_dir),
        }
        .run(journal, lock)
    })?;
    let done = match result {
        RunResult::Done(done) => done,
        RunResult::Blocked(Blocked::DriveAway) => return Ok(later(LATER_DRIVE)),
        RunResult::Blocked(Blocked::Cancelled) => return Ok(StagedEnd::plain(End::Quitting)),
        RunResult::Blocked(why) => return Err(format!("it could not be carried on ({why:?})")),
    };
    let context = after_publish::Context {
        data_dir,
        journal_dir: records,
        machine_id: &machine,
        notes: tools.notes,
    };
    let mut warnings = done.kept;
    match after_publish::run(&context, journal, lock) {
        Ok(report) => {
            warnings.extend(report.left);
            warnings.extend(report.notes);
            if !report.retry.is_empty() || report.blocked.is_some() {
                log::warn!("Staged run {}: {:?}", journal.run_id, report.retry);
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
    // An unfinished one needs nothing here: the record stays for the next start.
    warnings.extend(album_loudness::run(tools, records, journal, lock, halt_loudness).lines);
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

fn at_end(q: &mut DownloadQueue, attempt: &Attempt, run_id: &str) -> AtEnd {
    let item = q
        .items
        .iter()
        .find(|i| i.status.id == attempt.id && i.staging_run.as_deref() == Some(run_id));
    let Some(item) = item else {
        // Removed, or given another folder. Only a cancel is a reason to throw
        // away what had arrived.
        return if q.staged_runs.cancelled.remove(run_id) {
            AtEnd::ThrowAway
        } else {
            AtEnd::Leave
        };
    };
    match item.status.state {
        DownloadState::Cancelled if q.staged_runs.may_throw_away(run_id) => AtEnd::ThrowAway,
        DownloadState::Queued | DownloadState::Downloading | DownloadState::Processing
            if item.attempt != attempt.number =>
        {
            AtEnd::UsedAgain
        }
        _ => AtEnd::Leave,
    }
}

/// What the queue remembers about working folders whose item is cancelled or
/// removed. A folder is thrown away only for a download that was cancelled, or
/// removed while it waited, and that had never been marked failed: a failed
/// download has told the person that its files are kept.
#[derive(Debug, Default)]
pub(crate) struct StagedRuns {
    /// Runs of a waiting or running item whose download had failed before, or
    /// for which that is not known.
    failed: HashSet<String>,
    /// Runs whose files the person is told are kept. A later cancel, or
    /// clearing the item away, must not undo that, now or at the next start.
    kept: HashSet<String>,
    /// Runs to throw away once nothing holds them.
    cancelled: HashSet<String>,
    /// Runs nothing holds, or will hold again.
    dropped: Vec<LetGo>,
    /// Where a cancel is noted. Known once a download has a working folder.
    records: Option<PathBuf>,
    /// The runs the saved queue named for its items at this start, whether or
    /// not the items go on in them.
    from_last_time: HashSet<String>,
}

/// One entry of [`StagedRuns::dropped`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct LetGo {
    download_id: String,
    run_id: String,
    throw_away: bool,
}

impl StagedRuns {
    /// The item was shown as failed, and MeedyaDL is about to queue it again
    /// in the same folder. (A failed item needs no note while its state says
    /// so.)
    pub(crate) fn note_failed(&mut self, item: &QueueItem) {
        self.failed.extend(item.staging_run.clone());
    }

    /// The item was cancelled while its run was going on. The run throws its
    /// folder away once it has stopped; this note is for the next start, should
    /// it not get that far.
    pub(crate) fn note_cancelled(&self, item: &QueueItem) {
        if let Some(run_id) = item.staging_run.as_deref() {
            if self.may_throw_away(run_id) {
                self.write_note(run_id);
            }
        }
        self.note_no_loudness(item);
    }

    /// The person cancelled or removed the download of `item`: no older song is
    /// measured for this run. One gap, accepted: a song that failed its check
    /// is kept under its own record, and if it passes at a later start the
    /// album is measured then, as for any newly added song.
    pub(crate) fn note_no_loudness(&self, item: &QueueItem) {
        let (Some(records), Some(run_id)) = (&self.records, item.staging_run.as_deref()) else {
            return;
        };
        if let Err(e) = note_loudness_unwanted(records, run_id) {
            log::warn!("Staged run {run_id}: its cancel could not be noted: {e}");
        }
    }

    fn may_throw_away(&self, run_id: &str) -> bool {
        !self.failed.contains(run_id) && !self.kept.contains(run_id)
    }

    fn write_note(&self, run_id: &str) {
        let Some(records) = &self.records else {
            return;
        };
        if let Err(e) = note_cancelled(records, run_id) {
            log::warn!("Staged run {run_id}: its cancel could not be noted: {e}");
        }
    }

    /// A cancelled item, or a removed one that had not failed, gives up its
    /// folder. `waiting`: no run of it was going on.
    pub(crate) fn let_go(&mut self, item: &mut QueueItem, waiting: bool) {
        self.note_no_loudness(item);
        let Some(run_id) = item.staging_run.take() else {
            return;
        };
        let throw_away = self.may_throw_away(&run_id);
        if throw_away {
            self.write_note(&run_id);
            self.cancelled.insert(run_id.clone());
        }
        if waiting {
            self.dropped.push(LetGo {
                download_id: item.status.id.clone(),
                run_id,
                throw_away,
            });
        }
    }

    /// The item is about to be removed from the queue, if its state allows it.
    pub(crate) fn removed(&mut self, item: &mut QueueItem) {
        match item.status.state {
            DownloadState::Queued => self.let_go(item, true),
            DownloadState::Cancelled => self.let_go(item, false),
            // Its run may still be going.
            DownloadState::Error if item.stalled_attempt.is_some() => self.note_no_loudness(item),
            _ => {}
        }
    }

    /// The working folder of an item read from the saved queue. Forgotten
    /// while the route is off: the item then goes the usual way, and the
    /// folder and its record stay. Whether the download had failed is not
    /// saved, so the folder is never thrown away for a cancel.
    pub(crate) fn restored(&mut self, run_id: Option<String>) -> Option<String> {
        self.restored_when(STAGING_ROUTE_READY, run_id)
    }

    fn restored_when(&mut self, ready: bool, run_id: Option<String>) -> Option<String> {
        self.from_last_time.extend(run_id.clone());
        let run_id = run_id.filter(|_| ready);
        self.failed.extend(run_id.clone());
        run_id
    }

    /// Whether the saved queue named this run for one of its items.
    pub(super) fn was_named_last_time(&self, run_id: &str) -> bool {
        self.from_last_time.contains(run_id)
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
            let what = {
                let mut q = queue.lock().await;
                let what = at_end(&mut q, &attempt, &run_id);
                if what == AtEnd::Leave {
                    q.staged_runs.kept.insert(run_id.clone());
                }
                what
            };
            if what != AtEnd::ThrowAway {
                // Cancelled, but wanted again since.
                forget_cancelled(&records, &run_id);
            }
            let empty = holds_no_file_now(&run_dir).await;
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
                let done = if only_if_empty && !holds_no_file(&run_dir) {
                    Err("a file appeared in it".to_string())
                } else {
                    discard_run(&data_dir, &records, &lock)
                };
                // Handed back, so the outcome is said before the run is let go.
                (done, lock)
            })
            .await;
            let (done, lock) = match done {
                Ok((done, lock)) => (Ok(done), Some(lock)),
                Err(e) => (Err(e), None),
            };
            match done {
                Ok(Ok(())) => {
                    if !empty {
                        (tools.say)(THROWN_AWAY);
                    }
                    // Never held while waiting for the queue.
                    drop(lock);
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
pub(super) fn holds_no_file(dir: &Path) -> bool {
    match facts::list_staged(dir, &AtomicBool::new(false)) {
        Ok(files) => files.is_empty(),
        Err(_) => matches!(
            dir.symlink_metadata(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound
        ),
    }
}

/// [`holds_no_file`] on a blocking thread: the folder may be on a slow drive.
async fn holds_no_file_now(dir: &Path) -> bool {
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || holds_no_file(&dir))
        .await
        .unwrap_or(false)
}

/// Throws away the run `lock` is for: its folder with everything in it, then
/// its record. Refused, with nothing changed, unless the record is this
/// computer's, nothing has been moved yet, and the folder is a real folder
/// (not a shortcut) standing directly in one of MeedyaDL's working folders
/// under the run's own name. Can be done again after a stop. Blocks.
pub(super) fn discard_run(data_dir: &Path, records: &Path, lock: &RunLock) -> Result<(), String> {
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
        // Gone, not only out of reach. The working folder around it may have
        // been removed too.
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && (root.is_dir() || journal.run_folder_gone_from(data_dir)) =>
        {
            false
        }
        Err(e) => return Err(format!("its folder could not be reached: {e}")),
    };
    journal.state = RunState::Discarding;
    journal.save(records)?;
    if there {
        // Does not follow shortcuts inside the folder.
        std::fs::remove_dir_all(&folder).map_err(|e| e.to_string())?;
    }
    std::fs::remove_file(RunJournal::path_in(records, run_id)).map_err(|e| e.to_string())?;
    forget_cancelled(records, run_id);
    forget_loudness_unwanted(records, run_id);
    Ok(())
}

/// Deals with the working folders of waiting items that were cancelled or
/// removed ([`StagedRuns`]), in the background: a folder may still be held for
/// a while, and the queue must not wait for it.
pub(crate) async fn discard_dropped(app: &AppHandle, queue: &QueueHandle) {
    let runs = std::mem::take(&mut queue.lock().await.staged_runs.dropped);
    if runs.is_empty() {
        return;
    }
    let shutdown = tauri::Manager::state::<ShutdownSignal>(app).inner().clone();
    let data_dir = crate::utils::platform::get_app_data_dir(app);
    let app = app.clone();
    tokio::spawn(async move {
        let say = |id: &str, line: &str| emit_download_log(&app, id, line);
        discard_all(&data_dir, runs, &shutdown, &say).await;
    });
}

async fn discard_all(
    data_dir: &Path,
    runs: Vec<LetGo>,
    shutdown: &ShutdownSignal,
    say: &(dyn Fn(&str, &str) + Send + Sync),
) {
    let records = records_dir(data_dir);
    for LetGo {
        download_id,
        run_id,
        throw_away,
    } in runs
    {
        if !throw_away {
            say(&download_id, LEFT_BEHIND_UNKNOWN);
            continue;
        }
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
