// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Paths are compared as paths, never as text: Windows joins with "\".

use super::*;
use crate::models::download::{DownloadRequest, DownloadState};
use crate::services::download_queue::staging::journal::Recovery;
use crate::services::download_queue::{new_queue_handle, QueueItem};
use crate::services::held_files::RECORDS_FILE;
use crate::services::metadata_tag_service::test_support::minimal_alac;
use meedya_core::metadata::{publish as pubs, SaveSettings};
use std::sync::atomic::AtomicUsize;

const URL: &str = "https://music.apple.com/us/album/x/1";
const SHORT: Duration = Duration::from_millis(80);

struct Rig {
    dir: tempfile::TempDir,
    queue: QueueHandle,
    shutdown: ShutdownSignal,
    settings: AppSettings,
    /// The link the download is for.
    link: &'static str,
    /// Songs measured for the album loudness; `None` switches that off.
    measured: Option<Arc<AtomicUsize>>,
    /// Whether Windows' limits on the length of a path apply. Off on every
    /// computer: the temporary folder of a Windows test computer is itself too
    /// long for them.
    windows: bool,
    said: Arc<Mutex<Vec<String>>>,
    store: &'static WriteStore,
    notes: &'static Store,
}

/// What a download that has begun holds.
struct Begun {
    attempt: Attempt,
    options: GamdlOptions,
    companions: GamdlOptions,
    folder: RunFolder,
    run: Option<Arc<Run>>,
}

impl Begun {
    fn run(&self) -> &Arc<Run> {
        self.run.as_ref().expect("staged")
    }
    fn id(&self) -> String {
        self.run().run_id.clone()
    }
    fn dir(&self) -> PathBuf {
        self.run().run_dir.clone()
    }
}

impl Rig {
    async fn new() -> Self {
        Self::new_in(tempfile::tempdir().unwrap()).await
    }

    async fn new_in(dir: tempfile::TempDir) -> Self {
        for d in ["lib", "data"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        let store: &'static WriteStore = Box::leak(Box::new(WriteStore::new(
            dir.path().join("data").join(RECORDS_FILE),
        )));
        // The shared library insists on recovery before the first publish.
        let _ = pubs::recover_all(
            &SaveSettings::default(),
            store,
            &held_files::recovery_settings(store),
        );
        let notes = Box::leak(Box::new(Store::at(&dir.path().join("notes"))));
        let rig = Self {
            queue: new_queue_handle(),
            shutdown: ShutdownSignal::new(),
            settings: AppSettings {
                staging_enabled: true,
                ..Default::default()
            },
            link: URL,
            measured: None,
            windows: false,
            said: Arc::default(),
            store,
            notes,
            dir,
        };
        {
            let mut q = rig.queue.lock().await;
            // The slots are not what these tests are about.
            q.max_concurrent = 10;
            q.enqueue(
                DownloadRequest {
                    urls: vec![URL.to_string()],
                    ..Default::default()
                },
                &rig.saved_settings(),
            );
        }
        rig
    }

    fn lib(&self) -> PathBuf {
        self.dir.path().join("lib")
    }
    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }
    fn records(&self) -> PathBuf {
        records_dir(&self.data())
    }
    fn saved_settings(&self) -> AppSettings {
        AppSettings {
            output_path: self.lib().to_string_lossy().into_owned(),
            ..Default::default()
        }
    }

    fn tools(&self) -> Tools {
        let said = self.said.clone();
        Tools {
            data_dir: self.data(),
            store: self.store,
            notes: self.notes,
            say: Box::new(move |line| locked(&said).push(line.to_string())),
            still_busy: Box::new(|| {}),
            check: Box::new(|_| SavedVerdict::Passed),
            loudness: self
                .measured
                .clone()
                .map(|count| album_loudness::AlbumGain {
                    reference_level: -18.0,
                    prevent_clipping: false,
                    measure: Box::new(move |_, _| {
                        count.fetch_add(1, Ordering::SeqCst);
                        Ok((-12.0, 0.5))
                    }),
                    cloud_only: Box::new(|_| false),
                }),
        }
    }

    fn said(&self, line: &str) -> bool {
        locked(&self.said).iter().any(|l| l.contains(line))
    }

    /// Starts the next waiting item, as the queue does.
    async fn begin(&self) -> Begun {
        self.begin_when(true).await
    }

    async fn begin_when(&self, ready: bool) -> Begun {
        let (attempt, mut options) = {
            let mut q = self.queue.lock().await;
            let attempt = q.next_pending().expect("an item waits").attempt;
            (attempt, q.items[0].merged_options.clone())
        };
        let mut companions = options.clone();
        let lib = self.lib();
        let folder = RunFolder::choose(options.output_path.as_deref(), lib.to_str(), || None);
        let (folder, run) = begin_with(
            ready,
            self.windows,
            self.tools(),
            &self.settings,
            Start {
                queue: &self.queue,
                attempt: &attempt,
                shutdown: &self.shutdown,
                apple_music: true,
                urls: &[self.link.to_string()],
                options: &mut options,
                companions: &mut companions,
            },
            folder,
            |_| RunFolder::choose(None, lib.to_str(), || None),
        )
        .await;
        Begun {
            attempt,
            options,
            companions,
            folder: folder.unwrap(),
            run,
        }
    }

    async fn item<T>(&self, read: impl FnOnce(&QueueItem) -> T) -> T {
        read(&self.queue.lock().await.items[0])
    }

    async fn processing(&self, begun: &Begun) {
        self.queue.lock().await.set_processing(&begun.attempt);
        begun.run().mark_processing(Some("h1")).await;
    }

    fn record(&self, run_id: &str) -> Option<RunJournal> {
        RunJournal::load(&self.records(), run_id).unwrap()
    }

    async fn discard(&self, runs: Vec<LetGo>) {
        let said = self.said.clone();
        let say = move |_: &str, line: &str| locked(&said).push(line.to_string());
        discard_all(&self.data(), runs, &self.shutdown, &say).await;
    }

    /// Waits until the background end of a dropped run has let go of it.
    async fn settled(&self, run_id: &str) {
        // It holds the lock from the moment the run is dropped.
        let lock = take_lock(&self.records(), run_id, &ShutdownSignal::new()).await;
        assert!(lock.unwrap().is_some());
    }
}

fn put(dir: &Path, rel: &str, text: &str) -> PathBuf {
    let path = rel
        .split('/')
        .fold(dir.to_path_buf(), |p, part| p.join(part));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    path
}

fn passed(paths: &[&PathBuf]) -> HashMap<PathBuf, SavedVerdict> {
    paths
        .iter()
        .map(|p| ((*p).clone(), SavedVerdict::Passed))
        .collect()
}

/// Every file under `dir`.
fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.path().is_dir() {
            out.extend(walk(&entry.path()));
        } else {
            out.push(entry.path());
        }
    }
    out
}

