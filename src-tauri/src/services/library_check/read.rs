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

/// How many folder levels below the download folder the album folder sits,
/// from the folder templates (`{album_artist}/{album}` is two), so the
/// search goes no deeper than needed. Two when no template says.
pub fn album_levels(templates: &[Option<&str>]) -> u32 {
    templates
        .iter()
        .flatten()
        .map(|t| t.split('/').filter(|part| !part.is_empty()).count())
        .max()
        .filter(|levels| *levels > 0)
        .map_or(2, |levels| u32::try_from(levels).unwrap_or(4).min(4))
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

/// Whether a folder is hidden or belongs to the system (a drive's own
/// bookkeeping, a NAS's thumbnails): not being able to list one says nothing
/// about the person's music.
fn hidden_or_system(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    name.starts_with('.')
        || [
            "$RECYCLE.BIN",
            "System Volume Information",
            "lost+found",
            "@eaDir",
            "#recycle",
        ]
        .iter()
        .any(|s| name.eq_ignore_ascii_case(s))
}

/// Calls `visit` for each entry of `dir` (never MeedyaDL's working folders)
/// with whether it is a folder. Returns false when something that matters
/// could not be listed; a folder that does not exist is empty.
fn list(dir: &Path, visit: &mut dyn FnMut(PathBuf, bool) -> bool) -> bool {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => return e.kind() == std::io::ErrorKind::NotFound || hidden_or_system(dir),
    };
    let mut complete = true;
    for entry in entries {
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

/// The folders at most `levels` below `library` that could hold the album
/// called `album_name`, in any letter case, either way of writing accents,
/// and with or without an `[Explicit]` / `[Clean]` label. A folder that
/// matches is not looked inside. MeedyaDL's working folders are skipped. The
/// second value is false when part of the library could not be listed.
pub fn candidate_album_dirs(library: &Path, album_name: &str, levels: u32) -> (Vec<PathBuf>, bool) {
    let wanted = comparable_name(album_name);
    if wanted.is_empty() {
        return (Vec::new(), false);
    }
    fn search(dir: &Path, left: u32, wanted: &str, found: &mut Vec<PathBuf>) -> bool {
        list(dir, &mut |path, is_dir| {
            if !is_dir {
                return true;
            }
            let matches = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| comparable_name(n) == wanted);
            if matches {
                found.push(path);
                true
            } else if left > 1 {
                search(&path, left - 1, wanted, found)
            } else {
                true
            }
        })
    }
    let mut dirs = Vec::new();
    let complete = search(library, levels.max(1), &wanted, &mut dirs);
    dirs.sort();
    (dirs, complete)
}

/// The music files directly in `album_dir` and one folder level below it
/// (disc folders). The second value is false when something could not be
/// read.
pub fn album_files(album_dir: &Path) -> (Vec<PathBuf>, bool) {
    fn collect(dir: &Path, deeper: bool, files: &mut Vec<PathBuf>) -> bool {
        list(dir, &mut |path, is_dir| {
            if is_dir {
                return !deeper || collect(&path, false, files);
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
    let complete = collect(album_dir, true, &mut files);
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
        let (found, complete) = candidate_album_dirs(library.path(), "Album", 3);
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
        let (none, complete) = candidate_album_dirs(&library.path().join("nope"), "Album", 2);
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
        let count = |levels| {
            candidate_album_dirs(library.path(), "Album", levels)
                .0
                .len()
        };
        assert_eq!(count(1), 1);
        // "Artist/Album" and "x/Album"; nothing inside a folder that matched.
        assert_eq!(count(2), 3);
        assert_eq!(count(3), 4);
        assert_eq!(album_levels(&[Some("{album_artist}/{album}"), None]), 2);
        assert_eq!(album_levels(&[Some("{album}"), Some("a/b/{album}")]), 3);
        assert_eq!(album_levels(&[None, None]), 2);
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
            let (_, complete) = candidate_album_dirs(library.path(), "Album", 2);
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
