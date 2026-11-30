// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! The one way `MeedyaDL` reads, saves, removes and moves its keys.
//!
//! On macOS and Windows keys are always kept in the system's secure store.
//! On Linux there are two stores, and the person's choice picks one:
//!
//! - the desktop's keyring (the default, as in every earlier version);
//! - the key file in `MeedyaDL`'s own folder ([`file_store`]), for computers
//!   with no keyring.
//!
//! The rules:
//!
//! - Reading, saving and removing a key use the chosen store only. With the
//!   file chosen, those three never contact the keyring ([`route`]). The
//!   settings screen's status, a move and the checks at start-up do look.
//! - The file is chosen only by the person. A missing, silent or locked
//!   keyring never switches stores by itself.
//! - Keys are moved when the person asks, with one exception: at start-up, if
//!   the file was chosen because there was no usable keyring and an unlocked
//!   keyring is there now, any keys are moved into it and it is chosen again
//!   ([`moves`]).
//! - A key removed while the file is in use is recorded by name, and a copy of
//!   it in the keyring is removed by the next move.
//! - All of it runs on one thread ([`worker`]), with time limits.
//!
//! No key value is ever logged, or returned by the settings screen's commands.

mod backend;
mod choice;
#[cfg(target_os = "linux")]
mod classify;
mod error;
pub mod file_store;
mod moves;
#[cfg(target_os = "linux")]
mod probe;
mod route;
mod worker;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use backend::{Backend, SystemStore};
use file_store::KeyFile;
use route::{decide, Failure, Op, Route};
use worker::Worker;

pub use choice::CHOICE_FILE;
pub use error::{KeyError, KeyErrorKind};
pub use moves::MoveReport;
pub use route::{KeyringState, StoreKind};

/// How long a read that nobody is waiting on at the screen may take.
const READ_WAIT: Duration = Duration::from_secs(20);

/// How long a save or a move that the person started may take.
const PERSON_WAIT: Duration = Duration::from_secs(120);

/// How long, after a read finds that the store is not answering, later reads
/// fail at once instead of each waiting again. It ends sooner when the job
/// that held the store up finishes, or when the store answers.
const SILENT_FOR: Duration = Duration::from_secs(2 * 60);

/// How long a key that was read stays in memory.
const KEEP_IN_MEMORY: Duration = Duration::from_secs(10 * 60);

/// Name of the event that tells the page a message is waiting to be fetched
/// with [`take_notices`].
const NOTICE_EVENT: &str = "key-store-notice";

/// Every key `MeedyaDL` saves.
///
/// A new secret needs a new entry here; the moves between stores and from
/// older versions work through this list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Account {
    /// The `MusicKit` private key the person pastes into Settings.
    MusicKitKey,
    /// The key taken from the Apple Music sign-in window.
    WebPlayerKey,
    /// The marker saying developer access is on.
    DevAccess,
}

impl Account {
    /// All of them.
    pub const ALL: [Self; 3] = [Self::MusicKitKey, Self::WebPlayerKey, Self::DevAccess];

    /// The name it is saved under. Never change one: saved keys are found by
    /// it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::MusicKitKey => "musickit_private_key",
            Self::WebPlayerKey => "webplayer_developer_token",
            Self::DevAccess => "dev_access_token",
        }
    }

    /// The key saved under `name`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.name() == name)
    }

    /// The words used for it in the log, so that the storage name itself is
    /// never written there (the code scanner treats those names as if they
    /// were the secrets).
    #[must_use]
    pub fn log_label(self) -> &'static str {
        match self {
            Self::MusicKitKey => "the MusicKit key",
            Self::WebPlayerKey => "the Apple Music web player key",
            Self::DevAccess => "the developer tools marker",
        }
    }

    /// The words that complete "`MeedyaDL` could not save ...".
    #[must_use]
    fn phrase(self) -> &'static str {
        match self {
            Self::MusicKitKey => "your MusicKit private key",
            Self::WebPlayerKey => "the Apple Music web player key",
            Self::DevAccess => "the developer tools marker",
        }
    }
}