// ------------------------------------------------------------
// Start
// ------------------------------------------------------------

#[tokio::test]
async fn with_the_route_off_nothing_changes_and_nothing_is_written() {
    // The setting is on; only "ready" is not. That is what the app passes.
    const { assert!(!STAGING_ROUTE_READY) };
    let rig = Rig::new().await;
    let plain = rig.item(|i| i.merged_options.to_cli_args()).await;
    let begun = rig.begin_when(STAGING_ROUTE_READY).await;
    assert!(begun.run.is_none());
    assert!(!begun.folder.is_staged());
    assert_eq!(begun.folder.dir, rig.lib());
    assert_eq!(begun.options.to_cli_args(), plain);
    assert_eq!(begun.companions.to_cli_args(), plain);
    let marks = rig
        .item(|i| (i.staging_run.clone(), i.run_output.clone()))
        .await;
    assert_eq!(marks, (None, None));
    assert!(!rig.records().exists());
    assert_eq!(std::fs::read_dir(rig.lib()).unwrap().count(), 0);
    assert!(locked(&rig.said).is_empty());

    // Ready but switched off is the same.
    let mut rig = Rig::new().await;
    rig.settings.staging_enabled = false;
    assert!(rig.begin().await.run.is_none());
    assert!(!rig.records().exists());
    assert!(locked(&rig.said).is_empty());
}

/// A library whose folder names leave too little room keeps the ordinary route
/// on Windows, and only there.
#[tokio::test]
async fn a_long_library_folder_is_not_staged_on_windows() {
    for windows in [true, false] {
        let long = tempfile::Builder::new().prefix(&"m".repeat(60)).tempdir();
        let mut rig = Rig::new_in(long.unwrap()).await;
        rig.windows = windows;
        let begun = rig.begin().await;
        assert_eq!(begun.run.is_none(), windows);
        assert_eq!(rig.said("too long for Windows"), windows);
        if windows {
            assert_eq!(begun.folder.dir, rig.lib());
            assert!(!rig.lib().join(STAGING_DIR_NAME).exists());
        }
    }
}

/// The app applies the rule on Windows.
#[test]
fn the_app_passes_in_whether_it_runs_on_windows() {
    let live = include_str!("../live.rs");
    let body = live.split("pub(crate) async fn begin(").nth(1).unwrap();
    assert!(body.contains("let windows = cfg!(windows);\n    begin_with(true, windows, "));
}

/// The app itself asks nothing and reads nothing while the route is off.
#[test]
fn the_apps_own_start_returns_before_it_looks_at_anything() {
    let live = include_str!("../live.rs");
    let body = live.split("pub(crate) async fn begin(").nth(1).unwrap();
    let gate = body.find("if !STAGING_ROUTE_READY {").expect("the gate");
    for later in ["load_settings_for_queue", "Tools::of", "begin_with("] {
        assert!(gate < body.find(later).unwrap(), "{later}");
    }
}

#[tokio::test]
async fn a_staged_download_points_everything_at_its_working_folder() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let dir = begun.dir();
    assert!(dir.is_dir());
    assert_eq!(dir.parent().unwrap(), rig.lib().join(STAGING_DIR_NAME));
    assert!(dir.with_file_name(".plexignore").exists());

    let names_it = |path: &Option<String>| path.as_deref().map(Path::new) == Some(dir.as_path());
    assert!(names_it(&begun.options.output_path));
    assert!(names_it(&begun.companions.output_path));
    assert!(rig.item(|i| names_it(&i.merged_options.output_path)).await);
    assert!(begun.folder.is_staged());
    assert_eq!(begun.folder.dir, dir);
    assert_eq!(begun.folder.library_side().dir, rig.lib());

    let id = begun.id();
    assert_eq!(rig.item(|i| i.staging_run.clone()).await, Some(id.clone()));
    let record = rig.record(&id).unwrap();
    assert_eq!(record.state, RunState::Downloading);
    assert_eq!(record.library_root, rig.lib());
    assert_eq!(record.staging_dir, dir);
    let files = begun.run().run_files();
    assert!(names_it(&files.folder));
    assert!(files.music_before.unwrap().is_empty());
    assert!(files.videos_before.unwrap().is_empty());
}

#[tokio::test]
async fn a_download_that_cannot_be_staged_goes_the_usual_way_and_says_why() {
    let rig = Rig::new().await;
    rig.queue.lock().await.items[0].merged_options.overwrite = Some(true);
    let begun = rig.begin().await;
    assert!(begun.run.is_none());
    assert_eq!(begun.folder.dir, rig.lib());
    assert!(!rig.records().exists());
    assert!(rig.said("goes straight into your music folder"));
}

/// A shortcut in the place of the working folder is not followed.
#[cfg(unix)]
#[tokio::test]
async fn a_shortcut_instead_of_the_working_folder_is_refused() {
    let rig = Rig::new().await;
    let elsewhere = rig.dir.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, rig.lib().join(STAGING_DIR_NAME)).unwrap();
    let begun = rig.begin().await;
    assert!(begun.run.is_none());
    assert_eq!(begun.folder.dir, rig.lib());
    let (records, _) = RunJournal::load_all(&rig.records());
    assert!(records.is_empty());
}

#[tokio::test]
async fn the_working_folder_is_never_shown() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let song = put(&begun.dir(), "A/01.m4a", "x");
    let event = GamdlOutputEvent::Complete {
        path: song.to_string_lossy().into_owned(),
    };
    let shown = {
        let mut q = rig.queue.lock().await;
        q.update_item_progress(&begun.attempt, &event);
        serde_json::to_string(&q.get_status()).unwrap()
    };
    assert!(!shown.contains(STAGING_DIR_NAME), "{shown}");
    let work = rig.item(QueueItem::work_path).await;
    assert_eq!(work.map(PathBuf::from), Some(song));
    assert!(matches!(for_the_page(event), GamdlOutputEvent::Complete { path } if path.is_empty()));
    // Other files keep their path.
    let other = GamdlOutputEvent::Complete {
        path: "/music/A/01.m4a".into(),
    };
    assert!(
        matches!(for_the_page(other), GamdlOutputEvent::Complete { path } if path == "/music/A/01.m4a")
    );
}

#[tokio::test]
async fn files_found_on_disk_are_not_shown_either() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    put(&begun.dir(), "A/B/01.m4a", "x");
    let mut q = rig.queue.lock().await;
    assert!(
        crate::services::download_queue::processing::recover_clean_exit_output(
            &mut q,
            &begun.attempt.id,
            false,
            false,
            begun.dir().to_str(),
            0,
        )
    );
    assert_eq!(q.items[0].status.output_path, None);
    assert!(q.items[0].work_path().unwrap().contains(STAGING_DIR_NAME));
}

// ------------------------------------------------------------
// Finish
// ------------------------------------------------------------

