// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Reading the facts the publish planner needs (#1448, unit 3).
// ============================================================
//
// Three readers: the files of a run folder, what each of them is, and what the
// library already holds where they are going. Read only: nothing here creates,
// changes, moves or deletes anything.
//
// The rules that keep a person's music safe:
//   - a folder that cannot be read is an error, never an empty list;
//   - a file that is only in the cloud is never opened (its name still counts
//     as taken);
//   - anything that cannot be told for certain (which song, which format,
//     which of two album folders) is left unsure, so the planner keeps both.
//
// NOT CALLED by the live download path.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use icu_normalizer::ComposingNormalizerBorrowed;
use meedya_core::metadata::publish as pubs;
use mp4ameta::{AdvisoryRating, FreeformIdent, Tag};

use super::plan::{
    is_never_published, side_suffix, Advisory, Kind, LibraryFile, SavedVerdict, StagedFile,
};
use crate::services::library_check::judge::Format;
use crate::services::library_check::read::{
    self, candidate_album_dirs, AlbumSearch, UNLABELLED_LOSSY,
};
use crate::services::metadata_tag_service::song_id_of;
use crate::utils::fs_safe::{is_filesystem_sidecar, is_temporary_subtitle_file};
use crate::utils::image_info::read_image_info_from_file;
use crate::utils::working_folders::is_working_folder;

/// How many folders deep a run folder is read before it is called wrong.
const MAX_DEPTH: usize = 32;

/// Endings of files that follow a song.
const SIDE_EXTENSIONS: [&str; 7] = ["ttml", "lrc", "srt", "vtt", "ass", "lyrics", "txt"];
const PICTURE_EXTENSIONS: [&str; 3] = ["jpg", "jpeg", "png"];
const MEDIA_EXTENSIONS: [&str; 3] = ["m4a", "m4v", "mp4"];
/// The names a cover picture is saved under.
const COVER_STEMS: [&str; 3] = ["cover", "frontcover", "folder"];

/// What the library holds where a run's files are going. The two parts go
/// into [`super::plan::PlanInput`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct LibraryFacts {
    pub files: Vec<LibraryFile>,
    /// Staged folder → the folder in the library it belongs in, both relative.
    pub existing_folders: BTreeMap<PathBuf, PathBuf>,
}

#[cfg(test)]
thread_local!(static UNREADABLE: std::cell::RefCell<Vec<PathBuf>> =
    const { std::cell::RefCell::new(Vec::new()) });

/// What a folder entry is, without following a shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Folder,
    File,
    Shortcut,
}

