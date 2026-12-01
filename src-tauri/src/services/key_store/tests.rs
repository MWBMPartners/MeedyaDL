// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! Tests of the key store as a whole, with a stand-in secure store, so they
//! run on every platform and touch no real one. The ignored Linux tests at the
//! end use the real keyring; `ci.yml`'s "Secret Service check" runs them.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tempfile::TempDir;

use super::backend::Probe;
use super::file_store::KEY_FILE;
use super::*;

const MUSIC: Account = Account::MusicKitKey;
const WEB: Account = Account::WebPlayerKey;

/// Where a stand-in entry lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Place {
    Current,
    OldIdentifier,
    Kernel,
}

#[derive(Default)]
struct FakeState {
    items: HashMap<(Place, Account), String>,
    /// `None` means ready.
    broken: Option<KeyringState>,
    locked_items: bool,
    /// Removing anything from the desktop keyring fails.
    refuse_removal: bool,
    /// Saves are accepted but a different value is kept.
    corrupt_saves: bool,
    /// Calls made on the desktop keyring (not the kernel keyring).
    calls: usize,
}

/// A stand-in secure store that tests can look into and break.
#[derive(Clone, Default)]
struct Fake(Arc<Mutex<FakeState>>);

impl Fake {
    fn state(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.0.lock().unwrap()
    }
    fn put(&self, place: Place, account: Account, value: &str) {
        self.state()
            .items
            .insert((place, account), value.to_string());
    }
    fn at(&self, place: Place, account: Account) -> Option<String> {
        self.state().items.get(&(place, account)).cloned()
    }
    fn saved(&self, account: Account) -> Option<String> {
        self.at(Place::Current, account)
    }
    fn break_with(&self, state: Option<KeyringState>) {
        self.state().broken = state;
    }
    fn calls(&self) -> usize {
        self.state().calls
    }
    fn entry_at(&self, place: Place, account: Account) -> keyring::Entry {
        keyring::Entry::new_with_credential(Box::new(FakeEntry {
            fake: self.clone(),
            place,
            account,
        }))
    }
}

struct FakeEntry {
    fake: Fake,
    place: Place,
    account: Account,
}

impl FakeEntry {
    /// Counts the call and fails it if the store is broken.
    fn call(&self) -> keyring::Result<std::sync::MutexGuard<'_, FakeState>> {
        let mut state = self.fake.state();
        if self.place == Place::Kernel {
            return Ok(state);
        }
        state.calls += 1;
        match state.broken {
            None | Some(KeyringState::Ready) => Ok(state),
            Some(problem) => Err(keyring::Error::PlatformFailure(
                format!("{problem:?}").into(),
            )),
        }
    }
}

impl keyring::credential::CredentialApi for FakeEntry {
    fn set_secret(&self, secret: &[u8]) -> keyring::Result<()> {
        let mut value = String::from_utf8(secret.to_vec()).unwrap();
        let mut state = self.call()?;
        if state.corrupt_saves {
            value.push('!');
        }
        state.items.insert((self.place, self.account), value);
        Ok(())
    }
    fn get_secret(&self) -> keyring::Result<Vec<u8>> {
        self.call()?
            .items
            .get(&(self.place, self.account))
            .map(|v| v.clone().into_bytes())
            .ok_or(keyring::Error::NoEntry)
    }
    fn delete_credential(&self) -> keyring::Result<()> {
        let mut state = self.call()?;
        if state.refuse_removal && self.place == Place::Current {
            return Err(keyring::Error::PlatformFailure("refused".into()));
        }
        state
            .items
            .remove(&(self.place, self.account))
            .map(|_| ())
            .ok_or(keyring::Error::NoEntry)
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl Backend for Fake {
    fn entry(&self, account: Account) -> keyring::Result<keyring::Entry> {
        Ok(self.entry_at(Place::Current, account))
    }
    fn old_identifier_entry(&self, account: Account) -> keyring::Result<keyring::Entry> {
        Ok(self.entry_at(Place::OldIdentifier, account))
    }
    fn kernel_entry(&self, account: Account) -> Option<keyring::Result<keyring::Entry>> {
        Some(Ok(self.entry_at(Place::Kernel, account)))
    }
    fn state_of(&self, error: &keyring::Error) -> KeyringState {
        let text = error.to_string();
        [
            KeyringState::Locked,
            KeyringState::NoDefault,
            KeyringState::NotRunning,
            KeyringState::NotAnswering,
        ]
        .into_iter()
        .find(|s| text.contains(&format!("{s:?}")))
        .unwrap_or(KeyringState::Other)
    }
    fn probe(&self) -> Probe {
        let state = self.state();
        let kind = state.broken.unwrap_or(KeyringState::Ready);
        let mut probe = Probe::state(kind);
        probe.locked_items = state.locked_items;
        if !matches!(kind, KeyringState::NotRunning | KeyringState::NotAnswering) {
            probe.has = Account::ALL
                .into_iter()
                .filter(|a| state.items.contains_key(&(Place::Current, *a)))
                .collect();
        }
        probe
    }
}

/// A key store over a stand-in secure store in a temporary folder.
struct World {
    dir: TempDir,
    keyring: Fake,
    said: Arc<Mutex<Vec<String>>>,
    damaged: Arc<AtomicUsize>,
}

impl World {
    fn new() -> Self {
        Self {
            dir: TempDir::new().unwrap(),
            keyring: Fake::default(),
            said: Arc::default(),
            damaged: Arc::default(),
        }
    }

    /// Starts the key store, as the app does at launch, and waits for the
    /// start-up moves.
    fn start_as(&self, on_linux: bool, move_old: bool) -> KeyStore {
        let said = self.said.clone();
        let damaged = self.damaged.clone();
        let report: Report = Arc::new(move |event| match event {
            Event::Activity(m) | Event::Notice(m) => said.lock().unwrap().push(m.clone()),
            Event::DamagedKeyFile(_) | Event::DamagedChoice(_) => {
                damaged.fetch_add(1, Ordering::SeqCst);
            }
        });
        let store = KeyStore::start(
            on_linux,
            Box::new(self.keyring.clone()),
            self.dir.path().to_path_buf(),
            report,
            move_old,
        );
        store.worker.call(Duration::from_secs(30), || {}).unwrap();
        store
    }

    fn start(&self) -> KeyStore {
        self.start_as(true, false)
    }

    /// A key store with the file chosen because there was no keyring.
    fn with_file_chosen(&self) -> KeyStore {
        self.keyring.break_with(Some(KeyringState::NotRunning));
        let store = self.start();
        store.switch_to(StoreKind::File, false).unwrap();
        store
    }

    fn key_file_text(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.path().join(KEY_FILE)).ok()
    }

    fn choice_text(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.path().join(CHOICE_FILE)).ok()
    }

