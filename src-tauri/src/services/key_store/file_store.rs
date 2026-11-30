// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! The key file: `saved-keys.json` in the app data folder (used on Linux).
//!
//! ```text
//! {"format":1,"protection":"none","keys":{"<name>":"<value>"},"removed":["<name>"]}
//! ```
//!
//! `removed` (left out when empty) names keys removed while the file was in
//! use. A keyring may still hold an older copy of such a key; the next move to
//! the keyring removes that copy, so a removed key cannot come back. Saving
//! the key again takes its name off the list. If the file is set aside as
//! damaged, the list goes with it.
//!
//! The keys are **not encrypted**. What protects them is the file's
//! permissions: only the person's own account (and the computer's
//! administrator) can read it. Programs run by that account, and backups of
//! the home folder, can read it too.
//!
//! Rules kept here:
//!
//! - every read-change-write holds a lock inside this process and a lock on
//!   `saved-keys.lock`, so two threads, or two copies of the app, cannot lose
//!   each other's changes;
//! - the file is replaced as a whole (`atomic_write_private`);
//! - a link, anything that is not an ordinary file, or a file owned by another
//!   account is refused and left alone;
//! - permissions wider than owner read and write are narrowed;
//! - a file that cannot be understood is moved aside and reported, never
//!   overwritten. If it cannot be moved aside, nothing is written.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::utils::atomic_write::atomic_write_private;
use crate::utils::damaged_file::preserve_damaged_file;

/// Name of the key file in the app data folder.
pub const KEY_FILE: &str = "saved-keys.json";

/// Name of the empty file that is locked while the key file (or the
/// remembered choice) is read or changed.
pub const LOCK_FILE: &str = "saved-keys.lock";

/// The only file layout this build reads and writes.
const FORMAT: u32 = 1;

/// The value of `protection`: the keys are stored as they are.
const PROTECTION: &str = "none";

/// Held, along with the lock file, around every read and write in this
/// process. A lock on a file does not separate two threads of one process on
/// every system.
static PROCESS_LOCK: Mutex<()> = Mutex::new(());

/// The contents of the key file. Deliberately not `Debug`, so the keys cannot
/// be printed by accident.
#[derive(Serialize, Deserialize)]
struct Contents {
    format: u32,
    protection: String,
    keys: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    removed: BTreeSet<String>,
}

impl Default for Contents {
    fn default() -> Self {
        Self {
            format: FORMAT,
            protection: PROTECTION.to_string(),
            keys: BTreeMap::new(),
            removed: BTreeSet::new(),
        }
    }
}

/// Told where a file that could not be understood was moved to.
pub type DamageReport = Arc<dyn Fn(Option<&Path>) + Send + Sync>;

/// Runs `work` while holding both locks for the folder `dir`, creating the
/// folder and the lock file if needed.
///
/// `work` must not call this again: the lock inside the process cannot be
/// taken twice.
pub fn with_lock<T>(dir: &Path, work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let _process = PROCESS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("Could not create MeedyaDL's own folder: {e}"))?;

    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = options
        .open(dir.join(LOCK_FILE))
        .map_err(|e| format!("Could not open the key file's lock: {e}"))?;
    fs2::FileExt::lock_exclusive(&lock).map_err(|e| format!("Could not lock the key file: {e}"))?;
    // The lock on the file is given up when `lock` is closed on return.
    work()
}

/// Reads a private file, or `Ok(None)` if there is none.
///
/// Refuses a link, anything that is not an ordinary file and a file owned by
/// another account. Narrows permissions that let anyone else in. Call it
/// inside [`with_lock`].
pub fn read_private_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let refuse = |why: &str| {
        format!(
            "MeedyaDL will not use {} because {why}. Move it out of the way and try again.",
            path.display()
        )
    };
    match std::fs::symlink_metadata(path) {
        Ok(found) if found.file_type().is_symlink() => return Err(refuse("it is a link")),
        Ok(found) if !found.is_file() => return Err(refuse("it is not an ordinary file")),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Could not look at {}: {e}", path.display())),
    }

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // `O_NOFOLLOW` refuses a link put there since the look above, and
        // `O_NONBLOCK` stops a pipe put there from holding the open for ever.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Could not open {}: {e}", path.display())),
    };
    let found = file
        .metadata()
        .map_err(|e| format!("Could not look at {}: {e}", path.display()))?;
    if !found.is_file() {
        return Err(refuse("it is not an ordinary file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        // SAFETY: `geteuid` takes no arguments and cannot fail.
        let me = unsafe { libc::geteuid() };
        if !owned_by(found.uid(), me) {
            return Err(refuse("it belongs to another account"));
        }
        // Anything beyond owner read and write is taken away, on the file
        // that is open rather than on whatever now has its name.
        if found.mode() & 0o7177 != 0 {
            file.set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("Could not make {} private: {e}", path.display()))?;
        }
    }

    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut bytes)
        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    Ok(Some(bytes))
}