/// The entries of `dir`, sorted by name, MeedyaDL's working folders left out.
/// Anything that cannot be read is an error, `dir` not being there included.
fn entries(dir: &Path, stop: &AtomicBool) -> io::Result<Vec<(PathBuf, Entry)>> {
    let stopped = || io::Error::new(io::ErrorKind::Interrupted, "the look was stopped");
    if stop.load(Ordering::Relaxed) {
        return Err(stopped());
    }
    #[cfg(test)]
    if UNREADABLE.with(|u| u.borrow().iter().any(|p| p == dir)) {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        if stop.load(Ordering::Relaxed) {
            return Err(stopped());
        }
        let entry = entry?;
        if is_working_folder(&entry.file_name()) {
            continue;
        }
        let kind = entry.file_type()?;
        let kind = if kind.is_symlink() {
            Entry::Shortcut
        } else if kind.is_dir() {
            Entry::Folder
        } else {
            Entry::File
        };
        found.push((entry.path(), kind));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}

fn lower_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn lower_extension(path: &Path) -> String {
    path.extension()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// Whether a file is a marker, a lock, a temporary copy or the system's own,
/// and so is not one of the files of anything.
fn not_a_file_of_ours(path: &Path) -> bool {
    is_never_published(Path::new(path.file_name().unwrap_or_default()))
        || is_filesystem_sidecar(path)
        || is_temporary_subtitle_file(path)
        || matches!(lower_extension(path).as_str(), "tmp" | "part")
}

/// The files of a run folder, relative to it, in name order. Shortcuts are
/// listed (so that nothing is silently left) but never followed. What is left
/// out stays in the run folder, where publishing reports it.
///
/// # Errors
///
/// When any folder or entry cannot be read, the run folder is not there, the
/// folders go absurdly deep, or `stop` was set.
pub fn list_staged(run_dir: &Path, stop: &AtomicBool) -> io::Result<Vec<PathBuf>> {
    fn walk(
        run_dir: &Path,
        dir: &Path,
        depth: usize,
        stop: &AtomicBool,
        out: &mut Vec<PathBuf>,
    ) -> io::Result<()> {
        if depth > MAX_DEPTH {
            return Err(io::Error::other(
                "the working folder has too many folders inside each other",
            ));
        }
        for (path, kind) in entries(dir, stop)? {
            if kind == Entry::Folder {
                walk(run_dir, &path, depth + 1, stop, out)?;
            } else if !not_a_file_of_ours(&path) {
                let rel = path.strip_prefix(run_dir).map_err(io::Error::other)?;
                out.push(rel.to_path_buf());
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(run_dir, run_dir, 0, stop, &mut out)?;
    out.sort();
    Ok(out)
}

/// Whether the file may be opened: an ordinary file that is certainly on this
/// disk. When that cannot be told, it may not.
fn may_open(path: &Path, cloud_only: &dyn Fn(&Path) -> bool) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_file()) && !cloud_only(path)
}

fn cloud_only(path: &Path) -> bool {
    pubs::is_cloud_only(path).unwrap_or(true)
}

/// What a song's or video's tags say: its Apple Music number, Clean/Explicit
/// and format. Two different numbers in one file give none.
fn media_kind(path: &Path, open: bool) -> Kind {
    let unsure = Kind::Media {
        id: None,
        advisory: Advisory::None,
        format: String::new(),
    };
    if !open {
        return unsure;
    }
    let Ok(tag) = Tag::read_from_path(path) else {
        return unsure;
    };
    let ours = tag
        .strings_of(&FreeformIdent::new_static("MeedyaMeta", "AppleMusicSongId"))
        .map(|v| v.trim().to_string())
        .find(|v| !v.is_empty());
    let id = match (ours, song_id_of(&tag)) {
        (Some(a), Some(b)) if a != b => None,
        (a, b) => a.or(b),
    };
    let advisory = match tag.advisory_rating() {
        Some(AdvisoryRating::Explicit) => Advisory::Explicit,
        Some(AdvisoryRating::Clean) => Advisory::Clean,
        Some(AdvisoryRating::Inoffensive) | None => Advisory::None,
    };
    let format = match read::read_found_file(path).format {
        Format::Lossless => "lossless".to_string(),
        Format::Atmos => "atmos".to_string(),
        // Which lossy format an unlabelled file is cannot be told, so it is
        // never "the same format" as another.
        Format::Lossy(name) if name != UNLABELLED_LOSSY => name,
        Format::Lossy(_) | Format::Unknown => String::new(),
    };
    Kind::Media {
        id,
        advisory,
        format,
    }
}

/// What each file of one folder is. `paths` are full paths of files beside
/// each other.
fn kinds(paths: &[PathBuf], cloud_only: &dyn Fn(&Path) -> bool) -> Vec<Kind> {
    let visible = |p: &Path| lower_name(p).trim_start_matches('.').to_string();
    // Artwork videos are not songs or videos of the album.
    let artwork = |p: &Path| {
        matches!(
            visible(p).as_str(),
            "frontcover.mp4" | "frontcoverportrait.mp4" | "portraitcover.mp4"
        )
    };
    let artist = |p: &Path| visible(p) == "artistspotlightcover.mp4";
    let is_media = |p: &Path| {
        MEDIA_EXTENSIONS.contains(&lower_extension(p).as_str()) && !artwork(p) && !artist(p)
    };
    let media: Vec<&PathBuf> = paths.iter().filter(|p| is_media(p)).collect();
    paths
        .iter()
        .map(|path| {
            if artist(path) {
                return Kind::ArtistLevel;
            }
            if artwork(path) {
                return Kind::Other;
            }
            if is_media(path) {
                return media_kind(path, may_open(path, cloud_only));
            }
            let extension = lower_extension(path);
            let picture = PICTURE_EXTENSIONS.contains(&extension.as_str());
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if picture && COVER_STEMS.contains(&stem.as_str()) {
                let info = may_open(path, cloud_only)
                    .then(|| read_image_info_from_file(path))
                    .flatten();
                // A picture of unknown size is never compared by size.
                return info.map_or(Kind::Other, |i| Kind::Cover { pixels: i.pixels() });
            }
            if picture || SIDE_EXTENSIONS.contains(&extension.as_str()) {
                // The longest song name it is named after. A picture follows a
                // song only under the song's exact name.
                let song = media
                    .iter()
                    .filter(|m| {
                        side_suffix(path, m).is_some_and(|rest| {
                            !picture || rest.eq_ignore_ascii_case(&format!(".{extension}"))
                        })
                    })
                    .max_by_key(|m| m.file_stem().map_or(0, |s| s.len()));
                if let Some(song) = song {
                    return Kind::Side {
                        of: (*song).clone(),
                    };
                }
            }
            Kind::Other
        })
        .collect()
}

/// The files of a run and what each is. A file with no verdict in `verdicts`
/// (keyed by path relative to the run folder) was not fully checked.
///
/// # Errors
///
/// As [`list_staged`].
pub fn staged_files(
    run_dir: &Path,
    verdicts: &HashMap<PathBuf, SavedVerdict>,
    stop: &AtomicBool,
) -> io::Result<Vec<StagedFile>> {
    staged_files_with(run_dir, verdicts, stop, &cloud_only)
}

fn staged_files_with(
    run_dir: &Path,
    verdicts: &HashMap<PathBuf, SavedVerdict>,
    stop: &AtomicBool,
    cloud_only: &dyn Fn(&Path) -> bool,
) -> io::Result<Vec<StagedFile>> {
    let mut folders: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    for rel in list_staged(run_dir, stop)? {
        let folder = rel.parent().unwrap_or(Path::new("")).to_path_buf();
        folders.entry(folder).or_default().push(run_dir.join(rel));
    }
    let relative = |p: &Path| p.strip_prefix(run_dir).unwrap_or(p).to_path_buf();
    let mut out = Vec::new();
    for paths in folders.values() {
        for (path, mut kind) in paths.iter().zip(kinds(paths, cloud_only)) {
            if let Kind::Side { of } = &mut kind {
                *of = relative(of);
            }
            let rel = relative(path);
            let verdict = verdicts.get(&rel).copied().unwrap_or_default();
            out.push(StagedFile { rel, kind, verdict });
        }
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(out)
}

/// A name as two spellings of it share it: composed accents, lower case.
fn fold(name: &std::ffi::OsStr) -> String {
    ComposingNormalizerBorrowed::new_nfc()
        .normalize(&name.to_string_lossy())
        .to_lowercase()
}

/// Whether a folder name is a disc folder's (`Disc 2`, `CD1`).
fn is_disc_folder(path: &Path) -> bool {
    let name = lower_name(path);
    ["disc", "disk", "cd"].iter().any(|start| {
        name.strip_prefix(start).is_some_and(|rest| {
            let number = rest.trim_start_matches([' ', '_', '-']);
            !number.is_empty() && number.chars().all(|c| c.is_ascii_digit())
        })
    })
}

/// [`entries`], but a folder that is not there is empty, and a shortcut to a
/// folder is a folder.
fn library_entries(dir: &Path, stop: &AtomicBool) -> Result<Vec<(PathBuf, Entry)>, String> {
    let fail = |e: io::Error| format!("Could not read {}: {e}", dir.display());
    let mut found = match entries(dir, stop) {
        Ok(found) => found,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(fail(e)),
    };
    for (path, kind) in &mut found {
        if *kind == Entry::Shortcut {
            match std::fs::metadata(&*path) {
                Ok(m) if m.is_dir() => *kind = Entry::Folder,
                Ok(_) => {}
                // A shortcut to nothing still takes its name.
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(fail(e)),
            }
        }
    }
    Ok(found)
}

/// Where `rel` is in the library: `rel`, except that a folder already there
/// under another letter case or accent form keeps its own spelling. With two
/// such folders and no exact one, the given name stays.
fn as_spelled(
    library: &Path,
    start: PathBuf,
    rest: &Path,
    stop: &AtomicBool,
) -> Result<PathBuf, String> {
    let mut here = start;
    for part in rest.components() {
        let want = part.as_os_str();
        let folders: Vec<std::ffi::OsString> = library_entries(&library.join(&here), stop)?
            .into_iter()
            .filter(|(_, kind)| *kind == Entry::Folder)
            .filter_map(|(path, _)| path.file_name().map(std::ffi::OsStr::to_os_string))
            .collect();
        let exact = folders.iter().any(|n| n == want);
        let alike: Vec<_> = folders.iter().filter(|n| fold(n) == fold(want)).collect();
        match alike.as_slice() {
            [one] if !exact => here.push(one),
            _ => here.push(want),
        }
    }
    Ok(here)
}

/// The album folders, among `candidate` and the folders in it, that hold a
/// song with one of `ids`. A disc folder counts as its parent.
fn albums_holding(
    candidate: &Path,
    ids: &BTreeSet<&str>,
    stop: &AtomicBool,
    cloud_only: &dyn Fn(&Path) -> bool,
    found: &mut BTreeSet<PathBuf>,
) -> Result<(), String> {
    let mut folders = vec![candidate.to_path_buf()];
    folders.extend(
        library_entries(candidate, stop)?
            .into_iter()
            .filter(|(_, kind)| *kind == Entry::Folder)
            .map(|(path, _)| path),
    );
    for folder in folders {
        for (path, kind) in library_entries(&folder, stop)? {
            if stop.load(Ordering::Relaxed) {
                return Err("The look through your library was stopped.".into());
            }
            if kind != Entry::File
                || not_a_file_of_ours(&path)
                || !MEDIA_EXTENSIONS.contains(&lower_extension(&path).as_str())
                || !may_open(&path, cloud_only)
            {
                continue;
            }
            let Kind::Media { id: Some(id), .. } = media_kind(&path, true) else {
                continue;
            };
            if ids.contains(id.as_str()) {
                let album = match folder.parent() {
                    Some(parent) if is_disc_folder(&folder) => parent,
                    _ => &folder,
                };
                found.insert(album.to_path_buf());
            }
        }
    }
    Ok(())
}

/// The folder in the library for the staged album folder `staged`, relative.
/// An album already there under another name keeps it, when exactly one folder
/// holds any of its songs (D-049). Looked for by name (as the library check
/// does) and among the folders beside the one the templates name.
fn album_home(
    library: &Path,
    staged: &Path,
    ids: &BTreeSet<&str>,
    search: &AlbumSearch,
    stop: &AtomicBool,
    cloud_only: &dyn Fn(&Path) -> bool,
) -> Result<PathBuf, String> {
    let usual = as_spelled(library, PathBuf::new(), staged, stop)?;
    let Some(name) = staged.file_name().and_then(|n| n.to_str()) else {
        return Ok(usual);
    };
    if ids.is_empty() {
        return Ok(usual);
    }
    let (named, complete) = candidate_album_dirs(library, name, search, stop);
    if !complete {
        return Err("Part of your library could not be read.".into());
    }
    let mut candidates: BTreeSet<PathBuf> = named.into_iter().collect();
    candidates.insert(library.join(&usual));
    // Never the whole library: only beside a folder that has a parent in it.
    if let Some(parent) = usual.parent().filter(|p| !p.as_os_str().is_empty()) {
        candidates.extend(
            library_entries(&library.join(parent), stop)?
                .into_iter()
                .filter(|(_, kind)| *kind == Entry::Folder)
                .map(|(path, _)| path),
        );
    }
    let mut holding = BTreeSet::new();
    for candidate in &candidates {
        albums_holding(candidate, ids, stop, cloud_only, &mut holding)?;
    }
    let mut holding = holding.into_iter();
    Ok(match (holding.next(), holding.next()) {
        (Some(one), None) => match one.strip_prefix(library) {
            Ok(rel) if !rel.as_os_str().is_empty() => rel.to_path_buf(),
            _ => usual,
        },
        _ => usual,
    })
}

/// What the library holds in the folders `staged` is going to, and which of
/// those folders are there under another name. `passes` checks a library file;
/// it is asked only about a file that could make a staged one unneeded.
///
/// # Errors
///
/// A plain message when the library is not there, any folder looked at cannot
/// be read, or `stop` was set. The caller must not take that for an empty
/// library it may replace things in: it may only plan to publish beside
/// whatever is there.
pub fn library_files(
    library: &Path,
    staged: &[StagedFile],
    search: &AlbumSearch,
    stop: &AtomicBool,
    passes: &dyn Fn(&Path) -> bool,
) -> Result<LibraryFacts, String> {
    library_files_with(library, staged, search, stop, passes, &cloud_only)
}

fn library_files_with(
    library: &Path,
    staged: &[StagedFile],
    search: &AlbumSearch,
    stop: &AtomicBool,
    passes: &dyn Fn(&Path) -> bool,
    cloud_only: &dyn Fn(&Path) -> bool,
) -> Result<LibraryFacts, String> {
    if !library.is_dir() {
        return Err("Your library folder is not there.".into());
    }
    // It must be listable even when there is nothing to look for in it.
    entries(library, stop).map_err(|e| format!("Could not read your library folder: {e}"))?;
    let folder_of = |p: &Path| p.parent().unwrap_or(Path::new("")).to_path_buf();

    // The album folders and the songs each is getting.
    let mut albums: BTreeMap<PathBuf, BTreeSet<&str>> = BTreeMap::new();
    for file in staged {
        if let Kind::Media { id, .. } = &file.kind {
            let mut folder = folder_of(&file.rel);
            if is_disc_folder(&folder) {
                folder = folder_of(&folder);
            }
            if !folder.as_os_str().is_empty() {
                albums.entry(folder).or_default().extend(id.as_deref());
            }
        }
    }
    let mut homes: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    for (folder, ids) in &albums {
        let home = album_home(library, folder, ids, search, stop, cloud_only)?;
        homes.insert(folder.clone(), home);
    }

    // Every folder a staged file is in, placed under its album's folder.
    let dirs: BTreeSet<PathBuf> = staged.iter().map(|f| folder_of(&f.rel)).collect();
    let mut placed: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    for dir in &dirs {
        let album = dir.ancestors().find(|a| homes.contains_key(*a));
        let (start, rest) = match album {
            Some(a) => (homes[a].clone(), dir.strip_prefix(a).unwrap_or(dir)),
            None => (PathBuf::new(), dir.as_path()),
        };
        placed.insert(dir.clone(), as_spelled(library, start, rest, stop)?);
    }
    let mut existing_folders: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    for (from, to) in homes.iter().chain(&placed) {
        // A folder that stays needs saying only when one above it moves.
        if from != to
            || from
                .ancestors()
                .skip(1)
                .any(|a| existing_folders.contains_key(a))
        {
            existing_folders.insert(from.clone(), to.clone());
        }
    }

    let wanted: BTreeSet<(&Path, &str, u8, &str)> = staged
        .iter()
        .filter_map(|f| match &f.kind {
            Kind::Media {
                id: Some(id),
                advisory,
                format,
            } if !format.is_empty() => Some((
                placed[&folder_of(&f.rel)].as_path(),
                id.as_str(),
                *advisory as u8,
                format.as_str(),
            )),
            _ => None,
        })
        .collect();
    let mut files = Vec::new();
    for dir in placed.values().collect::<BTreeSet<_>>() {
        let paths: Vec<PathBuf> = library_entries(&library.join(dir), stop)?
            .into_iter()
            .filter(|(path, kind)| *kind != Entry::Folder && !not_a_file_of_ours(path))
            .map(|(path, _)| path)
            .collect();
        for (path, mut kind) in paths.iter().zip(kinds(&paths, cloud_only)) {
            let rel = dir.join(path.file_name().unwrap_or_default());
            if let Kind::Side { of } = &mut kind {
                *of = dir.join(of.file_name().unwrap_or_default());
            }
            // A shortcut is not opened either, but it is not in the cloud.
            let in_cloud = path.symlink_metadata().is_ok_and(|m| m.is_file()) && cloud_only(path);
            let passes_check = match &kind {
                Kind::Media {
                    id: Some(id),
                    advisory,
                    format,
                } => wanted.contains(&(dir.as_path(), id, *advisory as u8, format)) && passes(path),
                _ => false,
            };
            files.push(LibraryFile {
                rel,
                kind,
                cloud_only: in_cloud,
                passes_check,
            });
        }
    }
    Ok(LibraryFacts {
        files,
        existing_folders,
    })
}

#[cfg(test)]
mod tests;
