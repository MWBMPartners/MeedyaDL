// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// The publish planner (#1448, step S4c).
// ======================================
//
// PURE: no disk access. Input is the staged files and the facts read once
// from the library; output is an ordered list of steps. Nothing here moves,
// replaces or deletes anything. Which number a file gets when its name is
// taken is decided by the shared library at the moment of publishing, so the
// final names come from the executor's result, never from this plan.
//
// Rules (plan section 1, D-049, D-074, D-075, D-085 to D-088, D-146):
//   - a song and its side files are one set and keep matching names;
//   - "the same file" = same song or video ID AND same Clean/Explicit AND same
//     format. Anything unsure is "different" and kept beside (keep both);
//   - with Overwrite off a true duplicate is set aside, but only once the
//     library copy is known to pass its check, else it is kept numbered;
//   - a file that failed its check is not published, and neither are its side
//     files;
//   - of two downloaded copies of one song in one folder, one is published and
//     the other kept;
//   - an existing artist-level file or cover stays; a bigger cover replaces
//     and the old one is held (D-074);
//   - a cloud-only library file is never replaced (D-075): keep both;
//   - the album record is merged, never thrown away;
//   - replacing songs (Overwrite on) is planned but not yet carried out, and
//     many replacements ask the person once.
//
// Folder names are compared in lower case. Comparing by Unicode form too
// needs the caller to pass names already put in one form; this file does not
// do that.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// More replacements than this in one run ask the person first.
pub const LARGE_REPLACE_COUNT: usize = 50;

/// Clean or Explicit (or neither), as the file's tags say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Advisory {
    None,
    Clean,
    Explicit,
}

/// What a file's check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SavedVerdict {
    /// Passed at least the default check.
    Passed,
    /// The check did not run, or a lowered check ran. It never replaces.
    #[default]
    NotFullyChecked,
    /// The check ran and failed. It is not published.
    Failed,
}

/// What a file is.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Kind {
    /// A song or music video. `id` is Apple Music's number when the file
    /// carries one; `format` names the format AND quality (lossless depth and
    /// rate, a video's picture), so that equal means "as good as". Empty when
    /// it could not be told.
    Media {
        id: Option<String>,
        advisory: Advisory,
        format: String,
    },
    /// Lyrics, subtitles and the like beside a song, which it follows.
    /// `of` is the song's path (relative to its own root).
    Side { of: PathBuf },
    /// A file belonging to the artist's folder (artist video, picture).
    ArtistLevel,
    /// A cover picture, with its size in pixels.
    Cover { pixels: u64 },
    /// Anything else.
    #[default]
    Other,
}

/// One file downloaded into the staging folder. `rel` is relative to the run
/// folder and mirrors the final layout (`Artist/Album/01 Song.m4a`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedFile {
    pub rel: PathBuf,
    pub kind: Kind,
    /// What the checks made of it.
    pub verdict: SavedVerdict,
}

/// One file already in the library, read once. `rel` is relative to the
/// library root, under the name the library really stores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryFile {
    pub rel: PathBuf,
    pub kind: Kind,
    /// The file is only a placeholder; its content is in the cloud (D-075).
    pub cloud_only: bool,
    /// The file passed its check: the download check for a song, video or
    /// artist video, a whole-file check for a cover. Without it the file makes
    /// nothing unneeded.
    pub passes_check: bool,
}

/// What the planner needs besides the files.
#[derive(Debug, Clone)]
pub struct PlanInput {
    pub run_id: String,
    pub staged: Vec<StagedFile>,
    pub library: Vec<LibraryFile>,
    /// A staged album folder that proves to be an album already in the
    /// library under another name (staged folder → existing library folder,
    /// both relative, D-049). Folders not listed map to themselves.
    pub existing_folders: BTreeMap<PathBuf, PathBuf>,
    pub overwrite: bool,
}

