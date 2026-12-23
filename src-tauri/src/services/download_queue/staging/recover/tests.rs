// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Paths are compared as paths, never as text: Windows joins with "\".

use super::*;
use crate::models::download::DownloadRequest;
use crate::models::settings::AppSettings;
use crate::services::download_queue::staging::journal::{
    identity_or_unknown, note_cancelled, RUN_JOURNAL_VERSION,
};
use crate::services::download_queue::staging::publish;
use crate::services::download_queue::{new_queue_handle, PersistedQueueItem};
use crate::services::held_files::{WriteStore, RECORDS_FILE};
use crate::utils::working_folders::STAGING_DIR_NAME;
use meedya_core::metadata::SaveSettings;
use std::sync::atomic::AtomicUsize;
use std::sync::Mutex;
use std::time::SystemTime;

const URL: &str = "https://music.apple.com/us/album/x/1";
const ITEM: &str = "item-1";

struct Rig {
    dir: tempfile::TempDir,
    said: Arc<Mutex<Vec<String>>>,
    queue_changed: Arc<AtomicBool>,
    finisher: Finisher,
}

impl Rig {
    /// A song whose text holds "bad" fails its check, one with "odd" cannot be
    /// fully checked, any other passes.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        for d in ["lib", "data"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        let store: &'static WriteStore =
            Box::leak(Box::new(WriteStore::new(data.join(RECORDS_FILE))));
        // The shared library insists on recovery before the first publish.
        let _ = pubs::recover_all(
            &SaveSettings::default(),
            store,
            &held_files::recovery_settings(store),
        );
        let notes = Box::leak(Box::new(tag_save::Store::at(&dir.path().join("notes"))));
        let said: Arc<Mutex<Vec<String>>> = Arc::default();
        let lines = said.clone();
        let tools = Tools {
            data_dir: data,
            store,
            notes,
            say: Box::new(move |line| lines.lock().unwrap().push(line.to_string())),
            still_busy: Box::new(|| {}),
            check: Box::new(|_| SavedVerdict::Passed),
            loudness: None,
        };
        let queue_changed: Arc<AtomicBool> = Arc::default();
        let changed = queue_changed.clone();
        let finisher = Finisher {
            tools: Arc::new(tools),
            check_fully: Arc::new(|path| match std::fs::read_to_string(path) {
                Ok(t) if t.contains("bad") => SavedVerdict::Failed,
                Ok(t) if !t.contains("odd") => SavedVerdict::Passed,
                _ => SavedVerdict::NotFullyChecked,
            }),
            can_check: true,
            queue: new_queue_handle(),
            closing: Arc::default(),
            stop: Arc::default(),
            signs: Arc::default(),
            quiet: QUIET,
            search: Arc::new(AlbumSearch::from_templates(&[])),
            probe: Arc::new(answers),
            probe_limit: PROBE_LIMIT,
            started: tokio::time::Instant::now(),
            said_waiting: Arc::default(),
            queue_changed: Arc::new(move || changed.store(true, Ordering::SeqCst)),
        };
        Self {
            dir,
            said,
            queue_changed,
            finisher,
        }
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
    fn folder(&self, id: &str) -> PathBuf {
        self.lib().join(STAGING_DIR_NAME).join(id)
    }

    /// A run in the library `lib` with these files in its folder.
    fn run_in(&self, lib: &Path, id: &str, state: RunState, files: &[(&str, &str)]) -> RunJournal {
        let run = RunJournal {
            version: RUN_JOURNAL_VERSION,
            run_id: id.into(),
            machine_id: machine_id(&self.data()).unwrap(),
            download_id: ITEM.into(),
            links: vec![URL.into()],
            history_id: Some("h1".into()),
            first_started_at: SystemTime::now(),
            staging_dir: lib.join(STAGING_DIR_NAME).join(id),
            library_root: lib.to_path_buf(),
            library_identity: identity_or_unknown(lib),
            same_drive: false,
            state,
            plan: None,
            files: Vec::new(),
            records_updated: false,
            check_tries: 0,
            loudness_covered: 0,
            single_song: false,
            loudness_not_wanted: false,
        };
        std::fs::create_dir_all(&run.staging_dir).unwrap();
        for (rel, text) in files {
            put(&run.staging_dir, rel, text);
        }
        run.save(&self.records()).unwrap();
        run
    }

    fn run(&self, id: &str, state: RunState, files: &[(&str, &str)]) -> RunJournal {
        self.run_in(&self.lib(), id, state, files)
    }

    /// A run whose files were checked and whose plan is fixed.
    fn planned(&self, id: &str, files: &[(&str, &str)]) -> RunJournal {
        let mut run = self.run(id, RunState::Processing, files);
        let planned = self.finisher.plan_again(&self.records(), &mut run);
        assert!(matches!(planned, Ok(Planned::Ready)));
        assert_eq!(run.state, RunState::ReadyToPublish);
        run
    }

    /// Puts the run's item back in the queue, as a start does.
    async fn restore(&self, run_id: Option<&str>, error: Option<&str>) {
        self.finisher.queue.lock().await.restore_items(
            vec![PersistedQueueItem {
                id: ITEM.into(),
                request: DownloadRequest {
                    urls: vec![URL.into()],
                    ..Default::default()
                },
                created_at: "2026-12-23T00:00:00Z".into(),
                error: error.map(str::to_string),
                service: None,
                staging_run: run_id.map(str::to_string),
            }],
            &AppSettings::default(),
        );
    }

    async fn state(&self) -> DownloadState {
        self.finisher.queue.lock().await.items[0]
            .status
            .state
            .clone()
    }

    fn record(&self, id: &str) -> Option<RunJournal> {
        RunJournal::load(&self.records(), id).unwrap()
    }

    fn said(&self, text: &str) -> bool {
        self.said.lock().unwrap().iter().any(|l| l.contains(text))
    }

    fn quiet(&self) -> bool {
        self.said.lock().unwrap().is_empty()
    }

    /// Everything on disk: path and content.
    fn all(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out: Vec<_> = walk(self.dir.path())
            .into_iter()
            // Taking a lock leaves its empty file.
            .filter(|p| p.extension().is_none_or(|e| e != "lock"))
            .map(|p| (p.clone(), std::fs::read(&p).unwrap()))
            .collect();
        out.sort();
        out
    }
}

fn at(dir: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(dir.to_path_buf(), |p, part| p.join(part))
}

/// A path inside a folder, made of its parts.
fn rel(path: &str) -> PathBuf {
    path.split('/').collect()
}

