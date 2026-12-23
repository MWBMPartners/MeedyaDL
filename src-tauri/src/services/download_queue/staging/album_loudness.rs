// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Album loudness across the old and new songs (#1448, D-146).
// ===========================================================
//
// A staged download is measured on its own, so the album loudness it carries
// into the library speaks of the new songs only. Once they are in, and part of
// the album was there before, the whole album is measured and its two
// album-loudness values are saved into every song of it. Nothing else in a
// file is changed.
//
// These are songs already in the person's library, so:
//   - a song counts only when its tags carry one of the new songs' Apple Music
//     album numbers;
//   - nothing of an album is changed unless the whole of it can be told and
//     measured: a song that is only in the cloud (never opened), a shortcut, a
//     song with no album number or one that cannot be measured leaves every
//     file as it was, and the person is told;
//   - a single song whose values were made for another target loudness, or
//     that still waits for a check or repair, is left as it was;
//   - every save goes through `tag_save` under the app-wide per-file lock;
//   - a link to one song changes no other song (D-139, D-156).
//
// Reached only from `live` and `recover`; no download takes this route yet
// (D-155).

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use meedya_core::metadata::{publish as pubs, CommonTag};
use mp4ameta::{Data, FreeformIdent, Tag};
use tauri::AppHandle;

use super::super::repair;
use super::facts;
use super::journal::{FileResult, RunJournal, RunLock, RunState};
use super::live::Tools;
use crate::models::settings::AppSettings;
use crate::services::replaygain_service::{self, DEFAULT_REFERENCE_LEVEL};
use crate::utils::signs_of_life::sign;
use crate::utils::tag_save::{self, read_tag_guarded, SaveWhat};

/// Asks its second argument while it works and gives up once that says so.
type Measure = dyn Fn(&Path, &dyn Fn() -> bool) -> Result<(f64, f64), String> + Send + Sync;

/// Whether the step may go on. Asked only until the saving of an album has
/// begun: that short part is always finished, so no album is left mixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Halt {
    No,
    /// MeedyaDL is closing or has stopped waiting: it is owed at a later start.
    Later,
    /// The person cancelled or removed the download: it is not done at all.
    Never,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Outcome {
    /// What the person should be told.
    pub lines: Vec<String>,
    /// It was stopped and is still owed: the run's record must be kept.
    pub unfinished: bool,
}

/// What measuring an album again needs, passed in so that tests need no app.
pub(super) struct AlbumGain {
    pub reference_level: f64,
    pub prevent_clipping: bool,
    /// A song's integrated loudness and true peak. Blocks.
    pub measure: Box<Measure>,
    /// Whether a file is only in the cloud, or that cannot be told.
    pub cloud_only: Box<dyn Fn(&Path) -> bool + Send + Sync>,
}

impl AlbumGain {
    /// `None` unless the person has loudness and album loudness switched on.
    /// Call from inside the async runtime; `measure` is then used from a
    /// blocking thread.
    pub(super) fn of(app: &AppHandle, settings: &AppSettings) -> Option<Self> {
        if !(settings.replaygain_enabled && settings.replaygain_album_gain) {
            return None;
        }
        let (app, reference_level) = (app.clone(), settings.replaygain_reference_level);
        let runtime = tokio::runtime::Handle::current();
        Some(Self {
            reference_level,
            prevent_clipping: settings.replaygain_prevent_clipping,
            measure: Box::new(move |file, stopped| {
                runtime.block_on(async {
                    let job = replaygain_service::measure_song(&app, file, reference_level);
                    tokio::pin!(job);
                    loop {
                        tokio::select! {
                            done = &mut job => return done,
                            // Dropping the job ends FFmpeg.
                            () = tokio::time::sleep(Duration::from_millis(250)) => {
                                if stopped() {
                                    return Err("it was stopped".into());
                                }
                            }
                        }
                    }
                })
            }),
            cloud_only: Box::new(|path| pubs::is_cloud_only(path).unwrap_or(true)),
        })
    }
}