/// One key as the settings screen is told about it: never its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct KeyRef {
    /// The name to send back when choosing which copy to keep.
    pub account: &'static str,
    /// The words to show.
    pub label: &'static str,
}

impl From<Account> for KeyRef {
    fn from(account: Account) -> Self {
        Self {
            account: account.name(),
            label: account.phrase(),
        }
    }
}

/// What the settings screen is told about where keys are kept.
#[derive(Debug, Serialize)]
pub struct KeyStoreStatus {
    /// True on Linux, the only system with a choice. When false the other
    /// fields say nothing of interest.
    pub supported: bool,
    /// The chosen store.
    pub store: StoreKind,
    /// The file was chosen while a keyring was there, so keys are not moved
    /// by themselves.
    pub keep_file: bool,
    /// The state of the keyring right now.
    pub keyring: KeyringState,
    /// Keys the keyring holds, as far as can be seen without unlocking it.
    pub keyring_has: Vec<KeyRef>,
    /// The keyring is chosen, but the key file still holds keys.
    pub stray_key_file: bool,
    /// Keys saved by an earlier version are still waiting to be moved.
    pub old_keys_waiting: bool,
    /// Keys whose two copies differ, waiting for the person to pick one.
    pub conflicts: Vec<KeyRef>,
    /// Where the key file is (or would be).
    pub key_file_path: String,
}

/// Something the key store wants the person to know.
#[derive(Debug)]
enum Event {
    /// A line for the activity log.
    Activity(String),
    /// A message to show in the app. The page fetches it with
    /// [`take_notices`], and it goes in the activity log then, because the
    /// page may not be listening yet when it happens.
    Notice(String),
    /// The key file could not be understood.
    DamagedKeyFile(Option<PathBuf>),
    /// The remembered choice could not be understood.
    DamagedChoice(Option<PathBuf>),
}

/// Where events go.
type Report = Arc<dyn Fn(&Event) + Send + Sync>;

/// A move that stopped because some keys differ between the two stores.
#[derive(Debug, Clone)]
struct Pending {
    target: StoreKind,
    accounts: Vec<Account>,
}

/// What is remembered between operations. Nothing here is saved to disk.
#[derive(Default)]
struct Memory {
    /// Keys read or saved recently, and when.
    cache: HashMap<Account, (Instant, String)>,
    pending: Option<Pending>,
    old_keys_waiting: bool,
    /// Messages the page has not fetched yet.
    notices: Vec<String>,
    /// "There is no keyring" has been logged once this run.
    said_no_keyring: bool,
    /// Keys the activity log has already been told could not be read.
    said_unreadable: HashSet<Account>,
    /// Set while the store is known not to be answering. A key that is merely
    /// not saved never sets it.
    silent: Option<Silent>,
}

/// A read found that the store was not answering.
struct Silent {
    since: Instant,
    /// The job that was holding the store up, when the read gave up waiting.
    /// `None` when the store itself said it got no answer.
    held_by: Option<u64>,
    kind: KeyErrorKind,
}

/// Everything the operations work with.
struct Env {
    /// Linux rules apply: two stores and the person's choice.
    on_linux: bool,
    backend: Box<dyn Backend>,
    file: KeyFile,
    report: Report,
    memory: Arc<Mutex<Memory>>,
}

impl Env {
    fn memory(&self) -> MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn say(&self, event: Event) {
        if let Event::Notice(message) = &event {
            self.memory().notices.push(message.clone());
        }
        (self.report)(&event);
    }