    fn said(&self) -> String {
        self.said.lock().unwrap().join("\n")
    }
}

const FILE_CHOSEN: &str = r#"{"format":1,"store":"file"}"#;
const FILE_KEPT: &str = r#"{"format":1,"store":"file","keep_file":true}"#;
const KEYRING_CHOSEN: &str = r#"{"format":1,"store":"keyring"}"#;

fn notices(store: &KeyStore) -> Vec<String> {
    std::mem::take(&mut store.env.memory().notices)
}

#[test]
fn the_keyring_is_the_default_and_no_file_is_made() {
    let world = World::new();
    let store = world.start();
    store.set(MUSIC, "secret").unwrap();
    assert_eq!(world.keyring.saved(MUSIC).as_deref(), Some("secret"));
    assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("secret"));
    store.delete(MUSIC).unwrap();
    assert_eq!(store.get(MUSIC).unwrap(), None);
    assert_eq!(world.key_file_text(), None);
    assert_eq!(world.choice_text(), None);
}

#[test]
fn with_no_keyring_nothing_is_saved_anywhere_until_the_person_chooses() {
    for state in [KeyringState::NotRunning, KeyringState::NoDefault] {
        let world = World::new();
        world.keyring.break_with(Some(state));
        let store = world.start();
        assert_eq!(store.get(MUSIC).unwrap(), None);
        let error = store.set(MUSIC, "secret").unwrap_err();
        assert_eq!(error.kind, KeyErrorKind::NoKeyring);
        let error = store.delete(MUSIC).unwrap_err();
        assert_eq!(error.kind, KeyErrorKind::NoKeyring);
        assert!(error.to_string().contains("may still be there"));
        assert_eq!(world.key_file_text(), None);
        assert_eq!(world.choice_text(), None);
    }
}

#[test]
fn a_locked_keyring_never_leads_to_the_file() {
    let world = World::new();
    world.keyring.break_with(Some(KeyringState::Locked));
    let store = world.start();
    for error in [
        store.get(MUSIC).unwrap_err(),
        store.set(MUSIC, "secret").unwrap_err(),
        store.delete(MUSIC).unwrap_err(),
    ] {
        assert_eq!(error.kind, KeyErrorKind::Locked);
        assert!(error.to_string().contains("Unlock it"));
    }
    assert_eq!(world.key_file_text(), None);
    assert_eq!(world.choice_text(), None);
}

#[test]
fn choosing_the_file_with_no_keyring_saves_there_and_is_remembered() {
    let world = World::new();
    {
        let store = world.start();
        world.keyring.break_with(Some(KeyringState::NotRunning));
        let report = store.switch_to(StoreKind::File, false).unwrap();
        assert!(report.left_in_keyring);
        assert_eq!(world.choice_text().as_deref(), Some(FILE_CHOSEN));

        let before = world.keyring.calls();
        store.set(MUSIC, "secret").unwrap();
        assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("secret"));
        assert_eq!(store.get(WEB).unwrap(), None);
        store.delete(WEB).unwrap();
        assert_eq!(
            world.keyring.calls(),
            before,
            "the keyring must not be contacted"
        );
    }
    // A new run reads the same file.
    let again = world.start();
    assert_eq!(again.get(MUSIC).unwrap().as_deref(), Some("secret"));
}

#[test]
fn keys_move_into_a_keyring_that_appears_later() {
    let world = World::new();
    {
        let store = world.with_file_chosen();
        store.set(MUSIC, "music").unwrap();
        store.set(WEB, "web").unwrap();
    }
    world.keyring.break_with(None);
    let store = world.start();
    assert_eq!(world.keyring.saved(MUSIC).as_deref(), Some("music"));
    assert_eq!(world.keyring.saved(WEB).as_deref(), Some("web"));
    assert_eq!(world.choice_text().as_deref(), Some(KEYRING_CHOSEN));
    assert_eq!(world.key_file_text(), None, "the key file is removed");
    let said = notices(&store);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("MeedyaDL moved your MusicKit private key"));
    assert!(!said[0].contains("music\""));
    assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("music"));
}