fn put(dir: &Path, rel: &str, text: &str) -> PathBuf {
    let path = at(dir, rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    path
}

fn text(dir: &Path, rel: &str) -> String {
    std::fs::read_to_string(at(dir, rel)).unwrap_or_default()
}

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

const SONG: &str = "Artist/Album/01 One.m4a";
const TWO: &str = "Artist/Album/02 Two.m4a";
const LYRICS: &str = "Artist/Album/01 One.lrc";

// ------------------------------------------------------------
// Nothing to do
// ------------------------------------------------------------

#[test]
fn with_no_records_nothing_is_held_or_written() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let queue = new_queue_handle();
    assert!(look_in(&data, &queue).is_none());
    assert!(!data.exists());
    // An empty records folder, or only a lock file in it, is nothing either.
    put(&records_dir(&data), "aaaa1111.lock", "");
    assert!(look_in(&data, &queue).is_none());
    assert_eq!(walk(dir.path()).len(), 1);
    let waiting = queue.blocking_lock().installs_waiting.clone();
    assert_eq!(waiting.load(Ordering::SeqCst), 0);
}

/// The order in which the app starts things.
#[test]
fn the_app_starts_this_in_the_right_place() {
    let lib = include_str!("../../../../lib.rs");
    let place = |what: &str| {
        let found: Vec<_> = lib.match_indices(what).collect();
        assert_eq!(found.len(), 1, "{what}");
        found[0].0
    };
    let order = [
        "utils::tag_save::start(app.handle());",
        "staging::recover::look(",
        "            setup_queue_recovery(app,",
        "= services::download_queue::run_pending_repairs(",
        // Nothing found: the repairs start by themselves, as they always did.
        "None => {\n                        tauri::async_runtime::spawn(repairs);",
        "staging::recover::run_at_start(",
        "finish.await;\n                            repairs.await;",
    ];
    let places: Vec<_> = order.iter().map(|w| place(w)).collect();
    assert!(places.is_sorted(), "{places:?}");
}

/// Files must not be stranded by switching the route off.
#[test]
fn whether_the_route_is_on_is_never_asked() {
    let code = include_str!("../recover.rs");
    assert!(!code.contains("staging_enabled"));
    assert!(!code.contains("STAGING_ROUTE_READY"));
}

// ------------------------------------------------------------
// Holding the queue
// ------------------------------------------------------------

/// The hold as [`look`] takes it, from inside a test's runtime.
async fn found(rig: &Rig) -> Unfinished {
    let (data, queue) = (rig.data(), rig.finisher.queue.clone());
    tokio::task::spawn_blocking(move || look_in(&data, &queue))
        .await
        .unwrap()
        .expect("a record")
}

async fn queue_is_free(queue: &QueueHandle) -> bool {
    let mut q = queue.lock().await;
    q.maintenance.is_none() && q.next_pending().is_some()
}

const POLL: Duration = Duration::from_millis(5);

#[tokio::test]
async fn no_download_starts_until_it_is_done() {
    let rig = Rig::new();
    rig.planned("aaaa1111", &[(SONG, "one")]);
    let found = found(&rig).await;
    rig.restore(None, None).await;
    let queue = rig.finisher.queue.clone();
    assert!(queue.lock().await.next_pending().is_none());
    let inside = queue.clone();
    let work = async move {
        let mut q = inside.lock().await;
        assert!(q.maintenance.is_some());
        assert!(q.next_pending().is_none());
    };
    let shutdown = ShutdownSignal::new();
    assert!(with_queue_held(&queue, &shutdown, found, async { true }, POLL, work).await);
    assert!(queue_is_free(&queue).await);
}

#[tokio::test]
async fn a_fault_still_lets_the_queue_go() {
    let rig = Rig::new();
    rig.run("aaaa1111", RunState::Downloading, &[]);
    let found = found(&rig).await;
    rig.restore(None, None).await;
    let queue = rig.finisher.queue.clone();
    let shutdown = ShutdownSignal::new();
    let work = async { panic!("a fault, on purpose") };
    assert!(!with_queue_held(&queue, &shutdown, found, async { true }, POLL, work).await);
    assert!(queue_is_free(&queue).await);
}

#[tokio::test]
async fn nothing_is_done_when_saving_never_became_possible() {
    let rig = Rig::new();
    rig.run("aaaa1111", RunState::Downloading, &[]);
    let found = found(&rig).await;
    rig.restore(None, None).await;
    let queue = rig.finisher.queue.clone();
    let shutdown = ShutdownSignal::new();
    let ran = Arc::new(AtomicBool::new(false));
    let mark = ran.clone();
    let work = async move { mark.store(true, Ordering::SeqCst) };
    with_queue_held(&queue, &shutdown, found, async { false }, POLL, work).await;
    assert!(!ran.load(Ordering::SeqCst));
    assert!(queue_is_free(&queue).await);
}

#[tokio::test]
async fn it_waits_its_turn_and_stops_waiting_when_closing() {
    let rig = Rig::new();
    rig.run("aaaa1111", RunState::Downloading, &[]);
    let found = found(&rig).await;
    let queue = rig.finisher.queue.clone();
    let taken = queue.lock().await.reserve_maintenance().unwrap();
    let shutdown = ShutdownSignal::new();
    let closing = shutdown.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        closing.trigger();
    });
    let work = async { panic!("not while something else has the slot") };
    assert!(with_queue_held(&queue, &shutdown, found, async { true }, POLL, work).await);
    // The other holder's slot is not given away.
    assert_eq!(queue.lock().await.maintenance, Some(taken));
}

// ------------------------------------------------------------
// Each state
// ------------------------------------------------------------

