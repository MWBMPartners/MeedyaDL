// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! The remembered choice of where keys are kept: `key-store.json` in the app
//! data folder (used on Linux).
//!
//! ```text
//! {"format":1,"store":"file","keep_file":true}
//! ```
//!
//! - No file means the keyring, which is what every earlier version did.
//!   Finding that out takes no lock, so a lock file that cannot be locked does
//!   not stop the keyring being used.
//! - `keep_file` is true when the person chose the file while a keyring was
//!   there to use. `MeedyaDL` then never goes back to the keyring by itself.
//!   When the file was chosen because there was no keyring, or one that did
//!   not answer, it is false (and left out), and at a later start that finds
//!   an unlocked keyring any keys are moved into it and it is chosen again.
//!
//! It is a file of its own, not a setting, so that settings exports, imports,
//! backups and profile bundles cannot carry the choice to another computer,
//! and so that it survives a key file that has to be set aside as damaged.

use serde::{Deserialize, Serialize};

use super::file_store::{read_private_file, with_lock, KeyFile};
use super::route::StoreKind;
use crate::utils::atomic_write::atomic_write_private;
use crate::utils::damaged_file::preserve_damaged_file;

/// Name of the file in the app data folder.
pub const CHOICE_FILE: &str = "key-store.json";

/// The only file layout this build reads and writes.
const FORMAT: u32 = 1;

/// Where keys are kept, as the person chose.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    /// The store in use.
    pub store: StoreKind,
    /// Never go back to the keyring by itself (see the module notes).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_file: bool,
}

/// The file's contents.
#[derive(Serialize, Deserialize)]
struct OnDisk {
    format: u32,
    #[serde(flatten)]
    choice: Choice,
}

/// Reads the choice kept beside `key_file`.
///
/// A file that cannot be understood is moved aside and reported through
/// `on_damaged`. If the key file then holds keys or records of removals, the
/// file stays the chosen store (and is written down as such, with
/// `keep_file`), so that saved keys do not seem to vanish and removed ones do
/// not come back.
///
/// # Errors
///
/// When the file exists but cannot be read, or is damaged and cannot be moved
/// aside. The caller must not guess a store then.
pub fn load(
    key_file: &KeyFile,
    on_damaged: &dyn Fn(Option<&std::path::Path>),
) -> Result<Choice, String> {
    let path = key_file.dir().join(CHOICE_FILE);
    // Looked for without the lock (see the module notes). The file is only
    // ever replaced as a whole, so it cannot be half there.
    if matches!(
        std::fs::symlink_metadata(&path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    ) {
        return Ok(Choice::default());
    }
    with_lock(key_file.dir(), || {
        let Some(bytes) = read_private_file(&path)? else {
            return Ok(Choice::default());
        };
        match serde_json::from_slice::<OnDisk>(&bytes) {
            Ok(found) if found.format == FORMAT => Ok(found.choice),
            _ => {
                let kept = preserve_damaged_file(&path);
                on_damaged(kept.as_deref());
                if kept.is_none() {
                    return Err(format!(
                        "MeedyaDL could not read {} or set it aside, so it has left it alone.",
                        path.display()
                    ));
                }
                if !key_file.holds_anything_while_locked()? {
                    return Ok(Choice::default());
                }
                let recovered = Choice {
                    store: StoreKind::File,
                    keep_file: true,
                };
                write(&path, recovered)?;
                Ok(recovered)
            }
        }
    })
}

/// Remembers `choice` beside `key_file`.
///
/// # Errors
///
/// When the file cannot be written.
pub fn save(key_file: &KeyFile, choice: Choice) -> Result<(), String> {
    let path = key_file.dir().join(CHOICE_FILE);
    with_lock(key_file.dir(), || write(&path, choice))
}

/// Writes the file. Call it inside `with_lock`.
fn write(path: &std::path::Path, choice: Choice) -> Result<(), String> {
    let bytes = serde_json::to_vec(&OnDisk {
        format: FORMAT,
        choice,
    })
    .map_err(|e| format!("Could not prepare the key store choice: {e}"))?;
    atomic_write_private(path, &bytes, "the key store choice")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::sync::Arc;
    use tempfile::TempDir;

    fn key_file() -> (TempDir, KeyFile) {
        let dir = TempDir::new().unwrap();
        let file = KeyFile::new(dir.path().to_path_buf(), Arc::new(|_| {}));
        (dir, file)
    }

    fn text(dir: &TempDir) -> String {
        std::fs::read_to_string(dir.path().join(CHOICE_FILE)).unwrap()
    }

    #[test]
    fn a_missing_file_means_the_keyring() {
        let (dir, file) = key_file();
        let choice = load(&file, &|_| panic!("nothing is damaged")).unwrap();
        assert_eq!(choice, Choice::default());
        assert_eq!(choice.store, StoreKind::Keyring);
        assert!(
            !dir.path().join(CHOICE_FILE).exists(),
            "reading writes nothing"
        );
    }

    #[test]
    fn with_no_choice_file_no_lock_is_needed() {
        let (dir, file) = key_file();
        // A folder where the lock file should be: it can be neither opened
        // nor locked.
        std::fs::create_dir(dir.path().join(super::super::file_store::LOCK_FILE)).unwrap();
        assert_eq!(load(&file, &|_| panic!()).unwrap(), Choice::default());
    }

    #[test]
    fn a_damaged_file_never_brings_removed_keys_back() {
        let (dir, file) = key_file();
        file.remove_and_record("a").unwrap();
        std::fs::write(dir.path().join(CHOICE_FILE), "nonsense").unwrap();
        assert_eq!(load(&file, &|_| {}).unwrap().store, StoreKind::File);
    }

    #[test]
    fn writes_the_documented_layout_and_reads_it_back() {
        let (dir, file) = key_file();
        let plain = Choice {
            store: StoreKind::File,
            keep_file: false,
        };
        save(&file, plain).unwrap();
        assert_eq!(text(&dir), r#"{"format":1,"store":"file"}"#);
        assert_eq!(load(&file, &|_| panic!()).unwrap(), plain);

        let kept = Choice {
            store: StoreKind::File,
            keep_file: true,
        };
        save(&file, kept).unwrap();
        assert_eq!(
            text(&dir),
            r#"{"format":1,"store":"file","keep_file":true}"#
        );
        assert_eq!(load(&file, &|_| panic!()).unwrap(), kept);

        save(&file, Choice::default()).unwrap();
        assert_eq!(text(&dir), r#"{"format":1,"store":"keyring"}"#);
    }

    #[test]
    fn a_damaged_file_with_no_saved_keys_falls_back_to_the_keyring() {
        let (dir, file) = key_file();
        std::fs::write(dir.path().join(CHOICE_FILE), "nonsense").unwrap();
        let reported = Cell::new(false);
        let choice = load(&file, &|_| reported.set(true)).unwrap();
        assert!(reported.get());
        assert_eq!(choice, Choice::default());
        assert!(dir.path().join("key-store.json.damaged").exists());
    }

    #[test]
    fn a_damaged_file_never_hides_keys_in_the_key_file() {
        let (dir, file) = key_file();
        file.set("a", "one").unwrap();
        std::fs::write(
            dir.path().join(CHOICE_FILE),
            r#"{"format":9,"store":"keyring"}"#,
        )
        .unwrap();
        let choice = load(&file, &|_| {}).unwrap();
        assert_eq!(
            choice,
            Choice {
                store: StoreKind::File,
                keep_file: true
            }
        );
        // Remembered, so the next start answers the same.
        assert_eq!(load(&file, &|_| panic!()).unwrap(), choice);
    }
}