#[tokio::test]
async fn a_finished_download_is_moved_in_and_named_there() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let a = put(&begun.dir(), "A/B/01.m4a", "one");
    let b = put(&begun.dir(), "A/B/02.m4a", "two");
    rig.processing(&begun).await;
    let run = begun.run();
    let left = run
        .wait_for_writers(&new_in_flight_writes(), false, SHORT)
        .await;
    assert_eq!(left, None);
    let end = run.finish(passed(&[&a, &b])).await;
    assert_eq!(end, StagedEnd::plain(End::Moved));
    let album = rig.lib().join("A").join("B");
    for (name, text) in [("01.m4a", "one"), ("02.m4a", "two")] {
        assert_eq!(std::fs::read_to_string(album.join(name)).unwrap(), text);
    }
    assert!(!begun.dir().exists());
    let q = rig.queue.lock().await;
    let item = &q.items[0];
    assert_eq!(
        item.status.output_path.as_deref().map(Path::new),
        Some(album.as_path())
    );
    assert!(item.status.output_is_directory);
    assert_eq!((&item.staging_run, &item.run_output), (&None, &None));
}

#[tokio::test]
async fn a_song_that_failed_its_check_is_kept_out_of_the_library() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let good = put(&begun.dir(), "A/01.m4a", "good");
    let bad = put(&begun.dir(), "A/02.m4a", "bad");
    rig.processing(&begun).await;
    let mut verdicts = passed(&[&good]);
    verdicts.insert(bad, SavedVerdict::Failed);
    let end = begun.run().finish(verdicts).await;
    assert_eq!(end.end, End::Moved);
    assert!(!end.warnings.is_empty());
    assert!(rig.lib().join("A").join("01.m4a").exists());
    assert!(!rig.lib().join("A").join("02.m4a").exists());
    // Kept, not deleted.
    let kept = walk(rig.dir.path())
        .into_iter()
        .any(|p| std::fs::read(p).is_ok_and(|t| t == b"bad"));
    assert!(kept);
}

/// The run stays `Processing`, nothing moves, and the item keeps a warning, so
/// that it never ends as an ordinary "complete".
#[tokio::test]
async fn left_for_later_moves_nothing_and_leaves_a_warning() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let song = put(&begun.dir(), "A/01.m4a", "x");
    rig.processing(&begun).await;
    let writing = writers::begin(&begun.attempt);
    let end = begun
        .run()
        .wait_for_writers(&new_in_flight_writes(), false, SHORT)
        .await
        .expect("left");
    assert_eq!(end.end, End::Later);
    assert_eq!(end.warnings, [LATER_WRITING]);
    let id = begun.id();
    {
        // The same steps the completion task takes with those lines.
        let mut q = rig.queue.lock().await;
        assert!(crate::services::download_queue::add_check_warnings(
            &mut q,
            &begun.attempt,
            &end.warnings
        ));
        let told = crate::services::download_queue::finish_item(&mut q, &begun.attempt, None, true);
        assert_eq!(
            told,
            Some(crate::services::notification_service::NotifyKind::DownloadWarnings)
        );
    }
    drop(writing);
    drop(begun);
    rig.settled(&id).await;
    assert!(song.exists());
    assert_eq!(rig.record(&id).unwrap().state, RunState::Processing);
    assert!(!rig.lib().join("A").exists());
}

/// The completion step skips the check when the run is left, and closing the
/// app leaves the item alone.
#[test]
fn the_download_code_branches_on_a_run_that_is_left() {
    let text = include_str!("../../processing.rs");
    let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("missing: {what}"));
    let wait = at(".wait_for_writers(");
    let skip = at("if staged_end.is_some() {");
    let check = at("super::checking::check_and_repair(");
    let problems = at("take_problems_under(&save_roots)");
    let finish = at("None => run.finish(verdicts).await,");
    let ended = at("stop_if_ended_outside(&mut q, &completion_attempt)");
    let done = at("\"All downloads and processing complete\"");
    let order = [wait, skip, check, problems, finish, ended, done];
    assert!(order.is_sorted(), "{order:?}");
    assert!(text[finish..ended].contains("End::Quitting"));
    assert!(text[ended..done].contains("if !files_left_behind {"));
    // A failed download goes the same way, on both of its paths.
    assert_eq!(text.matches("staging::live::finish_failed(").count(), 2);
}

#[tokio::test]
async fn closing_the_app_moves_and_deletes_nothing() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let song = put(&begun.dir(), "A/01.m4a", "x");
    rig.processing(&begun).await;
    rig.shutdown.trigger();
    let left = begun
        .run()
        .wait_for_writers(&new_in_flight_writes(), false, SHORT)
        .await;
    assert_eq!(left, Some(StagedEnd::plain(End::Quitting)));
    let end = begun.run().finish(passed(&[&song])).await;
    assert_eq!(end.end, End::Quitting);
    let id = begun.id();
    // Even for a cancelled item.
    rig.queue.lock().await.cancel(&begun.attempt.id);
    drop(begun);
    rig.settled(&id).await;
    assert!(song.exists());
    let record = rig.record(&id).unwrap();
    assert_eq!(record.state, RunState::Processing);
    // The next start knows that it was cancelled.
    assert!(record.was_cancelled(&rig.records()));
}

/// However a download is stopped, that is noted at once: the app can close
/// before the folder is thrown away.
#[tokio::test]
async fn a_cancel_is_noted_at_once_and_taken_back_when_the_files_are_kept() {
    for how in ["cancel", "abort", "waiting"] {
        let rig = Rig::new().await;
        let begun = rig.begin().await;
        put(&begun.dir(), "A/01.m4a", "x");
        let id = begun.id();
        let cancelled = || rig.record(&id).unwrap().was_cancelled(&rig.records());
        assert!(!cancelled());
        {
            let mut q = rig.queue.lock().await;
            match how {
                "cancel" => assert!(q.cancel(&begun.attempt.id)),
                "abort" => assert_eq!(q.abort_all().downloading_stopped, 1),
                _ => {
                    assert!(q.try_network_retry(&begun.attempt).is_some());
                    assert!(q.cancel(&begun.attempt.id));
                }
            }
        }
        assert!(cancelled(), "{how}");
        if how == "cancel" {
            // Wanted again before the run had stopped: its files are kept and
            // the person is told so, so the next start must keep them too.
            let settings = rig.saved_settings();
            assert!(rig.queue.lock().await.retry(&begun.attempt.id, &settings));
            drop(begun);
            rig.settled(&id).await;
            assert!(rig.said(LEFT_BEHIND));
            assert!(!cancelled());
        }
    }
}

/// A download that had failed before keeps its files when it is cancelled.
#[tokio::test]
async fn cancelling_a_download_that_had_failed_is_not_noted() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    {
        let mut q = rig.queue.lock().await;
        q.staged_runs.failed.insert(begun.id());
        q.cancel(&begun.attempt.id);
    }
    assert!(!rig
        .record(&begun.id())
        .unwrap()
        .was_cancelled(&rig.records()));
}

