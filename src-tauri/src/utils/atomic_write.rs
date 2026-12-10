// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Atomic JSON file write helper.
// =================================
//
// Codebase audit (#716 finding #8) identified 5+ services that
// independently implement the same "serialize → write to .tmp →
// rename" pattern: settings.json, queue.json, history.json, crash
// reports, manifest.meedyadl, engine config. Each open-codes:
//
//   1. `serde_json::to_string_pretty(&data).map_err(...)`
//   2. `path.with_extension("json.tmp")`
//   3. `std::fs::write(&tmp, &json).map_err(...)`
//   4. `std::fs::rename(&tmp, &path).map_err(...)`
//
// Centralising in a single helper means future durability changes
// (e.g. fsync after write, retry on transient `EBUSY`, lock-file
// support) live in one place and apply uniformly.
//
// Migration is opt-in per callsite (#716 follow-ups). Existing
// patterns keep working until they're individually refactored.

use serde::Serialize;
use std::path::Path;

/// Atomically writes a JSON-serialised value to `path`.
///
/// **Atomicity guarantee.** Writes to `{path}.tmp` first, then renames
/// to `path`. Rename is atomic on all major filesystems (APFS, ext4,
/// NTFS) so a process crash or power loss leaves either the old file
/// intact OR the new file fully written — never a half-written
/// corruption (#230).
///
/// **Pretty output.** Uses `serde_json::to_string_pretty` so the file
/// is human-readable for support / manual diff. Matches every
/// existing call site's behaviour.
///
/// **Error messages.** Returns a `String` error with the same shape
/// existing call sites produce (`"Failed to serialize {context}: {e}"`,
/// `"Failed to write {context}: {e}"`, `"Failed to rename {context}: {e}"`)
/// so call-site error-handling can switch to this helper without
/// regression in user-facing messages.
///
/// `context` is a short label used in the error messages (e.g.
/// `"settings"`, `"queue"`, `"manifest"`) — appears literally in the
/// returned errors.
pub fn atomic_write_json<T: Serialize + ?Sized>(
    path: &Path,
    data: &T,
    context: &str,
) -> Result<(), String> {
    let json = serde_json::to_string_pretty(data)
        .map_err(|e| format!("Failed to serialize {context}: {e}"))?;
    let tmp = path.with_extension(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| format!("{e}.tmp"))
            .unwrap_or_else(|| "tmp".to_string()),
    );
    std::fs::write(&tmp, &json).map_err(|e| format!("Failed to write {context}: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("Failed to rename {context}: {e}"))?;
    Ok(())
}

/// Writes `bytes` to `path` so that only the person's own account can read
/// them, and so that a crash leaves either the old file or the new one.
///
/// For files holding something private (saved keys, sign-in cookies):
///
/// - the bytes go into a new temporary file in the same folder, with a random
///   name. On macOS and Linux it is created with permissions `0600` (owner
///   only), and creating it fails if anything, including a link, already has
///   that name;
/// - the temporary file is flushed to disk, then renamed over `path`, and on
///   macOS and Linux the folder is flushed too;
/// - the temporary file is removed if any step before the rename fails.
///
/// Because the file is renamed into place, a link at `path` is replaced by an
/// ordinary file; nothing is written through it. On Windows the file takes the
/// folder's permissions.
///
/// `context` is a short label used in the error messages.
///
/// # Errors
///
/// Returns a sentence naming the step that failed. It never includes `bytes`.
pub fn atomic_write_private(path: &Path, bytes: &[u8], context: &str) -> Result<(), String> {
    let tmp = temporary_beside(path)
        .ok_or_else(|| format!("Failed to write {context}: the path has no file name"))?;
    write_private_through(&tmp, path, bytes, context)
}

/// [`atomic_write_private`], handing back the system's own error, for a caller
/// that must tell one kind of failure (a full disk) from another.
///
/// # Errors
///
/// The error of the step that failed; the step is only logged.
pub fn atomic_write_private_io(path: &Path, bytes: &[u8], context: &str) -> std::io::Result<()> {
    let tmp = temporary_beside(path).ok_or(std::io::ErrorKind::InvalidInput)?;
    write_private_steps(&tmp, path, bytes, context).map_err(|(step, e)| {
        log::warn!("Failed to {step} {context}: {e}");
        e
    })
}

fn temporary_beside(path: &Path) -> Option<std::path::PathBuf> {
    let name = path.file_name()?.to_str()?;
    let random = uuid::Uuid::new_v4().simple().to_string();
    Some(path.with_file_name(format!("{name}.{}.tmp", &random[..8])))
}

/// The work behind [`atomic_write_private`], with the temporary name passed in
/// so a test can put something in its way.
fn write_private_through(
    tmp: &Path,
    path: &Path,
    bytes: &[u8],
    context: &str,
) -> Result<(), String> {
    write_private_steps(tmp, path, bytes, context)
        .map_err(|(step, e)| format!("Failed to {step} {context}: {e}"))
}

/// The steps themselves; a failure names the step that failed.
fn write_private_steps(
    tmp: &Path,
    path: &Path,
    bytes: &[u8],
    context: &str,
) -> Result<(), (&'static str, std::io::Error)> {
    use std::io::Write;

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    // A failure here leaves nothing of ours behind: if the name was already
    // taken, what is there belongs to someone else and is not removed.
    let mut file = options.open(tmp).map_err(|e| ("create", e))?;

    let written = (|| {
        // The mode given at creation can only lose bits to the process's
        // umask; setting it again makes it exactly owner read and write.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(bytes)?;
        file.sync_all()
    })();
    drop(file);

    let renamed = written
        .map_err(|e| ("write", e))
        .and_then(|()| std::fs::rename(tmp, path).map_err(|e| ("rename", e)));
    if let Err(e) = renamed {
        let _ = std::fs::remove_file(tmp);
        return Err(e);
    }

    // Flush the folder so the rename itself survives a power cut. The new file
    // is already in place, so a failure here is only logged.
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        if let Err(e) = std::fs::File::open(parent).and_then(|folder| folder.sync_all()) {
            log::warn!("Could not flush the folder holding {context}: {e}");
        }
    }
    // Only the folder flush above uses the name, and Windows has no such step.
    #[cfg(not(unix))]
    let _ = context;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use tempfile::TempDir;

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Sample {
        name: String,
        count: u32,
    }

    #[test]
    fn writes_pretty_json_then_round_trips() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("data.json");
        let sample = Sample {
            name: "MeedyaDL".to_string(),
            count: 42,
        };

        atomic_write_json(&path, &sample, "sample").unwrap();

        // File exists and parses back to the same value.
        let raw = std::fs::read_to_string(&path).unwrap();
        let parsed: Sample = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed, sample);

        // Pretty output check — should contain a newline (compact JSON
        // would be a single line).
        assert!(raw.contains('\n'), "atomic_write_json should pretty-print");
    }

    #[test]
    fn overwrites_existing_file_atomically() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("data.json");

        atomic_write_json(
            &path,
            &Sample {
                name: "first".to_string(),
                count: 1,
            },
            "sample",
        )
        .unwrap();

        // Second write — should atomically replace the first content.
        atomic_write_json(
            &path,
            &Sample {
                name: "second".to_string(),
                count: 2,
            },
            "sample",
        )
        .unwrap();

        let parsed: Sample =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(parsed.name, "second");
        assert_eq!(parsed.count, 2);

        // No leftover .tmp file.
        let tmp_path = path.with_extension("json.tmp");
        assert!(!tmp_path.exists(), "temp file should have been renamed");
    }

    #[test]
    fn no_extension_path_still_works() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("dotless");
        atomic_write_json(
            &path,
            &Sample {
                name: "no-ext".to_string(),
                count: 0,
            },
            "sample",
        )
        .unwrap();
        assert!(path.exists());
    }

    #[test]
    fn returns_error_when_target_dir_missing() {
        let path = std::path::PathBuf::from("/definitely/does/not/exist/data.json");
        let result = atomic_write_json(
            &path,
            &Sample {
                name: "x".to_string(),
                count: 0,
            },
            "sample",
        );
        assert!(result.is_err());
        assert!(
            result.as_ref().unwrap_err().contains("sample"),
            "error should mention context label"
        );
    }

    /// Names of the files left in `dir`.
    #[cfg(unix)]
    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[cfg(unix)]
    fn mode_of(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[cfg(unix)]
    #[test]
    fn private_write_is_owner_only_and_leaves_no_temporary_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("secret.json");
        atomic_write_private(&path, b"value", "secret").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"value");
        assert_eq!(mode_of(&path), 0o600);
        assert_eq!(names_in(dir.path()), ["secret.json"]);
    }

    #[cfg(unix)]
    #[test]
    fn private_write_narrows_a_file_others_could_read() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("secret.json");
        std::fs::write(&path, b"old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        atomic_write_private(&path, b"new", "secret").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(mode_of(&path), 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn private_write_refuses_a_link_at_the_temporary_name() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("secret.json");
        let tmp = dir.path().join("secret.json.tmp");
        let elsewhere = dir.path().join("elsewhere");
        std::os::unix::fs::symlink(&elsewhere, &tmp).unwrap();
        assert!(write_private_through(&tmp, &path, b"value", "secret").is_err());
        assert!(
            !elsewhere.exists(),
            "nothing may be written through the link"
        );
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn private_write_removes_the_temporary_file_when_it_fails() {
        let dir = TempDir::new().unwrap();
        // A folder with something in it cannot be replaced by a file.
        let path = dir.path().join("taken");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("inside"), b"x").unwrap();
        assert!(atomic_write_private(&path, b"value", "secret").is_err());
        assert_eq!(names_in(dir.path()), ["taken"]);
    }
}