    /// Tells the activity log, once a run for each key, that it could not be
    /// read. The words are chosen from the kind of failure alone, so nothing
    /// from the store (least of all a key) can reach the line. The developer
    /// tools marker is not mentioned.
    fn say_unreadable(&self, account: Account, kind: KeyErrorKind) {
        if account == Account::DevAccess || !self.memory().said_unreadable.insert(account) {
            return;
        }
        let why = match kind {
            KeyErrorKind::Locked => {
                "your keyring is locked, or the request to unlock it was refused"
            }
            KeyErrorKind::NotAnswering => "your keyring did not answer",
            KeyErrorKind::Busy => {
                "your computer's secure store did not answer in time. If it is asking for \
                 permission or to be unlocked, answer it"
            }
            KeyErrorKind::File => "the file keys are saved in could not be used",
            KeyErrorKind::NoKeyring | KeyErrorKind::Other => {
                "your computer's secure store could not be read"
            }
        };
        self.say(Event::Activity(format!(
            "MeedyaDL could not read {}: {why}. Anything that needs it is left out until it \
             can be read.",
            account.phrase()
        )));
    }

    /// The remembered choice. Always the secure store outside Linux.
    fn choice(&self) -> Result<choice::Choice, KeyError> {
        if !self.on_linux {
            return Ok(choice::Choice::default());
        }
        choice::load(&self.file, &|kept| {
            (self.report)(&Event::DamagedChoice(kept.map(PathBuf::from)));
        })
        .map_err(KeyError::file)
    }

    /// The key saved for `account` in `store`, in a shape both stores share.
    fn entry_in(&self, store: StoreKind, account: Account) -> keyring::Result<keyring::Entry> {
        match store {
            StoreKind::Keyring => self.backend.entry(account),
            StoreKind::File => Ok(self.file.entry(account.name())),
        }
    }

    /// What a failed operation on the secure store means. `None` means a read
    /// should answer "nothing saved".
    fn store_failure(&self, op: Op, action: &str, error: &keyring::Error) -> Option<KeyError> {
        let described = || {
            KeyError::other(crate::utils::secure_store::describe_keyring_error(
                action, error,
            ))
        };
        if !self.on_linux {
            return Some(described());
        }
        // `Display` leaves the stored value out of the text.
        log::debug!("Keyring error (could not {action}): {error}");
        match decide(StoreKind::Keyring, op, Some(self.backend.state_of(error))) {
            Route::NothingSaved => {
                let first = !std::mem::replace(&mut self.memory().said_no_keyring, true);
                if first {
                    log::warn!(
                        "No desktop keyring is available, so no saved keys are found there: {error}"
                    );
                }
                None
            }
            Route::Fail(Failure::Locked) => {
                log::warn!("The keyring is locked (could not {action}): {error}");
                Some(KeyError::locked(action))
            }
            Route::Fail(Failure::NotAnswering) => {
                log::warn!("The keyring did not answer (could not {action}): {error}");
                Some(if op == Op::Delete {
                    KeyError::not_answering_to_remove(action)
                } else {
                    KeyError::not_answering(action)
                })
            }
            Route::Fail(Failure::NoKeyring) => {
                log::warn!("No usable keyring (could not {action}): {error}");
                Some(if op == Op::Delete {
                    KeyError::no_keyring_to_remove(action)
                } else {
                    KeyError::no_keyring_to_save(action)
                })
            }
            _ => Some(described()),
        }
    }

    /// The saved value for `account`, if any.
    fn read(&self, account: Account) -> Result<Option<String>, KeyError> {
        let action = format!("read {}", account.phrase());
        let value = match decide(self.choice()?.store, Op::Read, None) {
            Route::File => self.file.get(account.name()).map_err(KeyError::file)?,
            _ => match self
                .backend
                .entry(account)
                .and_then(|entry| entry.get_password())
            {
                Ok(value) => Some(value),
                Err(keyring::Error::NoEntry) => None,
                Err(e) => match self.store_failure(Op::Read, &action, &e) {
                    Some(failure) => return Err(failure),
                    None => None,
                },
            },
        };
        if let Some(value) = &value {
            self.remember(account, value);
        }
        Ok(value)
    }

    /// Saves `value` for `account`.
    fn save(&self, account: Account, value: &str) -> Result<(), KeyError> {
        let action = format!("save {}", account.phrase());
        self.memory().cache.remove(&account);
        match decide(self.choice()?.store, Op::Save, None) {
            Route::File => self
                .file
                .set(account.name(), value)
                .map_err(KeyError::file)?,
            _ => {
                if let Err(e) = self
                    .backend
                    .entry(account)
                    .and_then(|entry| entry.set_password(value))
                {
                    return Err(self
                        .store_failure(Op::Save, &action, &e)
                        .unwrap_or_else(|| KeyError::no_keyring_to_save(&action)));
                }
            }
        }
        self.remember(account, value);
        log::info!("Saved {}", account.log_label());
        Ok(())
    }