/// One planned step. The numbers are places in [`PlanInput::staged`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    /// Publish a file and its side files under `wanted_media` and names that
    /// follow it, never overwriting (all numbered alike if a name is taken).
    Set {
        media: usize,
        sides: Vec<usize>,
        wanted_media: PathBuf,
    },
    /// The library already has this file at `existing`. It is looked at again
    /// just before the new one is removed; if it does not hold up, the new one
    /// is published under `wanted_media` instead.
    Duplicate {
        file: usize,
        sides: Vec<usize>,
        existing: PathBuf,
        wanted_media: PathBuf,
    },
    /// A bigger cover takes the place of the one at `to`, which is held.
    ReplaceCover { file: usize, to: PathBuf },
    /// Overwrite: the song at `to` would be replaced. Not carried out yet.
    ReplaceMedia {
        file: usize,
        sides: Vec<usize>,
        to: PathBuf,
    },
    /// The album record: published if there is none, else to be merged.
    MergeRecord { file: usize, to: PathBuf },
    /// Kept out of the library.
    KeepAside { files: Vec<usize>, why: String },
}

impl Step {
    /// The staged files the step covers.
    pub fn files(&self) -> Vec<usize> {
        match self {
            Self::Set { media, sides, .. } => [&[*media][..], sides].concat(),
            Self::Duplicate { file, sides, .. } | Self::ReplaceMedia { file, sides, .. } => {
                [&[*file][..], sides].concat()
            }
            Self::ReplaceCover { file, .. } | Self::MergeRecord { file, .. } => vec![*file],
            Self::KeepAside { files, .. } => files.clone(),
        }
    }
}

/// Asked once of the person when a run would replace a lot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LargeReplace {
    pub replacements: usize,
}

/// The whole plan.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PublishPlan {
    pub steps: Vec<Step>,
    /// Set when the person must agree before the steps run.
    pub ask: Option<LargeReplace>,
}

/// Lower-case key a name is compared by.
fn key(p: &Path) -> String {
    // On Windows `/` and `\` name the same place, so a path built by joining
    // (which uses `\`) matches one written with `/`. On Mac and Linux a
    // backslash is an ordinary letter in a name, so two names that differ
    // only there are different files and must stay different.
    let text = p.to_string_lossy();
    if cfg!(windows) {
        text.replace('\\', "/").to_lowercase()
    } else {
        text.to_lowercase()
    }
}

fn parent_of(p: &Path) -> PathBuf {
    p.parent().map(Path::to_path_buf).unwrap_or_default()
}

/// What follows the song's own name in a side file's name (`.ttml`,
/// `.en.lrc`), when the side file stands beside the song and is named after
/// it. The same rule the shared library applies to a set.
pub(crate) fn side_suffix(side: &Path, song: &Path) -> Option<String> {
    if side.parent() != song.parent() {
        return None;
    }
    let stem = song.file_stem()?.to_str()?;
    let rest = side.file_name()?.to_str()?.strip_prefix(stem)?;
    rest.starts_with('.').then(|| rest.to_string())
}

/// Where the staged file's folder goes in the library.
fn destination_dir(staged_rel: &Path, input: &PlanInput) -> PathBuf {
    let dir = parent_of(staged_rel);
    // The longest staged folder named in the map that is a prefix of `dir`.
    let mut best: Option<(&PathBuf, &PathBuf)> = None;
    for (from, to) in &input.existing_folders {
        if dir.starts_with(from)
            && best.is_none_or(|(b, _)| from.components().count() > b.components().count())
        {
            best = Some((from, to));
        }
    }
    match best {
        Some((from, to)) => to.join(dir.strip_prefix(from).unwrap_or(Path::new(""))),
        None => dir,
    }
}

/// Whether a file in the run folder is one of MeedyaDL's or the shared
/// library's own (a marker, a lock, a temporary copy) and so is never moved
/// into the library. A marker moved to the library's top folder would hide
/// the whole library from media servers.
pub fn is_never_published(rel: &Path) -> bool {
    use crate::utils::working_folders::{is_working_folder, marker_files};
    if rel.components().any(|c| is_working_folder(c.as_os_str())) {
        return true;
    }
    let name = rel
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    marker_files().iter().any(|(m, _)| name == *m)
        || name == ".run.lock"
        || matches!(name.as_str(), ".ds_store" | "thumbs.db" | "desktop.ini")
        || (name.starts_with(".meedya-") && name.ends_with(".tmp"))
}

/// The name of the album record (`manifest.meedyadl`).
const ALBUM_RECORD: &str = "manifest.meedyadl";

