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
// Called through `live` and `recover`; no download takes this route yet (D-155).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use icu_normalizer::ComposingNormalizerBorrowed;
use meedya_core::metadata::publish as pubs;
use mp4ameta::{AdvisoryRating, FreeformIdent};

use super::plan::{
    is_never_published, side_suffix, Advisory, Kind, LibraryFile, SavedVerdict, StagedFile,
};
use crate::services::library_check::codec;
use crate::services::library_check::judge::Format;
use crate::services::library_check::read::{
    self, candidate_album_dirs, comparable_name, AlbumSearch, UNLABELLED_LOSSY,
};
use crate::services::metadata_tag_service::song_id_of;
use crate::utils::fs_safe::{is_filesystem_sidecar, is_temporary_subtitle_file};
use crate::utils::image_info::{picture_state, read_image_info_from_file, PictureState};
use crate::utils::signs_of_life::sign;
use crate::utils::tag_save::read_tag_guarded;
use crate::utils::working_folders::is_working_folder;

/// How many folders deep a run folder is read before it is called wrong.
const MAX_DEPTH: usize = 32;

/// Endings of files that follow a song.
const SIDE_EXTENSIONS: [&str; 7] = ["ttml", "lrc", "srt", "vtt", "ass", "lyrics", "txt"];
const PICTURE_EXTENSIONS: [&str; 3] = ["jpg", "jpeg", "png"];
const MEDIA_EXTENSIONS: [&str; 3] = ["m4a", "m4v", "mp4"];
/// The names a cover picture is saved under.
const COVER_STEMS: [&str; 3] = ["cover", "frontcover", "folder"];
/// Folders that hold more than one album, so are never taken for another one.
const SHARED_FOLDERS: [&str; 4] = ["music videos", "compilations", "playlists", "unknown album"];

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
        sign();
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
pub(super) fn not_a_file_of_ours(path: &Path) -> bool {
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
    sign();
    let unsure = Kind::Media {
        id: None,
        advisory: Advisory::None,
        format: String::new(),
    };
    if !open {
        return unsure;
    }
    let Some(tag) = read_tag_guarded(path) else {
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
    Kind::Media {
        id,
        advisory,
        format: quality_of(path),
    }
}

/// A file's format and quality, so that two equal answers mean neither is
/// better. Empty when any part of that cannot be told.
fn quality_of(path: &Path) -> String {
    let sound = match read::read_found_file(path).format {
        // 16-bit and hi-res are both lossless, and are not the same file.
        Format::Lossless => match codec::lossless_quality(path) {
            Some(q) => format!("lossless-{}bit-{}-{}ch", q.bits, q.rate, q.channels),
            None => return String::new(),
        },
        Format::Atmos => "atmos".to_string(),
        // Which lossy format an unlabelled file is cannot be told, so it is
        // never "the same format" as another.
        Format::Lossy(name) if name != UNLABELLED_LOSSY => name,
        Format::Lossy(_) | Format::Unknown => return String::new(),
    };
    match codec::picture_track(path) {
        Some(None) if lower_extension(path) != "m4v" => sound,
        Some(Some(v)) => format!(
            "{sound}+{}-{}x{}-{}-{}",
            String::from_utf8_lossy(&v.codec),
            v.width,
            v.height,
            v.description,
            v.bytes
        ),
        _ => String::new(),
    }
}

/// Whether a staged song or video and a library one are the same file as the
/// planner means it: same Apple Music number, Clean/Explicit, format and
/// quality, all of them known. For the publisher's last look.
pub fn same_song(staged: &Path, existing: &Path) -> bool {
    let of = |p: &Path| media_kind(p, may_open(p, &cloud_only));
    let (a, b) = (of(staged), of(existing));
    matches!(&a, Kind::Media { id: Some(_), format, .. } if !format.is_empty()) && a == b
}

fn visible_name(path: &Path) -> String {
    lower_name(path).trim_start_matches('.').to_string()
}

/// Artwork videos are not songs or videos of the album.
fn is_artwork_video(path: &Path) -> bool {
    matches!(
        visible_name(path).as_str(),
        "frontcover.mp4" | "frontcoverportrait.mp4" | "portraitcover.mp4"
    )
}

fn is_artist_video(path: &Path) -> bool {
    visible_name(path) == "artistspotlightcover.mp4"
}

/// A song or music video, by its name.
fn is_media(path: &Path) -> bool {
    MEDIA_EXTENSIONS.contains(&lower_extension(path).as_str())
        && !is_artwork_video(path)
        && !is_artist_video(path)
}

fn is_cover_picture(path: &Path) -> bool {
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_lowercase());
    PICTURE_EXTENSIONS.contains(&lower_extension(path).as_str())
        && stem.is_some_and(|s| COVER_STEMS.contains(&s.as_str()))
}

