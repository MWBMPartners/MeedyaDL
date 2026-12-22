// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Tests for repairing damaged downloads (#1508). The downloader and the
// checker are stand-ins; the tag copy and the swap are the real ones, on
// small real MP4 files in temporary folders.

use super::*;
use crate::models::manifest::{ManifestFile, ManifestSource, ManifestTrack};
use crate::models::settings::AppSettings;
use crate::services::metadata_tag_service::test_support::minimal_m4a_with_codec;
use crate::utils::tag_save::{self, SaveConfig, Store};
use meedya_core::metadata::check::{not_checked, Part};
use mp4ameta::{Data, Fourcc, FreeformIdent, Tag};
use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;
use std::time::SystemTime;

const ALBUM: &str = "https://music.apple.com/gb/album/x/100";
/// Bytes at the end of a file that the stand-in checker calls damaged. They
/// form an ordinary empty box, so the file's tags still read.
const DAMAGE: &[u8] = b"\0\0\0\x0ffreeDAMAGED";

/// What a stand-in file says about itself.
#[derive(Debug, Clone, Copy)]
struct Make {
    codec: &'static [u8; 4],
    song: u32,
    rating: Option<u8>,
    damaged: bool,
    /// A tag of the person's own, which a repair must keep.
    note: Option<&'static str>,
    /// Stands for how the sound is encoded: files with the same word have
    /// the same sound packets. `"unreadable"` has none that can be read and
    /// `"short"` too few to compare.
    sound: &'static str,
}

const GOOD: Make = Make {
    codec: b"alac",
    song: 7,
    rating: Some(4),
    damaged: false,
    note: None,
    sound: "same",
};
const BAD: Make = Make {
    damaged: true,
    note: Some("mine"),
    ..GOOD
};

fn make(path: &Path, spec: Make) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    minimal_m4a_with_codec(path, spec.codec);
    let mut tag = Tag::read_from_path(path).unwrap();
    tag.set_data(
        Fourcc(*b"cnID"),
        Data::BeSigned(spec.song.to_be_bytes().to_vec()),
    );
    if let Some(rating) = spec.rating {
        tag.set_data(Fourcc(*b"rtng"), Data::Reserved(vec![rating]));
    }
    tag.set_data(
        FreeformIdent::new_static("com.example", "Sound"),
        Data::Utf8(spec.sound.to_string()),
    );
    if let Some(note) = spec.note {
        tag.set_data(
            FreeformIdent::new_static("com.example", "Note"),
            Data::Utf8(note.to_string()),
        );
    }
    tag.write_to_path(path).unwrap();
    if spec.damaged {
        let mut bytes = std::fs::read(path).unwrap();
        bytes.extend_from_slice(DAMAGE);
        std::fs::write(path, bytes).unwrap();
    }
}

fn is_damaged(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|b| b.ends_with(DAMAGE))
}

/// What the next download does.
#[derive(Debug, Clone, Copy)]
enum Fetch {
    Give(Make),
    Offline,
    Fail,
    NotOffered,
    /// The person cancels while it runs.
    Cancel,
}

#[derive(Default)]
struct Seen {
    /// The folders downloads were written into.
    fetched: Vec<PathBuf>,
    /// The format each download asked for.
    asked: Vec<Wanted>,
    /// What each swap was asked with.
    swaps: Vec<(FileFacts, Option<PendingRetry>)>,
    /// The depths files were checked at.
    depths: Vec<CheckDepths>,
}

struct Fake {
    script: Mutex<VecDeque<Fetch>>,
    seen: Mutex<Seen>,
    config: SaveConfig,
    store: Store,
    cloud: Mutex<HashSet<PathBuf>>,
    /// Changes the damaged file just before the swap.
    touch_before_swap: AtomicBool,
    /// The person cancels while a file is checked.
    cancel_in_check: AtomicBool,
    /// The checker says it cannot run.
    cannot_run: AtomicBool,
}

impl RepairTools for Fake {
    fn fetch<'a>(
        &'a self,
        target: &'a RepairTarget,
        folder: &'a Path,
        cancel: Arc<AtomicBool>,
    ) -> Pin<Box<dyn Future<Output = Result<PathBuf, FetchError>> + Send + 'a>> {
        Box::pin(async move {
            {
                let mut seen = self.seen.lock().unwrap();
                seen.fetched.push(folder.to_path_buf());
                seen.asked.push(target.asking());
            }
            let next = self
                .script
                .lock()
                .unwrap()
                .pop_front()
                .expect("an unexpected download");
            match next {
                Fetch::Give(spec) => {
                    let path = folder.join("Artist/Album/01 Plain.m4a");
                    make(&path, spec);
                    Ok(path)
                }
                Fetch::Offline => Err(FetchError::Offline),
                Fetch::Fail => Err(FetchError::Failed("no".into())),
                Fetch::NotOffered => Err(FetchError::NotOffered),
                Fetch::Cancel => {
                    std::fs::write(folder.join("half"), b"half").unwrap();
                    cancel.store(true, Ordering::Relaxed);
                    Err(FetchError::Cancelled)
                }
            }
        })
    }

    fn signature(&self, path: &Path) -> Option<Signature> {
        let codec = match &crate::services::library_check::codec::sound_format(path)? {
            b"alac" => "alac",
            b"ec-3" => "eac3",
            b"ac-3" => "ac3",
            _ => "aac",
        };
        Some(Signature {
            video: Vec::new(),
            audio: vec![(codec.to_string(), 2, 44100, 16)],
        })
    }

    fn aac_high_efficiency(&self, _path: &Path) -> Option<bool> {
        Some(false)
    }

    fn packets(&self, path: &Path, _cancel: &AtomicBool) -> Option<Vec<Packet>> {
        let sound = Tag::read_from_path(path)
            .ok()?
            .strings_of(&FreeformIdent::new_static("com.example", "Sound"))
            .next()?
            .to_string();
        let count = if sound == "short" { 199 } else { 300 };
        (sound != "unreadable").then(|| {
            (0..count)
                .map(|i| packet(100, format!("{sound} {i}")))
                .collect()
        })
    }

    fn copy_tags(&self, from: &Path, to: &Path) -> Result<(), String> {
        tag_save::copy_all_tags_with(&self.config, &self.store, None, from, to)
    }

    fn replace(
        &self,
        path: &Path,
        copy: &Path,
        expected: &FileFacts,
        previous: Option<&PendingRetry>,
    ) -> Result<(), NotReplaced> {
        self.seen
            .lock()
            .unwrap()
            .swaps
            .push((*expected, previous.cloned()));
        if self.touch_before_swap.load(Ordering::Relaxed) {
            let mut bytes = std::fs::read(path).unwrap();
            bytes.extend_from_slice(b"\0\0\0\x08free");
            std::fs::write(path, bytes).unwrap();
        }
        tag_save::replace_damaged_with(
            &self.config,
            &self.store,
            None,
            path,
            copy,
            expected,
            previous,
        )
    }

    fn cloud_only(&self, path: &Path) -> bool {
        self.cloud.lock().unwrap().contains(path)
    }
}

struct Checker(Arc<Fake>, Arc<AtomicBool>);

impl MediaChecker for Checker {
    fn check(&self, request: &CheckRequest<'_>) -> CheckReport {
        self.0.seen.lock().unwrap().depths.push(request.depths);
        let mut report = not_checked(
            request.path,
            Part::Sound,
            CannotRun::TimedOut { after_secs: 1 },
        );
        if self.0.cancel_in_check.load(Ordering::Relaxed) {
            self.1.store(true, Ordering::Relaxed);
            report.outcome = Outcome::Cancelled;
        } else if self.0.cannot_run.load(Ordering::Relaxed) {
        } else if request.depths.audio < Depth::Full {
            // A lowered check fails everything, to show it is not believed.
            report.outcome = Outcome::Failed {
                part: Part::Sound,
                reason: "quick".into(),
            };
        } else if is_damaged(request.path) {
            report.outcome = Outcome::Failed {
                part: Part::Sound,
                reason: "broken".into(),
            };
        } else {
            report.outcome = Outcome::Passed;
        }
        report
    }
}

struct World {
    _dir: tempfile::TempDir,
    library: PathBuf,
    fake: Arc<Fake>,
    env: RepairEnv,
}

impl World {
    fn new(script: &[Fetch]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        // Resolved, so that paths compare equal after the library resolves
        // them.
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let library = root.join("library");
        std::fs::create_dir_all(&library).unwrap();
        let settings = AppSettings {
            output_path: library.to_string_lossy().into_owned(),
            ..AppSettings::default()
        };
        let fake = Arc::new(Fake {
            script: Mutex::new(script.iter().copied().collect()),
            seen: Mutex::default(),
            config: SaveConfig::from_settings(&settings),
            store: Store::at(&root.join("saving")),
            cloud: Mutex::default(),
            touch_before_swap: AtomicBool::new(false),
            cancel_in_check: AtomicBool::new(false),
            cannot_run: AtomicBool::new(false),
        });
        let cancel = Arc::new(AtomicBool::new(false));
        let env = RepairEnv {
            tools: fake.clone(),
            checker: Arc::new(Checker(fake.clone(), cancel.clone())),
            depths: CheckDepths::STANDARD,
            data_dir: root.join("data"),
            cache_dir: root.join("cache"),
            immediate: 2,
            cancel,
        };
        Self {
            _dir: dir,
            library,
            fake,
            env,
        }
    }