#[tokio::test]
async fn a_move_that_had_not_begun_is_carried_out() {
    let rig = Rig::new();
    rig.planned("aaaa1111", &[(SONG, "one"), (LYRICS, "la"), (TWO, "bad")]);
    // Since then the library got a file of that name: it is not overwritten.
    put(&rig.lib(), SONG, "mine");
    rig.restore(Some("aaaa1111"), None).await;
    rig.finisher.run().await;

    assert_eq!(text(&rig.lib(), SONG), "mine");
    let texts: Vec<_> = walk(&at(&rig.lib(), "Artist"))
        .iter()
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect();
    assert_eq!(texts.iter().filter(|t| *t == "one").count(), 1);
    assert_eq!(texts.iter().filter(|t| *t == "la").count(), 1);
    assert!(!texts.iter().any(|t| t == "bad"));
    assert!(rig.said(NOW_IN) && rig.said("failed its check and was kept"));
    // Over and done with: neither record nor folder stays.
    assert!(rig.record("aaaa1111").is_none());
    assert!(!rig.folder("aaaa1111").exists());
    // Kept just now, so none of its later tries is used up.
    let songs = kept_list(&rig.data()).unwrap();
    assert_eq!(songs.len(), 1);
    assert_eq!(songs[0].runs_left, failed_keep::RETRIES);

    // Its item is not downloaded a second time.
    assert_eq!(rig.state().await, DownloadState::Complete);
    assert!(rig.queue_changed.load(Ordering::SeqCst));
    let q = rig.finisher.queue.lock().await;
    let place = q.items[0].status.output_path.clone().unwrap();
    assert!(Path::new(&place).starts_with(at(&rig.lib(), "Artist/Album")));
}

#[tokio::test]
async fn an_item_is_marked_complete_only_for_its_own_finished_run() {
    // Queued again since with another folder.
    let rig = Rig::new();
    rig.planned("aaaa1111", &[(SONG, "one")]);
    rig.restore(Some("bbbb2222"), None).await;
    rig.finisher.run().await;
    assert_eq!(text(&rig.lib(), SONG), "one");
    assert_eq!(rig.state().await, DownloadState::Queued);

    // What arrived of a failed download went in; the download stays failed.
    let rig = Rig::new();
    let mut run = rig.planned("aaaa1111", &[(SONG, "one")]);
    run.history_id = None;
    run.save(&rig.records()).unwrap();
    rig.restore(Some("aaaa1111"), Some("it failed")).await;
    rig.finisher.run().await;
    assert_eq!(text(&rig.lib(), SONG), "one");
    assert_eq!(rig.state().await, DownloadState::Error);
}

#[test]
fn a_move_that_was_broken_off_is_finished() {
    let rig = Rig::new();
    let mut run = rig.planned("aaaa1111", &[(SONG, "one"), (TWO, "two")]);
    let lock = RunLock::try_take(&rig.records(), "aaaa1111")
        .unwrap()
        .unwrap();
    // Stops as a crash would, just after the first song was moved in and
    // before the record could say so.
    let library = rig.lib();
    publish::stop_before_a_change(|| {});
    let _ = carry_out(
        &rig.finisher.tools,
        &rig.records(),
        &mut run,
        &lock,
        None,
        &|| crate::services::download_queue::staging::album_loudness::Halt::No,
    );
    publish::stop_before_changes(false);
    drop(lock);
    std::fs::rename(at(&run.staging_dir, SONG), at(&library, SONG)).unwrap();
    let stopped = rig.record("aaaa1111").unwrap();
    assert_eq!(stopped.state, RunState::Publishing);
    assert!(!stopped.nothing_moved());

    let machine = machine_id(&rig.data()).unwrap();
    let done = rig
        .finisher
        .finish_run("aaaa1111", &machine, Recovery::FinishPublishing);
    assert!(done.unwrap().iter().any(|l| l == NOW_IN));
    assert_eq!(text(&library, SONG), "one");
    assert_eq!(text(&library, TWO), "two");
    // Recognised, not put in a second time.
    assert_eq!(walk(&at(&library, "Artist")).len(), 2);
    assert!(rig.record("aaaa1111").is_none());
}

#[tokio::test]
async fn records_still_to_be_brought_up_to_date_are() {
    let rig = Rig::new();
    let mut run = rig.planned("aaaa1111", &[(SONG, "one")]);
    // The move ended; bringing the records up to date did not.
    std::fs::rename(at(&run.staging_dir, SONG), put(&rig.lib(), SONG, "")).unwrap();
    run.files[0].started = true;
    run.files[0].result = FileResult::Moved {
        to: at(Path::new(""), SONG),
    };
    run.state = RunState::Updating;
    run.save(&rig.records()).unwrap();
    rig.restore(Some("aaaa1111"), None).await;
    rig.finisher.run().await;
    assert_eq!(text(&rig.lib(), SONG), "one");
    assert!(rig.record("aaaa1111").is_none());
    assert!(!rig.folder("aaaa1111").exists());
    assert_eq!(rig.state().await, DownloadState::Complete);
    assert!(rig.quiet());
}

#[tokio::test]
async fn an_unfinished_download_is_left_to_its_queue_item() {
    for (state, error) in [
        (RunState::Downloading, None),
        (RunState::Downloading, Some("it failed")),
        (RunState::Processing, None),
    ] {
        let rig = Rig::new();
        rig.run("aaaa1111", state, &[(SONG, "one")]);
        rig.restore(Some("aaaa1111"), error).await;
        let before = rig.all();
        rig.finisher.run().await;
        assert_eq!(rig.all(), before);
        assert!(rig.quiet());
        assert_ne!(rig.state().await, DownloadState::Complete);
    }
}

#[tokio::test]
async fn once_its_item_is_gone_only_what_passes_is_moved_in() {
    for state in [RunState::Downloading, RunState::Processing] {
        let rig = Rig::new();
        rig.run(
            "aaaa1111",
            state,
            &[
                (SONG, "one"),
                (TWO, "bad"),
                ("Artist/Album/03 T.m4a", "odd"),
            ],
        );
        rig.finisher.run().await;
        assert_eq!(text(&rig.lib(), SONG), "one");
        assert_eq!(walk(&at(&rig.lib(), "Artist")).len(), 1);
        // The damaged one is on the kept list, the other still in its folder.
        let songs = kept_list(&rig.data()).unwrap();
        assert_eq!(songs.len(), 1);
        assert_eq!(text(&songs[0].folder, TWO), "bad");
        assert_eq!(
            text(&rig.folder("aaaa1111"), "Artist/Album/03 T.m4a"),
            "odd"
        );
        assert!(rig.said(NOT_CHECKED));

        // The next start says so again and moves nothing.
        rig.said.lock().unwrap().clear();
        rig.finisher.run().await;
        assert!(rig.said("still in"));
        assert_eq!(
            text(&rig.folder("aaaa1111"), "Artist/Album/03 T.m4a"),
            "odd"
        );
        assert_eq!(walk(&at(&rig.lib(), "Artist")).len(), 1);
    }
}