/// Writes in the record that the loudness is not wanted, if `halt` says so.
/// Whatever state the move is in: one that is finished at a later start must
/// still know of the cancel.
pub(super) fn note_unwanted(records: &Path, journal: &mut RunJournal, halt: &dyn Fn() -> Halt) {
    if !journal.loudness_not_wanted && halt() == Halt::Never {
        journal.loudness_not_wanted = true;
        if let Err(e) = journal.save(records) {
            log::warn!("Staged run {}: {e}", journal.run_id);
        }
    }
}

/// Measures the albums that `journal`'s songs were moved into, once the move
/// is over. The download counts as complete whatever happens here. Blocks.
pub(super) fn run(
    tools: &Tools,
    records: &Path,
    journal: &mut RunJournal,
    lock: &RunLock,
    halt: &dyn Fn() -> Halt,
) -> Outcome {
    let Some(gain) = &tools.loudness else {
        return Outcome::default();
    };
    let over = matches!(
        journal.state,
        RunState::Published | RunState::PublishedWithLeft
    );
    if journal.single_song
        || journal.loudness_not_wanted
        || !over
        || lock.run_id() != journal.run_id
        || !journal.library_root.is_dir()
    {
        return Outcome::default();
    }
    let moved: Vec<PathBuf> = journal
        .files
        .iter()
        .filter(|f| f.kind_is_song())
        .filter_map(|f| match &f.result {
            FileResult::Moved { to } => Some(journal.library_root.join(to)),
            _ => None,
        })
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("m4a")))
        .collect();
    let covered = journal.loudness_covered;
    let count = u32::try_from(moved.len()).unwrap_or(u32::MAX);
    if count <= covered {
        return Outcome::default();
    }

    let halted = Cell::new(Halt::No);
    let new: BTreeSet<String> = moved.iter().map(|p| key(p)).collect();
    let mut folders: BTreeMap<&Path, Vec<&PathBuf>> = BTreeMap::new();
    for song in &moved {
        if let Some(folder) = facts::album_folder_of(song) {
            folders.entry(folder).or_default().push(song);
        }
    }
    let mut lines = Vec::new();
    for (folder, songs) in folders {
        let album = Album {
            tools,
            gain,
            folder,
            new: &new,
            // Songs of this download moved in at an earlier try were already
            // there for the ones moved in now.
            again: covered > 0,
            halt,
            halted: &halted,
        };
        if album.halted() {
            break;
        }
        match album.measure_again(&songs) {
            Ok(said) => lines.extend(said),
            Err(why) => lines.push(format!(
                "The album loudness in {} was not updated: {why}. No song there was changed for \
                 it.",
                folder.display()
            )),
        }
    }
    if halted.get() == Halt::Later {
        return Outcome {
            lines,
            unfinished: true,
        };
    }
    journal.loudness_covered = count;
    journal.loudness_not_wanted |= halted.get() == Halt::Never;
    if let Err(e) = journal.save(records) {
        log::warn!("Staged run {}: {e}", journal.run_id);
    }
    Outcome {
        lines,
        unfinished: false,
    }
}

