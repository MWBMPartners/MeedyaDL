// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// The publish planner (#1448, step S4c).
// ======================================
//
// PURE: no disk access. Input is the staged files and the facts read once
// from the library; output is an ordered list of steps plus the rename map.
// Nothing here moves, replaces or deletes anything.
//
// Rules (plan section 1, D-049, D-074, D-075, D-085 to D-088, D-146):
//   - "the same file" = same song or video ID AND same Clean/Explicit AND same
//     format. Anything unsure is "different" and kept beside (keep both);
//   - a replacing file TAKES THE EXISTING NAME, its side files following
//     (closes #1437 for the staged route);
//   - with Overwrite off a true duplicate is discarded, but only once the
//     library copy is known to pass its check, else it is kept numbered;
//   - anything else at a taken name is kept beside it under the next number
//     free for the WHOLE set (song and its side files);
//   - an existing artist-level file or cover stays; a bigger cover replaces
//     and the old one is held (D-074);
//   - a cloud-only library file is never replaced (D-075): keep both;
//   - many replacements ask the person once.
//
// Folder names are compared in lower case. Comparing by Unicode form too
// needs the caller to pass names already put in one form; this file does not
// do that.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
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
    /// carries one; `format` is the library format name (`lossless`, `atmos`,
    /// `aac`, …), empty when it could not be told.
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
}

/// One file already in the library, read once. `rel` is relative to the
/// library root, under the name the library really stores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryFile {
    pub rel: PathBuf,
    pub kind: Kind,
    /// The file is only a placeholder; its content is in the cloud (D-075).
    pub cloud_only: bool,
    /// The file passed the default check (only meaningful for media).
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

/// Why a staged file is not moved in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiscardWhy {
    /// The library already holds this exact file and it checks out.
    TrueDuplicate,
    /// The library already holds this artist-level file or cover.
    AlreadyThere,
}

/// Why a file was kept beside another under a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BesideWhy {
    /// A different file has the name.
    NameTaken,
    /// The same file is there but could not be replaced or confirmed.
    SameFileNotConfirmed,
}

/// One planned step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    /// Move in under a name nothing has.
    Publish { from: PathBuf, to: PathBuf },
    /// Move in under a numbered name because the plain one is taken.
    PublishBeside {
        from: PathBuf,
        to: PathBuf,
        why: BesideWhy,
    },
    /// Replace the library file at `to`; the old file goes to the holding
    /// folder at `hold` first.
    ReplaceAndHold {
        from: PathBuf,
        to: PathBuf,
        hold: PathBuf,
    },
    /// Leave the staged file out.
    /// `existing` is the library file that makes the staged one unneeded,
    /// when there is one; the executor looks at it again before throwing the
    /// staged file away.
    Discard {
        from: PathBuf,
        why: DiscardWhy,
        #[serde(default)]
        existing: Option<PathBuf>,
    },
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
    /// Staged path → final library path, for every file that is moved in.
    pub rename_map: Vec<(PathBuf, PathBuf)>,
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

fn stem_and_ext(name: &str) -> (String, String) {
    match name.rfind('.') {
        Some(i) if i > 0 => (name[..i].to_string(), name[i..].to_string()),
        _ => (name.to_string(), String::new()),
    }
}

/// The part of a side file's name after the song's own stem, e.g. `.ttml`.
fn side_suffix(side: &Path, song: &Path) -> String {
    let side_name = side.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let (song_stem, _) = stem_and_ext(song.file_name().and_then(|n| n.to_str()).unwrap_or(""));
    side_name
        .strip_prefix(song_stem.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| stem_and_ext(side_name).1)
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
        || (name.starts_with(".meedya-") && name.ends_with(".tmp"))
}