#[test]
fn start_up_leaves_the_file_alone_unless_the_keyring_is_open() {
    let cases = [
        (Some(KeyringState::Locked), false),
        (Some(KeyringState::NoDefault), false),
        (Some(KeyringState::NotRunning), false),
        (Some(KeyringState::Other), false),
        // Running and unlocked, but one of our entries is locked.
        (None, true),
    ];
    for (state, locked_items) in cases {
        let world = World::new();
        world.with_file_chosen().set(MUSIC, "music").unwrap();
        world.keyring.break_with(state);
        world.keyring.state().locked_items = locked_items;
        let before = world.keyring.calls();
        let store = world.start();
        assert_eq!(world.keyring.calls(), before, "{state:?}: nothing is asked");
        assert_eq!(world.choice_text().as_deref(), Some(FILE_CHOSEN));
        assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("music"));
        assert!(notices(&store).is_empty());
    }
}

#[test]
fn a_file_chosen_by_hand_while_there_was_a_keyring_stays() {
    for state in [None, Some(KeyringState::Locked)] {
        let world = World::new();
        {
            let store = world.start();
            store.set(MUSIC, "music").unwrap();
            // A locked keyring is unlocked when the person's move asks.
            let report = store.switch_to(StoreKind::File, false).unwrap();
            assert_eq!(report.moved, [KeyRef::from(MUSIC)]);
            if state.is_some() {
                // Chosen again while the keyring is locked: still deliberate.
                world.keyring.break_with(state);
                assert!(store.switch_to(StoreKind::File, false).is_err());
            }
        }
        assert_eq!(world.choice_text().as_deref(), Some(FILE_KEPT));
        assert_eq!(world.keyring.saved(MUSIC), None);

        world.keyring.break_with(None);
        let store = world.start();
        assert_eq!(world.choice_text().as_deref(), Some(FILE_KEPT));
        assert_eq!(world.keyring.saved(MUSIC), None);
        assert!(store.env.status().unwrap().keep_file);

        // Until the person moves them back.
        store.switch_to(StoreKind::Keyring, false).unwrap();
        assert_eq!(world.keyring.saved(MUSIC).as_deref(), Some("music"));
        assert_eq!(world.choice_text().as_deref(), Some(KEYRING_CHOSEN));
        assert_eq!(world.key_file_text(), None);
    }
}

/// A world where both stores hold a key, with different values for `MUSIC`.
fn differing_world() -> World {
    let world = World::new();
    {
        let store = world.with_file_chosen();
        store.set(MUSIC, "from-file").unwrap();
        store.set(WEB, "web").unwrap();
    }
    world.keyring.break_with(None);
    world.keyring.put(Place::Current, MUSIC, "from-keyring");
    world
}

#[test]
fn differing_copies_change_nothing_until_the_person_chooses() {
    let world = differing_world();
    let before = world.key_file_text();
    let store = world.start();
    assert_eq!(world.key_file_text(), before);
    assert_eq!(world.choice_text().as_deref(), Some(FILE_CHOSEN));
    assert_eq!(world.keyring.saved(MUSIC).as_deref(), Some("from-keyring"));
    assert_eq!(world.keyring.saved(WEB), None, "no key is copied either");
    let status = store.env.status().unwrap();
    assert_eq!(status.conflicts, [KeyRef::from(MUSIC)]);
    let json = serde_json::to_string(&status).unwrap();
    assert!(!json.contains("from-file") && !json.contains("from-keyring"));
    let said = notices(&store);
    assert_eq!(said.len(), 1);
    assert!(said[0].contains("Choose which to keep in Settings > Advanced."));
    assert!(!said[0].contains("from-"));
}

#[test]
fn keeping_either_copy_finishes_the_move() {
    for (keep, expected) in [
        (StoreKind::File, "from-file"),
        (StoreKind::Keyring, "from-keyring"),
    ] {
        let world = differing_world();
        let store = world.start();
        // Only a key that is waiting can be named.
        assert!(store.resolve_conflict(WEB, keep).is_err());
        let report = store.resolve_conflict(MUSIC, keep).unwrap();
        assert!(report.conflicts.is_empty());
        assert_eq!(world.keyring.saved(MUSIC).as_deref(), Some(expected));
        assert_eq!(world.keyring.saved(WEB).as_deref(), Some("web"));
        assert_eq!(world.choice_text().as_deref(), Some(KEYRING_CHOSEN));
        assert_eq!(world.key_file_text(), None);
        assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some(expected));
        assert!(store.env.status().unwrap().conflicts.is_empty());
    }
}

#[test]
fn two_differing_keys_are_chosen_one_at_a_time() {
    let world = differing_world();
    world.keyring.put(Place::Current, WEB, "other-web");
    let store = world.start();
    let report = store.resolve_conflict(MUSIC, StoreKind::File).unwrap();
    assert_eq!(report.conflicts, [KeyRef::from(WEB)]);
    assert_eq!(report.store, StoreKind::File);
    assert_eq!(world.choice_text().as_deref(), Some(FILE_CHOSEN));
    store.resolve_conflict(WEB, StoreKind::Keyring).unwrap();
    assert_eq!(world.keyring.saved(MUSIC).as_deref(), Some("from-file"));
    assert_eq!(world.keyring.saved(WEB).as_deref(), Some("other-web"));
    assert_eq!(world.choice_text().as_deref(), Some(KEYRING_CHOSEN));
}

#[test]
fn the_same_value_in_both_stores_just_moves() {
    let world = World::new();
    world.with_file_chosen().set(MUSIC, "same").unwrap();
    world.keyring.break_with(None);
    world.keyring.put(Place::Current, MUSIC, "same");
    let _store = world.start();
    assert_eq!(world.choice_text().as_deref(), Some(KEYRING_CHOSEN));
    assert_eq!(world.key_file_text(), None);
}