#[tokio::test]
async fn a_run_marked_stuck_is_planned_but_not_moved() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let song = put(&begun.dir(), "A/01.m4a", "x");
    rig.processing(&begun).await;
    let stuck = rig
        .queue
        .lock()
        .await
        .fail_stalled_attempt(&begun.attempt, "stuck");
    assert!(stuck);
    let end = begun.run().finish(passed(&[&song])).await;
    assert_eq!(end.end, End::Later);
    assert!(rig.said(LATER_STUCK));
    let id = begun.id();
    drop(begun);
    rig.settled(&id).await;
    assert!(song.exists());
    assert_eq!(rig.record(&id).unwrap().state, RunState::ReadyToPublish);
}

#[tokio::test]
async fn a_library_that_went_away_leaves_the_files() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let song = put(&begun.dir(), "A/01.m4a", "x");
    rig.processing(&begun).await;
    let run = begun.run();
    run.prepare(&passed(&[&song]), &AtomicBool::new(false))
        .unwrap();
    let away = rig.dir.path().join("away");
    std::fs::rename(rig.lib(), &away).unwrap();
    let end = run.move_in().unwrap();
    assert_eq!(end.end, End::Later);
    assert_eq!(end.warnings, [LATER_DRIVE]);
    let songs = walk(&away).iter().filter(|p| p.ends_with("01.m4a")).count();
    assert_eq!(songs, 1);
}

// ------------------------------------------------------------
// Failed downloads
// ------------------------------------------------------------

/// How [`Run::after_failure`] ended, and whether it asked for a check.
async fn failed(begun: &Begun, cut_short: bool) -> (StagedEnd, bool) {
    let checked = AtomicBool::new(false);
    let end = begun
        .run()
        .after_failure(cut_short, SHORT, |files| {
            checked.store(true, Ordering::SeqCst);
            let found = crate::services::download_queue::checking::new_files(&files, &|| false)
                .unwrap_or_default();
            async move { passed(&found.iter().collect::<Vec<_>>()) }
        })
        .await;
    (end, checked.load(Ordering::SeqCst))
}

#[tokio::test]
async fn a_failed_download_still_moves_in_what_arrived() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    put(&begun.dir(), "A/01.m4a", "x");
    rig.queue.lock().await.set_error(&begun.attempt, "network");
    let (end, checked) = failed(&begun, false).await;
    assert!(checked);
    assert_eq!(end.end, End::Moved);
    assert!(rig.lib().join("A").join("01.m4a").exists());
    assert!(rig.said(FAILED_BUT_MOVED));
    let state = rig.item(|i| i.status.state.clone()).await;
    assert_eq!(state, DownloadState::Error);
}

#[tokio::test]
async fn a_failed_download_waits_for_its_writers_too() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let song = put(&begun.dir(), "A/01.m4a", "x");
    rig.queue.lock().await.set_error(&begun.attempt, "network");
    let writing = writers::begin(&begun.attempt);
    let (end, checked) = failed(&begun, false).await;
    assert_eq!((end.end, checked), (End::Later, false));
    assert!(song.exists());
    assert!(!rig.lib().join("A").exists());
    assert_eq!(rig.record(&begun.id()).unwrap().state, RunState::Processing);
    drop(writing);

    // Extra copies that were stopped part-way count as cut short.
    let (end, checked) = failed(&begun, true).await;
    assert_eq!((end.end, checked), (End::Later, false));
    assert!(song.exists());
}

#[tokio::test]
async fn a_failed_download_with_no_files_leaves_nothing_behind() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    std::fs::create_dir_all(begun.dir().join("A").join("B")).unwrap();
    rig.queue.lock().await.set_error(&begun.attempt, "network");
    let (_, checked) = failed(&begun, false).await;
    assert!(!checked);
    let (id, dir) = (begun.id(), begun.dir());
    drop(begun);
    rig.settled(&id).await;
    assert!(!dir.exists());
    assert_eq!(rig.record(&id), None);
    assert!(!rig.said(THROWN_AWAY));
}

#[tokio::test]
async fn a_failed_download_whose_files_all_stayed_out_does_not_say_they_were_moved() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    put(&begun.dir(), "A/01.m4a", "bad");
    rig.queue.lock().await.set_error(&begun.attempt, "network");
    let bad = begun.dir().join("A").join("01.m4a");
    let end = begun
        .run()
        .after_failure(false, SHORT, |_| async {
            HashMap::from([(bad, SavedVerdict::Failed)])
        })
        .await;
    assert_eq!(end.end, End::Moved);
    assert!(!rig.lib().join("A").join("01.m4a").exists());
    assert!(!rig.said(FAILED_BUT_MOVED));
}

// ------------------------------------------------------------
// Retries
// ------------------------------------------------------------

#[tokio::test]
async fn an_automatic_retry_goes_on_in_the_same_folder() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let song = put(&begun.dir(), "A/01.m4a", "x");
    let (id, started) = (begun.id(), begun.run().first_started_at);
    let again = rig.queue.lock().await.try_network_retry(&begun.attempt);
    assert!(again.is_some());
    // The earlier attempt lets go only while the next one waits for it.
    let let_go = async {
        tokio::time::sleep(SHORT).await;
        drop(begun);
    };
    let (next, ()) = tokio::join!(rig.begin(), let_go);
    assert_eq!(next.id(), id);
    assert_eq!(next.run().first_started_at, started);
    assert!(song.exists());
    assert_eq!(next.folder.library_side().dir, rig.lib());
    assert_eq!(
        next.options.output_path.as_deref().map(Path::new),
        Some(next.dir().as_path())
    );
    // Its events still leave the folder out, though the earlier run is gone.
    let event = GamdlOutputEvent::Complete {
        path: song.to_string_lossy().into_owned(),
    };
    assert!(matches!(for_the_page(event), GamdlOutputEvent::Complete { path } if path.is_empty()));
}

#[tokio::test]
async fn an_automatic_retry_after_the_tidying_up_began_gets_a_new_folder() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let song = put(&begun.dir(), "A/01.m4a", "x");
    let id = begun.id();
    begun.run().mark_processing(None).await;
    let _ = rig.queue.lock().await.try_network_retry(&begun.attempt);
    drop(begun);
    let next = rig.begin().await;
    assert_ne!(next.id(), id);
    // The library is still the library, not the earlier working folder.
    assert_eq!(next.folder.library_side().dir, rig.lib());
    assert!(song.exists());
    assert!(rig.said(LEFT_BEHIND));
}

