// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Finding where a file of a run is after a stop part-way (#1448).
// ==============================================================
//
// A file is recognised by what it holds (size and fingerprint), never by its
// name alone: another program may have put a different file at the name we
// meant to use. Only the wanted name and its numbered forms are looked at, and
// a cloud-only file is never opened.

use std::path::{Path, PathBuf};

use icu_normalizer::ComposingNormalizerBorrowed;
use meedya_core::metadata::publish as pubs;

use crate::services::download_queue::staging::journal::{fingerprint, FileProgress};

/// Where a file of a run turned out to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Located {
    /// Still in the run folder, and not at any name it could have been given.
    Staged,
    /// Gone from the run folder and found in the library.
    At(PathBuf),
    /// In both places with the same content.
    Both(PathBuf),
    /// In neither. Nothing may be concluded from this.
    Lost,
}

/// Whether an ordinary file (not a shortcut) stands at `path`.
pub(super) fn is_plain_file(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_file())
}

/// Whether two different names both hold the same bytes. False whenever that
/// cannot be shown: a shortcut, a cloud-only file, an unreadable one, or one
/// and the same name reached by two paths.
pub(super) fn identical(a: &Path, b: &Path) -> bool {
    if !is_plain_file(a) || !is_plain_file(b) {
        return false;
    }
    // Unreadable canonical paths count as "may be the same name".
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) if x != y => {}
        _ => return false,
    }
    if pubs::is_cloud_only(a).unwrap_or(true) || pubs::is_cloud_only(b).unwrap_or(true) {
        return false;
    }
    let same_length = matches!(
        (a.metadata(), b.metadata()),
        (Ok(x), Ok(y)) if x.len() == y.len()
    );
    same_length && matches!((fingerprint(a), fingerprint(b)), (Ok(x), Ok(y)) if x == y)
}

/// Whether the file at `path` has the recorded size and fingerprint.
pub(super) fn matches_record(path: &Path, len: u64, sha256: &str) -> bool {
    !sha256.is_empty()
        && is_plain_file(path)
        && !pubs::is_cloud_only(path).unwrap_or(true)
        && path.metadata().is_ok_and(|m| m.len() == len)
        && fingerprint(path).is_ok_and(|f| f == sha256)
}

/// A name in one Unicode form: some drives store an accented letter as two
/// code points whatever they were given.
pub(super) fn composed(name: &str) -> String {
    ComposingNormalizerBorrowed::new_nfc()
        .normalize(name)
        .into_owned()
}

/// Whether `name` is `stem``suffix`, or `stem (n)``suffix`.
fn is_form_of(name: &str, stem: &str, suffix: &str) -> bool {
    let Some(middle) = name.strip_prefix(stem).and_then(|r| r.strip_suffix(suffix)) else {
        return false;
    };
    middle.is_empty()
        || middle
            .strip_prefix(" (")
            .and_then(|m| m.strip_suffix(')'))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Looks for the file recorded as `file`: at `staged`, and in `target_dir`
/// under `stem` + `suffix` or a numbered form of it.
pub(super) fn locate(
    file: &FileProgress,
    staged: &Path,
    target_dir: &Path,
    stem: &str,
    suffix: &str,
) -> Located {
    let here = is_plain_file(staged);
    let mut found: Vec<PathBuf> = std::fs::read_dir(target_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| is_form_of(&composed(n), &composed(stem), &composed(suffix)))
        })
        .map(|e| e.path())
        .filter(|p| {
            // With the staged file there, "found" must mean a second name.
            (!here || identical(staged, p)) && matches_record(p, file.len, &file.sha256)
        })
        .collect();
    // The same file number first: on one drive that is surely the file moved.
    // It is not required, because some drives renumber a file when renaming it.
    found.sort_by_key(|p| (pubs::identity_at(p).ok() != Some(file.identity), p.clone()));
    match (found.into_iter().next(), here) {
        (Some(p), true) => Located::Both(p),
        (Some(p), false) => Located::At(p),
        (None, true) => Located::Staged,
        (None, false) => Located::Lost,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_name_and_its_numbered_forms_count() {
        assert!(is_form_of("01 S.m4a", "01 S", ".m4a"));
        assert!(is_form_of("01 S (12).m4a", "01 S", ".m4a"));
        for other in ["01 S (x).m4a", "01 S ().m4a", "01 S copy.m4a", "01 S.ttml"] {
            assert!(!is_form_of(other, "01 S", ".m4a"), "{other}");
        }
    }
}