#[test]
fn a_copy_that_reads_back_wrong_changes_nothing() {
    let world = World::new();
    world.with_file_chosen().set(MUSIC, "music").unwrap();
    world.keyring.break_with(None);
    world.keyring.state().corrupt_saves = true;
    let store = world.start();
    assert_eq!(world.keyring.saved(MUSIC), None, "the bad copy is removed");
    assert_eq!(world.choice_text().as_deref(), Some(FILE_CHOSEN));
    assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("music"));
    assert!(world.said().contains("Nothing was changed."));

    let error = store.switch_to(StoreKind::Keyring, false).unwrap_err();
    assert!(error.to_string().ends_with("Nothing was changed."));
}

#[test]
fn moving_into_a_missing_keyring_is_refused() {
    let world = World::new();
    let store = world.with_file_chosen();
    store.set(MUSIC, "music").unwrap();
    let error = store.switch_to(StoreKind::Keyring, false).unwrap_err();
    assert_eq!(error.kind, KeyErrorKind::NoKeyring);
    assert_eq!(world.choice_text().as_deref(), Some(FILE_CHOSEN));
    assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("music"));
}

#[test]
fn a_refused_unlock_during_a_move_changes_nothing() {
    let world = World::new();
    let store = world.start();
    store.set(MUSIC, "music").unwrap();
    world.keyring.break_with(Some(KeyringState::Locked));
    let error = store.switch_to(StoreKind::File, false).unwrap_err();
    assert_eq!(error.kind, KeyErrorKind::Locked);
    assert!(error.to_string().ends_with("Nothing was changed."));
    assert_eq!(world.choice_text(), None);
    assert_eq!(world.key_file_text(), None);
}

#[test]
fn kernel_keys_wait_for_a_store_and_then_move_into_the_file() {
    let world = World::new();
    world.keyring.put(Place::Kernel, MUSIC, "kernel");
    world.keyring.break_with(Some(KeyringState::NotRunning));
    let store = world.start();
    assert!(store.env.status().unwrap().old_keys_waiting);
    assert_eq!(
        world.keyring.at(Place::Kernel, MUSIC).as_deref(),
        Some("kernel")
    );

    store.switch_to(StoreKind::File, false).unwrap();
    assert!(!store.env.status().unwrap().old_keys_waiting);
    assert_eq!(world.keyring.at(Place::Kernel, MUSIC), None);
    assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("kernel"));
}

#[test]
fn the_start_up_moves_finish_before_the_first_read() {
    let world = World::new();
    world.keyring.put(Place::Kernel, MUSIC, "kernel");
    world.keyring.put(Place::OldIdentifier, WEB, "old");
    // No waiting between start-up and the reads.
    let store = KeyStore::start(
        true,
        Box::new(world.keyring.clone()),
        world.dir.path().to_path_buf(),
        Arc::new(|_| {}),
        true,
    );
    assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("kernel"));
    assert_eq!(store.get(WEB).unwrap().as_deref(), Some("old"));
    assert_eq!(
        world.keyring.at(Place::OldIdentifier, WEB).as_deref(),
        Some("old"),
        "the old identifier's copy is left in place"
    );
}

#[test]
fn old_identifier_keys_are_copied_only_when_asked_and_never_overwrite() {
    let world = World::new();
    world.keyring.put(Place::OldIdentifier, MUSIC, "old");
    world.keyring.put(Place::OldIdentifier, WEB, "old-web");
    world.keyring.put(Place::Current, WEB, "newer");
    let _not_asked = world.start_as(false, false);
    assert_eq!(world.keyring.saved(MUSIC), None);
    let _asked = world.start_as(false, true);
    assert_eq!(world.keyring.saved(MUSIC).as_deref(), Some("old"));
    assert_eq!(world.keyring.saved(WEB).as_deref(), Some("newer"));
    assert!(world.said().contains("migrated the MusicKit key"));
}

#[test]
fn a_read_key_is_remembered_until_it_is_saved_removed_or_moved() {
    let world = World::new();
    let store = world.start();
    world.keyring.put(Place::Current, MUSIC, "first");
    assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("first"));
    world.keyring.put(Place::Current, MUSIC, "changed-outside");
    assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("first"));

    store.set(MUSIC, "second").unwrap();
    world.keyring.put(Place::Current, MUSIC, "changed-again");
    assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("second"));

    store.delete(MUSIC).unwrap();
    assert_eq!(store.get(MUSIC).unwrap(), None);

    store.set(MUSIC, "third").unwrap();
    store.switch_to(StoreKind::File, false).unwrap();
    assert!(store.env.memory().cache.is_empty());
    assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("third"));
}

#[test]
fn nothing_saved_is_not_remembered() {
    let world = World::new();
    let store = world.start();
    assert_eq!(store.get(MUSIC).unwrap(), None);
    world.keyring.put(Place::Current, MUSIC, "appeared");
    assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("appeared"));
}

#[test]
fn a_held_thread_gives_a_plain_waiting_message() {
    let world = World::new();
    let mut store = world.start();
    store.read_wait = Duration::from_millis(20);
    // Hold the thread, as an unanswered request to unlock would.
    let (release, held) = std::sync::mpsc::channel::<()>();
    let _ = store.worker.call(Duration::from_millis(5), move || {
        let _ = held.recv();
    });
    let error = store.get(MUSIC).unwrap_err();
    assert_eq!(error.kind, KeyErrorKind::Busy);
    assert!(error.to_string().contains("waiting for your keyring"));
    release.send(()).unwrap();
}