#[tokio::test]
async fn the_persons_retry_gets_a_folder_of_its_own() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let song = put(&begun.dir(), "A/01.m4a", "x");
    let id = begun.id();
    {
        let mut q = rig.queue.lock().await;
        q.set_error(&begun.attempt, "failed");
        assert!(q.retry(&begun.attempt.id, &rig.saved_settings()));
        assert_eq!(q.items[0].staging_run, None);
    }
    drop(begun);
    rig.settled(&id).await;
    let next = rig.begin().await;
    assert_ne!(next.id(), id);
    assert!(song.exists(), "the earlier files are kept");
    assert!(rig.record(&id).is_some());
}

#[tokio::test]
async fn retrying_without_the_wrapper_keeps_the_folder_only_when_automatic() {
    for automatic in [true, false] {
        let rig = Rig::new().await;
        let begun = rig.begin().await;
        let id = begun.id();
        {
            let mut q = rig.queue.lock().await;
            q.items[0].status.used_wrapper = true;
            q.set_error(&begun.attempt, "wrapper");
            let settings = rig.saved_settings();
            assert!(if automatic {
                q.retry_without_wrapper_auto(&begun.attempt, &settings)
            } else {
                q.retry_without_wrapper(&begun.attempt.id, &settings)
            });
        }
        drop(begun);
        assert_eq!(rig.begin().await.id() == id, automatic);
    }
}

// ------------------------------------------------------------
// Cancelled and removed
// ------------------------------------------------------------

#[tokio::test]
async fn cancelling_before_the_move_throws_the_folder_away() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let song = put(&begun.dir(), "A/01.m4a", "x");
    let outside = put(&rig.lib(), "Mine/01.m4a", "mine");
    let (id, dir) = (begun.id(), begun.dir());
    let writing = writers::begin(&begun.attempt);
    assert!(rig.queue.lock().await.cancel(&begun.attempt.id));
    let end = begun.run().finish(passed(&[&song])).await;
    assert_eq!(end.end, End::EndedOutside);
    drop(begun);
    // Not while something still writes there.
    tokio::time::sleep(SHORT * 4).await;
    assert!(song.exists());
    drop(writing);
    rig.settled(&id).await;
    assert!(!dir.exists());
    assert_eq!(rig.record(&id), None);
    assert!(rig.said(THROWN_AWAY));
    assert!(outside.exists());
}

#[tokio::test]
async fn removing_a_cancelled_item_still_throws_the_folder_away() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    put(&begun.dir(), "A/01.m4a", "x");
    let (id, dir) = (begun.id(), begun.dir());
    {
        let mut q = rig.queue.lock().await;
        q.cancel(&begun.attempt.id);
        q.clear_finished();
        assert!(q.items.is_empty());
    }
    drop(begun);
    rig.settled(&id).await;
    assert!(!dir.exists());
}

#[tokio::test]
async fn a_waiting_retry_that_is_stopped_is_thrown_away_too() {
    for stop in ["cancel", "delete", "clear", "abort"] {
        let rig = Rig::new().await;
        let begun = rig.begin().await;
        put(&begun.dir(), "A/01.m4a", "x");
        let (id, dir) = (begun.id(), begun.dir());
        let _ = rig.queue.lock().await.try_network_retry(&begun.attempt);
        let item = begun.attempt.id.clone();
        drop(begun);
        rig.settled(&id).await;
        assert!(dir.exists(), "{stop}: the retry still needs it");
        let dropped = {
            let mut q = rig.queue.lock().await;
            match stop {
                "cancel" => assert!(q.cancel(&item)),
                "delete" => assert!(q.delete(&item).unwrap()),
                "clear" => assert_eq!(q.clear_all(), 1),
                _ => assert_eq!(q.abort_all().queued_cancelled, 1),
            }
            std::mem::take(&mut q.staged_runs.dropped)
        };
        assert_eq!(dropped.len(), 1, "{stop}");
        assert_eq!(dropped[0].run_id, id, "{stop}");
        rig.discard(dropped).await;
        assert!(!dir.exists(), "{stop}");
        assert_eq!(rig.record(&id), None, "{stop}");
    }
}

#[tokio::test]
async fn cancelling_during_the_move_finishes_it_and_keeps_the_files() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let song = put(&begun.dir(), "A/01.m4a", "x");
    rig.processing(&begun).await;
    let run = begun.run().clone();
    run.prepare(&passed(&[&song]), &AtomicBool::new(false))
        .unwrap();
    assert!(run.may_start_moving().await);
    rig.queue.lock().await.cancel(&begun.attempt.id);
    let end = run.move_in_showing_progress().await.unwrap().unwrap();
    assert_eq!(end.end, End::Moved);
    let id = begun.id();
    drop((run, begun));
    rig.settled(&id).await;
    assert!(rig.lib().join("A").join("01.m4a").exists());
    let (state, path) = rig
        .item(|i| (i.status.state.clone(), i.status.output_path.clone()))
        .await;
    assert_eq!(state, DownloadState::Cancelled);
    assert!(path.is_some());
}

/// The words after a cancel follow what really happened to the files.
#[tokio::test]
async fn a_cancelled_move_that_did_not_finish_does_not_say_it_did() {
    for away in [false, true] {
        let rig = Rig::new().await;
        let begun = rig.begin().await;
        let song = put(&begun.dir(), "A/01.m4a", "x");
        rig.processing(&begun).await;
        let run = begun.run();
        run.prepare(&passed(&[&song]), &AtomicBool::new(false))
            .unwrap();
        assert!(run.may_start_moving().await);
        rig.queue.lock().await.cancel(&begun.attempt.id);
        if away {
            std::fs::rename(rig.lib(), rig.dir.path().join("away")).unwrap();
        }
        let end = run.move_and_tell().await;
        assert_eq!(end.end, if away { End::Later } else { End::Moved });
        assert_eq!(rig.said(KEPT_AFTER_CANCEL), !away);
        assert_eq!(rig.said(PART_KEPT_AFTER_CANCEL), away);
    }
}