/// A failed item is not downloaded again by itself, and no attempt uses a
/// folder the tidying-up had begun in.
#[tokio::test]
async fn a_failed_items_tidied_folder_is_not_waited_for() {
    let rig = Rig::new();
    rig.run("aaaa1111", RunState::Processing, &[(SONG, "one")]);
    rig.restore(Some("aaaa1111"), Some("it failed")).await;
    rig.finisher.run().await;
    assert_eq!(text(&rig.lib(), SONG), "one");
    assert_eq!(rig.state().await, DownloadState::Error);
}

#[tokio::test]
async fn an_empty_folder_goes_without_a_word() {
    let rig = Rig::new();
    rig.run("aaaa1111", RunState::Downloading, &[]);
    rig.finisher.run().await;
    assert!(rig.record("aaaa1111").is_none());
    assert!(!rig.folder("aaaa1111").exists());
    assert!(rig.quiet());
}

#[tokio::test]
async fn a_run_whose_folder_was_removed_by_hand_is_forgotten() {
    let rig = Rig::new();
    rig.run("aaaa1111", RunState::Processing, &[(SONG, "one")]);
    std::fs::remove_dir_all(rig.lib().join(STAGING_DIR_NAME)).unwrap();
    rig.finisher.run().await;
    // Not where drives have no file numbers: then it cannot be told.
    if identity_or_unknown(&rig.lib()) != (0, 0) {
        assert!(rig.record("aaaa1111").is_none());
    }
}

#[tokio::test]
async fn without_a_checker_the_files_wait_for_the_next_start() {
    let mut rig = Rig::new();
    rig.run("aaaa1111", RunState::Downloading, &[(SONG, "odd")]);
    rig.finisher.can_check = false;
    let before = rig.all();
    rig.finisher.run().await;
    assert_eq!(rig.all(), before);
    assert!(rig.said("FFmpeg"));
}

/// A stop between planning and moving must not turn "held back" into "was
/// checked before".
#[tokio::test]
async fn a_file_held_back_stays_held_back_when_planned_again() {
    let rig = Rig::new();
    rig.planned("aaaa1111", &[(SONG, "odd"), (TWO, "two")]);
    rig.finisher.run().await;
    assert_eq!(text(&rig.lib(), TWO), "two");
    assert_eq!(text(&rig.lib(), SONG), "");
    assert_eq!(text(&rig.folder("aaaa1111"), SONG), "odd");
}

/// A file that changed after its check is checked again.
#[tokio::test]
async fn a_changed_file_is_not_taken_at_its_old_word() {
    let rig = Rig::new();
    let run = rig.planned("aaaa1111", &[(SONG, "one")]);
    put(&run.staging_dir, SONG, "bad");
    rig.finisher.run().await;
    assert_eq!(text(&rig.lib(), SONG), "");
    assert_eq!(kept_list(&rig.data()).unwrap().len(), 1);
}

#[tokio::test]
async fn throwing_away_a_cancelled_download_is_finished() {
    let rig = Rig::new();
    let mine = put(&rig.lib(), SONG, "mine");
    rig.run("aaaa1111", RunState::Discarding, &[(SONG, "one")]);
    rig.finisher.run().await;
    assert!(!rig.folder("aaaa1111").exists());
    assert!(rig.record("aaaa1111").is_none());
    assert_eq!(std::fs::read_to_string(mine).unwrap(), "mine");
    assert!(rig.said(CANCELLED));

    // Never a folder that is not one of MeedyaDL's own.
    let rig = Rig::new();
    let mut run = rig.run("aaaa1111", RunState::Discarding, &[]);
    run.staging_dir = rig.lib().join("aaaa1111");
    put(&run.staging_dir, SONG, "mine");
    run.save(&rig.records()).unwrap();
    let before = rig.all();
    rig.finisher.run().await;
    assert_eq!(rig.all(), before);
    assert!(rig.said("could not be removed yet"));
}

#[tokio::test]
async fn files_left_behind_stay_and_are_named_again() {
    let rig = Rig::new();
    let mut run = rig.run("aaaa1111", RunState::PublishedWithLeft, &[(SONG, "one")]);
    run.records_updated = true;
    run.save(&rig.records()).unwrap();
    let before = rig.all();
    rig.finisher.run().await;
    assert_eq!(rig.all(), before);
    assert!(rig.said("still in"));

    // Taken out by hand since: nothing is left to say.
    rig.said.lock().unwrap().clear();
    std::fs::remove_file(at(&run.staging_dir, SONG)).unwrap();
    rig.finisher.run().await;
    assert!(rig.quiet());
    assert!(rig.record("aaaa1111").is_none());
    assert!(!run.staging_dir.exists());
}

/// Even a record that says "all moved" is not believed over a file.
#[tokio::test]
async fn a_finished_runs_folder_is_removed_only_when_empty() {
    let rig = Rig::new();
    let mut run = rig.run("aaaa1111", RunState::Published, &[(SONG, "one")]);
    run.records_updated = true;
    run.save(&rig.records()).unwrap();
    let before = rig.all();
    rig.finisher.run().await;
    assert_eq!(rig.all(), before);
    std::fs::remove_file(at(&run.staging_dir, SONG)).unwrap();
    rig.finisher.run().await;
    assert!(!run.staging_dir.exists());
    assert_eq!(walk(&rig.records()).len(), 0);
}

#[tokio::test]
async fn records_of_others_and_damaged_ones_are_not_touched() {
    let rig = Rig::new();
    let mut run = rig.run("aaaa1111", RunState::ReadyToPublish, &[(SONG, "one")]);
    run.machine_id = "another".into();
    run.save(&rig.records()).unwrap();
    put(&rig.records(), "bbbb2222.json", "{ half a rec");
    let before = rig.all();
    rig.finisher.run().await;
    assert_eq!(rig.all(), before);
    assert!(rig.said("1 record(s) of unfinished downloads could not be read"));
}

#[tokio::test]
async fn a_run_in_use_is_left_alone() {
    let rig = Rig::new();
    rig.planned("aaaa1111", &[(SONG, "one")]);
    let before = rig.all();
    let lock = RunLock::try_take(&rig.records(), "aaaa1111").unwrap();
    rig.finisher.run().await;
    drop(lock);
    assert_eq!(rig.all(), before);
}

// ------------------------------------------------------------
// Drives, and closing
// ------------------------------------------------------------