#[test]
fn a_key_that_cannot_be_read_is_said_once_without_its_value() {
    let world = World::new();
    let store = world.start();
    world
        .keyring
        .put(Place::Current, MUSIC, "very-secret-value");
    world.keyring.break_with(Some(KeyringState::Locked));
    for account in [MUSIC, MUSIC, WEB, WEB, MARKER, MARKER] {
        let _ = store.get(account);
    }
    let said = world.said();
    assert_eq!(
        said.matches("could not read your MusicKit private key")
            .count(),
        1
    );
    assert_eq!(
        said.matches("could not read the Apple Music web player key")
            .count(),
        1
    );
    assert!(!said.contains("developer"), "{said}");
    assert!(!said.contains("very-secret-value"), "{said}");
}

/// Async code reads keys only through the forms that wait on a blocking
/// thread. The direct, waiting forms are named in these files only.
#[test]
fn waiting_key_reads_are_not_called_from_other_files() {
    fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if !path.ends_with("key_store") {
                    walk(&path, found);
                }
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if ["apple_music_api.rs", "profile_bundle.rs", "credentials.rs"]
                .contains(&name.as_str())
            {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for line in text.lines().filter(|l| !l.trim_start().starts_with("//")) {
                if [
                    "get_private_key_from_keychain(",
                    "resolve_premium_feature_token(",
                    "get_webplayer_token_from_keychain(",
                    "key_store::get(",
                ]
                .iter()
                .any(|call| line.contains(call))
                {
                    found.push(format!("{name}: {}", line.trim()));
                }
            }
        }
    }
    let mut found = Vec::new();
    walk(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    assert!(found.is_empty(), "{found:#?}");
}

/// Holds the key thread, as an unanswered request to unlock would, until the
/// returned sender is used.
fn hold_the_key_thread(store: &KeyStore) -> std::sync::mpsc::Sender<()> {
    let (release, held) = std::sync::mpsc::channel::<()>();
    let _ = store.worker.call(Duration::from_millis(200), move || {
        let _ = held.recv();
    });
    assert!(store.worker.running_job().is_some());
    release
}

fn until_the_key_thread_is_idle(store: &KeyStore) {
    for _ in 0..1000 {
        if store.worker.running_job().is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the key thread stayed busy");
}

#[test]
fn several_reads_of_a_store_that_does_not_answer_cost_one_wait() {
    let world = World::new();
    let mut store = world.start();
    world.keyring.put(Place::Current, MUSIC, "music");
    store.read_wait = Duration::from_millis(600);
    let release = hold_the_key_thread(&store);

    let started = Instant::now();
    for account in [MUSIC, WEB, MUSIC, WEB, MUSIC, WEB] {
        assert_eq!(store.get(account).unwrap_err().kind, KeyErrorKind::Busy);
    }
    let took = started.elapsed();
    assert!(took >= store.read_wait, "{took:?}");
    assert!(took < store.read_wait * 2, "{took:?}");

    // The job holding the store ends: reads work again, with no save between.
    release.send(()).unwrap();
    until_the_key_thread_is_idle(&store);
    assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("music"));
    assert!(store.env.memory().silent.is_none());
}

#[test]
fn saving_still_waits_while_the_store_does_not_answer_and_success_clears_it() {
    let world = World::new();
    let mut store = world.start();
    store.read_wait = Duration::from_millis(50);
    let release = hold_the_key_thread(&store);
    assert!(store.get(MUSIC).is_err());
    assert!(store.env.memory().silent.is_some());

    let answer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        release.send(()).unwrap();
    });
    let started = Instant::now();
    store.set(WEB, "saved").unwrap();
    assert!(started.elapsed() >= Duration::from_millis(100));
    answer.join().unwrap();
    assert!(store.env.memory().silent.is_none());
    assert_eq!(store.get(WEB).unwrap().as_deref(), Some("saved"));
}

#[test]
fn the_silent_period_ends_and_a_missing_key_never_starts_one() {
    let world = World::new();
    let mut store = world.start();
    assert_eq!(store.get(MUSIC).unwrap(), None);
    assert!(store.env.memory().silent.is_none());

    store.read_wait = Duration::from_millis(100);
    store.silent_for = Duration::from_millis(20);
    let release = hold_the_key_thread(&store);
    assert!(store.get(MUSIC).is_err());
    std::thread::sleep(Duration::from_millis(40));
    let started = Instant::now();
    assert!(store.get(MUSIC).is_err());
    assert!(started.elapsed() >= store.read_wait, "it waited again");
    release.send(()).unwrap();
}

#[test]
fn a_damaged_key_file_is_kept_and_the_file_stays_chosen() {
    let world = World::new();
    {
        world.with_file_chosen().set(MUSIC, "music").unwrap();
    }
    std::fs::write(world.dir.path().join(KEY_FILE), "damaged").unwrap();
    let store = world.start();
    assert_eq!(store.get(MUSIC).unwrap(), None);
    assert_eq!(world.damaged.load(Ordering::SeqCst), 1);
    assert_eq!(world.choice_text().as_deref(), Some(FILE_CHOSEN));
    assert!(world.dir.path().join("saved-keys.json.damaged").exists());
}