/// Told once that the files are kept, the person finds them again, also after
/// the item is gone and MeedyaDL was started again.
#[tokio::test]
async fn files_said_to_be_kept_are_never_thrown_away_later() {
    for how in ["clear finished", "clear all", "delete", "add again"] {
        for left in ["cancelled while moving", "left, then cancelled"] {
            let rig = Rig::new().await;
            let begun = rig.begin().await;
            let song = put(&begun.dir(), "A/01.m4a", "x");
            rig.processing(&begun).await;
            let id = begun.id();
            let run = begun.run().clone();
            if left == "cancelled while moving" {
                run.prepare(&passed(&[&song]), &AtomicBool::new(false))
                    .unwrap();
                assert!(run.may_start_moving().await);
                rig.queue.lock().await.cancel(&begun.attempt.id);
                let away = rig.dir.path().join("away");
                std::fs::rename(rig.lib(), &away).unwrap();
                assert_eq!(run.move_and_tell().await.end, End::Later);
                std::fs::rename(&away, rig.lib()).unwrap();
            } else {
                assert_eq!(run.leave_for_later(LATER_WRITING).await.end, End::Later);
                rig.queue.lock().await.cancel(&begun.attempt.id);
            }
            let noted = || rig.record(&id).unwrap().was_cancelled(&rig.records());
            assert!(!noted(), "{left}");
            {
                let mut q = rig.queue.lock().await;
                assert_eq!(q.items[0].status.state, DownloadState::Cancelled);
                match how {
                    "clear finished" => {
                        q.clear_finished();
                    }
                    "clear all" => {
                        q.clear_all();
                    }
                    "delete" => assert!(q.delete(&begun.attempt.id).unwrap()),
                    _ => {
                        let again = DownloadRequest {
                            urls: vec![URL.to_string()],
                            ..Default::default()
                        };
                        q.enqueue(again, &rig.saved_settings());
                    }
                }
                assert!(!q.items.iter().any(|i| i.status.id == begun.attempt.id));
                assert!(q.staged_runs.dropped.iter().all(|d| !d.throw_away));
            }
            // What the next start goes by.
            assert!(!noted(), "{left}, {how}");
            drop((run, begun));
            rig.settled(&id).await;
            assert!(song.exists(), "{left}, {how}");
        }
    }
}

#[tokio::test]
async fn what_is_said_of_an_earlier_attempt_follows_its_record() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let mut record = rig.record(&begun.id()).unwrap();
    let mut line = |state| {
        record.state = state;
        left_behind_line(Some(&record))
    };
    assert_eq!(line(RunState::Downloading), Some(LEFT_BEHIND));
    assert_eq!(line(RunState::ReadyToPublish), Some(LEFT_BEHIND));
    assert_eq!(line(RunState::Publishing), Some(LEFT_BEHIND_PART));
    assert_eq!(line(RunState::PublishedWithLeft), Some(LEFT_BEHIND_PART));
    assert_eq!(line(RunState::Discarding), Some(LEFT_BEHIND_CANCELLED));
    assert_eq!(line(RunState::Published), None);
    assert_eq!(left_behind_line(None), Some(LEFT_BEHIND_UNKNOWN));

    // And it is what an automatic retry says, once.
    record.state = RunState::Publishing;
    record.save(&rig.records()).unwrap();
    let _ = rig.queue.lock().await.try_network_retry(&begun.attempt);
    let next = rig.begin().await;
    assert_ne!(next.id(), begun.id());
    let said = locked(&rig.said).clone();
    assert_eq!(said, [LEFT_BEHIND_PART]);
}

#[tokio::test]
async fn a_cancel_between_planning_and_moving_still_counts() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    rig.processing(&begun).await;
    rig.queue.lock().await.cancel(&begun.attempt.id);
    assert!(!begun.run().may_start_moving().await);
    assert!(!begun.run().kept.load(Ordering::SeqCst));
}

/// A failed download has told the person that its files are kept.
#[tokio::test]
async fn removing_a_failed_item_never_deletes_its_files() {
    for stuck in [true, false] {
        for how in ["delete", "clear", "add again"] {
            let rig = Rig::new().await;
            let begun = rig.begin().await;
            let song = put(&begun.dir(), "A/01.m4a", "x");
            let id = begun.id();
            {
                let mut q = rig.queue.lock().await;
                if stuck {
                    assert!(q.fail_stalled_attempt(&begun.attempt, "stuck"));
                } else {
                    q.set_error(&begun.attempt, "failed");
                }
                match how {
                    "delete" => assert!(q.delete(&begun.attempt.id).unwrap()),
                    "clear" => assert_eq!(q.clear_all(), 1),
                    _ => {
                        let again = DownloadRequest {
                            urls: vec![URL.to_string()],
                            ..Default::default()
                        };
                        q.enqueue(again, &rig.saved_settings());
                    }
                }
                assert!(!q.items.iter().any(|i| i.status.id == begun.attempt.id));
                assert!(q.staged_runs.dropped.is_empty());
            }
            // Its run was still being dealt with.
            let (end, checked) = failed(&begun, false).await;
            assert_eq!((end.end, checked), (End::EndedOutside, false));
            drop(begun);
            rig.settled(&id).await;
            assert!(song.exists(), "{how}, stuck: {stuck}");
            assert!(rig.record(&id).is_some());
            assert!(rig.said(LEFT_BEHIND) && !rig.said(THROWN_AWAY));
        }
    }
}

/// Queued again by MeedyaDL after it had failed, then cancelled or removed.
#[tokio::test]
async fn a_download_that_had_failed_before_keeps_its_files_when_cancelled() {
    for running in [false, true] {
        let rig = Rig::new().await;
        let begun = rig.begin().await;
        let song = put(&begun.dir(), "A/01.m4a", "x");
        let id = begun.id();
        {
            let mut q = rig.queue.lock().await;
            assert!(q.fail_stalled_attempt(&begun.attempt, "stuck"));
            assert!(q.retry_after_late_finish(&begun.attempt, &rig.saved_settings()));
        }
        drop(begun);
        rig.settled(&id).await;
        if running {
            let again = rig.begin().await;
            assert_eq!(again.id(), id);
            rig.queue.lock().await.cancel(&again.attempt.id);
            drop(again);
            rig.settled(&id).await;
            assert!(rig.said(LEFT_BEHIND));
        } else {
            let dropped = {
                let mut q = rig.queue.lock().await;
                assert_eq!(q.clear_all(), 1);
                std::mem::take(&mut q.staged_runs.dropped)
            };
            rig.discard(dropped).await;
            assert!(rig.said(LEFT_BEHIND_UNKNOWN));
        }
        assert!(song.exists(), "running: {running}");
        assert!(!rig.said(THROWN_AWAY));
    }
}

/// Tidying the list must not touch an item that is still waiting.
#[tokio::test]
async fn clearing_finished_items_leaves_a_waiting_retry_its_folder() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let song = put(&begun.dir(), "A/01.m4a", "x");
    let id = begun.id();
    {
        let mut q = rig.queue.lock().await;
        let _ = q.try_network_retry(&begun.attempt);
        q.clear_finished();
        assert!(q.staged_runs.dropped.is_empty());
    }
    drop(begun);
    assert_eq!(rig.begin().await.id(), id);
    assert!(song.exists());
}

#[tokio::test]
async fn stopping_a_stuck_run_says_where_its_files_are() {
    for abort in [true, false] {
        let rig = Rig::new().await;
        let begun = rig.begin().await;
        let song = put(&begun.dir(), "A/01.m4a", "x");
        let id = begun.id();
        {
            let mut q = rig.queue.lock().await;
            assert!(q.fail_stalled_attempt(&begun.attempt, "stuck"));
            if abort {
                q.abort_all();
            } else {
                q.cancel(&begun.attempt.id);
            }
        }
        drop(begun);
        rig.settled(&id).await;
        assert!(song.exists());
        assert!(rig.said(LEFT_BEHIND), "abort: {abort}");
    }
}