/// Whether a file owned by account `owner` may be used by account `me`.
#[cfg(unix)]
fn owned_by(owner: u32, me: u32) -> bool {
    owner == me
}

/// The key file in one folder.
#[derive(Clone)]
pub struct KeyFile {
    dir: PathBuf,
    on_damaged: DamageReport,
}

impl KeyFile {
    /// The key file in `dir`. `on_damaged` is told when a file there could not
    /// be understood and was moved aside.
    #[must_use]
    pub fn new(dir: PathBuf, on_damaged: DamageReport) -> Self {
        Self { dir, on_damaged }
    }

    /// The folder holding the key file.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where the key file is.
    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.dir.join(KEY_FILE)
    }

    /// Reads the file. Call it inside [`with_lock`]. No file, or a damaged one
    /// that has now been moved aside, reads as holding no keys.
    fn load(&self) -> Result<Contents, String> {
        let path = self.path();
        let Some(bytes) = read_private_file(&path)? else {
            return Ok(Contents::default());
        };
        match serde_json::from_slice::<Contents>(&bytes) {
            Ok(contents) if contents.format == FORMAT && contents.protection == PROTECTION => {
                Ok(contents)
            }
            _ => {
                // The parser's own message is not logged: it can quote the
                // text it stopped at, which may be part of a key.
                let kept = preserve_damaged_file(&path);
                (self.on_damaged)(kept.as_deref());
                if kept.is_some() {
                    Ok(Contents::default())
                } else {
                    Err(format!(
                        "MeedyaDL could not read {} or set it aside, so it has left it alone.",
                        path.display()
                    ))
                }
            }
        }
    }

    /// Replaces the file. Call it inside [`with_lock`].
    fn store(&self, contents: &Contents) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(contents)
            .map_err(|_| "Could not prepare the key file.".to_string())?;
        atomic_write_private(&self.path(), &bytes, "the key file")
    }

    /// The saved value under `name`, if any.
    pub fn get(&self, name: &str) -> Result<Option<String>, String> {
        with_lock(&self.dir, || Ok(self.load()?.keys.get(name).cloned()))
    }

    /// Saves `value` under `name`.
    pub fn set(&self, name: &str, value: &str) -> Result<(), String> {
        with_lock(&self.dir, || {
            let mut contents = self.load()?;
            contents.keys.insert(name.to_string(), value.to_string());
            contents.removed.remove(name);
            self.store(&contents)
        })
    }

    /// Removes `name`. Returns whether there was anything to remove. Removing
    /// the last key leaves a file with no keys.
    pub fn remove(&self, name: &str) -> Result<bool, String> {
        with_lock(&self.dir, || {
            let mut contents = self.load()?;
            if contents.keys.remove(name).is_none() {
                return Ok(false);
            }
            self.store(&contents)?;
            Ok(true)
        })
    }

    /// Removes `name` at the person's request: its value goes, and its name is
    /// recorded as removed whether or not this file held it, because a keyring
    /// may.
    pub fn remove_and_record(&self, name: &str) -> Result<(), String> {
        with_lock(&self.dir, || {
            let mut contents = self.load()?;
            contents.keys.remove(name);
            contents.removed.insert(name.to_string());
            self.store(&contents)
        })
    }

    /// The names recorded as removed.
    pub fn removals(&self) -> Result<Vec<String>, String> {
        with_lock(&self.dir, || Ok(self.load()?.removed.into_iter().collect()))
    }

    /// Takes `name` off the list of removed keys.
    pub fn forget_removal(&self, name: &str) -> Result<(), String> {
        with_lock(&self.dir, || {
            let mut contents = self.load()?;
            if contents.removed.remove(name) {
                self.store(&contents)?;
            }
            Ok(())
        })
    }

    /// Removes `name` only while it still holds `value`. `Ok(false)` means it
    /// holds something else now and was left alone.
    pub fn remove_if_equals(&self, name: &str, value: &str) -> Result<bool, String> {
        with_lock(&self.dir, || {
            let mut contents = self.load()?;
            match contents.keys.get(name) {
                None => Ok(true),
                Some(saved) if saved != value => Ok(false),
                Some(_) => {
                    contents.keys.remove(name);
                    self.store(&contents)?;
                    Ok(true)
                }
            }
        })
    }

    /// The names that have a saved value.
    pub fn names(&self) -> Result<Vec<String>, String> {
        with_lock(&self.dir, || self.names_while_locked())
    }

    /// [`Self::names`] for a caller already inside [`with_lock`].
    fn names_while_locked(&self) -> Result<Vec<String>, String> {
        Ok(self.load()?.keys.into_keys().collect())
    }

    /// Whether the file holds a key or a record of a removal. Call it inside
    /// [`with_lock`].
    pub fn holds_anything_while_locked(&self) -> Result<bool, String> {
        let contents = self.load()?;
        Ok(!contents.keys.is_empty() || !contents.removed.is_empty())
    }

    /// Removes the file itself if it exists and holds nothing.
    pub fn delete_if_empty(&self) -> Result<(), String> {
        with_lock(&self.dir, || {
            if self.holds_anything_while_locked()? {
                return Ok(());
            }
            match std::fs::remove_file(self.path()) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("Could not remove the empty key file: {e}")),
            }
        })
    }

    /// The key saved under `name`, in the same shape as a keyring entry, so
    /// the code that moves keys can treat both stores alike.
    #[must_use]
    pub fn entry(&self, name: &str) -> keyring::Entry {
        keyring::Entry::new_with_credential(Box::new(FileCredential {
            file: self.clone(),
            name: name.to_string(),
        }))
    }
}

