// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Reading the library for the library check (#1448, step S2).
// ===========================================================
//
// Read only: nothing here creates, changes, renames or deletes anything, and
// a file that is only in the cloud is never opened (opening it would make the
// cloud service download it).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use icu_normalizer::ComposingNormalizerBorrowed;
use mp4ameta::{FreeformIdent, Tag};

use super::judge::{Format, FoundFile};
use crate::services::metadata_tag_service;

/// A folder or album name in the form two spellings of the same album share:
/// composed letters, lower case, no advisory or format label, no " - Single" /
/// " - EP", and the characters GAMDL replaces in file names replaced alike.
pub fn comparable_name(name: &str) -> String {
    let composed = ComposingNormalizerBorrowed::new_nfc().normalize(name);
    let mut text = composed.trim().to_lowercase();
    let mut labels: Vec<String> = vec!["[explicit]".to_string(), "[clean]".to_string()];
    labels.extend(
        metadata_tag_service::registry_codec_suffixes()
            .into_iter()
            .map(str::to_lowercase),
    );
    labels.push(" - single".to_string());
    labels.push(" - ep".to_string());
    while let Some(shorter) = labels
        .iter()
        .find_map(|label| text.strip_suffix(label.as_str()))
    {
        let shorter = shorter.trim_end().to_string();
        if shorter.is_empty() {
            break;
        }
        text = shorter;
    }
    let mut cleaned: String = text
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | ';' => '_',
            other => other,
        })
        .collect();
    if cleaned.ends_with('.') {
        cleaned.pop();
        cleaned.push('_');
    }
    cleaned
}

/// How deep below the download folder the album folder is ever looked for.
const MAX_LEVELS: usize = 4;

/// Where album folders may sit below the download folder: for each folder
/// template, what each level must be called. `None` is any name (the part of
/// the template changes from album to album); a name is a part the template
/// spells out, in its comparable form.
#[derive(Debug, Clone)]
pub struct AlbumSearch {
    layouts: Vec<Vec<Option<String>>>,
    /// When set, the walk gives up at this moment, on its own.
    deadline: Option<std::time::Instant>,
}

impl AlbumSearch {
    /// The same search, giving up at `at`.
    pub fn until(mut self, at: std::time::Instant) -> Self {
        self.deadline = Some(at);
        self
    }

    /// True once the time set by [`until`](Self::until) has passed.
    pub fn out_of_time(&self) -> bool {
        self.deadline
            .is_some_and(|at| std::time::Instant::now() >= at)
    }

    /// Any folder, as deep as an album is ever looked for.
    pub fn everywhere() -> Self {
        Self::any(MAX_LEVELS)
    }

    /// Any folder, down to `levels`.
    pub fn any(levels: usize) -> Self {
        Self {
            layouts: vec![vec![None; levels.clamp(1, MAX_LEVELS)]],
            deadline: None,
        }
    }