/// An item read from the saved queue: whether it had failed is not known.
#[test]
fn a_restored_item_keeps_its_files_and_forgets_the_folder_with_the_route_off() {
    let mut runs = StagedRuns::default();
    assert_eq!(runs.restored_when(false, Some("a".into())), None);
    assert!(runs.failed.is_empty());
    let kept = runs.restored_when(true, Some("a".into()));
    assert_eq!(kept.as_deref(), Some("a"));
    assert!(runs.failed.contains("a"));
}

// ------------------------------------------------------------
// What may be thrown away
// ------------------------------------------------------------

/// Changes a run's record with `change`, then asks for it to be thrown away.
/// Answers with the song in its folder and whether that was done.
async fn discard_after(change: impl FnOnce(&Rig, &mut RunJournal)) -> (Rig, PathBuf, bool) {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let song = put(&begun.dir(), "A/01.m4a", "x");
    let id = begun.id();
    let mut record = rig.record(&id).unwrap();
    begun.run().kept.store(true, Ordering::SeqCst);
    drop(begun);
    change(&rig, &mut record);
    record.save(&rig.records()).unwrap();
    let lock = RunLock::try_take(&rig.records(), &id).unwrap().unwrap();
    let done = discard_run(&rig.data(), &rig.records(), &lock).is_ok();
    assert_eq!(rig.record(&id).is_none(), done);
    (rig, song, done)
}

#[tokio::test]
async fn only_an_unmoved_run_of_ours_is_thrown_away() {
    let (_rig, song, done) = discard_after(|_, _| {}).await;
    assert!(done && !song.exists());
    // Carrying on after a stop.
    let (_rig, song, done) = discard_after(|_, j| j.state = RunState::Discarding).await;
    assert!(done && !song.exists());

    let (_rig, song, done) = discard_after(|_, j| j.machine_id = "other".into()).await;
    assert!(!done && song.exists());
    for state in [
        RunState::Publishing,
        RunState::Updating,
        RunState::PublishedWithLeft,
    ] {
        let (_rig, song, done) = discard_after(|_, j| j.state = state).await;
        assert!(!done && song.exists(), "{state:?}");
    }
}