/// One key in the key file, as a `keyring` credential.
struct FileCredential {
    file: KeyFile,
    name: String,
}

/// Wraps one of this module's messages as a `keyring` error.
fn failure(message: String) -> keyring::Error {
    keyring::Error::PlatformFailure(message.into())
}

impl keyring::credential::CredentialApi for FileCredential {
    fn set_secret(&self, secret: &[u8]) -> keyring::Result<()> {
        let value = std::str::from_utf8(secret).map_err(|_| {
            keyring::Error::Invalid("secret".to_string(), "must be text".to_string())
        })?;
        self.file.set(&self.name, value).map_err(failure)
    }

    fn get_secret(&self) -> keyring::Result<Vec<u8>> {
        match self.file.get(&self.name).map_err(failure)? {
            Some(value) => Ok(value.into_bytes()),
            None => Err(keyring::Error::NoEntry),
        }
    }

    fn delete_credential(&self) -> keyring::Result<()> {
        if self.file.remove(&self.name).map_err(failure)? {
            Ok(())
        } else {
            Err(keyring::Error::NoEntry)
        }
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    /// The name and folder only; this type never holds a value.
    fn debug_fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "key file entry in {}", self.file.dir.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tempfile::TempDir;

    /// A key file in a fresh folder, and a count of damage reports.
    fn key_file() -> (TempDir, KeyFile, Arc<AtomicUsize>) {
        let dir = TempDir::new().unwrap();
        let reports = Arc::new(AtomicUsize::new(0));
        let seen = reports.clone();
        let file = KeyFile::new(
            dir.path().to_path_buf(),
            Arc::new(move |_| {
                seen.fetch_add(1, Ordering::SeqCst);
            }),
        );
        (dir, file, reports)
    }

    #[cfg(unix)]
    fn mode_of(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[test]
    fn saves_reads_back_and_removes() {
        let (dir, file, _) = key_file();
        assert_eq!(file.get("a").unwrap(), None);
        file.set("a", "one").unwrap();
        file.set("b", "two").unwrap();
        assert_eq!(file.get("a").unwrap().as_deref(), Some("one"));

        // The layout on disk is the documented one.
        let on_disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(file.path()).unwrap()).unwrap();
        assert_eq!(
            on_disk,
            serde_json::json!({
                "format": 1,
                "protection": "none",
                "keys": {"a": "one", "b": "two"}
            })
        );
        #[cfg(unix)]
        {
            assert_eq!(mode_of(&file.path()), 0o600);
            assert_eq!(mode_of(&dir.path().join(LOCK_FILE)), 0o600);
        }
        let _ = &dir;

        assert!(file.remove("a").unwrap());
        assert!(!file.remove("a").unwrap());
        assert!(file.remove("b").unwrap());
        // The last removal leaves the file, with no keys.
        assert!(file.path().exists());
        assert!(file.names().unwrap().is_empty());
        file.delete_if_empty().unwrap();
        assert!(!file.path().exists());
    }

    #[test]
    fn records_removals_until_the_key_is_saved_again() {
        let (_dir, file, _) = key_file();
        file.set("a", "a-secret-value").unwrap();
        file.remove_and_record("a").unwrap();
        file.remove_and_record("never-there").unwrap();
        assert_eq!(file.get("a").unwrap(), None);
        assert_eq!(file.removals().unwrap(), ["a", "never-there"]);
        // A file holding only the record is kept.
        file.delete_if_empty().unwrap();
        assert!(file.path().exists());
        assert!(!std::fs::read_to_string(file.path())
            .unwrap()
            .contains("a-secret-value"));

        file.set("a", "two").unwrap();
        assert_eq!(file.removals().unwrap(), ["never-there"]);
        file.forget_removal("never-there").unwrap();
        file.remove("a").unwrap();
        file.delete_if_empty().unwrap();
        assert!(!file.path().exists());
    }

    #[test]
    fn removes_only_the_value_it_was_told_about() {
        let (_dir, file, _) = key_file();
        file.set("a", "new").unwrap();
        assert!(!file.remove_if_equals("a", "old").unwrap());
        assert_eq!(file.get("a").unwrap().as_deref(), Some("new"));
        file.delete_if_empty().unwrap();
        assert!(file.path().exists(), "a file with keys is never deleted");
        assert!(file.remove_if_equals("a", "new").unwrap());
        assert_eq!(file.get("a").unwrap(), None);
    }

    #[test]
    fn works_as_a_keyring_entry() {
        let (_dir, file, _) = key_file();
        let entry = file.entry("a");
        assert!(matches!(entry.get_password(), Err(keyring::Error::NoEntry)));
        entry.set_password("one").unwrap();
        assert_eq!(file.entry("a").get_password().unwrap(), "one");
        entry.delete_credential().unwrap();
        assert!(matches!(
            entry.delete_credential(),
            Err(keyring::Error::NoEntry)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn narrows_permissions_that_let_others_in() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, file, _) = key_file();
        file.set("a", "one").unwrap();
        std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(0o666)).unwrap();
        assert_eq!(file.get("a").unwrap().as_deref(), Some("one"));
        assert_eq!(mode_of(&file.path()), 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_link_and_leaves_it_alone() {
        let (dir, file, reports) = key_file();
        let target = dir.path().join("target");
        std::fs::write(&target, b"not ours").unwrap();
        std::os::unix::fs::symlink(&target, file.path()).unwrap();
        assert!(file.get("a").unwrap_err().contains("it is a link"));
        assert!(file.set("a", "one").is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"not ours");
        assert!(std::fs::symlink_metadata(file.path())
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(reports.load(Ordering::SeqCst), 0);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_file_owned_by_another_account() {
        // A test cannot create a file as another account, so the rule is
        // tested on its own.
        assert!(owned_by(1000, 1000));
        assert!(!owned_by(0, 1000));
        assert!(!owned_by(1001, 1000));
    }

    #[test]
    fn refuses_a_folder_where_the_file_should_be() {
        let (_dir, file, _) = key_file();
        std::fs::create_dir_all(file.path()).unwrap();
        assert!(file
            .get("a")
            .unwrap_err()
            .contains("it is not an ordinary file"));
    }

    #[test]
    fn sets_a_damaged_file_aside_and_reports_it() {
        for damaged in [
            "{ not json",
            r#"{"format":2,"protection":"none","keys":{}}"#,
            r#"{"format":1,"protection":"sealed","keys":{}}"#,
        ] {
            let (dir, file, reports) = key_file();
            std::fs::write(file.path(), damaged).unwrap();
            assert_eq!(file.get("a").unwrap(), None);
            assert_eq!(reports.load(Ordering::SeqCst), 1);
            let kept = dir.path().join(format!("{KEY_FILE}.damaged"));
            assert_eq!(std::fs::read_to_string(&kept).unwrap(), damaged);
            #[cfg(unix)]
            assert_eq!(mode_of(&kept), 0o600);
            file.set("a", "one").unwrap();
            assert_eq!(std::fs::read_to_string(&kept).unwrap(), damaged);
        }
    }

    #[test]
    fn two_threads_saving_at_once_lose_nothing() {
        let (_dir, file, _) = key_file();
        let threads: Vec<_> = ["a", "b"]
            .into_iter()
            .map(|prefix| {
                let file = file.clone();
                std::thread::spawn(move || {
                    for n in 0..40 {
                        file.set(&format!("{prefix}{n}"), "v").unwrap();
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(file.names().unwrap().len(), 80);
    }
}
