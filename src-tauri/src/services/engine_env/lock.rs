// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! The checked file lists for the other Python engines, compiled into the app
//! (`src-tauri/engine-locks/<engine>/`, made by
//! `scripts/gamdl-lock/make_lock.py --package <engine>`). Same format and same
//! rules as GAMDL's (`gamdl_install::lock`), whose checks are reused.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::services::gamdl_install::lock::{is_well_formed, same_version, Lock, NotListed};

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/engine_locks.rs"));
}

#[derive(Deserialize)]
struct Index {
    #[serde(default)]
    lock: Vec<IndexEntry>,
}

#[derive(Deserialize)]
struct IndexEntry {
    version: String,
    download_bytes: u64,
    #[serde(default)]
    covers: BTreeMap<String, Vec<String>>,
}

/// Every usable list, by engine.
fn load(engines: &[embedded::EngineEntry]) -> Vec<(String, Lock)> {
    let mut found = Vec::new();
    for (engine, index, texts) in engines {
        let Ok(index) = toml::from_str::<Index>(index) else {
            log::error!("The list of {engine} file lists cannot be read");
            continue;
        };
        for entry in index.lock {
            let Some((_, text)) = texts.iter().find(|(v, _)| *v == entry.version) else {
                continue;
            };
            if !is_well_formed(text) {
                log::error!(
                    "The file list for {engine} {} cannot be used",
                    entry.version
                );
                continue;
            }
            let sha256 = Sha256::digest(text.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            found.push((
                (*engine).to_string(),
                Lock {
                    version: entry.version,
                    covers: entry.covers,
                    download_bytes: entry.download_bytes,
                    text,
                    sha256,
                },
            ));
        }
    }
    found
}

static LOCKS: LazyLock<Vec<(String, Lock)>> = LazyLock::new(|| load(embedded::ENGINES));

fn pick<'a>(
    locks: &'a [(String, Lock)],
    engine: &str,
    version: &str,
    platform: &str,
    python_minor: &str,
) -> Result<&'a Lock, NotListed> {
    let lock = locks
        .iter()
        .filter(|(e, _)| e == engine)
        .map(|(_, l)| l)
        .find(|l| same_version(&l.version, version))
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

/// The list to install `engine` at `version` from on this computer, if any.
pub(crate) fn choose(
    engine: &str,
    version: &str,
    platform: &str,
    python_minor: &str,
) -> Result<&'static Lock, NotListed> {
    pick(&LOCKS, engine, version, platform, python_minor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash() -> String {
        "0".repeat(64)
    }

    fn sample() -> Vec<(String, Lock)> {
        let text: &'static str =
            Box::leak(format!("votify==1.9.9 \\\n    --hash=sha256:{}\n", hash()).into_boxed_str());
        let index = "[[lock]]\nversion = \"1.9.9\"\ndownload_bytes = 5\n\
                     [lock.covers]\nmacos = [\"3.12\"]\n";
        load(&[entry("votify", index, vec![("1.9.9", text)])])
    }

    fn entry(
        engine: &'static str,
        index: &'static str,
        texts: Vec<(&'static str, &'static str)>,
    ) -> embedded::EngineEntry {
        (engine, index, Box::leak(texts.into_boxed_slice()))
    }

    #[test]
    fn every_compiled_in_list_can_be_used() {
        // With the real, possibly empty, set: whatever is there is usable.
        for (engine, lock) in LOCKS.iter() {
            assert!(is_well_formed(lock.text), "{engine} {}", lock.version);
            assert!(
                lock.text.contains(&format!("{engine}=={}", lock.version)),
                "{engine} {}",
                lock.version
            );
        }
    }

    #[test]
    fn a_covered_version_is_chosen_and_the_rest_are_refused_with_a_reason() {
        let locks = sample();
        assert_eq!(
            pick(&locks, "votify", "1.9.9", "macos", "3.12")
                .unwrap()
                .version,
            "1.9.9"
        );
        assert_eq!(
            pick(&locks, "votify", "1.9.9.0", "macos", "3.12")
                .unwrap()
                .version,
            "1.9.9"
        );
        assert_eq!(
            pick(&locks, "votify", "1.9.8", "macos", "3.12").unwrap_err(),
            NotListed::Version
        );
        assert!(matches!(
            pick(&locks, "votify", "1.9.9", "macos", "3.11"),
            Err(NotListed::Computer { .. })
        ));
        assert!(matches!(
            pick(&locks, "votify", "1.9.9", "linux-armv7", "3.12"),
            Err(NotListed::Computer { .. })
        ));
        // A list for one engine never answers for another.
        assert_eq!(
            pick(&locks, "ofscraper", "1.9.9", "macos", "3.12").unwrap_err(),
            NotListed::Version
        );
    }

    #[test]
    fn a_list_that_is_not_well_formed_is_left_out() {
        let index = "[[lock]]\nversion = \"1.0\"\ndownload_bytes = 1\n";
        let text = "votify>=1.0\n";
        assert!(load(&[entry("votify", index, vec![("1.0", text)])]).is_empty());
        assert!(load(&[entry("votify", "not toml [[", vec![])]).is_empty());
        // An index with no entries at all (the placeholder) is fine.
        assert!(load(&[entry("votify", "lock = []\n", vec![])]).is_empty());
    }
}
