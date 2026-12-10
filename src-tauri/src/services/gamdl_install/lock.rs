// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! The checked file lists compiled into the app (`src-tauri/gamdl-locks/`,
//! made by `scripts/gamdl-lock/make_lock.py`).

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;
use sha2::{Digest, Sha256};

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/gamdl_locks.rs"));
}

pub(crate) use embedded::VENDORED_WHEELS;

/// One version's list, ready to hand to pip.
#[derive(Debug)]
pub(crate) struct Lock {
    pub version: String,
    /// Platform id to the Python minors every line has a file for.
    pub covers: BTreeMap<String, Vec<String>>,
    /// Size of the files for one computer, for the free-space check.
    pub download_bytes: u64,
    /// The requirements file, exactly as committed.
    pub text: &'static str,
    /// Fingerprint of the list itself, recorded with what was installed.
    pub sha256: String,
}

/// Why there is no list to install from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NotListed {
    Version,
    Computer { python: String },
}

impl NotListed {
    /// The plain words the person is asked with.
    pub(crate) fn reason(&self, version: &str) -> String {
        match self {
            Self::Version => format!(
                "MeedyaDL has no checked list of files for GAMDL {version}, so it cannot make \
                 sure the files are exactly the expected ones."
            ),
            Self::Computer { python } => format!(
                "MeedyaDL's checked list of files for GAMDL {version} does not cover this \
                 computer with Python {python}, so it cannot make sure the files are exactly \
                 the expected ones."
            ),
        }
    }
}

#[derive(Deserialize)]
struct Index {
    lock: Vec<IndexEntry>,
}

#[derive(Deserialize)]
struct IndexEntry {
    version: String,
    download_bytes: u64,
    #[serde(default)]
    covers: BTreeMap<String, Vec<String>>,
}

/// A list holds only `name==version [; marker]` lines, each followed by one
/// or more fingerprints. Anything else (an option, an address, a range) makes
/// the whole list unusable: that version is then treated as having none.
pub(crate) fn is_well_formed(text: &str) -> bool {
    let joined = text.replace("\r\n", "\n").replace("\\\n", " ");
    let mut lines = joined.lines().filter(|l| !l.trim().is_empty()).peekable();
    if lines.peek().is_none() {
        return false;
    }
    lines.all(|line| {
        let mut parts = line.split("--hash=sha256:");
        let requirement = parts.next().unwrap_or_default().trim();
        let (pin, _) = requirement.split_once(';').unwrap_or((requirement, ""));
        let Some((name, version)) = pin.trim().split_once("==") else {
            return false;
        };
        let plain = |s: &str| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-+!".contains(c))
        };
        let hashes: Vec<&str> = parts.map(str::trim).collect();
        plain(name)
            && name.starts_with(|c: char| c.is_ascii_alphanumeric())
            && plain(version)
            && !requirement.contains("--")
            && !hashes.is_empty()
            && hashes
                .iter()
                .all(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
    })
}

fn load(index: &str, texts: &[(&str, &'static str)]) -> Vec<Lock> {
    let Ok(index) = toml::from_str::<Index>(index) else {
        log::error!("The list of GAMDL file lists cannot be read");
        return Vec::new();
    };
    index
        .lock
        .into_iter()
        .filter_map(|entry| {
            let text = texts.iter().find(|(v, _)| *v == entry.version)?.1;
            if !is_well_formed(text) {
                log::error!("The file list for GAMDL {} cannot be used", entry.version);
                return None;
            }
            let sha256 = Sha256::digest(text.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            Some(Lock {
                version: entry.version,
                covers: entry.covers,
                download_bytes: entry.download_bytes,
                text,
                sha256,
            })
        })
        .collect()
}

static LOCKS: LazyLock<Vec<Lock>> = LazyLock::new(|| load(embedded::INDEX, embedded::LOCK_TEXTS));

pub(crate) fn all() -> &'static [Lock] {
    &LOCKS
}

fn pick<'a>(
    locks: &'a [Lock],
    version: &str,
    platform: &str,
    python_minor: &str,
) -> Result<&'a Lock, NotListed> {
    let lock = locks
        .iter()
        .find(|l| l.version == version)
        .ok_or(NotListed::Version)?;
    let covered = lock
        .covers
        .get(platform)
        .is_some_and(|minors| minors.iter().any(|m| m == python_minor));
    if covered {
        Ok(lock)
    } else {
        Err(NotListed::Computer {
            python: python_minor.to_string(),
        })
    }
}

/// The list to install `version` from on this computer, if there is one.
pub(crate) fn choose(
    version: &str,
    platform: &str,
    python_minor: &str,
) -> Result<&'static Lock, NotListed> {
    pick(all(), version, platform, python_minor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_compiled_in_list_can_be_used() {
        assert_eq!(all().len(), embedded::LOCK_TEXTS.len());
        assert!(all().len() >= 9);
        for lock in all() {
            assert!(is_well_formed(lock.text), "{}", lock.version);
            assert!(
                lock.text.contains(&format!("gamdl=={}", lock.version)),
                "{}",
                lock.version
            );
        }
        assert!(VENDORED_WHEELS
            .iter()
            .any(|(name, bytes)| name.starts_with("construct-") && !bytes.is_empty()));
    }

    #[test]
    fn a_list_with_anything_else_in_it_is_not_used() {
        let hash = "0".repeat(64);
        let good = format!("a==1.0 ; python_version < '3.11' \\\n    --hash=sha256:{hash}\n");
        assert!(is_well_formed(&good));
        for bad in [
            String::new(),
            "a==1.0\n".to_string(),
            format!("a>=1.0 \\\n    --hash=sha256:{hash}\n"),
            format!("{good}--index-url https://example.com\n"),
            format!("{good}-e . \\\n    --hash=sha256:{hash}\n"),
            format!("a @ https://example.com/a.whl \\\n    --hash=sha256:{hash}\n"),
            format!("a==1.0 \\\n    --hash=sha256:{}\n", "0".repeat(63)),
        ] {
            assert!(!is_well_formed(&bad), "{bad}");
        }
    }

    #[test]
    fn a_version_or_python_without_a_list_is_said_so() {
        assert_eq!(
            choose("9.9.9", "macos", "3.12").unwrap_err(),
            NotListed::Version
        );
        assert_eq!(choose("3.9.1", "macos", "3.12").unwrap().version, "3.9.1");
        assert_eq!(
            choose("3.8.1", "linux-armv7", "3.12").unwrap_err(),
            NotListed::Computer {
                python: "3.12".into()
            }
        );
        assert!(choose("3.8.1", "linux-armv7", "3.11").is_ok());
        assert!(choose("3.8.5", "windows-aarch64", "3.12").is_ok());
        assert!(choose("3.9.1", "windows-aarch64", "3.12").is_err());
        let said = NotListed::Version.reason("9.9.9");
        assert!(said.contains("9.9.9") && !said.contains("hash"), "{said}");
    }
}