    /// A damaged file in `Artist/Album [Explicit]`.
    fn damaged(&self, name: &str) -> PathBuf {
        let path = self.library.join("Artist/Album [Explicit]").join(name);
        make(&path, BAD);
        path
    }

    fn target(&self, path: &Path) -> RepairTarget {
        let urls = vec![ALBUM.to_string()];
        let source = Source {
            download: "download-1",
            urls: &urls,
            overrides: None,
            root: &self.library,
            runs: 3,
        };
        plan_repair(
            self.fake.as_ref(),
            &source,
            path,
            &file_facts(path).unwrap(),
        )
        .expect("repairable")
    }

    async fn repair(&self, targets: Vec<RepairTarget>) -> Vec<Repaired> {
        self.env
            .repair_all(targets, |_| {})
            .await
            .into_iter()
            .map(|r| r.1)
            .collect()
    }

    fn pending(&self) -> Pending {
        load(&self.env.data_dir).unwrap()
    }

    fn fetches(&self) -> usize {
        self.fake.seen.lock().unwrap().fetched.len()
    }

    fn swaps(&self) -> usize {
        self.fake.seen.lock().unwrap().swaps.len()
    }

    fn private_folders(&self) -> usize {
        std::fs::read_dir(self.env.cache_dir.join(REPAIRS_FOLDER)).map_or(0, |d| d.count())
    }

    /// Handles the checks of a download made of `files`.
    async fn handle(&self, files: &[PathBuf], repair: bool, not_ours: &[PathBuf]) -> Handled {
        let urls = vec![ALBUM.to_string()];
        let facts: HashMap<PathBuf, FileFacts> = files
            .iter()
            .filter_map(|p| file_facts(p).ok().map(|f| (p.clone(), f)))
            .collect();
        let reports = files
            .iter()
            .filter_map(|p| {
                let expect = download_check::expect_for(p, None)?;
                Some(self.env.checker.check(&CheckRequest {
                    path: p,
                    expect,
                    depths: self.env.depths,
                    cancel: None,
                }))
            })
            .collect::<Vec<_>>();
        record_checks(&reports, &self.library, &self.env.data_dir);
        let not_ours = not_ours.iter().cloned().collect();
        let download = CheckedDownload {
            source: Source {
                download: "download-1",
                urls: &urls,
                overrides: None,
                root: &self.library,
                runs: 3,
            },
            facts: &facts,
            not_ours: &not_ours,
            repair,
        };
        self.env.handle_check(&download, reports, |_| {}).await
    }
}

/// Everything under `dir` but the download records: path, bytes and time.
fn tree(dir: &Path) -> Vec<(PathBuf, Vec<u8>, Option<SystemTime>)> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            all.push((path.clone(), Vec::new(), None));
            all.extend(tree(&path));
        } else if path.file_name().is_some_and(|n| n != "manifest.meedyadl") {
            let modified = entry.metadata().unwrap().modified().unwrap();
            all.push((path.clone(), std::fs::read(&path).unwrap(), Some(modified)));
        }
    }
    all.sort();
    all
}

fn manifest(folder: &Path, tracks: Vec<ManifestTrack>) {
    std::fs::create_dir_all(folder).unwrap();
    let source: ManifestSource = serde_json::from_value(serde_json::json!({
        "platform": "apple-music",
        "url": ALBUM,
        "downloaded_at": "2026-12-01T00:00:00Z",
        "tracks": tracks,
    }))
    .unwrap();
    std::fs::write(
        folder.join("manifest.meedyadl"),
        serde_json::to_string(&ManifestFile::new(source)).unwrap(),
    )
    .unwrap();
}

fn read_manifest(folder: &Path) -> ManifestFile {
    serde_json::from_str(&std::fs::read_to_string(folder.join("manifest.meedyadl")).unwrap())
        .unwrap()
}

fn note_of(path: &Path) -> Option<String> {
    Tag::read_from_path(path)
        .unwrap()
        .strings_of(&FreeformIdent::new_static("com.example", "Note"))
        .next()
        .map(str::to_string)
}

// ------------------------------------------------------------
// The repair itself
// ------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_file_is_replaced_where_it_is_and_nothing_else_changes() {
    for overwrite in [true, false] {
        let world = World::new(&[Fetch::Give(GOOD)]);
        let album = world.library.join("Artist/Album [Explicit]");
        manifest(&album, Vec::new());
        let damaged = world.damaged("01 Song [Lossless].m4a");
        let healthy = album.join("01 Song.m4a");
        make(&healthy, GOOD);
        std::fs::write(album.join("01 Song [Lossless].lrc"), b"words").unwrap();
        std::fs::write(album.join("Cover.jpg"), b"picture").unwrap();
        let others: Vec<_> = tree(&world.library)
            .into_iter()
            .filter(|f| f.0 != damaged)
            .collect();
        let _ = overwrite; // The setting plays no part: see `repair_options`.

        let handled = world
            .handle(std::slice::from_ref(&damaged), true, &[])
            .await;

        assert_eq!(handled.warnings, Vec::<String>::new());
        assert_eq!(
            handled.log,
            [
                "\"01 Song [Lossless].m4a\" was damaged, so MeedyaDL downloaded it again \
              and put the good copy in its place."
            ]
        );
        assert_eq!(handled.reports[0].outcome, Outcome::Passed);
        assert!(!is_damaged(&damaged));
        // The damaged file's own tags travelled with it.
        assert_eq!(note_of(&damaged).as_deref(), Some("mine"));
        let after: Vec<_> = tree(&world.library)
            .into_iter()
            .filter(|f| f.0 != damaged)
            .collect();
        assert_eq!(
            after, others,
            "no new file or folder, and nothing else changed"
        );
        assert!(read_manifest(&album).checks.is_empty());
        assert!(world.pending().repairs.is_empty());
        assert_eq!(world.private_folders(), 0);
        let seen = world.fake.seen.lock().unwrap();
        assert!(seen.fetched[0].starts_with(&world.env.cache_dir));
        assert!(!seen.fetched[0].starts_with(&world.library));
    }
}