/// A file that cannot be read just now is not known to be anything.
fn picture_of(path: &Path) -> PictureState {
    sign();
    std::fs::read(path).map_or(PictureState::Unknown, |bytes| picture_state(&bytes))
}

/// What each file of one folder is. `paths` are full paths of files beside
/// each other.
fn kinds(paths: &[PathBuf], cloud_only: &dyn Fn(&Path) -> bool) -> Vec<Kind> {
    let media: Vec<&PathBuf> = paths.iter().filter(|p| is_media(p)).collect();
    paths
        .iter()
        .map(|path| {
            if is_artist_video(path) {
                return Kind::ArtistLevel;
            }
            if is_artwork_video(path) {
                return Kind::Other;
            }
            if is_media(path) {
                return media_kind(path, may_open(path, cloud_only));
            }
            let extension = lower_extension(path);
            let picture = PICTURE_EXTENSIONS.contains(&extension.as_str());
            if is_cover_picture(path) {
                let info = may_open(path, cloud_only)
                    .then(|| read_image_info_from_file(path))
                    .flatten();
                // A picture of unknown size is never compared by size.
                return info.map_or(Kind::Other, |i| Kind::Cover { pixels: i.pixels() });
            }
            if picture || SIDE_EXTENSIONS.contains(&extension.as_str()) {
                // The longest song name it is named after. A picture follows a
                // song only under the song's exact name. With a song and a
                // video of one name, lyrics and subtitles go with the song.
                let song = media
                    .iter()
                    .filter(|m| {
                        side_suffix(path, m).is_some_and(|rest| {
                            !picture || rest.eq_ignore_ascii_case(&format!(".{extension}"))
                        })
                    })
                    .max_by_key(|m| {
                        (
                            m.file_stem().map_or(0, |s| s.len()),
                            !picture && lower_extension(m) == "m4a",
                        )
                    });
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
/// (keyed by path relative to the run folder) was not fully checked. Cover
/// pictures are checked here, as the download check looks at music only.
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
            let mut verdict = verdicts.get(&rel).copied().unwrap_or_default();
            if verdict != SavedVerdict::Failed
                && is_cover_picture(path)
                && may_open(path, cloud_only)
            {
                verdict = match picture_of(path) {
                    PictureState::Whole => SavedVerdict::Passed,
                    PictureState::CutShort => SavedVerdict::Failed,
                    PictureState::Unknown => SavedVerdict::NotFullyChecked,
                };
            }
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

/// The songs (`.m4a`) of an album folder: those directly in it and in its disc
/// folders, shortcuts included (not followed), so that the caller can see
/// there is something it cannot vouch for. Working folders, temporaries and
/// the system's own files are left out.
pub(super) fn album_songs(folder: &Path, stop: &AtomicBool) -> Result<Vec<PathBuf>, String> {
    let mut folders = vec![folder.to_path_buf()];
    let mut songs = Vec::new();
    let mut at = 0;
    // One level of disc folders only.
    while let Some(dir) = folders.get(at).cloned() {
        for (path, kind) in library_entries(&dir, stop)? {
            if kind == Entry::Folder {
                if at == 0 && is_disc_folder(&path) {
                    folders.push(path);
                }
            } else if lower_extension(&path) == "m4a" && !not_a_file_of_ours(&path) {
                songs.push(path);
            }
        }
        at += 1;
    }
    Ok(songs)
}

/// The folder of the album a song at `path` is in: above its disc folder, if
/// it is in one.
pub(super) fn album_folder_of(path: &Path) -> Option<&Path> {
    let parent = path.parent()?;
    if is_disc_folder(parent) {
        parent.parent()
    } else {
        Some(parent)
    }
}

/// The album numbers in a file's tags, earlier ones included. `None` when the
/// file cannot be read.
pub(super) fn albums_of(path: &Path) -> Option<BTreeSet<String>> {
    let tag = read_tag_guarded(path)?;
    Some(
        ["AppleMusicAlbumId", "AppleMusicFormerAlbumIds"]
            .into_iter()
            .flat_map(|name| {
                tag.strings_of(&FreeformIdent::new_static("MeedyaMeta", name))
                    .map(|v| v.trim().to_string())
                    .collect::<Vec<_>>()
            })
            .filter(|v| !v.is_empty())
            .collect(),
    )
}

/// Whether `long` is `short` with only bracketed additions after it.
fn adds_brackets(long: &str, short: &str) -> bool {
    let Some(mut rest) = long.strip_prefix(short).map(str::trim_start) else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    while !rest.is_empty() {
        let close = match rest.chars().next() {
            Some('(') => ')',
            Some('[') => ']',
            _ => return false,
        };
        let Some(end) = rest.find(close) else {
            return false;
        };
        rest = rest[end + 1..].trim_start();
    }
    true
}

/// Whether two folder names could be the same album's: the same, or one with a
/// bracketed or labelled addition.
fn names_related(a: &str, b: &str) -> bool {
    let (a, b) = (comparable_name(a), comparable_name(b));
    a == b || adds_brackets(&a, &b) || adds_brackets(&b, &a)
}

/// The songs and videos directly in `folder` and in its disc folders, by the
/// album folder they belong to. A disc folder counts as its parent.
fn media_by_album(
    folder: &Path,
    deeper: fn(&Path) -> bool,
    stop: &AtomicBool,
    found: &mut BTreeMap<PathBuf, BTreeSet<PathBuf>>,
) -> Result<(), String> {
    let mut folders = vec![folder.to_path_buf()];
    folders.extend(
        library_entries(folder, stop)?
            .into_iter()
            .filter(|(path, kind)| *kind == Entry::Folder && deeper(path))
            .map(|(path, _)| path),
    );
    for folder in folders {
        let album = match folder.parent() {
            Some(parent) if is_disc_folder(&folder) => parent.to_path_buf(),
            _ => folder.clone(),
        };
        for (path, kind) in library_entries(&folder, stop)? {
            if kind != Entry::Folder && !not_a_file_of_ours(&path) && is_media(&path) {
                found.entry(album.clone()).or_default().insert(path);
            }
        }
    }
    Ok(())
}

fn is_shared_folder(path: &Path) -> bool {
    SHARED_FOLDERS.contains(&lower_name(path).as_str())
}

/// The folder in the library for the staged album folder `staged`, relative.
/// The folder the templates name is kept whenever it already holds music.
/// Otherwise an album already there under another name keeps that name
/// (D-049), only when all of these hold, and only for exactly one folder: its
/// name is related to the wanted one; `shared`, the album numbers every staged
/// file carries, is not empty; and every file in it carries one of them.
/// Looked for by name (as the library check does) and beside the usual folder.
/// A file in a related folder that cannot be opened, or carries no album
/// number, leaves the usual folder.
fn album_home(
    library: &Path,
    staged: &Path,
    shared: &BTreeSet<String>,
    search: &AlbumSearch,
    stop: &AtomicBool,
    cloud_only: &dyn Fn(&Path) -> bool,
) -> Result<PathBuf, String> {
    let usual = as_spelled(library, PathBuf::new(), staged, stop)?;
    let Some(name) = staged.file_name().and_then(|n| n.to_str()) else {
        return Ok(usual);
    };
    if is_shared_folder(staged) || shared.is_empty() {
        return Ok(usual);
    }
    let mut there = BTreeMap::new();
    media_by_album(&library.join(&usual), is_disc_folder, stop, &mut there)?;
    if !there.is_empty() {
        return Ok(usual);
    }
    let (named, complete) = candidate_album_dirs(library, name, search, stop);
    if !complete {
        return Err("Part of your library could not be read.".into());
    }
    let mut candidates: BTreeSet<PathBuf> = named.into_iter().collect();
    // Never the whole library: only beside a folder that has a parent in it.
    if let Some(parent) = usual.parent().filter(|p| !p.as_os_str().is_empty()) {
        candidates.extend(
            library_entries(&library.join(parent), stop)?
                .into_iter()
                .filter(|(_, kind)| *kind == Entry::Folder)
                .map(|(path, _)| path),
        );
    }
    let mut albums = BTreeMap::new();
    for candidate in &candidates {
        media_by_album(candidate, |_| true, stop, &mut albums)?;
    }
    let mut proved = Vec::new();
    for (album, files) in &albums {
        let related = album
            .file_name()
            .is_some_and(|n| names_related(&n.to_string_lossy(), name));
        if !related || is_shared_folder(album) {
            continue;
        }
        let mut all_of_this_album = true;
        for path in files {
            if stop.load(Ordering::Relaxed) {
                return Err("The look through your library was stopped.".into());
            }
            let numbers = may_open(path, cloud_only)
                .then(|| albums_of(path))
                .flatten()
                .filter(|n| !n.is_empty());
            let Some(numbers) = numbers else {
                return Ok(usual);
            };
            all_of_this_album &= !numbers.is_disjoint(shared);
        }
        if all_of_this_album {
            proved.push(album);
        }
    }
    Ok(match proved.as_slice() {
        [one] => match one.strip_prefix(library) {
            Ok(rel) if !rel.as_os_str().is_empty() => rel.to_path_buf(),
            _ => usual,
        },
        _ => usual,
    })
}

/// What the library holds in the folders `staged` (the files of `run_dir`) is
/// going to, and which of those folders are there under another name. `passes`
/// runs the download check on a library file; it is asked only about a song,
/// video or artist video that could make a staged one unneeded. Covers are
/// checked here.
///
/// # Errors
///
/// A plain message when the library is not there, any folder looked at cannot
/// be read, or `stop` was set. The caller must not take that for an empty
/// library it may replace things in: it may only plan to publish beside
/// whatever is there.
pub fn library_files(
    library: &Path,
    run_dir: &Path,
    staged: &[StagedFile],
    search: &AlbumSearch,
    stop: &AtomicBool,
    passes: &dyn Fn(&Path) -> bool,
) -> Result<LibraryFacts, String> {
    library_files_with(library, run_dir, staged, search, stop, passes, &cloud_only)
}

fn library_files_with(
    library: &Path,
    run_dir: &Path,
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
    let drive = pubs::identity_at(library).ok();
    let folder_of = |p: &Path| p.parent().unwrap_or(Path::new("")).to_path_buf();

    // Each album folder, with the album numbers all its staged files carry.
    let mut albums: BTreeMap<PathBuf, BTreeSet<String>> = BTreeMap::new();
    for file in staged {
        if let Kind::Media { .. } = &file.kind {
            let mut folder = folder_of(&file.rel);
            if is_disc_folder(&folder) {
                folder = folder_of(&folder);
            }
            if !folder.as_os_str().is_empty() {
                let path = run_dir.join(&file.rel);
                let numbers = may_open(&path, cloud_only)
                    .then(|| albums_of(&path))
                    .flatten()
                    .unwrap_or_default();
                albums
                    .entry(folder)
                    .and_modify(|shared| shared.retain(|n| numbers.contains(n)))
                    .or_insert(numbers);
            }
        }
    }
    let mut homes: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    for (folder, shared) in &albums {
        let home = album_home(library, folder, shared, search, stop, cloud_only)?;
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
    let artist_videos: BTreeSet<&Path> = staged
        .iter()
        .filter(|f| f.kind == Kind::ArtistLevel)
        .map(|f| placed[&folder_of(&f.rel)].as_path())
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
                Kind::ArtistLevel => {
                    artist_videos.contains(dir.as_path())
                        && may_open(path, cloud_only)
                        && passes(path)
                }
                Kind::Cover { .. } => {
                    may_open(path, cloud_only) && picture_of(path) == PictureState::Whole
                }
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
    // A folder that was not found counted as empty above, so the library must
    // still be there, and be the same one.
    if entries(library, stop).is_err() || pubs::identity_at(library).ok() != drive {
        return Err("Your library folder went away while it was being read.".into());
    }
    Ok(LibraryFacts {
        files,
        existing_folders,
    })
}

#[cfg(test)]
mod tests;