    /// From the folder templates (`{album_artist}/{album}` is two levels), so
    /// the search goes no deeper than needed and only enters a folder a
    /// template could have made. Two levels of any name when no template says.
    pub fn from_templates(templates: &[Option<&str>]) -> Self {
        let layouts: Vec<Vec<Option<String>>> = templates
            .iter()
            .flatten()
            .map(|template| {
                template
                    .split(['/', '\\'])
                    .filter(|part| !part.is_empty())
                    .take(MAX_LEVELS)
                    .map(|part| {
                        let fixed = !part.contains(['{', '}']);
                        fixed.then(|| comparable_name(part))
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|layout| !layout.is_empty())
            .collect();
        if layouts.is_empty() {
            return Self::any(2);
        }
        Self {
            layouts,
            deadline: None,
        }
    }

    /// Whether the folder `name`, `depth` levels down (0 is directly in the
    /// download folder), may hold an album folder further down.
    fn may_hold_albums(&self, depth: usize, name: &str) -> bool {
        self.layouts.iter().any(|layout| {
            layout.len() > depth + 1
                && layout[depth]
                    .as_deref()
                    .is_none_or(|fixed| fixed == comparable_name(name))
        })
    }
}

/// What a folder listing says about one entry, without looking further than
/// it has to: the entry's own kind, and only for a shortcut the thing it
/// points to.
fn entry_is_dir(entry: &std::fs::DirEntry) -> Option<bool> {
    let kind = entry.file_type().ok()?;
    if kind.is_symlink() {
        return Some(std::fs::metadata(entry.path()).is_ok_and(|m| m.is_dir()));
    }
    Some(kind.is_dir())
}

/// Folders a drive, a system or a NAS keeps for itself.
const SYSTEM_FOLDERS: [&str; 5] = [
    "$RECYCLE.BIN",
    "System Volume Information",
    "lost+found",
    "@eaDir",
    "#recycle",
];

/// Whether a folder is hidden or belongs to the system (a drive's own
/// bookkeeping, a NAS's thumbnails): not being able to list one says nothing
/// about the person's music.
fn hidden_or_system(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    name.starts_with('.') || SYSTEM_FOLDERS.iter().any(|s| name.eq_ignore_ascii_case(s))
}

/// Whether the folder really is a library or program that macOS shows as one
/// item: the ending of its name alone proves nothing, because an artist's
/// name can end that way. Only on macOS; elsewhere no folder is such an item.
fn is_package(path: &Path, name: &str) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".app") {
        path.join("Contents/Info.plist").is_file()
    } else if lower.ends_with(".photoslibrary") {
        path.join("database").is_dir()
    } else if lower.ends_with(".musiclibrary") {
        path.join("Library.musicdb").is_file()
    } else {
        false
    }
}

/// Whether a folder is never gone into while looking for albums: the system's
/// own, a deleted-files folder, and a library another program keeps as one
/// item. Other folders whose name starts with a dot are gone into, because an
/// artist's name can start with dots.
fn never_holds_albums(path: &Path, name: &str) -> bool {
    const HIDDEN: [&str; 7] = [
        ".Trash",
        ".Trashes",
        ".Spotlight-V100",
        ".fseventsd",
        ".TemporaryItems",
        ".DocumentRevisions-V100",
        ".git",
    ];
    SYSTEM_FOLDERS
        .iter()
        .chain(HIDDEN.iter())
        .any(|s| name.eq_ignore_ascii_case(s))
        || is_package(path, name)
}

/// Calls `visit` for each entry of `dir` (never MeedyaDL's working folders)
/// with whether it is a folder. Returns false when something that matters
/// could not be listed, or when `stop` was set; a folder that does not exist
/// is empty. `stop` is looked at before the folder is listed and before each
/// entry.
fn list(dir: &Path, stop: &AtomicBool, visit: &mut dyn FnMut(PathBuf, bool) -> bool) -> bool {
    if stop.load(Ordering::Relaxed) {
        return false;
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => return e.kind() == std::io::ErrorKind::NotFound || hidden_or_system(dir),
    };
    let mut complete = true;
    for entry in entries {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        let Ok(entry) = entry else {
            complete = false;
            continue;
        };
        if crate::utils::working_folders::is_working_folder(&entry.file_name()) {
            continue;
        }
        match entry_is_dir(&entry) {
            Some(is_dir) => complete &= visit(entry.path(), is_dir),
            None => complete = false,
        }
    }
    complete
}

/// The folders below `library`, where `search` says albums sit, that could
/// hold the album called `album_name`, in any letter case, either way of
/// writing accents, and with or without an `[Explicit]` / `[Clean]` label. A
/// folder that matches is not looked inside. MeedyaDL's working folders are
/// skipped. The second value is false when part of the library could not be
/// listed, or the search was stopped.
pub fn candidate_album_dirs(
    library: &Path,
    album_name: &str,
    search: &AlbumSearch,
    stop: &AtomicBool,
) -> (Vec<PathBuf>, bool) {
    let wanted = comparable_name(album_name);
    if wanted.is_empty() {
        return (Vec::new(), false);
    }
    struct Walk<'a> {
        wanted: String,
        search: &'a AlbumSearch,
        stop: &'a AtomicBool,
        found: Vec<PathBuf>,
    }
    fn walk(dir: &Path, depth: usize, w: &mut Walk<'_>) -> bool {
        let stop = w.stop;
        if w.search.out_of_time() {
            return false;
        }
        list(dir, stop, &mut |path, is_dir| {
            if !is_dir {
                return true;
            }
            let name = path.file_name().and_then(|n| n.to_str());
            if name.is_some_and(|n| comparable_name(n) == w.wanted) {
                w.found.push(path);
                return true;
            }
            // A name that is not text cannot be compared with a template, so
            // it is gone into like any other.
            let name = name.unwrap_or("");
            if w.search.may_hold_albums(depth, name) && !never_holds_albums(&path, name) {
                walk(&path, depth + 1, w)
            } else {
                true
            }
        })
    }
    let mut w = Walk {
        wanted,
        search,
        stop,
        found: Vec::new(),
    };
    let complete = walk(library, 0, &mut w);
    w.found.sort();
    (w.found, complete)
}