/// Plans what happens to every staged file. Pure.
pub fn plan_publish(input: &PlanInput) -> PublishPlan {
    let mut plan = PublishPlan::default();
    let by_name: BTreeMap<String, &LibraryFile> =
        input.library.iter().map(|f| (key(&f.rel), f)).collect();
    let destination = |i: usize| {
        let rel = &input.staged[i].rel;
        destination_dir(rel, input).join(rel.file_name().unwrap_or_default())
    };
    let mut order: Vec<usize> = (0..input.staged.len())
        .filter(|&i| !is_never_published(&input.staged[i].rel))
        .collect();
    order.sort_by(|&a, &b| input.staged[a].rel.cmp(&input.staged[b].rel));
    let (songs, rest): (Vec<usize>, Vec<usize>) = order
        .into_iter()
        .partition(|&i| matches!(input.staged[i].kind, Kind::Media { .. }));

    // Side files go with their song; one with no song here stands alone.
    let mut sides: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut others = Vec::new();
    for i in rest {
        let song = match &input.staged[i].kind {
            Kind::Side { of } => songs.iter().copied().find(|&s| {
                &input.staged[s].rel == of && side_suffix(&input.staged[i].rel, of).is_some()
            }),
            _ => None,
        };
        match song {
            Some(s) => sides.entry(s).or_default().push(i),
            None => others.push(i),
        }
    }

    // Two downloads of one song in one folder: the better checked one wins.
    let identity = |i: usize| match &input.staged[i].kind {
        Kind::Media {
            id: Some(id),
            advisory,
            format,
        } if !format.is_empty() => Some((
            key(&parent_of(&destination(i))),
            id.clone(),
            *advisory as u8,
            format.clone(),
        )),
        _ => None,
    };
    let rank = |i: usize| match input.staged[i].verdict {
        SavedVerdict::Passed => 0u8,
        SavedVerdict::NotFullyChecked => 1,
        SavedVerdict::Failed => 2,
    };
    let mut best: BTreeMap<_, usize> = BTreeMap::new();
    for &i in &songs {
        if let Some(who) = identity(i) {
            let held = best.entry(who).or_insert(i);
            if rank(i) < rank(*held) {
                *held = i;
            }
        }
    }

    let mut replaced_in: BTreeMap<PathBuf, usize> = BTreeMap::new();
    for &i in &songs {
        let file = &input.staged[i];
        let sides = sides.remove(&i).unwrap_or_default();
        let aside = |why: &str| Step::KeepAside {
            files: [&[i][..], &sides].concat(),
            why: why.into(),
        };
        if file.verdict == SavedVerdict::Failed {
            plan.steps.push(aside("it failed its check"));
            continue;
        }
        if identity(i).is_some_and(|who| best.get(&who) != Some(&i)) {
            plan.steps
                .push(aside("another copy of the same song was downloaded"));
            continue;
        }
        let wanted = destination(i);
        let dir = parent_of(&wanted);
        let same = match &file.kind {
            Kind::Media {
                id: Some(id),
                advisory,
                format,
            } if !format.is_empty() => input.library.iter().find(|l| {
                key(&parent_of(&l.rel)) == key(&dir)
                    && matches!(&l.kind, Kind::Media { id: Some(lid), advisory: la, format: lf }
                        if lid == id && la == advisory && lf == format)
            }),
            _ => None,
        };
        plan.steps.push(match same {
            Some(lib)
                if !lib.cloud_only && input.overwrite && file.verdict == SavedVerdict::Passed =>
            {
                *replaced_in.entry(parent_of(&lib.rel)).or_default() += 1;
                Step::ReplaceMedia {
                    file: i,
                    sides,
                    to: lib.rel.clone(),
                }
            }
            Some(lib) if !lib.cloud_only && !input.overwrite && lib.passes_check => {
                Step::Duplicate {
                    file: i,
                    sides,
                    existing: lib.rel.clone(),
                    wanted_media: wanted,
                }
            }
            _ => Step::Set {
                media: i,
                sides,
                wanted_media: wanted,
            },
        });
    }

    for i in others {
        let file = &input.staged[i];
        let to = destination(i);
        let existing = by_name.get(&key(&to)).copied();
        let is_record = to
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(ALBUM_RECORD));
        if is_record {
            plan.steps.push(Step::MergeRecord { file: i, to });
            continue;
        }
        if file.verdict == SavedVerdict::Failed {
            plan.steps.push(Step::KeepAside {
                files: vec![i],
                why: "it failed its check".into(),
            });
            continue;
        }
        let same_sort = existing.filter(|l| {
            !l.cloud_only
                && matches!(
                    (&file.kind, &l.kind),
                    (Kind::Cover { .. }, Kind::Cover { .. })
                        | (Kind::ArtistLevel, Kind::ArtistLevel)
                )
        });
        plan.steps.push(match (same_sort, &file.kind) {
            (Some(lib), Kind::Cover { pixels })
                if matches!(lib.kind, Kind::Cover { pixels: old } if *pixels > old) =>
            {
                Step::ReplaceCover {
                    file: i,
                    to: lib.rel.clone(),
                }
            }
            (Some(lib), _) if lib.passes_check => Step::Duplicate {
                file: i,
                sides: Vec::new(),
                existing: lib.rel.clone(),
                wanted_media: to,
            },
            _ => Step::Set {
                media: i,
                sides: Vec::new(),
                wanted_media: to,
            },
        });
    }

    // Many replaced songs, or a quarter of one folder: ask once.
    let replacements: usize = replaced_in.values().sum();
    let quarter = replaced_in.iter().any(|(dir, n)| {
        let in_folder = input
            .library
            .iter()
            .filter(|l| parent_of(&l.rel) == *dir && matches!(l.kind, Kind::Media { .. }))
            .count();
        in_folder > 0 && n * 4 > in_folder
    });
    if replacements > LARGE_REPLACE_COUNT || quarter {
        plan.ask = Some(LargeReplace { replacements });
    }
    plan
}