#[tokio::test]
async fn a_drive_that_is_away_changes_nothing() {
    for state in [
        RunState::Downloading,
        RunState::Processing,
        RunState::ReadyToPublish,
        RunState::Updating,
        RunState::Discarding,
    ] {
        let rig = Rig::new();
        if state == RunState::ReadyToPublish {
            rig.planned("aaaa1111", &[(SONG, "one")]);
        } else {
            rig.run("aaaa1111", state, &[(SONG, "one")]);
        }
        let away = rig.dir.path().join("away");
        std::fs::rename(rig.lib(), &away).unwrap();
        let before = rig.all();
        rig.finisher.run().await;
        assert_eq!(rig.all(), before);
        assert!(!rig.lib().exists());
        assert!(rig.said("is not there just now"));

        // Back again: now it is finished.
        std::fs::rename(&away, rig.lib()).unwrap();
        rig.finisher.run().await;
        assert!(rig.record("aaaa1111").is_none() || state == RunState::Updating);
    }
}

#[tokio::test]
async fn a_drive_that_hangs_holds_up_only_its_own_files() {
    let mut rig = Rig::new();
    let hung = rig.dir.path().join("hung");
    std::fs::create_dir(&hung).unwrap();
    rig.run_in(&hung, "aaaa1111", RunState::Processing, &[(SONG, "one")]);
    rig.run_in(&hung, "bbbb2222", RunState::Processing, &[(TWO, "two")]);
    rig.run("cccc3333", RunState::Processing, &[(SONG, "three")]);
    let asked = Arc::new(AtomicUsize::new(0));
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let (count, stuck, wait) = (asked.clone(), hung.clone(), Mutex::new(wait));
    rig.finisher.probe = Arc::new(move |library, folder| {
        if library == stuck {
            count.fetch_add(1, Ordering::SeqCst);
            // Hangs until the test is over.
            let _ = wait.lock().unwrap().recv();
        }
        answers(library, folder)
    });
    rig.finisher.probe_limit = Duration::from_millis(100);
    rig.finisher.run().await;
    // Asked once, not once for each download on it.
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert!(rig.said("did not answer"));
    assert_eq!(text(&rig.lib(), SONG), "three");
    assert_eq!(walk(&hung).len(), 2);
    assert!(rig.record("aaaa1111").is_some() && rig.record("bbbb2222").is_some());
    drop(release);
    assert_eq!(PROBE_LIMIT, Duration::from_secs(10));
}

#[tokio::test]
async fn closing_stops_it_before_anything_moves() {
    let rig = Rig::new();
    rig.planned("aaaa1111", &[(SONG, "one")]);
    let before = rig.all();
    rig.finisher.stop.store(true, Ordering::SeqCst);
    rig.finisher.run().await;
    // Also when it was already on its way.
    let (finisher, machine) = (rig.finisher.clone(), machine_id(&rig.data()).unwrap());
    let done = tokio::task::spawn_blocking(move || {
        finisher.finish_run("aaaa1111", &machine, Recovery::FinishPublishing)
    });
    assert!(done.await.unwrap().is_err());
    assert_eq!(rig.all(), before);
}

// ------------------------------------------------------------
// Kept songs
// ------------------------------------------------------------

/// A run whose one song failed its check, dealt with by a first start.
async fn with_a_kept_song() -> Rig {
    let rig = Rig::new();
    rig.run("aaaa1111", RunState::Processing, &[(SONG, "bad")]);
    rig.finisher.run().await;
    assert_eq!(kept_list(&rig.data()).unwrap().len(), 1);
    rig.said.lock().unwrap().clear();
    rig
}

#[tokio::test]
async fn a_kept_song_that_passes_now_goes_in_and_its_records_go() {
    let rig = with_a_kept_song().await;
    let song = kept_list(&rig.data()).unwrap().remove(0);
    put(&song.folder, SONG, "good again");
    rig.finisher.run().await;
    assert_eq!(text(&rig.lib(), SONG), "good again");
    assert!(rig.said("passes now and is in your library"));
    assert!(kept_list(&rig.data()).unwrap().is_empty());
    assert!(!has_records(&rig.records()));
}

#[tokio::test]
async fn a_kept_song_that_still_fails_uses_one_try_a_start() {
    let rig = with_a_kept_song().await;
    rig.finisher.run().await;
    let songs = kept_list(&rig.data()).unwrap();
    assert_eq!(songs[0].runs_left, failed_keep::RETRIES - 1);
    assert_eq!(text(&songs[0].folder, SONG), "bad");
}

#[tokio::test]
async fn a_kept_song_on_a_hung_drive_is_not_looked_at() {
    let mut rig = with_a_kept_song().await;
    let before = rig.all();
    rig.finisher.probe = Arc::new(|_, _| {
        std::thread::sleep(Duration::from_millis(400));
        true
    });
    rig.finisher.probe_limit = Duration::from_millis(20);
    rig.finisher.run().await;
    assert_eq!(rig.all(), before);
    assert!(rig.said("did not answer"));
}

/// The download goes first: it may still be handing the song over.
#[test]
fn downloads_come_before_kept_songs() {
    let code = include_str!("../recover.rs");
    let body = code.split("    async fn run(&self) {").nth(1).unwrap();
    assert!(body.find("self.deal_with(").unwrap() < body.find("self.kept_songs(").unwrap());
}

// ------------------------------------------------------------
// Cancelled
// ------------------------------------------------------------

/// Closed before the folder could be thrown away: the record still says the
/// download was going on.
#[tokio::test]
async fn a_cancelled_download_never_ends_up_in_the_library() {
    for state in [
        RunState::Downloading,
        RunState::Processing,
        RunState::ReadyToPublish,
    ] {
        let rig = Rig::new();
        if state == RunState::ReadyToPublish {
            rig.planned("aaaa1111", &[(SONG, "one")]);
        } else {
            rig.run("aaaa1111", state, &[(SONG, "one")]);
        }
        note_cancelled(&rig.records(), "aaaa1111").unwrap();
        // The person's own Retry uses another folder, so it changes nothing.
        rig.restore(None, None).await;
        rig.finisher.run().await;
        assert!(!at(&rig.lib(), "Artist").exists(), "{state:?}");
        assert!(!rig.folder("aaaa1111").exists());
        assert!(rig.said(CANCELLED));
        assert_eq!(rig.state().await, DownloadState::Queued);
        // Record, note and lock are all gone.
        assert!(walk(&rig.records())
            .iter()
            .all(|p| p.extension().unwrap() == "lock"));
    }
}