/// The music files directly in `album_dir` and one folder level below it
/// (disc folders). The second value is false when something could not be
/// read, or the reading was stopped.
pub fn album_files(album_dir: &Path, stop: &AtomicBool) -> (Vec<PathBuf>, bool) {
    fn collect(dir: &Path, deeper: bool, stop: &AtomicBool, files: &mut Vec<PathBuf>) -> bool {
        list(dir, stop, &mut |path, is_dir| {
            if is_dir {
                return !deeper || collect(&path, false, stop, files);
            }
            let music = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| {
                    ["m4a", "m4v", "mp4"]
                        .iter()
                        .any(|x| ext.eq_ignore_ascii_case(x))
                });
            if music && !crate::utils::fs_safe::is_filesystem_sidecar(&path) {
                files.push(path);
            }
            true
        })
    }
    let mut files = Vec::new();
    let complete = collect(album_dir, true, stop, &mut files);
    files.sort();
    (files, complete)
}

/// macOS's mark for a file whose contents are only in the cloud
/// (`SF_DATALESS` in the file's flags).
#[cfg(any(target_os = "macos", test))]
const MAC_DATALESS: u32 = 0x4000_0000;

/// Windows' marks for the same: offline, recall on open, recall on data
/// access.
#[cfg(any(windows, test))]
const WINDOWS_CLOUD_ATTRIBUTES: u32 = 0x0000_1000 | 0x0004_0000 | 0x0040_0000;

/// Whether the file at `path` is only in the cloud. Reads the file's listing
/// information only, never its contents. Always false on Linux, which has no
/// standard mark for this.
pub fn is_cloud_only(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        meta.st_flags() & MAC_DATALESS != 0
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & WINDOWS_CLOUD_ATTRIBUTES != 0
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = meta;
        false
    }
}

/// What can be told about one music file. A cloud-only file is not opened.
pub fn read_found_file(path: &Path) -> FoundFile {
    read_found_file_with(path, is_cloud_only)
}

/// [`read_found_file`] with the cloud test passed in.
pub(crate) fn read_found_file_with(path: &Path, cloud_only: impl Fn(&Path) -> bool) -> FoundFile {
    let mut found = FoundFile {
        path: path.to_path_buf(),
        song_ids: Vec::new(),
        isrcs: Vec::new(),
        disc: None,
        track: None,
        format: Format::Unknown,
        cloud_only: false,
        unreadable: false,
    };
    if cloud_only(path) {
        found.cloud_only = true;
        return found;
    }
    let Ok(tag) = Tag::read_from_path(path) else {
        found.unreadable = true;
        return found;
    };

    let ours = |name: &'static str| FreeformIdent::new_static("MeedyaMeta", name);
    let itunes = |name: &'static str| FreeformIdent::new_static("com.apple.iTunes", name);
    let current: Vec<String> = tag
        .strings_of(&ours("AppleMusicSongId"))
        .map(str::to_string)
        .collect();
    let written_by_meedyadl = !current.is_empty();
    let former_ident = ours("AppleMusicFormerSongIds");
    let former: Vec<String> = tag.strings_of(&former_ident).map(str::to_string).collect();
    let ids = current
        .into_iter()
        .chain(metadata_tag_service::song_id_of(&tag))
        .chain(former);
    for id in ids {
        let id = id.trim().to_string();
        if !id.is_empty() && !found.song_ids.contains(&id) {
            found.song_ids.push(id);
        }
    }
    found.isrcs = tag
        .strings_of(&itunes("ISRC"))
        .flat_map(|value| value.split('/'))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect();

    // Disc and track from the tags, else from the file name.
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let (name_disc, name_track) =
        crate::services::download_queue::lyrics_pass::numbers_from_file_name(stem);
    found.track = tag.track_number().map(u32::from).or(name_track);
    found.disc = tag.disc_number().map(u32::from).or(name_disc);

    let suffix = crate::services::smart_retry_planner::detect_codec_suffix(stem);
    let marked = |name: &'static str, value: &str| {
        tag.strings_of(&itunes(name))
            .any(|v| v.eq_ignore_ascii_case(value))
    };
    found.format = format_from_evidence(&FormatEvidence {
        suffix,
        sound: super::codec::sound_format(path),
        atmos_tag: marked("SpatialType", "Dolby Atmos"),
        lossless_tag: marked("isLossless", "Y"),
        written_by_meedyadl,
    });
    found
}