/// A path as two spellings of it share it.
fn key(path: &Path) -> String {
    path.iter()
        .map(|part| part.to_string_lossy().to_lowercase())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The Apple Music album numbers a song carries: MeedyaDL's own and the one
/// the download engine writes (`plID`). Empty when there is none or the file
/// cannot be read.
fn album_ids(path: &Path) -> BTreeSet<String> {
    let mut ids = facts::albums_of(path).unwrap_or_default();
    ids.extend(read_tag_guarded(path).and_then(|tag| {
        tag.data_of(&mp4ameta::Fourcc(*b"plID"))
            .find_map(|d| match d {
                Data::BeSigned(b) | Data::Reserved(b) if !b.is_empty() && b.len() <= 8 => {
                    let n = b.iter().fold(0i64, |n, b| (n << 8) | i64::from(*b));
                    (n > 0).then(|| n.to_string())
                }
                _ => None,
            })
    }));
    ids
}

/// The first value of a `com.apple.iTunes` tag, under either spelling.
fn value(tag: &Tag, lower: &'static str, upper: &'static str) -> Option<String> {
    [lower, upper].into_iter().find_map(|name| {
        tag.strings_of(&FreeformIdent::new_static("com.apple.iTunes", name))
            .next()
            .map(|v| v.trim().to_string())
    })
}

struct Album<'a> {
    tools: &'a Tools,
    gain: &'a AlbumGain,
    folder: &'a Path,
    new: &'a BTreeSet<String>,
    again: bool,
    halt: &'a dyn Fn() -> Halt,
    halted: &'a Cell<Halt>,
}