    /// Removes the value saved for `account`. Nothing to remove is success.
    fn remove(&self, account: Account) -> Result<(), KeyError> {
        let action = format!("remove {}", account.phrase());
        self.memory().cache.remove(&account);
        match decide(self.choice()?.store, Op::Delete, None) {
            // A keyring may still hold an older copy, so the removal is
            // recorded for the next move.
            Route::File => self
                .file
                .remove_and_record(account.name())
                .map_err(KeyError::file)?,
            _ => match self
                .backend
                .entry(account)
                .and_then(|entry| entry.delete_credential())
            {
                Ok(()) | Err(keyring::Error::NoEntry) => {}
                Err(e) => {
                    return Err(self
                        .store_failure(Op::Delete, &action, &e)
                        .unwrap_or_else(|| KeyError::no_keyring_to_remove(&action)));
                }
            },
        }
        log::info!("Removed {}", account.log_label());
        Ok(())
    }

    fn remember(&self, account: Account, value: &str) {
        self.memory()
            .cache
            .insert(account, (Instant::now(), value.to_string()));
    }

    /// A recently read or saved value, without touching either store.
    fn remembered(&self, account: Account) -> Option<String> {
        let mut memory = self.memory();
        match memory.cache.get(&account) {
            Some((at, value)) if at.elapsed() < KEEP_IN_MEMORY => Some(value.clone()),
            Some(_) => {
                memory.cache.remove(&account);
                None
            }
            None => None,
        }
    }

    fn status(&self) -> Result<KeyStoreStatus, KeyError> {
        let key_file_path = self.file.path().to_string_lossy().into_owned();
        let choice = self.choice()?;
        if !self.on_linux {
            return Ok(KeyStoreStatus {
                supported: false,
                store: choice.store,
                keep_file: false,
                keyring: KeyringState::Ready,
                keyring_has: Vec::new(),
                stray_key_file: false,
                old_keys_waiting: false,
                conflicts: Vec::new(),
                key_file_path,
            });
        }
        let probe = self.backend.probe();
        // A key file that cannot be read must not hide the rest of the status.
        let stray_key_file = choice.store == StoreKind::Keyring
            && self
                .file
                .names()
                .is_ok_and(|names| names.iter().any(|name| Account::from_name(name).is_some()));
        let memory = self.memory();
        Ok(KeyStoreStatus {
            supported: true,
            store: choice.store,
            keep_file: choice.keep_file,
            keyring: probe.state,
            keyring_has: probe.has.into_iter().map(KeyRef::from).collect(),
            stray_key_file,
            old_keys_waiting: memory.old_keys_waiting,
            conflicts: memory
                .pending
                .iter()
                .flat_map(|p| p.accounts.iter().copied().map(KeyRef::from))
                .collect(),
            key_file_path,
        })
    }
}

/// The key store: its stores and the thread that works on them.
struct KeyStore {
    env: Arc<Env>,
    worker: Worker,
    read_wait: Duration,
    person_wait: Duration,
    silent_for: Duration,
}

impl KeyStore {
    /// Starts the thread. The moves that happen at start-up are its first job,
    /// so every later operation sees their result.
    fn start(
        on_linux: bool,
        backend: Box<dyn Backend>,
        dir: PathBuf,
        report: Report,
        move_old_identifier_keys: bool,
    ) -> Self {
        let on_damaged = report.clone();
        let env = Arc::new(Env {
            on_linux,
            backend,
            file: KeyFile::new(
                dir,
                Arc::new(move |kept| {
                    on_damaged(&Event::DamagedKeyFile(kept.map(PathBuf::from)));
                }),
            ),
            report,
            memory: Arc::new(Mutex::new(Memory::default())),
        });
        let first = env.clone();
        let worker = Worker::start(move || {
            first.startup(move_old_identifier_keys);
        });
        Self {
            env,
            worker,
            read_wait: READ_WAIT,
            person_wait: PERSON_WAIT,
            silent_for: SILENT_FOR,
        }
    }