/// Once files have moved a cancel no longer throws the rest away.
#[tokio::test]
async fn a_cancel_after_the_move_began_changes_nothing() {
    let rig = Rig::new();
    let mut run = rig.planned("aaaa1111", &[(SONG, "one"), (TWO, "two")]);
    std::fs::rename(at(&run.staging_dir, SONG), put(&rig.lib(), SONG, "")).unwrap();
    run.files[0].started = true;
    run.files[0].result = FileResult::Moved { to: rel(SONG) };
    run.state = RunState::Publishing;
    run.save(&rig.records()).unwrap();
    note_cancelled(&rig.records(), "aaaa1111").unwrap();
    rig.finisher.run().await;
    assert_eq!(text(&rig.lib(), SONG), "one");
    assert_eq!(text(&rig.lib(), TWO), "two");
}

// ------------------------------------------------------------
// Partly moved
// ------------------------------------------------------------

/// A lossless song with an Apple Music number, as `facts` reads them.
fn real_song(dir: &Path, rel: &str, id: &str) {
    let path = put(dir, rel, "");
    crate::services::metadata_tag_service::test_support::minimal_alac(&path, 16, 44_100);
    let mut tag = mp4ameta::Tag::read_from_path(&path).unwrap();
    tag.set_data(
        mp4ameta::FreeformIdent::new_static("MeedyaMeta", "AppleMusicSongId"),
        mp4ameta::Data::Utf8(id.to_string()),
    );
    tag.write_to_path(&path).unwrap();
}

/// The first of two songs is in the library, the second had to wait.
fn part_moved(rig: &mut Rig) -> RunJournal {
    rig.finisher.check_fully = Arc::new(|_| SavedVerdict::Passed);
    let mut run = rig.run("aaaa1111", RunState::Processing, &[]);
    real_song(&run.staging_dir, SONG, "1");
    real_song(&run.staging_dir, TWO, "2");
    put(&run.staging_dir, "Artist/Album/02 Two.lrc", "la");
    let planned = rig.finisher.plan_again(&rig.records(), &mut run);
    assert!(matches!(planned, Ok(Planned::Ready)));
    std::fs::rename(at(&run.staging_dir, SONG), put(&rig.lib(), SONG, "")).unwrap();
    for f in &mut run.files {
        f.started = true;
        f.result = if f.staged == rel(SONG) {
            FileResult::Moved { to: rel(SONG) }
        } else {
            FileResult::Retry {
                why: "the disk was full".into(),
            }
        };
    }
    run.state = RunState::Publishing;
    run.save(&rig.records()).unwrap();
    run
}

#[tokio::test]
async fn a_song_downloaded_again_meanwhile_does_not_get_a_second_copy() {
    let mut rig = Rig::new();
    part_moved(&mut rig);
    // The whole album came down again by another way: the same song, but not
    // byte for byte the same file.
    real_song(&rig.lib(), TWO, "2");
    let path = at(&rig.lib(), TWO);
    let mut tag = mp4ameta::Tag::read_from_path(&path).unwrap();
    tag.set_comment("another download");
    tag.write_to_path(&path).unwrap();
    rig.finisher.run().await;
    let mut names: Vec<_> = walk(&at(&rig.lib(), "Artist"))
        .iter()
        .map(|p| p.file_name().unwrap().to_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["01 One.m4a", "02 Two.lrc", "02 Two.m4a"]);
    assert!(rig.record("aaaa1111").is_none());
}

/// Another song of that name is not taken for it.
#[tokio::test]
async fn a_different_song_in_its_place_is_kept_beside_it() {
    let mut rig = Rig::new();
    part_moved(&mut rig);
    real_song(&rig.lib(), TWO, "3");
    rig.finisher.run().await;
    // Both songs of that name, the first song and the lyrics.
    assert_eq!(walk(&at(&rig.lib(), "Artist")).len(), 4);
}

/// What is left of a part-moved download is moved later; its item must not
/// download the whole of it again.
#[tokio::test]
async fn the_item_of_a_partly_moved_download_does_not_download_again() {
    // Still waiting after this start, because its place is taken by a file
    // where the album folder should be.
    let mut rig = Rig::new();
    let mut run = part_moved(&mut rig);
    for f in run.files.iter_mut().filter(|f| f.staged != rel(SONG)) {
        f.wanted = rel("Blocked").join(f.staged.file_name().unwrap());
    }
    for step in &mut run.plan.as_mut().unwrap().steps {
        if let Step::Set { wanted_media, .. } = step {
            *wanted_media = rel("Blocked").join(wanted_media.file_name().unwrap());
        }
    }
    run.save(&rig.records()).unwrap();
    put(&rig.lib(), "Blocked", "a file");
    rig.restore(Some("aaaa1111"), None).await;
    rig.finisher.run().await;
    assert_eq!(rig.record("aaaa1111").unwrap().state, RunState::Publishing);
    assert_eq!(rig.state().await, DownloadState::Complete);
    let warned = !rig.finisher.queue.lock().await.items[0]
        .status
        .warnings
        .is_empty();
    assert!(warned);

    // The same with the whole drive away.
    let mut rig = Rig::new();
    part_moved(&mut rig);
    std::fs::rename(rig.lib(), rig.dir.path().join("away")).unwrap();
    rig.restore(Some("aaaa1111"), None).await;
    rig.finisher.run().await;
    assert_eq!(rig.state().await, DownloadState::Complete);
    assert!(rig.record("aaaa1111").is_some());
}

// ------------------------------------------------------------
// Folders that are away, and folders that are gone
// ------------------------------------------------------------

/// An unmounted drive can leave an empty folder of the library's name.
#[tokio::test]
async fn an_empty_folder_in_the_drives_place_forgets_nothing() {
    let rig = Rig::new();
    let mut run = rig.run("aaaa1111", RunState::PublishedWithLeft, &[(SONG, "one")]);
    run.records_updated = true;
    run.save(&rig.records()).unwrap();
    let away = rig.dir.path().join("away");
    std::fs::rename(rig.lib(), &away).unwrap();
    std::fs::create_dir(rig.lib()).unwrap();
    rig.finisher.run().await;
    assert_eq!(rig.record("aaaa1111"), Some(run));
    assert!(rig.said("is not there just now"));
    // Back again, the files are named again.
    std::fs::remove_dir(rig.lib()).unwrap();
    std::fs::rename(&away, rig.lib()).unwrap();
    rig.finisher.run().await;
    assert!(rig.said("still in"));
}

/// The whole working folder was removed by hand.
#[tokio::test]
async fn discarding_ends_when_the_working_folder_is_gone() {
    let rig = Rig::new();
    let run = rig.run("aaaa1111", RunState::Discarding, &[(SONG, "one")]);
    std::fs::remove_dir_all(rig.lib().join(STAGING_DIR_NAME)).unwrap();
    // On a drive without file numbers it cannot be told.
    if run.library_identity != (0, 0) {
        rig.finisher.run().await;
        assert!(rig.record("aaaa1111").is_none());
        assert!(rig.quiet());
    }
}