impl Album<'_> {
    /// Asks, and remembers the first answer that was not to go on.
    fn halted(&self) -> bool {
        if self.halted.get() == Halt::No {
            self.halted.set((self.halt)());
        }
        self.halted.get() != Halt::No
    }

    /// Whether a song may be opened: a plain file that is on this computer.
    fn openable(&self, song: &Path) -> bool {
        song.symlink_metadata().is_ok_and(|m| m.is_file()) && !(self.gain.cloud_only)(song)
    }

    /// `Err` when nothing was changed and the person should know why.
    fn measure_again(&self, moved: &[&PathBuf]) -> Result<Vec<String>, String> {
        let songs = facts::album_songs(self.folder, &AtomicBool::new(false))?;
        if songs.iter().all(|s| self.new.contains(&key(s))) && !self.again {
            // The whole of it is new: what it carries is right.
            return Ok(Vec::new());
        }
        if songs.len() < 2 {
            return Ok(Vec::new());
        }
        let mut numbered = Vec::new();
        let mut unsure = false;
        for song in songs {
            let ids = if self.openable(&song) {
                sign();
                album_ids(&song)
            } else {
                BTreeSet::new()
            };
            unsure |= ids.is_empty();
            numbered.push((song, ids));
        }
        if unsure {
            return Err(
                "not every song there could be told to be of this album or another (one may be \
                 only in the cloud, or have no album number)"
                    .into(),
            );
        }
        let mut lines = Vec::new();
        for album in albums_among(&numbered, moved) {
            let members: Vec<&PathBuf> = numbered
                .iter()
                .filter(|(_, ids)| !ids.is_disjoint(&album))
                .map(|(song, _)| song)
                .collect();
            let older = members.iter().any(|s| !self.new.contains(&key(s)));
            if members.len() < 2 || !(older || self.again) {
                continue;
            }
            if self.halted() {
                break;
            }
            // One album that cannot be done says nothing about another.
            match self.save(&members) {
                Ok(said) => lines.extend(said),
                Err(why) => lines.push(format!(
                    "The album loudness of an album in {} was not updated: {why}. No song of \
                     that album was changed for it.",
                    self.folder.display()
                )),
            }
        }
        Ok(lines)
    }

    fn save(&self, members: &[&PathBuf]) -> Result<Vec<String>, String> {
        let mut tracks = Vec::new();
        for song in members {
            if self.halted() {
                return Ok(Vec::new());
            }
            sign();
            (self.tools.still_busy)();
            // Again, as measuring takes long and a file may have been moved
            // to the cloud since: opening it would download it.
            if !self.openable(song) {
                return Err(format!(
                    "{} is only in the cloud or can no longer be opened",
                    name(song)
                ));
            }
            match (self.gain.measure)(song, &|| self.halted()) {
                Ok(measured) => tracks.push(measured),
                Err(_) if self.halted() => return Ok(Vec::new()),
                Err(e) => return Err(format!("{} could not be measured: {e}", name(song))),
            }
        }
        if self.halted() {
            return Ok(Vec::new());
        }
        let (gain, peak) = replaygain_service::album_values(
            &tracks,
            self.gain.reference_level,
            self.gain.prevent_clipping,
        );
        let tags = replaygain_service::album_tags(gain, peak);
        let reference = (
            CommonTag::ReplayGainReferenceLoudness,
            format!("{:.2} LUFS", self.gain.reference_level),
        );
        let mut left = Vec::new();
        // Nothing stops this once it has begun.
        for song in members {
            sign();
            let _held = crate::utils::file_locks::global().lock_blocking(song);
            match self.may_write(song, &tags[0].1, &tags[1].1) {
                Ok(None) => {}
                Ok(Some(no_reference)) => {
                    let mut tags = tags.to_vec();
                    if no_reference {
                        tags.push(reference.clone());
                    }
                    if let Err(e) = tag_save::write_common(song, SaveWhat::Loudness, &tags) {
                        left.push(format!("{} ({e})", name(song)));
                        if e.is_no_space() {
                            break;
                        }
                    }
                }
                Err(why) => left.push(format!("{} ({why})", name(song))),
            }
        }
        // Said here, so not said a second time on its own.
        let asked: Vec<PathBuf> = members.iter().map(|s| (*s).clone()).collect();
        drop(tag_save::take_problems_under(&asked));
        Ok(if left.is_empty() {
            Vec::new()
        } else {
            vec![format!(
                "The album loudness could not be updated in: {}.",
                left.join(", ")
            )]
        })
    }

    /// `Ok(None)` when the song already says this; else whether it names no
    /// target loudness yet.
    fn may_write(&self, song: &Path, gain: &str, peak: &str) -> Result<Option<bool>, String> {
        if (self.gain.cloud_only)(song) {
            return Err("it is only in the cloud".into());
        }
        if repair::is_waiting(&self.tools.data_dir, song)? {
            return Err("it is still waiting for a check".into());
        }
        let tag = read_tag_guarded(song).ok_or("its details could not be read")?;
        let reference = value(
            &tag,
            "replaygain_reference_loudness",
            "REPLAYGAIN_REFERENCE_LOUDNESS",
        );
        let track = value(&tag, "replaygain_track_gain", "REPLAYGAIN_TRACK_GAIN");
        let no_reference = reference.is_none();
        let made_for = match reference {
            Some(text) => text.split_whitespace().next().and_then(|n| n.parse().ok()),
            // Values with no target named are by custom for the usual one.
            None if track.is_some() => Some(DEFAULT_REFERENCE_LEVEL),
            None => Some(self.gain.reference_level),
        };
        if made_for.is_none_or(|r: f64| (r - self.gain.reference_level).abs() > 0.005) {
            return Err("its loudness values are for another target loudness".into());
        }
        let has = |lower, upper, want: &str| value(&tag, lower, upper).as_deref() == Some(want);
        let same = has("replaygain_album_gain", "REPLAYGAIN_ALBUM_GAIN", gain)
            && has("replaygain_album_peak", "REPLAYGAIN_ALBUM_PEAK", peak);
        Ok((!same || no_reference).then_some(no_reference))
    }
}

fn name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The albums the moved songs are of, each as all the numbers known for it.
fn albums_among(
    numbered: &[(PathBuf, BTreeSet<String>)],
    moved: &[&PathBuf],
) -> Vec<BTreeSet<String>> {
    let moved: BTreeSet<String> = moved.iter().map(|p| key(p)).collect();
    let mut albums: Vec<BTreeSet<String>> = Vec::new();
    for (song, ids) in numbered {
        if ids.is_empty() || !moved.contains(&key(song)) {
            continue;
        }
        let mut all = ids.clone();
        albums.retain(|other| {
            let same = !other.is_disjoint(&all);
            if same {
                all.extend(other.iter().cloned());
            }
            !same
        });
        albums.push(all);
    }
    albums
}

#[cfg(test)]
mod tests;