/// Plans what happens to every staged file. Pure.
pub fn plan_publish(input: &PlanInput) -> PublishPlan {
    let mut plan = PublishPlan::default();
    // Every final name already used: by the library, then by earlier steps.
    let mut taken: BTreeSet<String> = input.library.iter().map(|f| key(&f.rel)).collect();
    let by_name: BTreeMap<String, &LibraryFile> =
        input.library.iter().map(|f| (key(&f.rel), f)).collect();

    // Media first, then everything else, each in path order.
    let mut staged: Vec<&StagedFile> = input
        .staged
        .iter()
        .filter(|f| !is_never_published(&f.rel))
        .collect();
    staged.sort_by(|a, b| {
        let rank = |f: &StagedFile| u8::from(!matches!(f.kind, Kind::Media { .. }));
        rank(a).cmp(&rank(b)).then_with(|| a.rel.cmp(&b.rel))
    });

    // A side file's final song name, once its song has been placed.
    let mut song_final: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    // Songs whose sides are to be dropped (true duplicate): staged song path.
    let mut song_duplicate: BTreeSet<PathBuf> = BTreeSet::new();
    let mut replacements = 0usize;

    let hold_for = |to: &Path| -> PathBuf {
        let mut s = to.as_os_str().to_os_string();
        s.push(format!(".{}", input.run_id));
        PathBuf::from(s)
    };

    for file in staged {
        match &file.kind {
            Kind::Media {
                id,
                advisory,
                format,
            } => {
                let dir = destination_dir(&file.rel, input);
                let name = file.rel.file_name().map(PathBuf::from).unwrap_or_default();
                let plain = dir.join(&name);
                // The same file already in the destination folder?
                let same = id.as_ref().and_then(|id| {
                    input.library.iter().find(|l| {
                        parent_of(&l.rel) == dir
                            && matches!(&l.kind, Kind::Media { id: Some(lid), advisory: ladv, format: lf }
                                if lid == id && ladv == advisory && lf == format && !format.is_empty())
                    })
                });
                match same {
                    Some(lib) if !lib.cloud_only && input.overwrite => {
                        plan.steps.push(Step::ReplaceAndHold {
                            from: file.rel.clone(),
                            to: lib.rel.clone(),
                            hold: hold_for(&lib.rel),
                        });
                        plan.rename_map.push((file.rel.clone(), lib.rel.clone()));
                        song_final.insert(file.rel.clone(), lib.rel.clone());
                        replacements += 1;
                    }
                    Some(lib) if !lib.cloud_only && !input.overwrite && lib.passes_check => {
                        plan.steps.push(Step::Discard {
                            from: file.rel.clone(),
                            why: DiscardWhy::TrueDuplicate,
                            existing: Some(lib.rel.clone()),
                        });
                        song_final.insert(file.rel.clone(), lib.rel.clone());
                        song_duplicate.insert(file.rel.clone());
                    }
                    other => {
                        // A different file has the name, or the same file
                        // cannot be confirmed or replaced: keep both.
                        let why = if other.is_some() {
                            BesideWhy::SameFileNotConfirmed
                        } else {
                            BesideWhy::NameTaken
                        };
                        let sides: Vec<&StagedFile> = input
                            .staged
                            .iter()
                            .filter(|s| matches!(&s.kind, Kind::Side { of } if of == &file.rel))
                            .collect();
                        if other.is_none() && !taken.contains(&key(&plain)) {
                            taken.insert(key(&plain));
                            plan.steps.push(Step::Publish {
                                from: file.rel.clone(),
                                to: plain.clone(),
                            });
                            plan.rename_map.push((file.rel.clone(), plain.clone()));
                            song_final.insert(file.rel.clone(), plain);
                        } else {
                            let to = numbered_set(&plain, &file.rel, &sides, &taken);
                            taken.insert(key(&to));
                            plan.steps.push(Step::PublishBeside {
                                from: file.rel.clone(),
                                to: to.clone(),
                                why,
                            });
                            plan.rename_map.push((file.rel.clone(), to.clone()));
                            song_final.insert(file.rel.clone(), to);
                        }
                    }
                }
            }
            Kind::Side { of } => {
                let Some(song_to) = song_final.get(of) else {
                    // The song was not planned (not in the run): treat like
                    // an unrelated file at its own name.
                    place_plain(file, input, &by_name, &mut taken, &mut plan);
                    continue;
                };
                let to = parent_of(song_to).join(format!(
                    "{}{}",
                    song_to
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default(),
                    side_suffix(&file.rel, of)
                ));
                let existing = by_name.get(&key(&to)).copied();
                if song_duplicate.contains(of) {
                    // The song is a true duplicate: a side file that is
                    // missing beside the library copy is added (D-087); one
                    // that is there is left alone.
                    if existing.is_some() || taken.contains(&key(&to)) {
                        plan.steps.push(Step::Discard {
                            from: file.rel.clone(),
                            why: DiscardWhy::AlreadyThere,
                            existing: existing.map(|l| l.rel.clone()),
                        });
                    } else {
                        taken.insert(key(&to));
                        plan.steps.push(Step::Publish {
                            from: file.rel.clone(),
                            to: to.clone(),
                        });
                        plan.rename_map.push((file.rel.clone(), to));
                    }
                } else if let Some(lib) = existing {
                    if input.overwrite && !lib.cloud_only {
                        plan.steps.push(Step::ReplaceAndHold {
                            from: file.rel.clone(),
                            to: lib.rel.clone(),
                            hold: hold_for(&lib.rel),
                        });
                        plan.rename_map.push((file.rel.clone(), lib.rel.clone()));
                        replacements += 1;
                    } else {
                        plan.steps.push(Step::Discard {
                            from: file.rel.clone(),
                            why: DiscardWhy::AlreadyThere,
                            existing: Some(lib.rel.clone()),
                        });
                    }
                } else if taken.contains(&key(&to)) {
                    plan.steps.push(Step::Discard {
                        from: file.rel.clone(),
                        why: DiscardWhy::AlreadyThere,
                        existing: None,
                    });
                } else {
                    taken.insert(key(&to));
                    plan.steps.push(Step::Publish {
                        from: file.rel.clone(),
                        to: to.clone(),
                    });
                    plan.rename_map.push((file.rel.clone(), to));
                }
            }
            Kind::ArtistLevel | Kind::Cover { .. } | Kind::Other => {
                let dir = destination_dir(&file.rel, input);
                let to = dir.join(file.rel.file_name().unwrap_or_default());
                if let (Kind::Cover { pixels }, Some(lib)) =
                    (&file.kind, by_name.get(&key(&to)).copied())
                {
                    if let Kind::Cover { pixels: old } = lib.kind {
                        if *pixels > old && !lib.cloud_only {
                            plan.steps.push(Step::ReplaceAndHold {
                                from: file.rel.clone(),
                                to: lib.rel.clone(),
                                hold: hold_for(&lib.rel),
                            });
                            plan.rename_map.push((file.rel.clone(), lib.rel.clone()));
                            replacements += 1;
                            continue;
                        }
                    }
                }
                place_plain(file, input, &by_name, &mut taken, &mut plan);
            }
        }
    }

    // Many replacements, or a quarter of one folder: ask once.
    let mut per_folder: BTreeMap<PathBuf, usize> = BTreeMap::new();
    for s in &plan.steps {
        if let Step::ReplaceAndHold { to, .. } = s {
            *per_folder.entry(parent_of(to)).or_default() += 1;
        }
    }
    let quarter = per_folder.iter().any(|(dir, n)| {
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

/// A cover, artist-level or other file with no special rule: an existing one
/// stays and the staged one is left out; a free name is published; a name
/// taken by something that is not the same kind is kept beside.
fn place_plain(
    file: &StagedFile,
    input: &PlanInput,
    by_name: &BTreeMap<String, &LibraryFile>,
    taken: &mut BTreeSet<String>,
    plan: &mut PublishPlan,
) {
    let dir = destination_dir(&file.rel, input);
    let to = dir.join(file.rel.file_name().unwrap_or_default());
    let k = key(&to);
    let same_sort = by_name
        .get(&k)
        .is_some_and(|l| std::mem::discriminant(&l.kind) == std::mem::discriminant(&file.kind));
    if by_name.contains_key(&k) && same_sort {
        plan.steps.push(Step::Discard {
            from: file.rel.clone(),
            why: DiscardWhy::AlreadyThere,
            existing: by_name.get(&k).map(|l| l.rel.clone()),
        });
    } else if taken.contains(&k) {
        let numbered = numbered_set(&to, &file.rel, &[], taken);
        taken.insert(key(&numbered));
        plan.steps.push(Step::PublishBeside {
            from: file.rel.clone(),
            to: numbered.clone(),
            why: BesideWhy::NameTaken,
        });
        plan.rename_map.push((file.rel.clone(), numbered));
    } else {
        taken.insert(k);
        plan.steps.push(Step::Publish {
            from: file.rel.clone(),
            to: to.clone(),
        });
        plan.rename_map.push((file.rel.clone(), to));
    }
}

/// `01 Song (2).m4a` for the first number from 2 where the song's name AND
/// every side file's name are free (D-085, D-086).
fn numbered_set(
    plain: &Path,
    staged_song: &Path,
    sides: &[&StagedFile],
    taken: &BTreeSet<String>,
) -> PathBuf {
    let dir = parent_of(plain);
    let name = plain.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let (stem, ext) = stem_and_ext(name);
    let suffixes: Vec<String> = sides
        .iter()
        .map(|s| side_suffix(&s.rel, staged_song))
        .collect();
    (2..)
        .map(|n| format!("{stem} ({n})"))
        .find(|new_stem| {
            let song = dir.join(format!("{new_stem}{ext}"));
            !taken.contains(&key(&song))
                && suffixes
                    .iter()
                    .all(|sfx| !taken.contains(&key(&dir.join(format!("{new_stem}{sfx}")))))
        })
        .map(|new_stem| dir.join(format!("{new_stem}{ext}")))
        .unwrap_or_else(|| plain.to_path_buf())
}

/// Rewrites a playlist file's text so each staged path becomes its final
/// path (D-146 plan: GAMDL's playlist files name staged paths). Whole lines
/// are replaced only where the line equals a staged path; other lines stay.
pub fn rewrite_playlist(text: &str, rename_map: &[(PathBuf, PathBuf)]) -> String {
    let map: BTreeMap<String, String> = rename_map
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
    fn media(id: &str, fmt: &str) -> Kind {
        Kind::Media {
            id: Some(id.into()),
            advisory: Advisory::None,
            format: fmt.into(),
        }
    }
    fn staged(rel: &str, kind: Kind) -> StagedFile {
        StagedFile { rel: p(rel), kind }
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
    fn final_of(plan: &PublishPlan, from: &str) -> Option<PathBuf> {
        plan.rename_map
            .iter()
            .find(|(a, _)| a == &p(from))
            .map(|(_, b)| b.clone())
    }

    #[test]
    fn an_empty_library_publishes_everything_under_its_own_names() {
        let plan = plan_publish(&input(
            vec![
                staged("A/B/01 S.m4a", media("1", "lossless")),
                side("A/B/01 S.ttml", "A/B/01 S.m4a"),
                staged("A/B/Cover.jpg", Kind::Cover { pixels: 100 }),
                staged("A/artist.mp4", Kind::ArtistLevel),
            ],
            vec![],
            false,
        ));
        assert_eq!(plan.steps.len(), 4);
        assert!(plan.steps.iter().all(|s| matches!(s, Step::Publish { .. })));
        for (a, b) in &plan.rename_map {
            assert_eq!(a, b);
        }
        assert_eq!(plan.ask, None);
    }

    // The three #1437 cases.
    #[test]
    fn replacing_a_labelled_name_takes_the_existing_name_and_sides_follow() {
        let plan = plan_publish(&input(
            vec![
                staged("A/B/01 S.m4a", media("1", "lossless")),
                side("A/B/01 S.ttml", "A/B/01 S.m4a"),
            ],
            vec![
                lib("A/B/01 S [Lossless].m4a", media("1", "lossless")),
                lib("A/B/01 S [Lossless].ttml", Kind::Side { of: p("x") }),
            ],
            true,
        ));
        assert_eq!(
            final_of(&plan, "A/B/01 S.m4a"),
            Some(p("A/B/01 S [Lossless].m4a"))
        );
        assert_eq!(
            final_of(&plan, "A/B/01 S.ttml"),
            Some(p("A/B/01 S [Lossless].ttml"))
        );
        assert!(plan
            .steps
            .iter()
            .all(|s| matches!(s, Step::ReplaceAndHold { .. })));
        // The old files go to the holding folder under the run's name.
        assert!(matches!(&plan.steps[0], Step::ReplaceAndHold { hold, .. }
            if hold == &p("A/B/01 S [Lossless].m4a.run1")));
    }

    #[test]
    fn replacing_an_older_named_file_takes_the_older_name() {
        let plan = plan_publish(&input(
            vec![staged("A/B/01 S.m4a", media("1", "lossless"))],
            vec![lib("A/B/1-01 S.m4a", media("1", "lossless"))],
            true,
        ));
        assert_eq!(final_of(&plan, "A/B/01 S.m4a"), Some(p("A/B/1-01 S.m4a")));
    }

    #[test]
    fn a_true_duplicate_with_overwrite_off_is_discarded_not_copied_again() {
        let plan = plan_publish(&input(
            vec![
                staged("A/B/01 S.m4a", media("1", "lossless")),
                side("A/B/01 S.ttml", "A/B/01 S.m4a"),
            ],
            vec![
                lib("A/B/01 S [Lossless].m4a", media("1", "lossless")),
                lib("A/B/01 S [Lossless].ttml", Kind::Side { of: p("x") }),
            ],
            false,
        ));
        assert!(plan.rename_map.is_empty());
        assert!(plan.steps.iter().all(|s| matches!(s, Step::Discard { .. })));
    }

    #[test]
    fn a_missing_side_file_beside_a_duplicate_is_added() {
        let plan = plan_publish(&input(
            vec![
                staged("A/B/01 S.m4a", media("1", "lossless")),
                side("A/B/01 S.lrc", "A/B/01 S.m4a"),
            ],
            vec![lib("A/B/01 S [Lossless].m4a", media("1", "lossless"))],
            false,
        ));
        assert_eq!(
            final_of(&plan, "A/B/01 S.lrc"),
            Some(p("A/B/01 S [Lossless].lrc"))
        );
    }

    #[test]
    fn a_duplicate_whose_library_copy_fails_its_check_is_kept_numbered() {
        let mut bad = lib("A/B/01 S.m4a", media("1", "lossless"));
        bad.passes_check = false;
        let plan = plan_publish(&input(
            vec![staged("A/B/01 S.m4a", media("1", "lossless"))],
            vec![bad],
            false,
        ));
        assert_eq!(final_of(&plan, "A/B/01 S.m4a"), Some(p("A/B/01 S (2).m4a")));
        assert!(matches!(
            &plan.steps[0],
            Step::PublishBeside {
                why: BesideWhy::SameFileNotConfirmed,
                ..
            }
        ));
    }

    #[test]
    fn a_different_file_at_the_name_is_kept_beside_with_the_whole_set_numbered() {
        let plan = plan_publish(&input(
            vec![
                staged("A/B/01 S.m4a", media("9", "lossless")),
                side("A/B/01 S.ttml", "A/B/01 S.m4a"),
                side("A/B/01 S.lrc", "A/B/01 S.m4a"),
            ],
            vec![
                lib("A/B/01 S.m4a", media("1", "lossless")),
                // "(2)" is free for the song but taken for a side file.
                lib("A/B/01 S (2).lrc", Kind::Side { of: p("x") }),
            ],
            true,
        ));
        assert_eq!(final_of(&plan, "A/B/01 S.m4a"), Some(p("A/B/01 S (3).m4a")));
        assert_eq!(
            final_of(&plan, "A/B/01 S.ttml"),
            Some(p("A/B/01 S (3).ttml"))
        );
        assert_eq!(final_of(&plan, "A/B/01 S.lrc"), Some(p("A/B/01 S (3).lrc")));
    }

    #[test]
    fn a_different_format_or_advisory_is_never_the_same_file() {
        let explicit = Kind::Media {
            id: Some("1".into()),
            advisory: Advisory::Explicit,
            format: "lossless".into(),
        };
        for (staged_kind, label) in [
            (media("1", "lossless"), "advisory differs"),
            (media("1", "aac"), "format differs"),
        ] {
            let plan = plan_publish(&input(
                vec![staged("A/B/01 S.m4a", staged_kind)],
                vec![lib("A/B/01 S.m4a", explicit.clone())],
                true,
            ));
            assert_eq!(
                final_of(&plan, "A/B/01 S.m4a"),
                Some(p("A/B/01 S (2).m4a")),
                "{label}"
            );
        }
    }

    #[test]
    fn a_lossy_library_copy_is_not_replaced_by_a_lossless_one() {
        let plan = plan_publish(&input(
            vec![staged("A/B/01 S.m4a", media("1", "lossless"))],
            vec![lib("A/B/01 S.m4a", media("1", "aac"))],
            true,
        ));
        assert!(!plan
            .steps
            .iter()
            .any(|s| matches!(s, Step::ReplaceAndHold { .. })));
        assert_eq!(final_of(&plan, "A/B/01 S.m4a"), Some(p("A/B/01 S (2).m4a")));
    }

    #[test]
    fn a_song_with_no_id_is_never_judged_the_same() {
        let plan = plan_publish(&input(
            vec![staged(
                "A/B/01 S.m4a",
                Kind::Media {
                    id: None,
                    advisory: Advisory::None,
                    format: "lossless".into(),
                },
            )],
            vec![lib(
                "A/B/01 S.m4a",
                Kind::Media {
                    id: None,
                    advisory: Advisory::None,
                    format: "lossless".into(),
                },
            )],
            true,
        ));
        assert_eq!(final_of(&plan, "A/B/01 S.m4a"), Some(p("A/B/01 S (2).m4a")));
    }

    #[test]
    fn a_cloud_only_library_file_is_never_replaced() {
        let mut cloud = lib("A/B/01 S.m4a", media("1", "lossless"));
        cloud.cloud_only = true;
        let plan = plan_publish(&input(
            vec![staged("A/B/01 S.m4a", media("1", "lossless"))],
            vec![cloud],
            true,
        ));
        assert!(!plan
            .steps
            .iter()
            .any(|s| matches!(s, Step::ReplaceAndHold { .. })));
        assert_eq!(final_of(&plan, "A/B/01 S.m4a"), Some(p("A/B/01 S (2).m4a")));
    }

    #[test]
    fn existing_artist_level_files_and_covers_stay() {
        let plan = plan_publish(&input(
            vec![
                staged("A/artist.mp4", Kind::ArtistLevel),
                staged("A/B/Cover.jpg", Kind::Cover { pixels: 100 }),
            ],
            vec![
                lib("A/artist.mp4", Kind::ArtistLevel),
                lib("A/B/Cover.jpg", Kind::Cover { pixels: 100 }),
            ],
            true,
        ));
        assert!(plan.steps.iter().all(|s| matches!(
            s,
            Step::Discard {
                why: DiscardWhy::AlreadyThere,
                ..
            }
        )));
    }

    #[test]
    fn a_bigger_cover_replaces_and_the_old_one_is_held() {
        let plan = plan_publish(&input(
            vec![staged("A/B/Cover.jpg", Kind::Cover { pixels: 900 })],
            vec![lib("A/B/Cover.jpg", Kind::Cover { pixels: 100 })],
            false,
        ));
        assert!(matches!(&plan.steps[0], Step::ReplaceAndHold { to, .. }
            if to == &p("A/B/Cover.jpg")));
    }

    #[test]
    fn an_existing_album_folder_under_another_name_is_written_into() {
        let mut inp = input(
            vec![staged("A/B/01 S.m4a", media("1", "lossless"))],
            vec![],
            false,
        );
        inp.existing_folders.insert(p("A/B"), p("A/B (Deluxe)"));
        let plan = plan_publish(&inp);
        assert_eq!(
            final_of(&plan, "A/B/01 S.m4a"),
            Some(p("A/B (Deluxe)/01 S.m4a"))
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
    fn names_are_compared_without_regard_to_letter_case() {
        let plan = plan_publish(&input(
            vec![staged("A/B/01 s.m4a", media("9", "lossless"))],
            vec![lib("A/B/01 S.M4A", media("1", "lossless"))],
            true,
        ));
        assert_eq!(final_of(&plan, "A/B/01 s.m4a"), Some(p("A/B/01 s (2).m4a")));
    }

    #[test]
    fn two_staged_files_wanting_one_name_do_not_collide() {
        let plan = plan_publish(&input(
            vec![
                staged("A/B/01 S.m4a", media("1", "lossless")),
                staged("A/B/01 s.m4a", media("2", "lossless")),
            ],
            vec![],
            false,
        ));
        let finals: BTreeSet<String> = plan.rename_map.iter().map(|(_, b)| key(b)).collect();
        assert_eq!(finals.len(), 2);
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
    fn marker_lock_and_temporary_files_are_never_planned() {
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
    fn planning_never_loses_a_staged_file() {
        // Every staged file ends up in exactly one step.
        let plan = plan_publish(&input(
            vec![
                staged("A/B/01 S.m4a", media("1", "lossless")),
                side("A/B/01 S.ttml", "A/B/01 S.m4a"),
                staged("A/B/Cover.jpg", Kind::Cover { pixels: 5 }),
            ],
            vec![lib("A/B/01 S.m4a", media("9", "lossless"))],
            true,
        ));
        let from = |s: &Step| match s {
            Step::Publish { from, .. }
            | Step::PublishBeside { from, .. }
            | Step::ReplaceAndHold { from, .. }
            | Step::Discard { from, .. } => from.clone(),
        };
        let mut seen: Vec<PathBuf> = plan.steps.iter().map(from).collect();
        seen.sort();
        assert_eq!(
            seen,
            vec![p("A/B/01 S.m4a"), p("A/B/01 S.ttml"), p("A/B/Cover.jpg")]
        );
    }
}