/// The format name for a file that is some lossy format, which one is not
/// known (AAC with no format label). It counts as "a lossy copy is there" in
/// the comparison, and never counts as the format a download asks for.
pub const UNLABELLED_LOSSY: &str = "unlabelled";

/// What a file says about its format.
struct FormatEvidence {
    /// The format label in its name, or empty.
    suffix: String,
    /// What the sound track itself says it is ([`super::codec`]).
    sound: Option<[u8; 4]>,
    atmos_tag: bool,
    lossless_tag: bool,
    written_by_meedyadl: bool,
}

/// The format of a file. The name's label and the sound track decide; the
/// format tags are only believed when they agree with them, because older
/// builds wrote tags onto whole folders. Any disagreement between the three
/// is [`Format::Unknown`].
fn format_from_evidence(e: &FormatEvidence) -> Format {
    use crate::models::gamdl_options::SongCodec;
    let labelled = if e.suffix.is_empty() {
        None
    } else {
        let codec = crate::models::codec_registry::CODEC_REGISTRY
            .audio
            .iter()
            .filter(|c| c.suffix.as_deref() == Some(e.suffix.as_str()))
            .find_map(|c| crate::models::codec_registry::registry_id_to_song_codec(&c.id));
        match codec {
            Some(codec) => Some(codec),
            None => return Format::Unknown,
        }
    };
    let format = match (&labelled, &e.sound) {
        (Some(codec), sound) => {
            let (format, expected) = match codec {
                SongCodec::Alac => (Format::Lossless, b"alac"),
                SongCodec::Atmos => (Format::Atmos, b"ec-3"),
                SongCodec::Ac3 => (Format::Lossy(codec.to_cli_string().to_string()), b"ac-3"),
                other => (Format::Lossy(other.to_cli_string().to_string()), b"mp4a"),
            };
            if sound.is_some_and(|s| s != *expected) {
                return Format::Unknown;
            }
            format
        }
        (None, Some(sound)) => match sound {
            b"alac" => Format::Lossless,
            b"ec-3" => Format::Atmos,
            b"ac-3" => Format::Lossy(SongCodec::Ac3.to_cli_string().to_string()),
            b"mp4a" => Format::Lossy(UNLABELLED_LOSSY.to_string()),
            _ => return Format::Unknown,
        },
        (None, None) => {
            // Nothing but tags. A format tag alone is not believed; a file
            // MeedyaDL tagged without one is some lossy format.
            if e.atmos_tag || e.lossless_tag || !e.written_by_meedyadl {
                return Format::Unknown;
            }
            Format::Lossy(UNLABELLED_LOSSY.to_string())
        }
    };
    if (e.atmos_tag && format != Format::Atmos) || (e.lossless_tag && format != Format::Lossless) {
        return Format::Unknown;
    }
    format
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::metadata_tag_service::test_support::minimal_m4a;
    use mp4ameta::Data;

    fn tag_with(path: &Path, items: &[(&'static str, &'static str, &str)]) {
        let mut tag = Tag::read_from_path(path).unwrap();
        for (mean, name, value) in items {
            tag.set_data(
                FreeformIdent::new_static(mean, name),
                Data::Utf8((*value).to_string()),
            );
        }
        tag.write_to_path(path).unwrap();
    }

    #[test]
    fn names_compare_across_case_labels_accents_and_gamdls_cleaning() {
        for (a, b) in [
            ("Album [Explicit]", "album"),
            ("ALBUM [Clean]", "Album"),
            ("Album [Dolby Atmos]", "Album"),
            // Composed and decomposed accents.
            ("Caf\u{e9}", "Cafe\u{301}"),
            ("DAMN_", "DAMN."),
            ("What_", "What?"),
            ("Song - Single", "Song"),
        ] {
            assert_eq!(comparable_name(a), comparable_name(b), "{a} / {b}");
        }
        assert_ne!(comparable_name("Album (Deluxe)"), comparable_name("Album"));
    }

    #[test]
    fn album_folders_are_found_but_never_in_a_working_folder() {
        let library = tempfile::tempdir().unwrap();
        for dir in [
            "Artist/Album",
            "Artist/ALBUM [Explicit]",
            "Artist/Album (Deluxe)",
            ".MeedyaDL_temp.nosync/run/Album",
            "a/b/c/d/Album",
        ] {
            std::fs::create_dir_all(library.path().join(dir)).unwrap();
        }
        let (found, complete) = find(library.path(), 3);
        assert!(complete);
        let mut relative: Vec<String> = found
            .iter()
            .map(|p| {
                p.strip_prefix(library.path())
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        relative.sort();
        // A case-insensitive drive keeps only one of the two spellings.
        assert!(
            relative
                .iter()
                .all(|r| r.to_lowercase().starts_with("artist/album")),
            "{relative:?}"
        );
        assert!(!relative.is_empty() && !relative.iter().any(|r| r.contains("Deluxe")));
        // A library that does not exist yet is simply empty.
        let (none, complete) = find(&library.path().join("nope"), 2);
        assert!(none.is_empty() && complete);
    }

    #[test]
    fn a_files_tags_give_its_song_numbers_and_format() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("03 Song [Explicit] [Lossless].m4a");
        minimal_m4a(&path, 3, 2, true);
        tag_with(
            &path,
            &[
                ("MeedyaMeta", "AppleMusicSongId", "10"),
                ("MeedyaMeta", "AppleMusicFormerSongIds", "8"),
                ("com.apple.iTunes", "ISRC", "GBA1 / GBA2"),
            ],
        );
        let f = read_found_file(&path);
        assert_eq!(f.song_ids, ["10", "8"]);
        assert_eq!(f.isrcs, ["GBA1", "GBA2"]);
        assert_eq!((f.disc, f.track), (Some(2), Some(3)));
        assert_eq!(f.format, Format::Lossless);
        assert!(!f.cloud_only && !f.unreadable);
    }

    #[test]
    fn format_comes_from_marks_then_the_name_then_meedyadls_own_tags() {
        let dir = tempfile::tempdir().unwrap();
        let read = |name: &str, items: &[(&'static str, &'static str, &str)]| {
            let path = dir.path().join(name);
            minimal_m4a(&path, 1, 1, false);
            if !items.is_empty() {
                tag_with(&path, items);
            }
            read_found_file(&path).format
        };
        let ours = ("MeedyaMeta", "AppleMusicSongId", "1");
        assert_eq!(read("c [Dolby Atmos].m4a", &[]), Format::Atmos);
        assert_eq!(
            read("d [AAC Legacy].m4a", &[]),
            Format::Lossy("aac-legacy".to_string())
        );
        assert_eq!(
            read("e [Explicit].m4a", &[ours]),
            Format::Lossy(UNLABELLED_LOSSY.to_string())
        );
        assert_eq!(read("f.m4a", &[]), Format::Unknown);
    }

    #[test]
    fn album_folders_are_looked_for_no_deeper_than_the_templates_put_them() {
        let library = tempfile::tempdir().unwrap();
        for dir in [
            "Album",
            "Artist/Album",
            "Genre/Artist/Album",
            "x/Album/Album",
        ] {
            std::fs::create_dir_all(library.path().join(dir)).unwrap();
        }
        let count = |levels| find(library.path(), levels).0.len();
        assert_eq!(count(1), 1);
        // "Artist/Album" and "x/Album"; nothing inside a folder that matched.
        assert_eq!(count(2), 3);
        assert_eq!(count(3), 4);
        let from = |templates: &[Option<&str>]| {
            search_with(library.path(), &AlbumSearch::from_templates(templates)).len()
        };
        assert_eq!(from(&[Some("{album_artist}/{album}"), None]), 3);
        assert_eq!(from(&[None, None]), 3);
        // Only one level: nothing below the download folder is listed.
        assert_eq!(from(&[Some("{album}")]), 1);
    }

    /// A part of the template that is spelled out limits which folders are
    /// gone into; a part that changes from album to album does not.
    #[test]
    fn only_folders_a_template_could_have_made_are_gone_into() {
        let library = tempfile::tempdir().unwrap();
        for dir in [
            "Music/Artist/Album",
            "Other/Artist/Album",
            "Compilations/Album",
        ] {
            std::fs::create_dir_all(library.path().join(dir)).unwrap();
        }
        let from = |templates: &[Option<&str>]| {
            search_with(library.path(), &AlbumSearch::from_templates(templates))
        };
        assert_eq!(
            from(&[Some("music/{album_artist}/{album}")]),
            [library.path().join("Music/Artist/Album")]
        );
        assert_eq!(
            from(&[
                Some("music/{album_artist}/{album}"),
                Some("Compilations/{album}")
            ]),
            [
                library.path().join("Compilations/Album"),
                library.path().join("Music/Artist/Album"),
            ]
        );
        // The usual templates still look everywhere two levels down.
        assert_eq!(
            from(&[
                Some("{album_artist}/{album}"),
                Some("Compilations/{album} ({album_id})")
            ]),
            [library.path().join("Compilations/Album")]
        );
    }

    #[test]
    fn system_folders_are_not_gone_into_but_names_starting_with_dots_are() {
        let library = tempfile::tempdir().unwrap();
        for dir in [
            ".Trash/Album",
            "$RECYCLE.BIN/Album",
            "...And You Will Know Us/Album",
        ] {
            std::fs::create_dir_all(library.path().join(dir)).unwrap();
        }
        assert_eq!(
            find(library.path(), 2).0,
            [library.path().join("...And You Will Know Us/Album")]
        );
    }

    /// An artist whose name ends like a package is gone into; a real library
    /// or program is not, on macOS only.
    #[test]
    fn only_a_real_package_is_left_alone_and_only_on_macos() {
        let library = tempfile::tempdir().unwrap();
        let root = library.path();
        for dir in [
            "X.app/Album",
            "Y.photoslibrary/Album",
            "Z.musiclibrary/Album",
            "Real.app/Contents",
            "Real.app/Album",
            "Real.photoslibrary/database",
            "Real.photoslibrary/Album",
            "Real.musiclibrary/Album",
        ] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join("Real.app/Contents/Info.plist"), b"x").unwrap();
        std::fs::write(root.join("Real.musiclibrary/Library.musicdb"), b"x").unwrap();
        let mut expected = vec![
            root.join("X.app/Album"),
            root.join("Y.photoslibrary/Album"),
            root.join("Z.musiclibrary/Album"),
        ];
        if !cfg!(target_os = "macos") {
            expected.extend(
                [
                    "Real.app/Album",
                    "Real.photoslibrary/Album",
                    "Real.musiclibrary/Album",
                ]
                .map(|d| root.join(d)),
            );
        }
        expected.sort();
        assert_eq!(find(root, 2).0, expected);
    }

    #[test]
    fn a_stopped_search_lists_nothing_and_is_not_complete() {
        let library = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(library.path().join("Artist/Album")).unwrap();
        let stop = AtomicBool::new(true);
        let (found, complete) =
            candidate_album_dirs(library.path(), "Album", &AlbumSearch::any(2), &stop);
        assert!(found.is_empty() && !complete);
        let (files, complete) = album_files(library.path(), &stop);
        assert!(files.is_empty() && !complete);
    }

    /// The flag is looked at before each folder, so setting it part-way ends
    /// the walk at the next one.
    #[test]
    fn a_walk_ends_at_the_next_folder_once_stopped() {
        let library = tempfile::tempdir().unwrap();
        for n in 0..5 {
            std::fs::create_dir_all(library.path().join(format!("{n}/inside"))).unwrap();
        }
        let stop = AtomicBool::new(false);
        let mut listed = 0;
        let complete = list(library.path(), &stop, &mut |path, _| {
            listed += 1;
            stop.store(true, Ordering::Relaxed);
            list(&path, &stop, &mut |_, _| panic!("listed after the stop"))
        });
        assert!(!complete);
        assert_eq!(listed, 1);
    }

    fn search_with(library: &Path, search: &AlbumSearch) -> Vec<PathBuf> {
        candidate_album_dirs(library, "Album", search, &AtomicBool::new(false)).0
    }

    fn find(library: &Path, levels: usize) -> (Vec<PathBuf>, bool) {
        candidate_album_dirs(
            library,
            "Album",
            &AlbumSearch::any(levels),
            &AtomicBool::new(false),
        )
    }

    /// A system or hidden folder that cannot be listed (a drive's own
    /// bookkeeping) does not make the whole check unsure; an ordinary one
    /// does.
    #[cfg(unix)]
    #[test]
    fn unreadable_hidden_and_system_folders_do_not_make_the_check_unsure() {
        use std::os::unix::fs::PermissionsExt;
        let set = |p: &Path, mode| {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        for (name, complete_expected) in [
            (".Spotlight-V100", true),
            ("lost+found", true),
            ("$RECYCLE.BIN", true),
            ("System Volume Information", true),
            ("Some Artist", false),
        ] {
            let library = tempfile::tempdir().unwrap();
            let locked = library.path().join(name);
            std::fs::create_dir(&locked).unwrap();
            set(&locked, 0o000);
            let (_, complete) = find(library.path(), 2);
            set(&locked, 0o755);
            assert_eq!(complete, complete_expected, "{name}");
        }
    }

    /// Older builds wrote format tags onto whole folders, so a tag that
    /// disagrees with the file's label or its real sound format is not
    /// believed: the format is then unknown.
    #[test]
    fn a_stale_format_tag_is_not_believed() {
        use crate::services::metadata_tag_service::test_support::minimal_m4a_with_codec;
        let dir = tempfile::tempdir().unwrap();
        let read =
            |name: &str, codec: Option<&[u8; 4]>, items: &[(&'static str, &'static str, &str)]| {
                let path = dir.path().join(name);
                match codec {
                    Some(codec) => minimal_m4a_with_codec(&path, codec),
                    None => minimal_m4a(&path, 1, 1, false),
                }
                if !items.is_empty() {
                    tag_with(&path, items);
                }
                read_found_file(&path).format
            };
        let lossless = ("com.apple.iTunes", "isLossless", "Y");
        let atmos = ("com.apple.iTunes", "SpatialType", "Dolby Atmos");
        let ours = ("MeedyaMeta", "AppleMusicSongId", "1");
        for codec in [None, Some(b"ac-3")] {
            assert_eq!(
                read("a [Dolby Digital].m4a", codec, &[lossless, ours]),
                Format::Unknown
            );
        }
        for codec in [None, Some(b"mp4a")] {
            assert_eq!(
                read("b [Binaural].m4a", codec, &[lossless, ours]),
                Format::Unknown
            );
        }
        // An ALAC file carrying an Atmos tag.
        assert_eq!(
            read("c [Lossless].m4a", Some(b"alac"), &[atmos]),
            Format::Unknown
        );
        assert_eq!(
            read("d.m4a", Some(b"alac"), &[atmos, ours]),
            Format::Unknown
        );
        assert_eq!(
            read("e.m4a", Some(b"mp4a"), &[lossless, ours]),
            Format::Unknown
        );
        // A label the real sound format contradicts.
        assert_eq!(
            read("f [Lossless].m4a", Some(b"mp4a"), &[]),
            Format::Unknown
        );
        assert_eq!(
            read("g [Dolby Atmos].m4a", Some(b"alac"), &[]),
            Format::Unknown
        );
        // Without a label, a tag alone proves nothing.
        assert_eq!(read("h.m4a", None, &[lossless]), Format::Unknown);
        assert_eq!(read("i.m4a", None, &[atmos]), Format::Unknown);
        // Agreement.
        assert_eq!(
            read("j [Lossless].m4a", Some(b"alac"), &[lossless]),
            Format::Lossless
        );
        assert_eq!(read("k.m4a", Some(b"alac"), &[]), Format::Lossless);
        assert_eq!(read("l.m4a", Some(b"ec-3"), &[atmos]), Format::Atmos);
        assert_eq!(
            read("m [Dolby Digital].m4a", Some(b"ac-3"), &[]),
            Format::Lossy("ac3".to_string())
        );
        assert_eq!(
            read("n.m4a", Some(b"mp4a"), &[]),
            Format::Lossy(UNLABELLED_LOSSY.to_string())
        );
    }

    #[test]
    fn a_cloud_only_file_is_never_opened() {
        let dir = tempfile::tempdir().unwrap();
        // A real file with tags: if it were opened, they would be read.
        let path = dir.path().join("01 Song.m4a");
        minimal_m4a(&path, 1, 1, false);
        tag_with(&path, &[("MeedyaMeta", "AppleMusicSongId", "1")]);
        let f = read_found_file_with(&path, |_| true);
        assert!(f.cloud_only);
        assert!(f.song_ids.is_empty() && f.track.is_none() && !f.unreadable);
        // An ordinary file on this machine is not cloud-only.
        assert!(!is_cloud_only(&path));
        assert_eq!(MAC_DATALESS, 0x4000_0000);
        assert_eq!(WINDOWS_CLOUD_ATTRIBUTES, 0x0044_1000);
    }
}