/// Rewrites a playlist file's text so each staged path becomes its final
/// path (D-146 plan: GAMDL's playlist files name staged paths). Whole lines
/// are replaced only where the line equals a staged path; other lines stay.
pub fn rewrite_playlist(text: &str, renamed: &[(PathBuf, PathBuf)]) -> String {
    let map: BTreeMap<String, String> = renamed
        .iter()
        .map(|(a, b)| {
            (
                a.to_string_lossy().into_owned(),
                b.to_string_lossy().into_owned(),
            )
        })
        .collect();
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let (body, cr) = match line.strip_suffix('\r') {
            Some(b) => (b, "\r"),
            None => (line, ""),
        };
        out.push_str(map.get(body).map_or(body, String::as_str));
        out.push_str(cr);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }
    fn song(id: &str, advisory: Advisory, format: &str) -> Kind {
        Kind::Media {
            id: Some(id.into()),
            advisory,
            format: format.into(),
        }
    }
    fn media(id: &str, fmt: &str) -> Kind {
        song(id, Advisory::None, fmt)
    }
    fn staged(rel: &str, kind: Kind) -> StagedFile {
        StagedFile {
            rel: p(rel),
            kind,
            verdict: SavedVerdict::Passed,
        }
    }
    fn side(rel: &str, of: &str) -> StagedFile {
        staged(rel, Kind::Side { of: p(of) })
    }
    fn lib(rel: &str, kind: Kind) -> LibraryFile {
        LibraryFile {
            rel: p(rel),
            kind,
            cloud_only: false,
            passes_check: true,
        }
    }
    fn input(staged: Vec<StagedFile>, library: Vec<LibraryFile>, overwrite: bool) -> PlanInput {
        PlanInput {
            run_id: "run1".into(),
            staged,
            library,
            existing_folders: BTreeMap::new(),
            overwrite,
        }
    }
    fn set(media: usize, sides: &[usize], wanted: &str) -> Step {
        Step::Set {
            media,
            sides: sides.to_vec(),
            wanted_media: p(wanted),
        }
    }
    fn duplicate(file: usize, sides: &[usize], existing: &str, wanted: &str) -> Step {
        Step::Duplicate {
            file,
            sides: sides.to_vec(),
            existing: p(existing),
            wanted_media: p(wanted),
        }
    }

    #[test]
    fn a_song_and_its_side_files_are_one_set() {
        let plan = plan_publish(&input(
            vec![
                side("A/B/01 S.ttml", "A/B/01 S.m4a"),
                staged("A/B/01 S.m4a", media("1", "lossless")),
                side("A/B/01 S.en.lrc", "A/B/01 S.m4a"),
                staged("A/B/Cover.jpg", Kind::Cover { pixels: 100 }),
                staged("A/artist.mp4", Kind::ArtistLevel),
            ],
            vec![],
            false,
        ));
        assert_eq!(
            plan.steps,
            vec![
                set(1, &[2, 0], "A/B/01 S.m4a"),
                set(3, &[], "A/B/Cover.jpg"),
                set(4, &[], "A/artist.mp4"),
            ]
        );
        assert_eq!(plan.ask, None);
    }

    #[test]
    fn a_side_file_not_named_after_its_song_stands_alone() {
        let plan = plan_publish(&input(
            vec![
                staged("A/B/01 S.m4a", media("1", "lossless")),
                side("A/B/01 S [x].lrc", "A/B/01 S.m4a"),
                side("A/B/gone.lrc", "A/B/gone.m4a"),
            ],
            vec![],
            false,
        ));
        assert_eq!(
            plan.steps,
            vec![
                set(0, &[], "A/B/01 S.m4a"),
                set(1, &[], "A/B/01 S [x].lrc"),
                set(2, &[], "A/B/gone.lrc"),
            ]
        );
    }

    #[test]
    fn a_true_duplicate_with_overwrite_off_is_looked_at_again_not_copied() {
        let plan = plan_publish(&input(
            vec![
                staged("A/B/01 S.m4a", media("1", "lossless")),
                side("A/B/01 S.ttml", "A/B/01 S.m4a"),
            ],
            vec![lib("A/B/01 S [Lossless].m4a", media("1", "lossless"))],
            false,
        ));
        assert_eq!(
            plan.steps,
            vec![duplicate(
                0,
                &[1],
                "A/B/01 S [Lossless].m4a",
                "A/B/01 S.m4a"
            )]
        );
    }

    #[test]
    fn anything_unsure_is_published_beside_not_judged_the_same() {
        let mut bad = lib("A/B/x.m4a", media("1", "lossless"));
        bad.passes_check = false;
        let mut cloud = lib("A/B/x.m4a", media("1", "lossless"));
        cloud.cloud_only = true;
        let no_id = Kind::Media {
            id: None,
            advisory: Advisory::None,
            format: "lossless".into(),
        };
        for (new, old, why) in [
            (media("1", "lossless"), bad, "library copy fails its check"),
            (media("1", "lossless"), cloud, "cloud only"),
            (
                media("1", "lossless"),
                lib("A/B/x.m4a", media("1", "aac")),
                "format",
            ),
            (
                media("1", "lossless"),
                lib("A/B/x.m4a", song("1", Advisory::Explicit, "lossless")),
                "advisory",
            ),
            (no_id.clone(), lib("A/B/x.m4a", no_id), "no id"),
        ] {
            for overwrite in [false, true] {
                // A failing library copy may still be overwritten on request.
                if overwrite && why == "library copy fails its check" {
                    continue;
                }
                let plan = plan_publish(&input(
                    vec![staged("A/B/x.m4a", new.clone())],
                    vec![old.clone()],
                    overwrite,
                ));
                assert_eq!(plan.steps, vec![set(0, &[], "A/B/x.m4a")], "{why}");
            }
        }
    }

    #[test]
    fn overwrite_replaces_only_a_checked_song_and_keeps_the_existing_name() {
        let library = vec![lib("A/B/1-01 S.m4a", media("1", "lossless"))];
        let mut new = staged("A/B/01 S.m4a", media("1", "lossless"));
        let plan = plan_publish(&input(vec![new.clone()], library.clone(), true));
        assert_eq!(
            plan.steps,
            vec![Step::ReplaceMedia {
                file: 0,
                sides: vec![],
                to: p("A/B/1-01 S.m4a")
            }]
        );
        new.verdict = SavedVerdict::NotFullyChecked;
        let plan = plan_publish(&input(vec![new], library, true));
        assert_eq!(plan.steps, vec![set(0, &[], "A/B/01 S.m4a")]);
    }

    #[test]
    fn a_folder_that_differs_only_in_letter_case_is_the_same_folder() {
        let plan = plan_publish(&input(
            vec![staged("Artist/Album/01 S.m4a", media("1", "lossless"))],
            vec![lib("artist/album/01 S.m4a", media("1", "lossless"))],
            false,
        ));
        assert_eq!(
            plan.steps,
            vec![duplicate(
                0,
                &[],
                "artist/album/01 S.m4a",
                "Artist/Album/01 S.m4a"
            )]
        );
    }

    #[test]
    fn a_failed_song_and_its_side_files_stay_out() {
        let mut bad = staged("A/B/01 S.m4a", media("1", "lossless"));
        bad.verdict = SavedVerdict::Failed;
        let plan = plan_publish(&input(
            vec![bad, side("A/B/01 S.ttml", "A/B/01 S.m4a")],
            vec![],
            false,
        ));
        assert!(matches!(&plan.steps[..], [Step::KeepAside { files, .. }] if files == &[0, 1]));
    }

    #[test]
    fn of_two_copies_of_one_song_the_checked_one_is_published() {
        let mut first = staged("A/B/01 S.m4a", media("1", "lossless"));
        first.verdict = SavedVerdict::NotFullyChecked;
        let plan = plan_publish(&input(
            vec![
                first,
                staged("A/B/01 S again.m4a", media("1", "lossless")),
                // Another format of the same song is its own file.
                staged("A/B/01 S [AAC].m4a", media("1", "aac")),
            ],
            vec![],
            false,
        ));
        assert!(plan.steps.contains(&set(1, &[], "A/B/01 S again.m4a")));
        assert!(plan.steps.contains(&set(2, &[], "A/B/01 S [AAC].m4a")));
        assert!(plan
            .steps
            .iter()
            .any(|s| matches!(s, Step::KeepAside { files, .. } if files == &[0])));
    }

    #[test]
    fn an_existing_cover_or_artist_file_stays_and_a_bigger_cover_replaces() {
        let library = vec![
            lib("A/artist.mp4", Kind::ArtistLevel),
            lib("A/B/Cover.jpg", Kind::Cover { pixels: 100 }),
        ];
        let plan = plan_publish(&input(
            vec![
                staged("A/B/Cover.jpg", Kind::Cover { pixels: 100 }),
                staged("A/artist.mp4", Kind::ArtistLevel),
            ],
            library.clone(),
            false,
        ));
        assert_eq!(
            plan.steps,
            vec![
                duplicate(0, &[], "A/B/Cover.jpg", "A/B/Cover.jpg"),
                duplicate(1, &[], "A/artist.mp4", "A/artist.mp4"),
            ]
        );
        let plan = plan_publish(&input(
            vec![staged("A/B/cover.jpg", Kind::Cover { pixels: 900 })],
            library,
            false,
        ));
        assert_eq!(
            plan.steps,
            vec![Step::ReplaceCover {
                file: 0,
                to: p("A/B/Cover.jpg")
            }]
        );
        assert_eq!(plan.ask, None, "a cover never asks");
    }

    #[test]
    fn other_files_are_never_planned_away_and_the_record_is_merged() {
        let plan = plan_publish(&input(
            vec![
                staged("A/B/notes.txt", Kind::Other),
                staged("A/B/manifest.meedyadl", Kind::Other),
            ],
            vec![
                lib("A/B/notes.txt", Kind::Other),
                lib("A/B/manifest.meedyadl", Kind::Other),
            ],
            false,
        ));
        assert_eq!(
            plan.steps,
            vec![
                Step::MergeRecord {
                    file: 1,
                    to: p("A/B/manifest.meedyadl")
                },
                set(0, &[], "A/B/notes.txt"),
            ]
        );
    }

    #[test]
    fn an_existing_album_folder_under_another_name_is_written_into() {
        let mut inp = input(
            vec![staged("A/B/01 S.m4a", media("1", "lossless"))],
            vec![],
            false,
        );
        inp.existing_folders.insert(p("A/B"), p("A/B (Deluxe)"));
        assert_eq!(
            plan_publish(&inp).steps,
            vec![set(0, &[], "A/B (Deluxe)/01 S.m4a")]
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn a_backslash_in_a_name_is_a_letter_on_mac_and_linux() {
        // On Mac and Linux `A\\B` is one folder name, not folder A then B.
        assert_ne!(
            key(Path::new("A\\B/Cover.jpg")),
            key(Path::new("A/B/Cover.jpg"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn slash_and_backslash_are_the_same_place_on_windows() {
        assert_eq!(
            key(Path::new("A\\B\\Cover.jpg")),
            key(Path::new("A/B/Cover.jpg"))
        );
    }

    #[test]
    fn many_replacements_ask_the_person_once() {
        let n = LARGE_REPLACE_COUNT + 1;
        let mut s = Vec::new();
        let mut l = Vec::new();
        for i in 0..n {
            s.push(staged(
                &format!("A/B{i}/s.m4a"),
                media(&i.to_string(), "lossless"),
            ));
            // Plenty of other songs in each folder so the quarter rule is
            // not what fires.
            for j in 0..10 {
                l.push(lib(
                    &format!("A/B{i}/x{j}.m4a"),
                    media(&format!("x{i}-{j}"), "lossless"),
                ));
            }
            l.push(lib(
                &format!("A/B{i}/s.m4a"),
                media(&i.to_string(), "lossless"),
            ));
        }
        let plan = plan_publish(&input(s, l, true));
        assert_eq!(plan.ask, Some(LargeReplace { replacements: n }));
    }

    #[test]
    fn replacing_a_quarter_of_one_folder_asks_but_a_few_do_not() {
        let mk = |replace: usize| {
            let mut s = Vec::new();
            let mut l = Vec::new();
            for i in 0..12 {
                l.push(lib(
                    &format!("A/B/{i}.m4a"),
                    media(&i.to_string(), "lossless"),
                ));
                if i < replace {
                    s.push(staged(
                        &format!("A/B/{i}.m4a"),
                        media(&i.to_string(), "lossless"),
                    ));
                }
            }
            plan_publish(&input(s, l, true))
        };
        assert_eq!(mk(3).ask, None, "3 of 12 is exactly a quarter");
        assert!(mk(4).ask.is_some(), "4 of 12 is more than a quarter");
    }

    #[test]
    fn a_playlist_gets_final_paths_and_keeps_everything_else() {
        let map = vec![(p("A/B/01 S.m4a"), p("A/B/01 S [Lossless].m4a"))];
        let text = "#EXTM3U\r\nA/B/01 S.m4a\r\nunrelated line\nA/B/02 T.m4a";
        assert_eq!(
            rewrite_playlist(text, &map),
            "#EXTM3U\r\nA/B/01 S [Lossless].m4a\r\nunrelated line\nA/B/02 T.m4a"
        );
    }

    #[test]
    fn markers_locks_and_temporaries_are_never_planned() {
        let names = [
            ".run.lock",
            ".plexignore",
            ".ignore",
            ".nomedia",
            "A/.meedya-new-0123456789abcdef-abcdef.tmp",
            "A/.MeedyaDL_held.nosync/old.m4a",
        ];
        let plan = plan_publish(&input(
            names.iter().map(|n| staged(n, Kind::Other)).collect(),
            vec![],
            false,
        ));
        assert_eq!(plan, PublishPlan::default());
    }

    #[test]
    fn every_staged_file_is_in_exactly_one_step() {
        let mut bad = staged("A/B/03 U.m4a", media("3", "lossless"));
        bad.verdict = SavedVerdict::Failed;
        let files = vec![
            staged("A/B/01 S.m4a", media("1", "lossless")),
            side("A/B/01 S.ttml", "A/B/01 S.m4a"),
            staged("A/B/02 T.m4a", media("2", "lossless")),
            side("A/B/02 T.lrc", "A/B/02 T.m4a"),
            bad,
            staged("A/B/Cover.jpg", Kind::Cover { pixels: 5 }),
            staged("A/B/manifest.meedyadl", Kind::Other),
        ];
        let n = files.len();
        let plan = plan_publish(&input(
            files,
            vec![lib("A/B/02 T.m4a", media("2", "lossless"))],
            false,
        ));
        let mut seen: Vec<usize> = plan.steps.iter().flat_map(Step::files).collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..n).collect::<Vec<_>>());
    }
}