/// Condition 1: the new copy is confirmed from itself, before the damaged
/// file's tags (which would repeat the expected answers) are put on it.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_is_not_the_same_item_and_format_replaces_nothing() {
    for wrong in [
        Make { song: 8, ..GOOD },
        Make {
            rating: Some(2),
            ..GOOD
        },
        Make {
            rating: None,
            ..GOOD
        },
        Make {
            codec: b"ec-3",
            ..GOOD
        },
        Make {
            codec: b"mp4a",
            ..GOOD
        },
    ] {
        let world = World::new(&[Fetch::Give(wrong); 3]);
        let damaged = world.damaged("01 Song.m4a");
        let before = tree(&world.library);
        let results = world.repair(vec![world.target(&damaged)]).await;
        assert_eq!(
            results,
            [Repaired::GaveUp { bad_copies: true }],
            "{wrong:?}"
        );
        assert_eq!(world.fetches(), 3, "one try and two more");
        assert_eq!(world.swaps(), 0);
        assert_eq!(tree(&world.library), before);
        assert!(world.pending().repairs.is_empty());
        assert_eq!(world.private_folders(), 0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_copy_that_fails_its_check_is_never_used_and_two_bad_files_stop_a_download() {
    let still_bad = Make {
        damaged: true,
        ..GOOD
    };
    let world = World::new(&[Fetch::Give(still_bad); 6]);
    let files = [
        world.damaged("01 A.m4a"),
        world.damaged("02 B.m4a"),
        world.damaged("03 C.m4a"),
    ];
    let before = tree(&world.library);
    let targets = files.iter().map(|f| world.target(f)).collect();
    let results = world.repair(targets).await;
    assert_eq!(
        results,
        [
            Repaired::GaveUp { bad_copies: true },
            Repaired::GaveUp { bad_copies: true },
            Repaired::Later { used_a_try: false },
        ]
    );
    assert_eq!(world.fetches(), 6, "the third is not downloaded");
    assert_eq!(tree(&world.library), before);
    let pending = world.pending();
    assert_eq!(pending.repairs.len(), 1);
    assert_eq!(pending.repairs[0].runs_left, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn being_offline_uses_no_try_and_other_trouble_uses_one_a_run() {
    let world = World::new(&[Fetch::Offline]);
    let damaged = world.damaged("01 Song.m4a");
    assert_eq!(
        world.repair(vec![world.target(&damaged)]).await,
        [Repaired::Later { used_a_try: false }]
    );
    assert_eq!(world.pending().repairs[0].runs_left, 3);
    assert_eq!(world.private_folders(), 0);

    // Three later runs, then it is given up.
    for left in [2, 1, 0] {
        world.fake.script.lock().unwrap().extend([Fetch::Fail; 3]);
        let lines = world.env.run_pending(true).await.lines;
        assert!(lines[0].contains("next time it starts"), "{lines:?}");
        assert_eq!(world.pending().repairs[0].runs_left, left);
    }
    world.fake.script.lock().unwrap().extend([Fetch::Fail; 3]);
    let lines = world.env.run_pending(true).await.lines;
    assert!(lines[0].contains("after several tries"), "{lines:?}");
    assert!(world.pending().repairs.is_empty());
    assert!(is_damaged(&damaged));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cloud_only_file_is_neither_downloaded_for_nor_replaced() {
    let world = World::new(&[]);
    let damaged = world.damaged("01 Song.m4a");
    let target = world.target(&damaged);
    world.fake.cloud.lock().unwrap().insert(damaged.clone());
    assert_eq!(
        world.repair(vec![target]).await,
        [Repaired::Later { used_a_try: false }]
    );
    assert_eq!((world.fetches(), world.swaps()), (0, 0));
    // The app itself refuses it too, whatever asked.
    assert!(tag_save::replace_damaged_with(
        &world.fake.config,
        &world.fake.store,
        None,
        Path::new("/no/such/file.m4a"),
        Path::new("/no/such/copy.m4a"),
        &world.pending().repairs[0].facts,
        None,
    )
    .is_err());
    let source = include_str!("../../utils/tag_save.rs");
    let replace = &source[source.index_of("pub fn replace_damaged_with(")..];
    let cloud = replace.index_of("is_cloud_only(path)");
    assert!(cloud < replace.index_of("mm::replace_with_checked("));
}

/// A small helper for the source checks.
trait IndexOf {
    fn index_of(&self, text: &str) -> usize;
}

impl IndexOf for str {
    fn index_of(&self, text: &str) -> usize {
        self.find(text)
            .unwrap_or_else(|| panic!("{text} not found"))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_changed_after_its_check_is_left_alone() {
    // Changed before the repair starts: nothing is downloaded.
    let world = World::new(&[]);
    let damaged = world.damaged("01 Song.m4a");
    let target = world.target(&damaged);
    make(
        &damaged,
        Make {
            note: Some("edited"),
            ..BAD
        },
    );
    let before = tree(&world.library);
    assert_eq!(world.repair(vec![target]).await, [Repaired::Changed]);
    assert_eq!(world.fetches(), 0);
    assert_eq!(tree(&world.library), before);
    assert!(world.pending().repairs.is_empty());

    // Changed at the last moment: the library refuses, and that is final. New
    // facts are never taken.
    let world = World::new(&[Fetch::Give(GOOD)]);
    let damaged = world.damaged("01 Song.m4a");
    let target = world.target(&damaged);
    let facts = target.facts;
    world.fake.touch_before_swap.store(true, Ordering::Relaxed);
    assert_eq!(world.repair(vec![target]).await, [Repaired::Changed]);
    assert!(is_damaged(&damaged) || note_of(&damaged).is_some());
    assert_eq!(note_of(&damaged).as_deref(), Some("mine"));
    assert_eq!((world.fetches(), world.swaps()), (1, 1));
    assert_eq!(world.fake.seen.lock().unwrap().swaps[0].0, facts);
    assert!(world.pending().repairs.is_empty());
    assert_eq!(world.private_folders(), 0);
}

#[test]
fn a_drive_that_cannot_show_a_file_is_unchanged_is_said_to_be_so() {
    let world = World::new(&[]);
    let damaged = world.damaged("01 Song.m4a");
    let urls = vec![ALBUM.to_string()];
    let source = Source {
        download: "d",
        urls: &urls,
        overrides: None,
        root: &world.library,
        runs: 3,
    };
    let mut facts = file_facts(&damaged).unwrap();
    facts.changed = None;
    assert_eq!(
        plan_repair(world.fake.as_ref(), &source, &damaged, &facts).unwrap_err(),
        NotRepairable::CannotShow
    );
    for end in [Repaired::Changed, Repaired::CannotShow] {
        let line = message("x.m4a", &end);
        assert!(!line.contains("changed after"), "{line}");
        assert!(!line.contains("someone"), "{line}");
    }
    assert!(message("x", &Repaired::Changed).contains("could not confirm the file is unchanged"));
    assert!(message("x", &Repaired::CannotShow).contains("its drive cannot show"));
}

/// Condition 6: a swap to try again carries the library's note and the same
/// facts.
#[tokio::test(flavor = "multi_thread")]
async fn names_not_found_keep_the_file_and_the_retry_goes_back_with_the_same_facts() {
    let world = World::new(&[Fetch::Give(GOOD)]);
    let damaged = world.damaged("01 Song.m4a");
    // A second name outside every folder MeedyaDL searches.
    let other = world.env.data_dir.parent().unwrap().join("elsewhere.m4a");
    std::fs::hard_link(&damaged, &other).unwrap();
    let target = world.target(&damaged);
    let facts = target.facts;
    assert_eq!(
        world.repair(vec![target]).await,
        [Repaired::Later { used_a_try: false }]
    );
    assert!(is_damaged(&damaged) && is_damaged(&other));
    let kept = world.pending().repairs.remove(0);
    assert_eq!(kept.facts, facts);
    let pending = kept.pending.clone().expect("the library's note");
    assert!(kept.copy.is_some(), "the checked copy is kept");

    // The next run: no new download, the same facts, the note handed back.
    world.env.run_pending(true).await;
    assert_eq!(world.fetches(), 1);
    let seen = world.fake.seen.lock().unwrap();
    assert_eq!(seen.swaps.len(), 2);
    assert_eq!(seen.swaps[1].0, facts);
    assert_eq!(seen.swaps[1].1.as_ref(), Some(&pending));
    assert!(
        is_damaged(&damaged) && is_damaged(&other),
        "all names or none"
    );
}

// ------------------------------------------------------------
// Interruptions
// ------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_leaves_the_library_alone_and_removes_the_private_folder() {
    for during_check in [false, true] {
        let script = if during_check {
            Fetch::Give(GOOD)
        } else {
            Fetch::Cancel
        };
        let world = World::new(&[script]);
        let damaged = world.damaged("01 Song.m4a");
        let target = world.target(&damaged);
        world
            .fake
            .cancel_in_check
            .store(during_check, Ordering::Relaxed);
        let before = tree(&world.library);
        assert_eq!(world.repair(vec![target]).await, [Repaired::Stopped]);
        assert_eq!(world.swaps(), 0);
        assert_eq!(tree(&world.library), before);
        assert_eq!(world.private_folders(), 0);
        let pending = world.pending();
        assert_eq!(pending.repairs.len(), 1, "tried again later");
        assert_eq!(pending.repairs[0].runs_left, 3);
        assert_eq!(pending.repairs[0].copy, None);
    }
}

/// A target as it is recorded after its copy passed: where a crash leaves it.
fn verified(world: &World, damaged: &Path) -> RepairTarget {
    let mut target = world.target(damaged);
    let folder = private_folder(&world.env.cache_dir, &target.id);
    let copy = folder.join("new.m4a");
    make(&copy, GOOD);
    target.copy = Some(VerifiedCopy {
        facts: file_facts(&copy).unwrap(),
        path: copy,
    });
    note_repair(&world.env.data_dir, &target);
    target
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_crash_a_checked_copy_is_checked_again_and_swapped_in() {
    // Stopped before the swap.
    let world = World::new(&[]);
    let damaged = world.damaged("01 Song.m4a");
    verified(&world, &damaged);
    let lines = world.env.run_pending(true).await.lines;
    assert!(lines[0].contains("put the good copy"), "{lines:?}");
    assert_eq!((world.fetches(), world.swaps()), (0, 1));
    assert!(!is_damaged(&damaged));
    assert!(world.fake.seen.lock().unwrap().depths.len() == 1);
    assert!(world.pending().repairs.is_empty());
    assert_eq!(world.private_folders(), 0);

    // Stopped just after the swap: the file already is the copy, which is
    // not "changed by someone else".
    let world = World::new(&[]);
    let damaged = world.damaged("01 Song.m4a");
    let target = verified(&world, &damaged);
    std::fs::copy(&target.copy.as_ref().unwrap().path, &damaged).unwrap();
    let lines = world.env.run_pending(true).await.lines;
    assert!(lines[0].contains("put the good copy"), "{lines:?}");
    assert_eq!((world.fetches(), world.swaps()), (0, 0));
    assert!(world.pending().repairs.is_empty());
    assert_eq!(world.private_folders(), 0);
}

/// Condition 3: a copy touched after it passed is not used.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_changed_after_its_check_is_thrown_away() {
    let world = World::new(&[Fetch::Give(GOOD)]);
    let damaged = world.damaged("01 Song.m4a");
    let target = verified(&world, &damaged);
    let stale = target.copy.as_ref().unwrap().path.clone();
    make(
        &stale,
        Make {
            note: Some("touched"),
            ..GOOD
        },
    );
    world.env.run_pending(true).await;
    assert_eq!(world.fetches(), 1, "downloaded again");
    assert_eq!(note_of(&damaged).as_deref(), Some("mine"));
}

#[test]
fn private_folders_with_no_record_are_removed_and_the_record_is_never_overwritten() {
    let world = World::new(&[]);
    let damaged = world.damaged("01 Song.m4a");
    let target = verified(&world, &damaged);
    let stray = private_folder(&world.env.cache_dir, "stray");
    std::fs::create_dir_all(&stray).unwrap();
    remove_unowned_folders(&world.env.data_dir, &world.env.cache_dir);
    assert!(!stray.exists());
    assert!(private_folder(&world.env.cache_dir, &target.id).exists());
    // An unreadable record: nothing is removed or written over.
    let store = world.env.data_dir.join(STORE_FILE);
    std::fs::write(&store, b"not json").unwrap();
    remove_unowned_folders(&world.env.data_dir, &world.env.cache_dir);
    finish_file(&world.env.data_dir, &damaged, "download-1", true);
    assert_eq!(std::fs::read(&store).unwrap(), b"not json");
    assert!(private_folder(&world.env.cache_dir, &target.id).exists());
}

// ------------------------------------------------------------
// What is repaired at all
// ------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_repaired_when_off_or_not_ours_or_only_a_lowered_check_failed() {
    let world = World::new(&[]);
    let damaged = world.damaged("01 Song.m4a");
    let before = tree(&world.library);
    let handled = world
        .handle(std::slice::from_ref(&damaged), false, &[])
        .await;
    assert_eq!(handled.warnings, [off_message("01 Song.m4a")]);
    let handled = world
        .handle(
            std::slice::from_ref(&damaged),
            true,
            std::slice::from_ref(&damaged),
        )
        .await;
    assert_eq!(handled.warnings, [not_ours_message("01 Song.m4a")]);
    assert_eq!(world.fetches(), 0);
    assert_eq!(tree(&world.library), before);
    assert!(world.pending().repairs.is_empty());

    // A lowered check fails a sound file: the full check passes it.
    let mut world = World::new(&[]);
    let sound = world.library.join("a/01 Song.m4a");
    make(&sound, GOOD);
    world.env.depths.audio = Depth::Quick;
    let handled = world.handle(std::slice::from_ref(&sound), true, &[]).await;
    assert_eq!(handled.reports[0].outcome, Outcome::Passed);
    assert_eq!(world.fetches(), 0);

    // Lowered depths still check the new copy at the standard.
    let mut world = World::new(&[Fetch::Give(GOOD)]);
    let damaged = world.damaged("01 Song.m4a");
    world.env.depths = CheckDepths {
        audio: Depth::Off,
        video: Depth::Off,
        sound_in_video: Depth::Off,
    };
    assert_eq!(
        world.repair(vec![world.target(&damaged)]).await,
        [Repaired::Done]
    );
    assert!(world
        .fake
        .seen
        .lock()
        .unwrap()
        .depths
        .iter()
        .all(|d| !d.below_standard()));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unchecked_file_is_checked_at_a_later_start_and_repaired_if_it_fails() {
    let world = World::new(&[Fetch::Give(GOOD)]);
    let damaged = world.damaged("01 Song.m4a");
    let sound = world.library.join("a/02 Sound.m4a");
    make(&sound, GOOD);
    let edited = world.library.join("a/03 Edited.m4a");
    make(&edited, GOOD);
    world.fake.cannot_run.store(true, Ordering::Relaxed);
    let files = [damaged.clone(), sound.clone(), edited.clone()];
    let handled = world.handle(&files, true, &[]).await;
    assert_eq!(handled.warnings, [will_check_message(3)]);
    assert_eq!(
        will_check_message(3),
        "MeedyaDL could not check 3 file(s) yet; it will check them by itself."
    );
    assert_eq!(world.pending().checks.len(), 3);
    make(
        &edited,
        Make {
            note: Some("edited"),
            ..GOOD
        },
    );

    world.fake.cannot_run.store(false, Ordering::Relaxed);
    let lines = world.env.run_pending(true).await.lines;
    assert!(!is_damaged(&damaged), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("02 Sound.m4a\" passed")));
    let pending = world.pending();
    assert!(pending.checks.is_empty() && pending.repairs.is_empty());
    assert!(
        crate::services::check_records::load(&world.env.data_dir)
            .unwrap()
            .iter()
            .all(|r| r.path == edited),
        "only the edited file keeps its record"
    );
}

#[test]
fn the_song_comes_from_the_tags_or_from_one_clear_manifest_match() {
    let dir = tempfile::tempdir().unwrap();
    let album = dir.path().join("Artist/Album");
    let path = album.join("01 My Song.m4a");
    std::fs::create_dir_all(&album).unwrap();
    minimal_m4a_with_codec(&path, b"alac");
    let track = |id: &str, title: &str| ManifestTrack {
        number: 1,
        disc: 1,
        title: title.to_string(),
        url: None,
        codec: None,
        isrc: None,
        song_id: Some(id.to_string()),
        has_lyricsfile: false,
    };
    manifest(&album, vec![track("41", "My Song")]);
    assert_eq!(manifest_song_id(&path, dir.path()).as_deref(), Some("41"));
    manifest(&album, vec![track("41", "My Song"), track("42", "Song")]);
    assert_eq!(manifest_song_id(&path, dir.path()), None, "two match");
    manifest(&album, vec![track("41", "Another")]);
    assert_eq!(manifest_song_id(&path, dir.path()), None, "title differs");

    let signature = |codec: &str| {
        Some(Signature {
            video: Vec::new(),
            audio: vec![(codec.to_string(), 2, 44100, 16)],
        })
    };
    let of = |codec: &'static [u8; 4], name: &str| {
        minimal_m4a_with_codec(&path, codec);
        read_identity(&path, signature(name), || Some("41".into()))
    };
    assert_eq!(
        of(b"alac", "alac").unwrap().wanted,
        Wanted::Song(SongCodec::Alac)
    );
    assert_eq!(
        of(b"ec-3", "eac3").unwrap().wanted,
        Wanted::Song(SongCodec::Atmos)
    );
    assert_eq!(
        of(b"ac-3", "ac3").unwrap().wanted,
        Wanted::Song(SongCodec::Ac3)
    );
    // The AAC kinds cannot be told apart from the file: an unlabelled one is
    // taken to be plain AAC, and the sound packets decide.
    assert_eq!(
        of(b"mp4a", "aac").unwrap().wanted,
        Wanted::Song(SongCodec::Aac)
    );
    // Sound that does not match what the file says.
    assert_eq!(of(b"mp4a", "alac").unwrap_err().0, Unidentified::Format);
    // A file's own number comes first; with neither, it is not repaired.
    minimal_m4a_with_codec(&path, b"alac");
    let why = |result: Result<Identity, (Unidentified, String)>| result.unwrap_err().0;
    assert_eq!(
        why(read_identity(&path, signature("alac"), || None)),
        Unidentified::Number
    );
    assert_eq!(
        why(read_identity(&path, None, || Some("41".into()))),
        Unidentified::Format
    );
    make(&path, GOOD);
    assert_eq!(
        read_identity(&path, signature("alac"), || Some("41".into()))
            .unwrap()
            .song_id,
        "7"
    );
    std::fs::write(&path, b"not an mp4").unwrap();
    assert_eq!(
        why(read_identity(&path, signature("alac"), || Some(
            "41".into()
        ))),
        Unidentified::Tags
    );
}

#[test]
fn the_makeup_of_a_file_leaves_cover_pictures_out() {
    let json = r#"{"streams":[
        {"codec_type":"audio","codec_name":"alac","channels":2,"sample_rate":"96000",
         "bits_per_raw_sample":"24"},
        {"codec_type":"video","codec_name":"png","width":600,"height":600,
         "disposition":{"attached_pic":1}}]}"#;
    assert_eq!(
        parse_signature(json),
        Some(Signature {
            video: Vec::new(),
            audio: vec![("alac".into(), 2, 96000, 24)],
        })
    );
    assert_eq!(parse_signature(r#"{"streams":[]}"#), None);
    assert_eq!(parse_signature("no"), None);
}

#[test]
fn a_repair_download_asks_for_one_format_and_nothing_extra() {
    use super::super::repair_app::{downloaded_file, repair_options};
    for overwrite in [Some(true), Some(false), None] {
        let own = GamdlOptions {
            overwrite,
            song_codec: Some(SongCodec::Atmos),
            song_codec_priority: Some("atmos,alac,aac".into()),
            save_playlist: Some(true),
            synced_lyrics_only: Some(true),
            ..GamdlOptions::default()
        };
        let options = repair_options(own, &Wanted::Song(SongCodec::Alac));
        assert_eq!(options.song_codec_priority.as_deref(), Some("alac"));
        assert_eq!(options.song_codec, Some(SongCodec::Alac));
        assert_eq!(options.overwrite, Some(false));
        assert_eq!(options.save_playlist, Some(false));
        assert_eq!(options.synced_lyrics_only, None);
    }
    // A web kind goes out under the name the installed GAMDL knows.
    let web = repair_options(GamdlOptions::default(), &Wanted::Song(SongCodec::AacLegacy));
    assert_eq!(
        web.song_codec_priority.as_deref(),
        Some(SongCodec::AacLegacy.to_runtime_cli_string())
    );
    let video = repair_options(
        GamdlOptions {
            music_video_codec_priority: Some("h265,h264".into()),
            ..GamdlOptions::default()
        },
        &Wanted::Video(VideoCodec::H264),
    );
    assert_eq!(video.music_video_codec_priority.as_deref(), Some("h264"));

    let dir = tempfile::tempdir().unwrap();
    let wanted = Wanted::Song(SongCodec::Alac);
    assert!(downloaded_file(dir.path(), &wanted).is_err());
    make(&dir.path().join("A/B/1.m4a"), GOOD);
    std::fs::write(dir.path().join("A/B/Cover.jpg"), b"c").unwrap();
    assert!(downloaded_file(dir.path(), &wanted).is_ok());
    make(&dir.path().join("A/B/2.m4a"), GOOD);
    assert!(downloaded_file(dir.path(), &wanted).is_err(), "two files");
}

// ------------------------------------------------------------
// Rules held by the source
// ------------------------------------------------------------

#[test]
fn a_repair_download_is_never_run_into_the_library() {
    let source = include_str!("repair_app.rs");
    assert!(source.contains("private_run(folder, &target.id)"));
    assert!(source.contains("RunFolder::private(folder, run_id)"));
    for forbidden in ["RunFolder::resolve", "RunFolder::choose", "output_path"] {
        assert!(!source.contains(forbidden), "{forbidden}");
    }
}

/// Condition 7: what a repair could not carry over is logged, never put to
/// the person.
#[test]
fn repair_warnings_are_only_logged() {
    let source = include_str!("../../utils/tag_save.rs");
    let from = source.index_of("// Replacing a damaged file (#1508)");
    let to = source.index_of("// The start-up gate");
    assert!(!source[from..to].contains("record_problem"));
}

#[test]
fn nothing_asks_the_person_to_do_a_repair_themselves() {
    let mut lines = vec![
        off_message("x"),
        unidentified_message("x.m4a", Unidentified::Format),
        unidentified_message("x.m4a", Unidentified::Tags),
        unidentified_message("x.m4v", Unidentified::Number),
        unidentified_message("x.m4v", Unidentified::Link),
        not_ours_message("x"),
        will_check_message(1),
        crate::utils::process::error_guidance("damaged").to_string(),
    ];
    for end in [
        Repaired::Done,
        Repaired::Later { used_a_try: true },
        Repaired::GaveUp { bad_copies: true },
        Repaired::Changed,
        Repaired::CannotShow,
        Repaired::CouldNotReplace,
        Repaired::Unconfirmed,
        Repaired::Stopped,
    ] {
        lines.push(message("x", &end));
    }
    lines.push(include_str!("../download_check.rs").to_string());
    lines.push(include_str!("../../../../help/troubleshooting.md").replace('*', ""));
    for text in &lines {
        let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
        for manual in [
            "Check Again",
            "delete it, then",
            "rename it yourself",
            "Delete the damaged file",
            "Install FFmpeg in",
        ] {
            assert!(!words.contains(manual), "{manual}: {words}");
        }
    }
}

/// Start-up repairs take the queue's slot, so no download runs alongside,
/// and the stuck-slot sweep leaves it alone.
#[test]
fn repairs_never_run_while_a_download_does() {
    let mut queue = DownloadQueue::new();
    let id = queue.enqueue(
        crate::models::download::DownloadRequest {
            urls: vec![ALBUM.to_string()],
            options: None,
            mv_companion_override: None,
            urls_rewritten: false,
        },
        &AppSettings::default(),
    );
    let attempt = queue.next_pending().unwrap().attempt;
    assert_eq!(queue.reserve_maintenance(), None);
    queue.set_complete(&attempt);
    queue.release_slot(&attempt);
    let slot = queue.reserve_maintenance().unwrap();
    assert_eq!(queue.reserve_maintenance(), None);
    assert!(queue.orphaned_slots().is_empty());
    assert!(!queue.release_orphaned_slot(slot));
    queue.retry(&id, &AppSettings::default());
    queue.enqueue(
        crate::models::download::DownloadRequest {
            urls: vec!["https://music.apple.com/gb/album/y/200".to_string()],
            options: None,
            mv_companion_override: None,
            urls_rewritten: false,
        },
        &AppSettings::default(),
    );
    assert!(queue.next_pending().is_none(), "the slot is taken");
    queue.release_maintenance(slot);
    assert!(queue.next_pending().is_some());
}

// ------------------------------------------------------------
// Messages
// ------------------------------------------------------------

#[test]
fn each_reason_a_file_cannot_be_repaired_is_said_truthfully() {
    for (why, line) in [
        (
            Unidentified::Format,
            "\"06 Song.m4a\" is damaged, and MeedyaDL cannot confirm its exact sound format, \
             so it cannot be sure a new copy would match. It was kept as it is.",
        ),
        (
            Unidentified::Tags,
            "\"06 Song.m4a\" is too badly damaged for MeedyaDL to read its details, so it was \
             kept as it is.",
        ),
        (
            Unidentified::Number,
            "\"06 Song.m4a\" is damaged, and MeedyaDL cannot tell which song it is, so it was \
             kept as it is.",
        ),
        (
            Unidentified::Link,
            "\"06 Song.m4a\" is damaged, and MeedyaDL cannot ask Apple Music for just this \
             song, so it was kept as it is.",
        ),
    ] {
        assert_eq!(unidentified_message("06 Song.m4a", why), line);
        let video = unidentified_message("Clip.m4v", why);
        assert!(
            !video.contains("song") && !video.contains("sound"),
            "{video}"
        );
    }
    assert!(unidentified_message("Clip.mp4", Unidentified::Number).contains("which video it is"));
    assert_eq!(
        message("06 Song.m4a", &Repaired::Unconfirmed),
        unidentified_message("06 Song.m4a", Unidentified::Format)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_reason_a_failed_file_is_not_repaired_reaches_the_download() {
    let world = World::new(&[]);
    let no_number = world.library.join("a/01 Song.m4a");
    make(&no_number, BAD);
    let mut tag = Tag::read_from_path(&no_number).unwrap();
    tag.remove_data_of(&Fourcc(*b"cnID"));
    tag.write_to_path(&no_number).unwrap();
    let mut bytes = std::fs::read(&no_number).unwrap();
    bytes.extend_from_slice(DAMAGE);
    std::fs::write(&no_number, bytes).unwrap();
    let unreadable = world.library.join("a/02 Song.m4a");
    std::fs::write(&unreadable, [b"junk".as_slice(), DAMAGE].concat()).unwrap();

    let handled = world.handle(&[no_number, unreadable], true, &[]).await;
    assert_eq!(
        handled.warnings,
        [
            unidentified_message("01 Song.m4a", Unidentified::Number),
            unidentified_message("02 Song.m4a", Unidentified::Tags),
        ]
    );
    assert_eq!(world.fetches(), 0);
}

// ------------------------------------------------------------
// The AAC kinds (D-104)
// ------------------------------------------------------------

/// A damaged plain AAC file, and copies of it.
const AAC: Make = Make {
    codec: b"mp4a",
    ..GOOD
};
const BAD_AAC: Make = Make {
    codec: b"mp4a",
    ..BAD
};
/// A sound copy of another AAC kind.
const OTHER_AAC: Make = Make {
    sound: "other",
    ..AAC
};

fn damaged_aac(world: &World, name: &str) -> PathBuf {
    let path = world.library.join("Artist/Album").join(name);
    make(&path, BAD_AAC);
    path
}

fn asked(world: &World) -> Vec<Wanted> {
    world.fake.seen.lock().unwrap().asked.clone()
}

fn kinds(kinds: &[SongCodec]) -> Vec<Wanted> {
    kinds.iter().cloned().map(Wanted::Song).collect()
}

fn packet(size: u64, checksum: impl Into<String>) -> Packet {
    Packet {
        size,
        checksum: checksum.into(),
    }
}

/// `n` different packets of real sound.
fn sound(n: usize) -> Vec<Packet> {
    (0..n).map(|i| packet(100, format!("{i}"))).collect()
}

/// `sound(n)` with the packets in `at` replaced.
fn changed(n: usize, at: std::ops::Range<usize>) -> Vec<Packet> {
    let mut packets = sound(n);
    for i in at {
        packets[i] = packet(100, format!("changed {i}"));
    }
    packets
}

#[test]
fn packets_decide_only_when_the_start_and_nearly_all_of_them_match() {
    use Encoding::{Different, Same, TooLittle};
    let whole = sound(1000);
    assert_eq!(same_encoding(&whole, &whole), Same);
    // One difference up to the 200th packet refuses; the 201st may differ.
    for at in [0, 199] {
        assert_eq!(
            same_encoding(&changed(1000, at..at + 1), &whole),
            Different,
            "{at}"
        );
    }
    assert_eq!(same_encoding(&changed(1000, 200..201), &whole), Same);
    // 95 in 100 of the packets both have: 50 of 1000 may differ, not 51.
    assert_eq!(same_encoding(&changed(1000, 500..550), &whole), Same);
    assert_eq!(same_encoding(&changed(1000, 500..551), &whole), Different);
    // Only the packets both files have are counted.
    assert_eq!(same_encoding(&sound(300), &whole), Same);
    assert_eq!(same_encoding(&whole, &sound(300)), Same);
    // A very short file, damaged or copy, confirms nothing, even if equal.
    assert_eq!(same_encoding(&sound(199), &whole), TooLittle);
    assert_eq!(same_encoding(&sound(199), &sound(199)), TooLittle);
    assert_eq!(same_encoding(&whole, &sound(199)), TooLittle);
    assert_eq!(same_encoding(&sound(200), &whole), Same);
    assert_eq!(same_encoding(&[], &whole), TooLittle);
    assert_eq!(same_encoding(&[], &[]), TooLittle);
}

#[test]
fn silent_and_repeated_packets_are_not_real_sound() {
    use Encoding::{Different, Same, TooLittle};
    // Three seconds of silence, the same in every kind, then the sound.
    let with_start = |tail: Vec<Packet>| {
        let mut packets = vec![packet(4, "silence"); 129];
        packets.extend(tail);
        packets
    };
    let other = |n: usize| {
        (0..n)
            .map(|i| packet(100, format!("other {i}")))
            .collect::<Vec<_>>()
    };
    // Cut off in the silence, or soon after it: it "matches" any kind.
    for cut in [with_start(Vec::new()), with_start(sound(199))] {
        assert_eq!(same_encoding(&cut, &with_start(other(500))), TooLittle);
        assert_eq!(same_encoding(&cut, &with_start(sound(500))), TooLittle);
    }
    // With enough sound after it, the silence changes nothing, and all of it
    // up to the 200th packet of sound must match.
    let damaged = with_start(sound(500));
    assert_eq!(last_packet_to_match(&damaged), Some(328));
    assert_eq!(same_encoding(&damaged, &with_start(sound(500))), Same);
    assert_eq!(same_encoding(&damaged, &with_start(other(500))), Different);
    let mut one_off = damaged.clone();
    one_off[328] = packet(100, "x");
    assert_eq!(same_encoding(&damaged, &one_off), Different);
    // 16 bytes is still silence; 17 is sound, but only if it occurs once.
    let sized = |size| (0..200).map(|i| packet(size, format!("{i}"))).collect();
    let (small, enough): (Vec<_>, Vec<_>) = (sized(16), sized(17));
    assert_eq!(last_packet_to_match(&small), None);
    assert_eq!(last_packet_to_match(&enough), Some(199));
    assert_eq!(last_packet_to_match(&vec![packet(100, "again"); 900]), None);
}

#[test]
fn the_packet_listing_is_read_by_size_and_checksum() {
    let listing = "#format: frame checksums\n#stream#, dts, pts, duration, size, hash\n\
        0,      -1024,      -1024,     1024,      256, aaaa, S=1,       10, bbbb\n\
        0,          0,          0,     1024,      258, cccc\n\nnonsense\n";
    assert_eq!(
        parse_framemd5(listing),
        [packet(256, "aaaa"), packet(258, "cccc")]
    );
}

#[test]
fn aac_kinds_are_the_recorded_one_then_the_others_of_the_files_profile() {
    use SongCodec::*;
    assert_eq!(
        aac_search(&AacBinaural, Some(false)).to_try,
        [AacBinaural, Aac, AacLegacy, AacDownmix]
    );
    assert_eq!(
        aac_search(&AacHeLegacy, None).to_try,
        [AacHeLegacy, AacHe, AacHeBinaural, AacHeDownmix]
    );
    // A wrongly recorded kind of the other profile is left out.
    assert_eq!(aac_search(&Aac, Some(true)).to_try, HIGH_EFFICIENCY);
    // The recorded kind comes from the label, else the tags, else plain.
    let world = World::new(&[]);
    for (name, kind) in [
        ("01 Song.m4a", Aac),
        ("01 Song [Binaural].m4a", AacBinaural),
        ("01 Song [AAC Legacy].m4a", AacLegacy),
    ] {
        let path = damaged_aac(&world, name);
        let target = world.target(&path);
        assert_eq!(target.asking(), Wanted::Song(kind), "{name}");
        assert_eq!(target.aac.unwrap().downloads, 0);
    }
    // Only AAC is searched.
    let lossless = world.damaged("02 Song.m4a");
    assert_eq!(world.target(&lossless).aac, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_aac_file_is_replaced_by_the_kind_whose_sound_packets_match() {
    // The recorded kind is right.
    let world = World::new(&[Fetch::Give(AAC)]);
    let damaged = damaged_aac(&world, "01 Song.m4a");
    assert_eq!(
        world.repair(vec![world.target(&damaged)]).await,
        [Repaired::Done]
    );
    assert_eq!(asked(&world), kinds(&[SongCodec::Aac]));
    assert_eq!(note_of(&damaged).as_deref(), Some("mine"));
    assert!(!is_damaged(&damaged));

    // It is wrong: another kind matches, after one that is not offered. These
    // use none of the tries at once.
    let world = World::new(&[
        Fetch::Give(OTHER_AAC),
        Fetch::NotOffered,
        Fetch::Give(OTHER_AAC),
        Fetch::Give(AAC),
    ]);
    let damaged = damaged_aac(&world, "01 Song [Binaural].m4a");
    assert_eq!(
        world.repair(vec![world.target(&damaged)]).await,
        [Repaired::Done]
    );
    assert_eq!(
        asked(&world),
        kinds(&[
            SongCodec::AacBinaural,
            SongCodec::Aac,
            SongCodec::AacLegacy,
            SongCodec::AacDownmix
        ])
    );
    assert_eq!(world.swaps(), 1);
    assert!(world.pending().repairs.is_empty());
    assert_eq!(world.private_folders(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_matching_kind_the_file_is_kept_and_no_download_is_called_bad() {
    let world = World::new(&[Fetch::Give(OTHER_AAC); 12]);
    let files = ["01 A.m4a", "02 B.m4a", "03 C.m4a"].map(|n| damaged_aac(&world, n));
    let before = tree(&world.library);
    let targets = files.iter().map(|f| world.target(f)).collect();
    // The third is tried too: mismatches never trip the "two bad files" stop.
    assert_eq!(
        world.repair(targets).await,
        [(); 3].map(|()| Repaired::Unconfirmed)
    );
    assert_eq!(world.fetches(), 12, "four each");
    assert_eq!(world.swaps(), 0);
    assert_eq!(tree(&world.library), before);
    assert!(world.pending().repairs.is_empty());
    assert_eq!(world.private_folders(), 0);
}

/// The packets only add to the other checks.
#[tokio::test(flavor = "multi_thread")]
async fn matching_packets_never_replace_the_other_checks() {
    for wrong in [
        Make { song: 8, ..AAC },
        Make {
            rating: Some(2),
            ..AAC
        },
        Make {
            damaged: true,
            ..AAC
        },
    ] {
        let world = World::new(&[Fetch::Give(wrong); 3]);
        let damaged = damaged_aac(&world, "01 Song.m4a");
        let before = tree(&world.library);
        assert_eq!(
            world.repair(vec![world.target(&damaged)]).await,
            [Repaired::GaveUp { bad_copies: true }],
            "{wrong:?}"
        );
        assert_eq!(world.swaps(), 0);
        assert_eq!(tree(&world.library), before);
    }
    // Another format (here: not AAC at all) is not a damaged copy.
    let world = World::new(&[Fetch::Give(GOOD); 4]);
    let damaged = damaged_aac(&world, "01 Song.m4a");
    assert_eq!(
        world.repair(vec![world.target(&damaged)]).await,
        [Repaired::Unconfirmed]
    );
    assert_eq!(world.swaps(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn sound_that_cannot_be_compared_confirms_nothing() {
    // The damaged file's cannot be read: nothing is downloaded, and it is
    // looked at again later.
    let world = World::new(&[]);
    let damaged = world.library.join("a/01 Song.m4a");
    make(
        &damaged,
        Make {
            sound: "unreadable",
            ..BAD_AAC
        },
    );
    let before = tree(&world.library);
    assert_eq!(
        world.repair(vec![world.target(&damaged)]).await,
        [Repaired::Later { used_a_try: true }]
    );
    assert_eq!(world.fetches(), 0);
    assert_eq!(tree(&world.library), before);

    // Too little sound in the damaged file: that is final.
    let world = World::new(&[]);
    let damaged = world.library.join("a/01 Song.m4a");
    make(
        &damaged,
        Make {
            sound: "short",
            ..BAD_AAC
        },
    );
    assert_eq!(
        world.repair(vec![world.target(&damaged)]).await,
        [Repaired::Unconfirmed]
    );
    assert_eq!(world.fetches(), 0);

    // Too little in the new copy: not another kind, and nothing is replaced.
    let world = World::new(&[Fetch::Give(Make {
        sound: "short",
        ..AAC
    })]);
    let damaged = damaged_aac(&world, "01 Song.m4a");
    assert_eq!(
        world.repair(vec![world.target(&damaged)]).await,
        [Repaired::Unconfirmed]
    );
    assert_eq!((world.fetches(), world.swaps()), (1, 0));

    // The new copy's: it is not called damaged, and nothing is replaced.
    let world = World::new(&[Fetch::Give(Make {
        sound: "unreadable",
        ..AAC
    })]);
    let damaged = damaged_aac(&world, "01 Song.m4a");
    let before = tree(&world.library);
    assert_eq!(
        world.repair(vec![world.target(&damaged)]).await,
        [Repaired::Later { used_a_try: true }]
    );
    assert_eq!((world.fetches(), world.swaps()), (1, 0));
    assert_eq!(tree(&world.library), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_aac_search_is_remembered_over_offline_cancelled_and_later_runs() {
    let world = World::new(&[Fetch::Give(OTHER_AAC), Fetch::Offline]);
    let damaged = damaged_aac(&world, "01 Song.m4a");
    assert_eq!(
        world.repair(vec![world.target(&damaged)]).await,
        [Repaired::Later { used_a_try: false }]
    );
    // Offline used neither a download nor a later run.
    let kept = world.pending().repairs.remove(0);
    assert_eq!(kept.runs_left, 3);
    assert_eq!(kept.aac.as_ref().unwrap().downloads, 1);
    assert_eq!(kept.asking(), Wanted::Song(SongCodec::AacLegacy));

    // Cancelled: the same.
    world.fake.script.lock().unwrap().push_back(Fetch::Cancel);
    world.env.run_pending(true).await;
    assert_eq!(world.pending().repairs[0].aac, kept.aac);
    world.env.cancel.store(false, Ordering::Relaxed);

    // A download that fails uses a later run, but no download.
    world.fake.script.lock().unwrap().extend([Fetch::Fail; 3]);
    world.env.run_pending(true).await;
    let kept = world.pending().repairs.remove(0);
    assert_eq!((kept.runs_left, kept.aac.unwrap().downloads), (2, 1));

    // Real answers count: four in all, whatever the later runs allow.
    world
        .fake
        .script
        .lock()
        .unwrap()
        .extend([Fetch::Give(OTHER_AAC); 3]);
    world.env.run_pending(true).await;
    assert_eq!(world.fetches(), 9);
    assert!(world.pending().repairs.is_empty());
    assert!(is_damaged(&damaged));
}

// ------------------------------------------------------------
// The last looks before the swap
// ------------------------------------------------------------

/// Waiting for the file's write lock can take a long time: the private copy
/// and "stopped?" are looked at after it, just before the replace.
#[tokio::test(flavor = "multi_thread")]
async fn the_last_looks_are_made_while_holding_the_files_lock() {
    for stop in [false, true] {
        let world = World::new(&[]);
        let damaged = world.damaged("01 Song.m4a");
        let target = verified(&world, &damaged);
        let copy = target.copy.clone().unwrap();
        let before = tree(&world.library);
        let held = crate::utils::file_locks::global().lock(&damaged).await;
        let env = world.env.clone();
        let swap = {
            let (target, copy) = (target.clone(), copy.clone());
            tokio::spawn(async move { env.swap(&target, &copy).await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(!swap.is_finished(), "waiting for the lock");
        if stop {
            world.env.cancel.store(true, Ordering::Relaxed);
        } else {
            make(
                &copy.path,
                Make {
                    note: Some("touched"),
                    ..GOOD
                },
            );
        }
        drop(held);
        let ended = swap.await.unwrap().unwrap();
        assert!(
            match ended {
                Swap::Stopped => stop,
                Swap::CopyTouched => !stop,
                Swap::Tried(_) => false,
            },
            "stop: {stop}"
        );
        assert_eq!(world.swaps(), 0);
        assert_eq!(tree(&world.library), before);
    }
}

// ------------------------------------------------------------
// Nothing still to be checked is lost
// ------------------------------------------------------------

fn report(path: &Path, outcome: Option<Outcome>) -> CheckReport {
    let mut report = not_checked(path, Part::Sound, CannotRun::TimedOut { after_secs: 1 });
    if let Some(outcome) = outcome {
        report.outcome = outcome;
    }
    report
}

fn note_source(world: &World) -> crate::services::download_queue::checking::NoteSource {
    crate::services::download_queue::checking::NoteSource {
        data_dir: world.env.data_dir.clone(),
        download: "download-1".to_string(),
        urls: vec![ALBUM.to_string()],
        overrides: None,
        root: world.library.clone(),
        runs: 3,
    }
}

fn facts_of(files: &[PathBuf]) -> HashMap<PathBuf, FileFacts> {
    files
        .iter()
        .map(|p| (p.clone(), file_facts(p).unwrap()))
        .collect()
}

fn pending_check_paths(world: &World) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = world.pending().checks.into_iter().map(|c| c.path).collect();
    paths.sort();
    paths
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_stopped_and_the_unchecked_files_stay_to_be_checked() {
    let world = World::new(&[]);
    let files: Vec<PathBuf> = (1..=4)
        .map(|n| world.damaged(&format!("0{n} Song [Lossless].m4a")))
        .collect();
    let facts = facts_of(&files);
    note_source(&world).note(&facts, &HashSet::new());
    assert_eq!(pending_check_paths(&world), files);

    let reports = vec![
        report(&files[0], Some(Outcome::Passed)),
        report(
            &files[1],
            Some(Outcome::Failed {
                part: Part::Sound,
                reason: "broken".into(),
            }),
        ),
        report(&files[2], Some(Outcome::Cancelled)),
        report(&files[3], None),
    ];
    let urls = vec![ALBUM.to_string()];
    let not_ours = HashSet::new();
    let download = CheckedDownload {
        source: Source {
            download: "download-1",
            urls: &urls,
            overrides: None,
            root: &world.library,
            runs: 3,
        },
        facts: &facts,
        not_ours: &not_ours,
        repair: false,
    };
    world.env.handle_check(&download, reports, |_| {}).await;
    assert_eq!(
        pending_check_paths(&world),
        vec![files[2].clone(), files[3].clone()]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_noted_before_a_crash_is_checked_and_repaired_at_the_next_start() {
    let world = World::new(&[Fetch::Give(GOOD)]);
    let damaged = world.damaged("01 Song [Lossless].m4a");
    let not_ours = world.damaged("02 Other [Lossless].m4a");
    note_source(&world).note(
        &facts_of(&[damaged.clone(), not_ours.clone()]),
        &HashSet::from([not_ours.clone()]),
    );
    // The app stops here: `handle_check` is never called.
    assert_eq!(pending_check_paths(&world), vec![damaged.clone()]);
    world.env.run_pending(true).await;
    assert!(!is_damaged(&damaged));
    assert!(is_damaged(&not_ours));
    assert!(world.pending().checks.is_empty() && world.pending().repairs.is_empty());
}

// ------------------------------------------------------------
// Everything is said, and a repaired download stops being failed
// ------------------------------------------------------------

fn note_one(world: &World, files: &[PathBuf]) {
    note_source(world).note(&facts_of(files), &HashSet::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_is_not_checked_after_all_is_said_so() {
    let world = World::new(&[]);
    let files: Vec<PathBuf> = ["changed", "gone", "never"]
        .iter()
        .map(|n| {
            let path = world.library.join(format!("Artist/Album/{n}.m4a"));
            make(&path, GOOD);
            path
        })
        .collect();
    note_one(&world, &files);
    make(&files[0], BAD);
    std::fs::remove_file(&files[1]).unwrap();
    world.fake.cannot_run.store(true, Ordering::Relaxed);
    let mut lines = Vec::new();
    for _ in 0..3 {
        lines.extend(world.env.run_pending(true).await.lines);
    }
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("was changed after")));
    assert!(lines.iter().any(|l| l.contains("is no longer there")));
    assert!(lines
        .iter()
        .any(|l| l.contains("could not be checked after several tries")));
    assert!(world.pending().checks.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_repair_off_drops_waiting_repairs_and_says_so() {
    let world = World::new(&[]);
    let one = world.damaged("01 Song [Lossless].m4a");
    let two = world.damaged("02 Song [Lossless].m4a");
    let dropped = world.target(&one);
    let mut kept = world.target(&two);
    kept.pending = Some(PendingRetry {
        path: two.clone(),
        runs_left: 1,
        class: meedya_core::metadata::FailureClass::Temporary,
        last_error: "busy".into(),
    });
    for target in [&dropped, &kept] {
        std::fs::create_dir_all(private_folder(&world.env.cache_dir, &target.id)).unwrap();
        note_repair(&world.env.data_dir, target);
    }
    note_failed(&world.env.data_dir, failed_download());
    let run = world.env.run_pending(false).await;
    assert_eq!(run.lines, vec![off_message("01 Song [Lossless].m4a")]);
    assert!(run.repaired.is_empty());
    assert!(is_damaged(&one));
    let pending = world.pending();
    assert_eq!(pending.repairs.len(), 1);
    assert_eq!(pending.repairs[0].path, two);
    assert!(pending.failed_items.is_empty());
    assert!(private_folder(&world.env.cache_dir, &kept.id).is_dir());
    assert!(!private_folder(&world.env.cache_dir, &dropped.id).exists());
}

fn failed_download() -> FailedItem {
    FailedItem {
        download: "download-1".to_string(),
        url: ALBUM.to_string(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_download_is_returned_only_when_every_file_was_repaired() {
    // Offline: still to come, so the download is remembered as failed.
    let world = World::new(&[Fetch::Offline]);
    let one = world.damaged("01 Song [Lossless].m4a");
    let handled = world.handle(std::slice::from_ref(&one), true, &[]).await;
    assert!(handled.all_failures_pending);
    // Not ours: a final answer, so it is not.
    let other = World::new(&[]);
    let two = other.damaged("01 Song [Lossless].m4a");
    let handled = other
        .handle(std::slice::from_ref(&two), true, std::slice::from_ref(&two))
        .await;
    assert!(!handled.all_failures_pending);

    note_failed(&world.env.data_dir, failed_download());
    world
        .fake
        .script
        .lock()
        .unwrap()
        .push_back(Fetch::Give(GOOD));
    let run = world.env.run_pending(true).await;
    assert_eq!(run.repaired, vec![failed_download()]);
    assert!(world.pending().failed_items.is_empty());

    // One file repaired, one given up on: it stays failed.
    let world = World::new(&[Fetch::Give(GOOD), Fetch::NotOffered]);
    let files = [
        world.damaged("01 Song [Lossless].m4a"),
        world.damaged("02 Song [Lossless].m4a"),
    ];
    for file in &files {
        let mut target = world.target(file);
        target.runs_left = 0;
        note_repair(&world.env.data_dir, &target);
    }
    note_failed(&world.env.data_dir, failed_download());
    world
        .fake
        .script
        .lock()
        .unwrap()
        .extend([Fetch::NotOffered; 2]);
    let run = world.env.run_pending(true).await;
    assert!(run.repaired.is_empty(), "{:?}", run.lines);
    assert!(world.pending().failed_items.is_empty());
}

#[test]
fn a_record_without_failed_downloads_still_loads() {
    let pending: Pending = serde_json::from_str(r#"{"repairs":[],"checks":[]}"#).unwrap();
    assert!(pending.failed_items.is_empty());
}

// ------------------------------------------------------------
// Repairing what can be repaired
// ------------------------------------------------------------

#[test]
fn a_playlist_song_with_no_album_is_asked_for_on_its_own() {
    let world = World::new(&[]);
    let path = world.damaged("01 Song [Lossless].m4a");
    let identity = world.target(&path).identity;
    let playlist = vec![
        "https://music.apple.com/gb/playlist/x/pl.0123456789abcdef0123456789abcdef".to_string(),
    ];
    assert_eq!(
        item_link(&path, &identity, &playlist).unwrap(),
        "https://music.apple.com/gb/song/_/7"
    );
    assert_eq!(
        item_link(&path, &identity, &[ALBUM.to_string()]).unwrap(),
        "https://music.apple.com/gb/album/_/100?i=7"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_that_only_fails_uses_none_of_the_aac_downloads() {
    let other = Fetch::Give(OTHER_AAC);
    let world = World::new(&[
        Fetch::Fail,
        Fetch::Fail,
        Fetch::Fail,
        other,
        other,
        other,
        other,
    ]);
    let path = damaged_aac(&world, "01 Song.m4a");
    let mut target = world.target(&path);
    // The first run fails three times and uses a later run, no download.
    assert_eq!(
        world.env.repair(&mut target).await,
        Repaired::Later { used_a_try: true }
    );
    assert_eq!(target.aac.as_ref().unwrap().downloads, 0);
    // The next one tries all four kinds.
    assert_eq!(world.env.repair(&mut target).await, Repaired::Unconfirmed);
    assert_eq!(world.fetches(), 7);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_comparison_that_fails_waits_for_a_later_run() {
    let world = World::new(&[]);
    let path = world.library.join("Artist/Album/01 Song.m4a");
    make(
        &path,
        Make {
            sound: "unreadable",
            ..BAD_AAC
        },
    );
    let mut target = world.target(&path);
    assert_eq!(
        world.env.repair(&mut target).await,
        Repaired::Later { used_a_try: true }
    );
    target.runs_left = 0;
    assert_eq!(world.env.repair(&mut target).await, Repaired::Unconfirmed);
    assert_eq!(world.fetches(), 0);
}

#[test]
fn a_recorded_kind_of_the_other_profile_is_left_out() {
    assert_eq!(
        aac_search(&SongCodec::AacHe, Some(false)).to_try,
        LOW_COMPLEXITY
    );
    assert_eq!(
        aac_search(&SongCodec::Aac, Some(true)).to_try,
        HIGH_EFFICIENCY
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn stopped_before_planning_the_file_stays_to_be_checked() {
    let world = World::new(&[]);
    let path = world.damaged("01 Song [Lossless].m4a");
    world.env.cancel.store(true, Ordering::Relaxed);
    world.handle(std::slice::from_ref(&path), true, &[]).await;
    assert_eq!(pending_check_paths(&world), vec![path]);
}

#[test]
fn a_subtitle_to_try_again_is_used_up_and_dropped() {
    let pending: Pending = serde_json::from_str(r#"{"repairs":[]}"#).unwrap();
    assert!(pending.subtitles.is_empty());
    let dir = tempfile::tempdir().unwrap();
    let video = dir.path().join("V.mp4");
    note_subtitle(dir.path(), &video, 2);
    assert_eq!(subtitle_tried(dir.path(), &video, true), None);
    assert_eq!(load(dir.path()).unwrap().subtitles[0].runs_left, 1);
    let line = subtitle_tried(dir.path(), &video, true).unwrap();
    assert!(
        line.contains("\"V.mp4\"") && !line.contains("delet"),
        "{line}"
    );
    assert!(load(dir.path()).unwrap().subtitles.is_empty());
    note_subtitle(dir.path(), &video, 2);
    assert_eq!(subtitle_tried(dir.path(), &video, false), None);
    assert!(load(dir.path()).unwrap().subtitles.is_empty());
}

#[test]
fn replacing_another_downloads_note_says_so_but_your_own_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.m4a");
    std::fs::write(&file, b"x").unwrap();
    let check = |download: &str| PendingCheck {
        download: download.to_string(),
        path: file.clone(),
        root: dir.path().to_path_buf(),
        urls: Vec::new(),
        overrides: None,
        facts: file_facts(&file).unwrap(),
        runs_left: 2,
    };
    let mut pending = Pending::default();
    pending.checks.push(check("old"));
    let told = pending.take_over(&file, "new");
    assert_eq!(told.as_deref(), Some(file.as_path()));
    assert!(replaced_line(std::slice::from_ref(&file)).is_some_and(|l| l.contains("a.m4a")));
    // Several files make one line, not one each.
    let many = replaced_line(&[file.clone(), file.clone(), file.clone()]).unwrap();
    assert!(many.starts_with("3 files"));
    assert!(replaced_line(&[]).is_none());
    assert!(pending.checks.is_empty());

    pending.checks.push(check("same"));
    assert_eq!(pending.take_over(&file, "same"), None);
}