/// A run in the app's own folder (a synced library), whose folder was never
/// made or was removed.
#[tokio::test]
async fn a_missing_folder_in_the_apps_own_folder_is_gone() {
    for (state, root_too) in [
        (RunState::Downloading, false),
        (RunState::Downloading, true),
        (RunState::Discarding, true),
        (RunState::PublishedWithLeft, true),
    ] {
        let rig = Rig::new();
        let mut run = rig.run("aaaa1111", state, &[]);
        run.staging_dir = rig.data().join("staging").join("aaaa1111");
        run.records_updated = true;
        run.save(&rig.records()).unwrap();
        if !root_too {
            std::fs::create_dir(rig.data().join("staging")).unwrap();
            if identity_or_unknown(&rig.data()) == (0, 0) {
                continue;
            }
        }
        rig.finisher.run().await;
        assert!(rig.record("aaaa1111").is_none(), "{state:?} {root_too}");
        assert!(rig.quiet(), "{state:?} {root_too}");
    }
}

// ------------------------------------------------------------
// Checks that did not finish
// ------------------------------------------------------------

/// A first start that held one song back, because its check did not finish.
async fn with_a_song_held_back() -> Rig {
    let rig = Rig::new();
    rig.run(
        "aaaa1111",
        RunState::Processing,
        &[
            (SONG, "one"),
            (TWO, "odd"),
            ("Artist/Album/02 Two.lrc", "la"),
        ],
    );
    rig.finisher.run().await;
    assert_eq!(text(&rig.folder("aaaa1111"), TWO), "odd");
    assert!(rig.said(NOT_CHECKED));
    rig.said.lock().unwrap().clear();
    rig
}

#[tokio::test]
async fn a_song_whose_check_finishes_later_goes_in() {
    let mut rig = with_a_song_held_back().await;
    rig.finisher.check_fully = Arc::new(|_| SavedVerdict::Passed);
    rig.finisher.run().await;
    assert_eq!(text(&rig.lib(), TWO), "odd");
    assert_eq!(text(&rig.lib(), "Artist/Album/02 Two.lrc"), "la");
    assert!(rig.said(NOW_IN) && !rig.said("still in"));
    assert!(rig.record("aaaa1111").is_none());
    assert!(!rig.folder("aaaa1111").exists());
}

#[tokio::test]
async fn a_song_that_turns_out_damaged_goes_to_the_kept_songs() {
    let mut rig = with_a_song_held_back().await;
    rig.finisher.check_fully = Arc::new(|_| SavedVerdict::Failed);
    rig.finisher.run().await;
    assert_eq!(text(&rig.lib(), TWO), "");
    let songs = kept_list(&rig.data()).unwrap();
    assert_eq!(songs.len(), 1);
    assert_eq!(text(&songs[0].folder, TWO), "odd");
}

#[tokio::test]
async fn an_unfinished_check_is_tried_at_three_starts_only() {
    let mut rig = with_a_song_held_back().await;
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    rig.finisher.check_fully = Arc::new(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        SavedVerdict::NotFullyChecked
    });
    // Without a checker no try is used up.
    rig.finisher.can_check = false;
    rig.finisher.run().await;
    rig.finisher.can_check = true;
    for start in 1..=5 {
        rig.said.lock().unwrap().clear();
        rig.finisher.run().await;
        assert_eq!(asked.load(Ordering::SeqCst), start.min(3));
        assert!(rig.said("still in"));
        assert_eq!(rig.said(CHECKED_AGAIN), start < 3);
        assert_eq!(text(&rig.folder("aaaa1111"), TWO), "odd");
    }
}

// ------------------------------------------------------------
// Work that stands still
// ------------------------------------------------------------

/// A drive that answered at first and hangs afterwards.
#[tokio::test]
async fn work_that_stands_still_is_said_and_then_not_waited_for() {
    let mut rig = Rig::new();
    rig.run("aaaa1111", RunState::Processing, &[(SONG, "one")]);
    rig.run("bbbb2222", RunState::Processing, &[(TWO, "two")]);
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    rig.finisher.check_fully = Arc::new(move |_| {
        // Hangs until the test is over.
        let _ = wait.lock().unwrap().recv();
        SavedVerdict::NotFullyChecked
    });
    rig.finisher.quiet = Quiet {
        say: Duration::from_millis(200),
        give_up: Duration::from_millis(600),
        poll: Duration::from_millis(20),
    };
    let ended = tokio::time::timeout(Duration::from_secs(20), rig.finisher.run()).await;
    assert!(ended.is_ok());
    assert!(rig.said(STILL_WAITING) && rig.said(NOT_WAITED_FOR));
    // Nothing more is begun, and MeedyaDL itself is not closing.
    assert!(rig.finisher.stop.load(Ordering::SeqCst));
    assert!(!rig.finisher.closing.load(Ordering::SeqCst));
    assert_eq!(text(&rig.folder("bbbb2222"), TWO), "two");
    assert!(!at(&rig.lib(), "Artist").exists());
    drop(release);
}

/// Work that goes on is waited for however long it takes.
#[tokio::test]
async fn slow_work_that_goes_on_is_waited_for() {
    let mut rig = Rig::new();
    rig.finisher.quiet = Quiet {
        say: Duration::from_secs(5),
        give_up: Duration::from_millis(1500),
        poll: Duration::from_millis(20),
    };
    let signs = rig.finisher.signs.clone();
    let done = rig.finisher.blocking(move |_| {
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(100));
            signs.fetch_add(1, Ordering::Relaxed);
        }
        7
    });
    assert_eq!(done.await, Ok(7));
    assert!(rig.quiet());
}

/// That it is still going on is said once all the same, however many pieces
/// the work has.
#[tokio::test]
async fn slow_work_that_goes_on_is_spoken_of_once() {
    let mut rig = Rig::new();
    rig.finisher.quiet = Quiet {
        say: Duration::from_millis(400),
        give_up: Duration::from_secs(20),
        poll: Duration::from_millis(20),
    };
    for _ in 0..5 {
        let signs = rig.finisher.signs.clone();
        let done = rig.finisher.blocking(move |_| {
            for _ in 0..10 {
                std::thread::sleep(Duration::from_millis(25));
                signs.fetch_add(1, Ordering::Relaxed);
            }
        });
        assert_eq!(done.await, Ok(()));
    }
    assert_eq!(*rig.said.lock().unwrap(), [STILL_WAITING]);
}