#[test]
fn status_reports_a_key_file_left_beside_the_keyring() {
    let world = World::new();
    let store = world.start();
    assert!(!store.env.status().unwrap().stray_key_file);
    store.env.file.set(MUSIC.name(), "left over").unwrap();
    let status = store.env.status().unwrap();
    assert!(status.supported && status.stray_key_file);
    assert_eq!(status.store, StoreKind::Keyring);
    store.switch_to(StoreKind::Keyring, false).unwrap();
    assert!(!store.env.status().unwrap().stray_key_file);
    assert_eq!(world.keyring.saved(MUSIC).as_deref(), Some("left over"));
}

#[test]
fn other_systems_only_ever_use_the_secure_store() {
    let world = World::new();
    // A choice file and a key file copied from elsewhere are ignored.
    std::fs::write(world.dir.path().join(CHOICE_FILE), FILE_CHOSEN).unwrap();
    world.keyring.put(Place::Kernel, MUSIC, "kernel");
    let store = world.start_as(false, false);
    store.set(MUSIC, "secret").unwrap();
    assert_eq!(world.keyring.saved(MUSIC).as_deref(), Some("secret"));
    assert_eq!(world.key_file_text(), None);
    assert!(!store.env.status().unwrap().supported);
    assert!(store.switch_to(StoreKind::File, false).is_err());
    assert_eq!(
        world.keyring.at(Place::Kernel, MUSIC).as_deref(),
        Some("kernel")
    );

    world.keyring.break_with(Some(KeyringState::NotRunning));
    let error = store.set(WEB, "x").unwrap_err();
    assert_eq!(error.kind, KeyErrorKind::Other);
    assert!(error.to_string().starts_with("MeedyaDL could not save"));
}

// ------------------------------------------------------------------
// Keys removed while the file is in use stay removed.
// ------------------------------------------------------------------

const MARKER: Account = Account::DevAccess;

/// The file chosen while the keyring, which holds two keys, was not running.
/// Both are then removed while the file is in use.
fn removed_while_the_keyring_was_away() -> World {
    let world = World::new();
    world.keyring.put(Place::Current, MUSIC, "old");
    world.keyring.put(Place::Current, MARKER, "old-marker");
    let store = world.with_file_chosen();
    store.set(WEB, "web").unwrap();
    store.delete(MUSIC).unwrap();
    store.delete(MARKER).unwrap();
    drop(store);
    world.keyring.break_with(None);
    world
}

#[test]
fn the_start_up_move_removes_what_was_removed_in_the_file() {
    let world = removed_while_the_keyring_was_away();
    let store = world.start();
    assert_eq!(world.choice_text().as_deref(), Some(KEYRING_CHOSEN));
    assert_eq!(world.keyring.saved(MUSIC), None);
    assert_eq!(world.keyring.saved(MARKER), None);
    assert_eq!(world.keyring.saved(WEB).as_deref(), Some("web"));
    assert_eq!(store.get(MUSIC).unwrap(), None);
    assert_eq!(world.key_file_text(), None, "the record is cleared too");
}

#[test]
fn saving_a_key_again_takes_it_off_the_record() {
    let world = removed_while_the_keyring_was_away();
    {
        world.keyring.break_with(Some(KeyringState::NotRunning));
        world.start().set(MUSIC, "new").unwrap();
    }
    world.keyring.break_with(None);
    // The keyring's older copy differs, so the person is asked: it is not
    // silently removed or replaced.
    let store = world.start();
    assert_eq!(store.env.status().unwrap().conflicts, [KeyRef::from(MUSIC)]);
    assert_eq!(world.keyring.saved(MUSIC).as_deref(), Some("old"));
    assert_eq!(world.keyring.saved(MARKER).as_deref(), Some("old-marker"));
    store.resolve_conflict(MUSIC, StoreKind::File).unwrap();
    assert_eq!(world.keyring.saved(MUSIC).as_deref(), Some("new"));
    assert_eq!(world.keyring.saved(MARKER), None);
}

#[test]
fn a_removal_that_cannot_be_applied_gives_the_move_up() {
    let world = removed_while_the_keyring_was_away();
    world.keyring.state().refuse_removal = true;
    let store = world.start();
    assert_eq!(world.choice_text().as_deref(), Some(FILE_CHOSEN));
    assert_eq!(world.keyring.saved(MUSIC).as_deref(), Some("old"));
    assert_eq!(world.keyring.saved(WEB), None, "copies are taken back");
    assert_eq!(store.get(MUSIC).unwrap(), None);
    assert!(store
        .env
        .file
        .removals()
        .unwrap()
        .contains(&MUSIC.name().to_string()));
    let error = store.switch_to(StoreKind::Keyring, false).unwrap_err();
    assert!(error.to_string().ends_with("Nothing was changed."));

    // Choosing the file again must not copy it back either.
    let report = store.switch_to(StoreKind::File, false).unwrap();
    assert!(report.left_behind.contains(&KeyRef::from(MUSIC)));
    assert_eq!(store.get(MUSIC).unwrap(), None);

    world.keyring.state().refuse_removal = false;
    store.switch_to(StoreKind::Keyring, false).unwrap();
    assert_eq!(world.keyring.saved(MUSIC), None);
    assert_eq!(world.keyring.saved(WEB).as_deref(), Some("web"));
}

#[test]
fn an_out_of_date_record_never_removes_a_key_from_the_keyring() {
    let world = World::new();
    let store = world.start();
    store.set(MUSIC, "kept").unwrap();
    store.env.file.remove_and_record(MUSIC.name()).unwrap();
    store.switch_to(StoreKind::Keyring, false).unwrap();
    assert_eq!(world.keyring.saved(MUSIC).as_deref(), Some("kept"));
    assert!(store.env.file.removals().unwrap().is_empty());
}

