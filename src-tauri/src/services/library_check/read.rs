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

use icu_normalizer::ComposingNormalizerBorrowed;
use mp4ameta::{FreeformIdent, Tag};

use super::judge::{Format, FoundFile};
use crate::services::metadata_tag_service;
use crate::utils::fs_walk::walk_dir_depth_reporting;

/// How far below the library folder an album folder is looked for
/// (`Artist/Album` is two levels; one more for people who group artists).
const ALBUM_SEARCH_DEPTH: u32 = 2;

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

/// The folders under `library` that could hold the album called
/// `album_name`, in any letter case, either way of writing accents, and with
/// or without an `[Explicit]` / `[Clean]` label. MeedyaDL's working folders
/// are skipped. The second value is false when part of the library could not
/// be read.
pub fn candidate_album_dirs(library: &Path, album_name: &str) -> (Vec<PathBuf>, bool) {
    let wanted = comparable_name(album_name);
    if wanted.is_empty() {
        return (Vec::new(), false);
    }
    let (mut dirs, complete) = walk_dir_depth_reporting(library, ALBUM_SEARCH_DEPTH, |path| {
        let name = path.file_name()?.to_str()?;
        (comparable_name(name) == wanted && path.is_dir()).then(|| path.to_path_buf())
    });
    dirs.sort();
    (dirs, complete)
}

/// The music files directly in `album_dir` and one folder level below it
/// (disc folders). The second value is false when something could not be
/// read.
pub fn album_files(album_dir: &Path) -> (Vec<PathBuf>, bool) {
    let (mut files, complete) = walk_dir_depth_reporting(album_dir, 1, |path| {
        if !path.is_file() || crate::utils::fs_safe::is_filesystem_sidecar(path) {
            return None;
        }
        let ext = path.extension().and_then(|e| e.to_str())?;
        ["m4a", "m4v", "mp4"]
            .iter()
            .any(|x| ext.eq_ignore_ascii_case(x))
            .then(|| path.to_path_buf())
    });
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
    found.format = if marked("SpatialType", "Dolby Atmos") {
        Format::Atmos
    } else if marked("isLossless", "Y") {
        Format::Lossless
    } else {
        format_from_suffix(&suffix, written_by_meedyadl)
    };
    found
}

/// The format name for a file MeedyaDL tagged that is neither marked lossless
/// or Dolby Atmos nor labelled: some lossy format, which one is not known.
/// It counts as "a lossy copy is there" in the comparison, and never counts
/// as the format a download asks for.
pub const UNLABELLED_LOSSY: &str = "unlabelled";

/// The format a file's name label stands for. With no label, only a file
/// MeedyaDL itself tagged (and so would have marked as lossless or Dolby
/// Atmos if it were) is taken to be some lossy format.
fn format_from_suffix(suffix: &str, written_by_meedyadl: bool) -> Format {
    use crate::models::gamdl_options::SongCodec;
    if suffix.is_empty() {
        return if written_by_meedyadl {
            Format::Lossy(UNLABELLED_LOSSY.to_string())
        } else {
            Format::Unknown
        };
    }
    let codec = crate::models::codec_registry::CODEC_REGISTRY
        .audio
        .iter()
        .filter(|c| c.suffix.as_deref() == Some(suffix))
        .find_map(|c| crate::models::codec_registry::registry_id_to_song_codec(&c.id));
    match codec {
        Some(SongCodec::Alac) => Format::Lossless,
        Some(SongCodec::Atmos) => Format::Atmos,
        Some(other) => Format::Lossy(other.to_cli_string().to_string()),
        None => Format::Unknown,
    }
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
        let (found, complete) = candidate_album_dirs(library.path(), "Album");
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
        let (none, complete) = candidate_album_dirs(&library.path().join("nope"), "Album");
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
        assert_eq!(
            read(
                "a.m4a",
                &[("com.apple.iTunes", "SpatialType", "Dolby Atmos")]
            ),
            Format::Atmos
        );
        assert_eq!(
            read("b.m4a", &[("com.apple.iTunes", "isLossless", "Y")]),
            Format::Lossless
        );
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
