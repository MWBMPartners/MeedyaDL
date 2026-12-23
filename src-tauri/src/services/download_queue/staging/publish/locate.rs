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

use std::io;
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
    /// The library could not be looked at, so it may be there.
    Unknown,
}

/// Whether an ordinary file (not a shortcut) stands at `path`.
pub(super) fn is_plain_file(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_file())
}

/// A file's fingerprint. A test can name files that must fail to be read.
fn read_fingerprint(path: &Path) -> io::Result<String> {
    #[cfg(test)]
    if UNREADABLE.with(|u| u.borrow().iter().any(|p| p == path)) {
        return Err(io::Error::other("unreadable for a test"));
    }
    fingerprint(path)
}

#[cfg(test)]
thread_local!(pub(super) static UNREADABLE: std::cell::RefCell<Vec<PathBuf>> =
    const { std::cell::RefCell::new(Vec::new()) });

/// Whether nothing at all stands at `path`. Not being able to look is not
/// the same thing.
pub(super) fn is_gone(path: &Path) -> bool {
    matches!(path.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

/// Refuses to open a cloud-only file: that would download it.
fn on_this_disk(path: &Path) -> io::Result<()> {
    if pubs::is_cloud_only(path)? {
        return Err(io::Error::other("the file is only in the cloud"));
    }
    Ok(())
}

/// Whether two different names both hold the same bytes; an error when that
/// could not be looked at. A shortcut, or one and the same name reached by two
/// paths, is never "the same bytes".
pub(super) fn same_content(a: &Path, b: &Path) -> io::Result<bool> {
    let (x, y) = (a.symlink_metadata()?, b.symlink_metadata()?);
    if !x.is_file() || !y.is_file() || a.canonicalize()? == b.canonicalize()? {
        return Ok(false);
    }
    if x.len() != y.len() {
        return Ok(false);
    }
    on_this_disk(a)?;
    on_this_disk(b)?;
    Ok(read_fingerprint(a)? == read_fingerprint(b)?)
}

/// [`same_content`], false whenever it cannot be shown.
pub(super) fn identical(a: &Path, b: &Path) -> bool {
    same_content(a, b).unwrap_or(false)
}

/// Whether the file at `path` has the recorded size and fingerprint; an error
/// when that could not be looked at.
pub(super) fn matches_record(path: &Path, len: u64, sha256: &str) -> io::Result<bool> {
    let found = match path.symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if sha256.is_empty() || !found.is_file() || found.len() != len {
        return Ok(false);
    }
    on_this_disk(path)?;
    Ok(read_fingerprint(path)? == sha256)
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
    let here = !is_gone(staged);
    look(file, staged, target_dir, stem, suffix, here).unwrap_or(Located::Unknown)
}

fn look(
    file: &FileProgress,
    staged: &Path,
    target_dir: &Path,
    stem: &str,
    suffix: &str,
    here: bool,
) -> io::Result<Located> {
    let entries = match std::fs::read_dir(target_dir) {
        Ok(entries) => Some(entries),
        // No such folder: nothing can be in it.
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let (stem, suffix) = (composed(stem), composed(suffix));
    let mut found: Vec<PathBuf> = Vec::new();
    for entry in entries.into_iter().flatten() {
        let entry = entry?;
        let named = entry
            .file_name()
            .to_str()
            .is_some_and(|n| is_form_of(&composed(n), &stem, &suffix));
        if !named {
            continue;
        }
        let path = entry.path();
        if matches_record(&path, file.len, &file.sha256)?
            // With the staged file there, "found" must mean a second name.
            && (!here || same_content(staged, &path)?)
        {
            found.push(path);
        }
    }
    // The same file number first: on one drive that is surely the file moved.
    // It is not required, because some drives renumber a file when renaming it.
    found.sort_by_key(|p| (pubs::identity_at(p).ok() != Some(file.identity), p.clone()));
    Ok(match (found.into_iter().next(), here) {
        (Some(p), true) => Located::Both(p),
        (Some(p), false) => Located::At(p),
        (None, true) => Located::Staged,
        (None, false) => Located::Lost,
    })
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