#[test]
fn a_removed_key_does_not_return_from_the_kernel_keyring() {
    let world = World::new();
    world.with_file_chosen().delete(MUSIC).unwrap();
    world.keyring.put(Place::Kernel, MUSIC, "kernel");
    let store = world.start();
    assert_eq!(store.get(MUSIC).unwrap(), None);
    assert_eq!(world.keyring.at(Place::Kernel, MUSIC), None);
}

#[test]
fn a_file_with_no_keys_gives_way_to_a_keyring_unless_chosen_by_hand() {
    let world = World::new();
    world.keyring.put(Place::Current, WEB, "still-there");
    drop(world.with_file_chosen());
    world.keyring.break_with(None);
    let store = world.start();
    assert_eq!(world.choice_text().as_deref(), Some(KEYRING_CHOSEN));
    assert_eq!(store.get(WEB).unwrap().as_deref(), Some("still-there"));
    assert!(notices(&store).is_empty(), "nothing was moved");

    // Chosen by hand: it stays, even with nothing in it.
    store.delete(WEB).unwrap();
    store.switch_to(StoreKind::File, false).unwrap();
    drop(store);
    let _again = world.start();
    assert_eq!(world.choice_text().as_deref(), Some(FILE_KEPT));
}

#[test]
fn a_keyring_that_does_not_answer_can_be_left_only_with_agreement() {
    let world = World::new();
    world.keyring.put(Place::Current, MUSIC, "unreachable");
    world.keyring.break_with(Some(KeyringState::NotAnswering));
    let store = world.start();
    for error in [
        store.get(MUSIC).unwrap_err(),
        store.set(MUSIC, "new").unwrap_err(),
        store.delete(MUSIC).unwrap_err(),
        store.switch_to(StoreKind::File, false).unwrap_err(),
    ] {
        assert_eq!(error.kind, KeyErrorKind::NotAnswering, "{error}");
    }
    assert_eq!(world.choice_text(), None);
    assert_eq!(world.key_file_text(), None);

    let before = world.keyring.calls();
    let report = store.switch_to(StoreKind::File, true).unwrap();
    assert!(report.left_in_keyring);
    assert_eq!(world.keyring.calls(), before, "it is not waited on again");
    // Chosen for want of a keyring that answers, so not kept for good.
    assert_eq!(world.choice_text().as_deref(), Some(FILE_CHOSEN));
    store.set(MUSIC, "new").unwrap();
    assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("new"));
    assert_eq!(world.keyring.saved(MUSIC).as_deref(), Some("unreachable"));
}

#[test]
fn agreement_to_leave_keys_never_applies_to_a_locked_keyring() {
    let world = World::new();
    world.keyring.put(Place::Current, MUSIC, "locked-away");
    world.keyring.break_with(Some(KeyringState::Locked));
    let store = world.start();
    let error = store.switch_to(StoreKind::File, true).unwrap_err();
    assert_eq!(error.kind, KeyErrorKind::Locked);
    assert_eq!(world.choice_text(), None);
}

#[test]
fn the_keyring_still_works_when_the_lock_file_cannot_be_locked() {
    let world = World::new();
    std::fs::create_dir(world.dir.path().join(super::file_store::LOCK_FILE)).unwrap();
    let store = world.start();
    store.set(MUSIC, "secret").unwrap();
    assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("secret"));
    store.delete(MUSIC).unwrap();
    assert_eq!(world.choice_text(), None);
}

#[test]
fn a_move_by_hand_removes_what_was_removed_in_the_file() {
    let world = World::new();
    let store = world.start();
    store.set(MUSIC, "music").unwrap();
    // The old copy cannot be removed when moving to the file.
    world.keyring.state().refuse_removal = true;
    let report = store.switch_to(StoreKind::File, false).unwrap();
    assert_eq!(report.left_behind, [KeyRef::from(MUSIC)]);
    world.keyring.state().refuse_removal = false;

    store.delete(MUSIC).unwrap();
    store.switch_to(StoreKind::Keyring, false).unwrap();
    assert_eq!(world.keyring.saved(MUSIC), None);
    assert_eq!(store.get(MUSIC).unwrap(), None);
    assert_eq!(world.key_file_text(), None);
}

/// A profile bundle's saved keys must come through the key store, so that it
/// carries what this computer's chosen store holds and nothing else.
#[test]
fn nothing_outside_this_module_opens_a_store_or_names_the_key_files() {
    let source = |path: &str| {
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(path))
            .unwrap()
    };
    for path in [
        "src/commands/profile_bundle.rs",
        "src/commands/settings.rs",
        "src/commands/credentials.rs",
        "src/services/apple_music_api.rs",
        "src/services/login_window_service.rs",
        "src/services/backup_service.rs",
        "src/services/diagnostic_bundle.rs",
        "src/models/settings.rs",
    ] {
        let text = source(path);
        let code = text.split("\n#[cfg(test)]").next().unwrap();
        for forbidden in ["keyring::Entry", "\"saved-keys", "\"key-store.json\""] {
            assert!(!code.contains(forbidden), "{path} contains {forbidden}");
        }
    }
    let bundle = source("src/commands/profile_bundle.rs");
    assert!(bundle.contains("get_private_key_from_keychain()"));
    assert!(bundle.contains("get_webplayer_token_from_keychain()"));
}

#[test]
fn settings_carry_nothing_about_the_key_store() {
    let json = serde_json::to_string(&crate::models::settings::AppSettings::default()).unwrap();
    for word in ["key_store", "keep_file", "saved-keys", "saved_keys"] {
        assert!(!json.contains(word), "{word}");
    }
}