    fn run<T: Send + 'static>(
        &self,
        wait: Duration,
        work: impl FnOnce(&Env) -> Result<T, KeyError> + Send + 'static,
    ) -> Result<T, KeyError> {
        let env = self.env.clone();
        let result = self
            .worker
            .call(wait, move || work(&env))
            .unwrap_or_else(|_| Err(KeyError::busy(self.env.on_linux)));
        if result.is_ok() {
            self.env.memory().silent = None;
        }
        result
    }

    /// The failure a read should give at once, without joining the queue,
    /// because the store is still not answering.
    fn still_silent(&self) -> Option<KeyErrorKind> {
        let mut memory = self.env.memory();
        let silent = memory.silent.as_ref()?;
        let over = silent.since.elapsed() >= self.silent_for
            || silent
                .held_by
                .is_some_and(|job| self.worker.running_job() != Some(job));
        if over {
            memory.silent = None;
            return None;
        }
        Some(silent.kind)
    }

    /// Remembers a failed read that shows the store is not answering: it
    /// timed out behind a job that is still running, or the store said so.
    fn note_silence(&self, kind: KeyErrorKind) {
        let held_by = match kind {
            KeyErrorKind::Busy => match self.worker.running_job() {
                Some(job) => Some(job),
                // The job ended just as the wait did.
                None => return,
            },
            KeyErrorKind::NotAnswering => None,
            _ => return,
        };
        self.env.memory().silent = Some(Silent {
            since: Instant::now(),
            held_by,
            kind,
        });
    }

    fn get(&self, account: Account) -> Result<Option<String>, KeyError> {
        if let Some(value) = self.env.remembered(account) {
            return Ok(Some(value));
        }
        if let Some(kind) = self.still_silent() {
            self.env.say_unreadable(account, kind);
            return Err(if kind == KeyErrorKind::NotAnswering {
                KeyError::not_answering(&format!("read {}", account.phrase()))
            } else {
                KeyError::busy(self.env.on_linux)
            });
        }
        let result = self.run(self.read_wait, move |env| env.read(account));
        if let Err(error) = &result {
            self.note_silence(error.kind);
            self.env.say_unreadable(account, error.kind);
        }
        result
    }

    fn set(&self, account: Account, value: &str) -> Result<(), KeyError> {
        let value = value.to_string();
        self.run(self.person_wait, move |env| env.save(account, &value))
    }

    fn delete(&self, account: Account) -> Result<(), KeyError> {
        self.run(self.person_wait, move |env| env.remove(account))
    }

    fn switch_to(&self, target: StoreKind, leave_unreadable: bool) -> Result<MoveReport, KeyError> {
        self.run(self.person_wait, move |env| {
            env.switch_to(target, leave_unreadable)
        })
    }

    fn resolve_conflict(&self, account: Account, keep: StoreKind) -> Result<MoveReport, KeyError> {
        self.run(self.person_wait, move |env| env.resolve(account, keep))
    }
}

/// The running app's key store.
static STORE: OnceLock<KeyStore> = OnceLock::new();