/// Given up on, or closed, after the first of two songs.
#[tokio::test]
async fn an_item_marked_complete_says_when_songs_are_still_to_come() {
    let mut rig = Rig::new();
    let mut run = rig.run("aaaa1111", RunState::Processing, &[]);
    real_song(&run.staging_dir, SONG, "1");
    real_song(&run.staging_dir, TWO, "2");
    // The library has the first, so that one is checked again when its turn
    // comes. The stop arrives then.
    real_song(&rig.lib(), SONG, "1");
    rig.finisher.check_fully = Arc::new(|_| SavedVerdict::Passed);
    let planned = rig.finisher.plan_again(&rig.records(), &mut run);
    assert!(matches!(planned, Ok(Planned::Ready)));
    let (stop, records) = (rig.finisher.stop.clone(), rig.records());
    let tools = Arc::get_mut(&mut rig.finisher.tools).unwrap();
    tools.check = Box::new(move |_| {
        let saved = RunJournal::load(&records, "aaaa1111").unwrap();
        if saved.is_some_and(|run| run.files.iter().any(|f| f.started)) {
            stop.store(true, Ordering::SeqCst);
        }
        SavedVerdict::Passed
    });
    rig.restore(Some("aaaa1111"), None).await;
    rig.finisher.run().await;
    assert!(!at(&rig.lib(), TWO).exists());
    assert!(at(&run.staging_dir, TWO).exists());
    assert_eq!(rig.state().await, DownloadState::Complete);
    let warnings = rig.finisher.queue.lock().await.items[0]
        .status
        .warnings
        .clone();
    assert_eq!(warnings, [REST_LATER]);
    // Saved also when nobody waits for the work any longer.
    assert!(rig.queue_changed.load(Ordering::SeqCst));

    // The next start keeps the promise.
    let tools = Arc::get_mut(&mut rig.finisher.tools).unwrap();
    tools.check = Box::new(|_| SavedVerdict::Passed);
    rig.finisher.stop.store(false, Ordering::SeqCst);
    rig.finisher.run().await;
    assert!(at(&rig.lib(), TWO).exists());
    assert!(rig.record("aaaa1111").is_none());
}

/// Reading files that are already checked, and looking through the library,
/// can take longer than the limit on a slow drive.
#[tokio::test]
async fn reading_is_a_sign_that_the_work_goes_on() {
    let rig = Rig::new();
    let big = rig.dir.path().join("big");
    std::fs::write(&big, vec![7u8; (3 << 20) + 1]).unwrap();
    put(&rig.lib(), SONG, "one");
    let lib = rig.lib();
    let signs = rig.finisher.signs.clone();
    let counts = rig.finisher.blocking(move |_| {
        let since = |job: &dyn Fn()| {
            let before = signs.load(Ordering::Relaxed);
            job();
            signs.load(Ordering::Relaxed) - before
        };
        let go = AtomicBool::new(false);
        [
            since(&|| {
                fingerprint(&big).unwrap();
            }),
            since(&|| {
                facts::list_staged(&lib, &go).unwrap();
            }),
            since(&|| {
                crate::services::library_check::read::candidate_album_dirs(
                    &lib,
                    "Not there",
                    &AlbumSearch::from_templates(&[]),
                    &go,
                );
            }),
        ]
    });
    let [file, folder, search] = counts.await.unwrap();
    // One for each megabyte, and at least one for each folder and file.
    assert_eq!(file, 4);
    assert!(folder >= 3 && search >= 1, "{folder} {search}");
}

/// A cancelled run is to go, so its files are not said to be kept.
#[tokio::test]
async fn a_cancelled_run_that_cannot_be_removed_is_not_said_to_be_kept() {
    let rig = Rig::new();
    let mut run = rig.run("aaaa1111", RunState::Processing, &[(SONG, "one")]);
    // Not one of the folders MeedyaDL may delete.
    run.staging_dir = rig.lib().join("aaaa1111");
    put(&run.staging_dir, SONG, "one");
    run.save(&rig.records()).unwrap();
    note_cancelled(&rig.records(), "aaaa1111").unwrap();
    rig.finisher.run().await;
    assert_eq!(text(&run.staging_dir, SONG), "one");
    assert!(rig.said("could not be removed yet") && !rig.said("still in its working"));
}

/// Closed while the album is being measured: the record stays, and the next
/// start measures it.
#[tokio::test]
async fn album_loudness_stopped_at_closing_is_done_at_the_next_start() {
    use crate::services::download_queue::staging::album_loudness::AlbumGain;
    let mut rig = Rig::new();
    rig.finisher.check_fully = Arc::new(|_| SavedVerdict::Passed);
    for (rel, id) in [(SONG, "1"), (TWO, "2")] {
        let root = if id == "1" {
            rig.lib()
        } else {
            rig.run("aaaa1111", RunState::Processing, &[]).staging_dir
        };
        real_song(&root, rel, id);
        let path = at(&root, rel);
        let mut tag = mp4ameta::Tag::read_from_path(&path).unwrap();
        tag.set_data(
            mp4ameta::FreeformIdent::new_static("MeedyaMeta", "AppleMusicAlbumId"),
            mp4ameta::Data::Utf8("100".to_string()),
        );
        tag.write_to_path(&path).unwrap();
    }
    let measured = Arc::new(AtomicUsize::new(0));
    let (count, stop) = (measured.clone(), rig.finisher.stop.clone());
    let tools = Arc::get_mut(&mut rig.finisher.tools).unwrap();
    tools.loudness = Some(AlbumGain {
        reference_level: -18.0,
        prevent_clipping: false,
        measure: Box::new(move |_, _| {
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                stop.store(true, Ordering::SeqCst);
            }
            Ok((-12.0, 0.5))
        }),
        cloud_only: Box::new(|_| false),
    });
    rig.finisher.run().await;
    assert!(at(&rig.lib(), TWO).exists());
    assert_eq!(measured.load(Ordering::SeqCst), 1);
    let record = rig.record("aaaa1111").expect("it is still owed");
    assert_eq!(record.loudness_covered, 0);

    rig.finisher.stop.store(false, Ordering::SeqCst);
    rig.finisher.run().await;
    assert_eq!(measured.load(Ordering::SeqCst), 3);
    assert!(rig.record("aaaa1111").is_none());
}