// ------------------------------------------------------------------
// The real Linux keyring. Each needs a particular setup, which the "Secret
// Service check" step in `ci.yml` provides.
// ------------------------------------------------------------------

#[cfg(target_os = "linux")]
mod linux {
    use super::*;

    /// Runs `work`, failing the test if it is not done in 30 seconds: a
    /// request to unlock that nobody can answer would otherwise wait for ever.
    fn within_30_seconds<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        let (done, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = done.send(work());
        });
        result
            .recv_timeout(Duration::from_secs(30))
            .expect("no answer within 30 seconds")
    }

    fn real_store(dir: &std::path::Path) -> KeyStore {
        let store = KeyStore::start(
            true,
            Box::new(SystemStore),
            dir.to_path_buf(),
            Arc::new(|_| {}),
            false,
        );
        store.worker.call(Duration::from_secs(30), || {}).unwrap();
        store
    }

    #[test]
    #[ignore = "needs an unlocked Secret Service; run by the CI Secret Service check"]
    fn linux_probe_running() {
        within_30_seconds(|| {
            assert_eq!(SystemStore.probe().state, KeyringState::Ready);
        });
    }

    /// Needs an unlocked keyring holding none of `MeedyaDL`'s keys.
    #[test]
    #[ignore = "needs an unlocked Secret Service; run by the CI Secret Service check"]
    fn linux_keys_move_from_the_file_into_a_running_keyring() {
        within_30_seconds(|| {
            // Never run against a keyring that holds a real key: it is
            // removed at the end.
            assert!(!SystemStore.probe().has.contains(&WEB));
            let dir = TempDir::new().unwrap();
            let file = KeyFile::new(dir.path().to_path_buf(), Arc::new(|_| {}));
            let value = uuid::Uuid::new_v4().to_string();
            file.set(WEB.name(), &value).unwrap();
            choice::save(
                &file,
                choice::Choice {
                    store: StoreKind::File,
                    keep_file: false,
                },
            )
            .unwrap();

            let store = real_store(dir.path());
            let status = store.env.status().unwrap();
            let read = store.get(WEB);
            let found = SystemStore.probe();
            store.delete(WEB).unwrap();

            assert_eq!(status.store, StoreKind::Keyring);
            assert!(!file.path().exists());
            assert_eq!(read.unwrap().as_deref(), Some(value.as_str()));
            assert!(found.has.contains(&WEB));
        });
    }

    #[test]
    #[ignore = "needs DBUS_SESSION_BUS_ADDRESS pointing nowhere; run by the CI Secret Service check"]
    fn linux_probe_not_running() {
        within_30_seconds(|| {
            assert_eq!(SystemStore.probe().state, KeyringState::NotRunning);
        });
    }

    #[test]
    #[ignore = "needs DBUS_SESSION_BUS_ADDRESS pointing nowhere; run by the CI Secret Service check"]
    fn linux_no_keyring_then_save_in_the_file_and_read_it_back() {
        within_30_seconds(|| {
            let dir = TempDir::new().unwrap();
            {
                let store = real_store(dir.path());
                assert_eq!(store.get(MUSIC).unwrap(), None);
                let refused = store.set(MUSIC, "a test value").unwrap_err();
                assert_eq!(refused.kind, KeyErrorKind::NoKeyring, "{refused}");
                let refused = store.delete(MUSIC).unwrap_err();
                assert_eq!(refused.kind, KeyErrorKind::NoKeyring, "{refused}");
                store.switch_to(StoreKind::File, false).unwrap();
                store.set(MUSIC, "a test value").unwrap();
            }
            let again = real_store(dir.path());
            assert_eq!(again.get(MUSIC).unwrap().as_deref(), Some("a test value"));
        });
    }

    #[test]
    #[ignore = "needs a Secret Service with no default keyring; run by the CI Secret Service check"]
    fn linux_probe_no_default_keyring() {
        within_30_seconds(|| {
            assert_eq!(SystemStore.probe().state, KeyringState::NoDefault);
            let dir = TempDir::new().unwrap();
            let store = real_store(dir.path());
            assert_eq!(store.get(MUSIC).unwrap(), None);
            let refused = store.set(MUSIC, "a test value").unwrap_err();
            assert_eq!(refused.kind, KeyErrorKind::NoKeyring, "{refused}");
            let refused = store.delete(MUSIC).unwrap_err();
            assert_eq!(refused.kind, KeyErrorKind::NoKeyring, "{refused}");
        });
    }

    #[test]
    #[ignore = "needs a stopped keyring service; run by the CI Secret Service check"]
    fn linux_keyring_that_does_not_answer() {
        within_30_seconds(|| {
            assert_eq!(SystemStore.probe().state, KeyringState::NotAnswering);
            let dir = TempDir::new().unwrap();
            let store = real_store(dir.path());
            let refused = store.set(MUSIC, "a test value").unwrap_err();
            assert_eq!(refused.kind, KeyErrorKind::NotAnswering, "{refused}");
            let report = store.switch_to(StoreKind::File, true).unwrap();
            assert!(report.left_in_keyring);
            store.set(MUSIC, "a test value").unwrap();
            assert_eq!(store.get(MUSIC).unwrap().as_deref(), Some("a test value"));
        });
    }

    #[test]
    #[ignore = "needs a locked default keyring; run by the CI Secret Service check"]
    fn linux_probe_locked() {
        within_30_seconds(|| {
            assert_eq!(SystemStore.probe().state, KeyringState::Locked);
        });
    }
}