#[tokio::test]
async fn a_folder_that_is_not_a_working_folder_is_never_thrown_away() {
    // Not directly inside a known working folder.
    let (rig, _, done) = discard_after(|rig, j| {
        put(&rig.lib(), &format!("Music/{}/01.m4a", j.run_id), "mine");
        j.staging_dir = rig.lib().join("Music").join(&j.run_id);
    })
    .await;
    assert!(!done);
    assert_eq!(walk(&rig.lib().join("Music")).len(), 1);
    // Another run's folder.
    let (_rig, song, done) = discard_after(|_, j| {
        j.staging_dir = j.staging_dir.with_file_name("other000");
        std::fs::create_dir(&j.staging_dir).unwrap();
    })
    .await;
    assert!(!done && song.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_shortcut_is_never_followed_when_throwing_away() {
    let (rig, _, done) = discard_after(|rig, j| {
        put(rig.dir.path(), "mine/01.m4a", "mine");
        std::fs::remove_dir_all(&j.staging_dir).unwrap();
        std::os::unix::fs::symlink(rig.dir.path().join("mine"), &j.staging_dir).unwrap();
    })
    .await;
    assert!(!done);
    assert!(rig.dir.path().join("mine/01.m4a").exists());
}

/// Slow disk work must not hold the queue up.
#[test]
fn slow_disk_work_is_kept_away_from_the_queue() {
    let processing = include_str!("../../processing.rs");
    let marked = processing.find(".mark_processing(Some(").unwrap();
    let before = &processing[..marked];
    let unlocked = before.rfind("drop(q);").unwrap();
    assert!(before.rfind("queue_clone.lock()").unwrap() < unlocked);

    let live = include_str!("../live.rs");
    let body = |start: &str| {
        let from = live.find(start).unwrap_or_else(|| panic!("{start}"));
        let to = from + live[from..].find("\n}\n").unwrap();
        &live[from..to]
    };
    let dropped = body("pub(crate) async fn discard_dropped(");
    assert!(dropped.find("tokio::spawn(").unwrap() < dropped.find("discard_all(").unwrap());
    // The plain form is called only inside a blocking job.
    assert_eq!(live.matches(" holds_no_file(").count(), 2);
    assert!(body("async fn holds_no_file_now(").contains("spawn_blocking(move || holds_no_file("));
}

// ------------------------------------------------------------
// What the next start will read, and source checks
// ------------------------------------------------------------

#[tokio::test]
async fn the_records_left_behind_are_ones_the_next_start_can_read() {
    let rig = Rig::new().await;
    let begun = rig.begin().await;
    let id = begun.id();
    let machine = machine_id(&rig.data()).unwrap();
    let recovery = || rig.record(&id).unwrap().recovery(&machine);
    assert_eq!(recovery(), Recovery::RunAgain);
    begun.run().mark_processing(None).await;
    assert_eq!(recovery(), Recovery::RunAgain);
}

/// Only the publishing code changes the real library of a staged run: nothing
/// else names it, apart from where it is chosen and looked at.
#[test]
fn only_publishing_writes_to_the_library() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/services/download_queue");
    let mut naming: Vec<String> = Vec::new();
    for path in walk(&here) {
        let rel = path.strip_prefix(&here).unwrap();
        let parts: Vec<_> = rel.iter().map(|p| p.to_string_lossy()).collect();
        let rel = parts.join("/");
        if rel.contains("tests") || !rel.ends_with(".rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let live = text.split("#[cfg(test)]\nmod tests").next().unwrap();
        if live.contains(".library_root") || live.contains("library.0") {
            naming.push(rel);
        }
    }
    naming.sort();
    assert_eq!(
        naming,
        [
            "run_folder.rs",
            "staging/after_publish.rs",
            // Changes two loudness tags of songs already there (D-146).
            "staging/album_loudness.rs",
            // Keeps a list; its songs go in through `publish`.
            "staging/failed_keep/mod.rs",
            "staging/journal.rs",
            "staging/live.rs",
            "staging/publish/mod.rs",
            // Asks whether it is there; moves go through `publish`.
            "staging/recover.rs",
        ]
    );
    let live = include_str!("../live.rs");
    for call in ["fs::rename", "fs::copy", "fs::write", "remove_dir("] {
        assert!(!live.contains(call), "{call}");
    }
    assert_eq!(live.matches("remove_dir_all(").count(), 1);
}

/// The events a download sends, in the order the code sends them. The staged
/// route adds none and moves none (#1448).
#[test]
fn the_download_code_sends_the_same_events() {
    let text = include_str!("../../processing.rs");
    let sent: Vec<&str> = text
        .split(".emit(")
        .skip(1)
        .filter_map(|rest| rest.trim_start().strip_prefix('"')?.split('"').next())
        .collect();
    assert_eq!(
        sent,
        [
            "preflight-warning",
            "preflight-cleared",
            "download-queued",
            "download-started",
            "download-queued",
            "download-error",
            "download-error",
            "download-complete",
            "queue-rate-limited",
            "download-queued",
            "download-queued",
            "download-error",
            "download-complete",
            "gamdl-output",
            "gamdl-output",
        ]
    );
}

#[tokio::test]
async fn the_record_says_whether_the_person_asked_for_one_song() {
    const SONG_LINK: &str = "https://music.apple.com/us/album/x/1?i=2";
    for (link, rewritten, single) in [
        (URL, false, false),
        (SONG_LINK, false, true),
        (SONG_LINK, true, false),
    ] {
        let mut rig = Rig::new().await;
        rig.link = link;
        rig.queue.lock().await.items[0].request.urls_rewritten = rewritten;
        let begun = rig.begin().await;
        assert_eq!(
            rig.record(&begun.id()).unwrap().single_song,
            single,
            "{link} {rewritten}"
        );
    }
}

/// The files are moved in all the same, but no older song is measured.
#[tokio::test]
async fn a_cancel_during_the_move_leaves_the_older_songs_loudness_alone() {
    for cancel in [false, true] {
        let mut rig = Rig::new().await;
        let measured = Arc::new(AtomicUsize::new(0));
        rig.measured = Some(measured.clone());
        let begun = rig.begin().await;
        let old = rig.lib().join("A").join("01.m4a");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::create_dir_all(begun.dir().join("A")).unwrap();
        let new = begun.dir().join("A").join("02.m4a");
        for song in [&old, &new] {
            minimal_alac(song, 16, 44_100);
            let mut tag = mp4ameta::Tag::read_from_path(song).unwrap();
            tag.set_data(
                mp4ameta::FreeformIdent::new_static("MeedyaMeta", "AppleMusicAlbumId"),
                mp4ameta::Data::Utf8("100".to_string()),
            );
            tag.write_to_path(song).unwrap();
        }
        let before = std::fs::read(&old).unwrap();
        rig.processing(&begun).await;
        let run = begun.run().clone();
        run.prepare(&passed(&[&new]), &AtomicBool::new(false))
            .unwrap();
        assert!(run.may_start_moving().await);
        if cancel {
            rig.queue.lock().await.cancel(&begun.attempt.id);
        }
        let end = run.move_in_showing_progress().await.unwrap().unwrap();
        assert_eq!(end.end, End::Moved);
        assert!(rig.lib().join("A").join("02.m4a").exists());
        assert_eq!(measured.load(Ordering::SeqCst), if cancel { 0 } else { 2 });
        assert_eq!(std::fs::read(&old).unwrap() == before, cancel);
    }
}

#[tokio::test]
async fn closing_does_not_undo_a_cancel_and_a_retry_is_not_one() {
    for (how, want) in [
        ("cancel and close", Halt::Never),
        ("replaced", Halt::Later),
        ("close", Halt::Later),
        ("nothing", Halt::No),
    ] {
        let rig = Rig::new().await;
        let begun = rig.begin().await;
        match how {
            "cancel and close" => {
                rig.queue.lock().await.cancel(&begun.attempt.id);
                rig.shutdown.trigger();
            }
            "replaced" => rig.queue.lock().await.items[0].attempt += 1,
            "close" => rig.shutdown.trigger(),
            _ => {}
        }
        assert_eq!(begun.run().halt_loudness(), want, "{how}");
    }
}

/// Saved as the person asks, not after the move: closing the app may come
/// first, and a stuck item reads only as replaced.
#[tokio::test]
async fn a_cancel_or_removal_is_on_disk_at_once() {
    use crate::services::download_queue::staging::journal::loudness_unwanted;
    for how in [
        "nothing",
        "cancel",
        "abort",
        "stuck cancel",
        "stuck abort",
        "stuck delete",
        "stuck clear",
    ] {
        let rig = Rig::new().await;
        let begun = rig.begin().await;
        rig.processing(&begun).await;
        // The files are kept from here on: no `.cancelled` note is written.
        assert!(begun.run().may_start_moving().await);
        {
            let mut q = rig.queue.lock().await;
            let id = &begun.attempt.id;
            if how.starts_with("stuck") {
                assert!(q.fail_stalled_attempt(&begun.attempt, "stuck"));
            }
            match how {
                "cancel" | "stuck cancel" => assert!(q.cancel(id)),
                "abort" | "stuck abort" => drop(q.abort_all()),
                "stuck delete" => assert!(q.delete(id).unwrap()),
                "stuck clear" => assert_eq!(q.clear_all(), 1),
                _ => {}
            }
        }
        assert_eq!(
            loudness_unwanted(&rig.records(), &begun.id()),
            how != "nothing",
            "{how}"
        );
    }
}

/// The stuck item stays failed, so its run reads as replaced, not cancelled.
#[tokio::test]
async fn cancelling_a_stuck_item_during_the_move_leaves_the_older_songs_alone() {
    for abort in [true, false] {
        let mut rig = Rig::new().await;
        let measured = Arc::new(AtomicUsize::new(0));
        rig.measured = Some(measured.clone());
        let begun = rig.begin().await;
        std::fs::create_dir_all(rig.lib().join("A")).unwrap();
        std::fs::create_dir_all(begun.dir().join("A")).unwrap();
        let old = rig.lib().join("A").join("01.m4a");
        let new = begun.dir().join("A").join("02.m4a");
        for song in [&old, &new] {
            minimal_alac(song, 16, 44_100);
            let mut tag = mp4ameta::Tag::read_from_path(song).unwrap();
            tag.set_data(
                mp4ameta::FreeformIdent::new_static("MeedyaMeta", "AppleMusicAlbumId"),
                mp4ameta::Data::Utf8("100".to_string()),
            );
            tag.write_to_path(song).unwrap();
        }
        rig.processing(&begun).await;
        let run = begun.run().clone();
        run.prepare(&passed(&[&new]), &AtomicBool::new(false))
            .unwrap();
        assert!(run.may_start_moving().await);
        {
            let mut q = rig.queue.lock().await;
            assert!(q.fail_stalled_attempt(&begun.attempt, "stuck"));
            if abort {
                q.abort_all();
            } else {
                q.cancel(&begun.attempt.id);
            }
        }
        run.move_in_showing_progress().await.unwrap().unwrap();
        assert!(rig.lib().join("A").join("02.m4a").exists());
        assert_eq!(measured.load(Ordering::SeqCst), 0, "abort: {abort}");
        // Marked as dealt with, so no later start measures it either.
        let record = rig.record(&begun.id()).unwrap();
        assert_eq!(record.loudness_covered, 1, "abort: {abort}");
    }
}