/// Starts the key store. Call once, early in start-up, after
/// `bundle_migration::run`. `move_old_identifier_keys` is that function's
/// answer to whether keys saved under the earlier identifier should be copied.
pub fn init(app: &AppHandle, app_data_dir: &std::path::Path, move_old_identifier_keys: bool) {
    let handle = app.clone();
    let report: Report = Arc::new(move |event| match event {
        Event::Activity(message) => crate::utils::activity_log::emit_app_log(&handle, message),
        Event::Notice(message) => {
            log::info!("{message}");
            if let Err(e) = handle.emit(NOTICE_EVENT, ()) {
                log::debug!("Could not tell the page about a saved-key message: {e}");
            }
        }
        Event::DamagedKeyFile(kept) => {
            crate::utils::damaged_file::report_damaged_file_without_backup(
                &handle,
                "keys",
                kept.as_deref(),
                "MeedyaDL has no saved keys until you save them again.",
            );
        }
        Event::DamagedChoice(kept) => {
            crate::utils::damaged_file::report_damaged_file_without_backup(
                &handle,
                "choice of where keys are kept",
                kept.as_deref(),
                "Check it in Settings > Advanced.",
            );
        }
    });
    let started = KeyStore::start(
        cfg!(target_os = "linux"),
        Box::new(SystemStore),
        app_data_dir.to_path_buf(),
        report,
        move_old_identifier_keys,
    );
    if STORE.set(started).is_err() {
        log::warn!("The key store was started twice; the first one is kept.");
    }
}

fn store() -> Result<&'static KeyStore, KeyError> {
    STORE
        .get()
        .ok_or_else(|| KeyError::other("MeedyaDL's saved keys are not ready yet."))
}

/// The saved value for `account`, or `None` if nothing is saved.
///
/// Waits up to 20 seconds, including any wait behind other key work, so
/// async code must call it through a blocking task and never on the main
/// thread. After a read finds the store not answering, later reads fail at
/// once for up to two minutes, or until the store answers or the job holding
/// it ends. The first failure for a key is also written to the activity log.
///
/// # Errors
///
/// A locked or unanswering store, or any other failure.
pub fn get(account: Account) -> Result<Option<String>, KeyError> {
    store()?.get(account)
}

/// Saves `value` for `account` in the chosen store. May wait up to two
/// minutes for the person to unlock it.
///
/// # Errors
///
/// [`KeyErrorKind::NoKeyring`] means the settings screen can offer the key
/// file.
pub fn set(account: Account, value: &str) -> Result<(), KeyError> {
    store()?.set(account, value)
}

/// Removes the value saved for `account` from the chosen store.
///
/// # Errors
///
/// When the store cannot say that the key is gone.
pub fn delete(account: Account) -> Result<(), KeyError> {
    store()?.delete(account)
}

/// Where keys are kept and what state the stores are in. Does not wait for
/// the key thread and never asks the person to unlock anything, but may take a
/// few seconds, so call it off the main thread.
///
/// # Errors
///
/// When the remembered choice cannot be read.
pub fn status() -> Result<KeyStoreStatus, KeyError> {
    store()?.env.status()
}

/// Moves the keys into `target` and remembers it as the chosen store (Linux).
///
/// `leave_unreadable` is the person's agreement, when moving to the file, that
/// keys a keyring does not answer about stay in the keyring. It never applies
/// to a locked keyring.
///
/// # Errors
///
/// When the move could not be made; nothing is changed then.
pub fn switch_to(target: StoreKind, leave_unreadable: bool) -> Result<MoveReport, KeyError> {
    store()?.switch_to(target, leave_unreadable)
}

/// Keeps the copy of `account` held in `keep`, and finishes the move that was
/// waiting once no differences are left.
///
/// # Errors
///
/// When there was nothing to choose, or the copy could not be written.
pub fn resolve_conflict(account: Account, keep: StoreKind) -> Result<MoveReport, KeyError> {
    store()?.resolve_conflict(account, keep)
}

/// Shows `message` in the app and the activity log.
pub fn notify(message: &str) {
    if let Ok(store) = store() {
        store.env.say(Event::Notice(message.to_string()));
    }
}

/// The messages waiting to be shown in the app. Each is returned once.
#[must_use]
pub fn take_notices() -> Vec<String> {
    store()
        .map(|store| std::mem::take(&mut store.env.memory().notices))
        .unwrap_or_default()
}

/// "keyring" or "key file", for the diagnostic report.
#[must_use]
pub fn kept_in_words() -> &'static str {
    match store().and_then(|store| store.env.choice()) {
        Ok(choice) if choice.store == StoreKind::File => "key file",
        Ok(_) => "keyring",
        Err(_) => "not known",
    }
}
