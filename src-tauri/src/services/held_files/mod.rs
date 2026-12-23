// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Keeping the old copy of a file MeedyaDL replaces (#1448, steps S4e/S4g).
// ======================================================================
//
// With "Keep replaced files" on (`hold_replaced_files`, off by default), a
// file MeedyaDL would overwrite — a cover picture a bigger one takes the
// place of, a lyrics file rewritten with word timing — is first given a name
// in a hidden folder, and only then does the new file take its name. The old
// copy stays for `hold_days` days (30 unless changed), then goes to the
// Trash. All the careful steps belong to the shared library
// (`meedya_core::metadata::publish`); this file only says where the hidden
// folder is, where the records are kept, and what the person has chosen.
//
// What is here:
//   - [`WriteStore`], the file holding the library's records of unfinished
//     writes and of kept files;
//   - [`HoldWhere`], the hidden folder for a library;
//   - [`replace_keeping_old`], the one function the two replacement sites
//     (cover upgrade, `.ttml` rewrite) call;
//   - `list`, `put_back`, `delete_now` and `expire`, behind the Settings
//     screen's list of kept files.
//
// Nothing here is used unless the setting is on: with it off every caller
// writes exactly as before.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use meedya_core::metadata::publish as pubs;
use tauri::{AppHandle, Manager};

use crate::utils::atomic_write::atomic_write_private_io;
use crate::utils::working_folders::{is_working_folder, write_markers, PlaceKind, StagingPlace};

/// Where the library's records of new-file writes are kept.
pub(crate) const RECORDS_FILE: &str = "write-records.json";

// ============================================================
// The record store
// ============================================================

/// The records of unfinished writes and kept files, in one JSON file.
///
/// A file that cannot be read is reported as an error and never written
/// over: it may be all that says how to finish a write or where a kept file
/// is.
pub(crate) struct WriteStore {
    path: PathBuf,
    lock: Mutex<()>,
}

impl WriteStore {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    fn read(&self) -> io::Result<Vec<pubs::WriteRecord>> {
        match std::fs::read(&self.path) {
            Ok(bytes) if bytes.iter().all(u8::is_ascii_whitespace) => Ok(Vec::new()),
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    fn write(&self, records: &[pubs::WriteRecord]) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(records).map_err(io::Error::other)?;
        if let Some(folder) = self.path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        atomic_write_private_io(
            &self.path,
            &bytes,
            "the records of kept and unfinished files",
        )
    }

    fn held(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl pubs::WriteJournal for WriteStore {
    fn save(&self, record: &pubs::WriteRecord) -> io::Result<()> {
        let _held = self.held();
        let mut records = self.read()?;
        records.retain(|r| r.id() != record.id());
        records.push(record.clone());
        self.write(&records)
    }

    fn remove(&self, id: &str) -> io::Result<()> {
        let _held = self.held();
        let mut records = self.read()?;
        records.retain(|r| r.id() != id);
        self.write(&records)
    }

    fn records(&self) -> io::Result<Vec<pubs::WriteRecord>> {
        let _held = self.held();
        self.read()
    }
}

// ============================================================
// Where kept files go
// ============================================================

/// The hidden folder a library's replaced files are kept in, and what to
/// tell the person about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HoldWhere {
    pub folder: PathBuf,
    /// Inside a library that a sync service watches (the folder is marked not
    /// to sync, which only iCloud honours).
    pub inside_synced_library: bool,
    /// One plain sentence for the activity log, empty when nothing needs
    /// saying.
    pub note: String,
}

impl HoldWhere {
    /// Works out the folder with the facts passed in (`same_volume` judges by
    /// the drives' own identity, never by path text).
    pub(crate) fn choose(
        library: &Path,
        app_data: &Path,
        same_volume: impl Fn(&Path, &Path) -> bool,
    ) -> Self {
        let place = StagingPlace::choose(library, app_data, same_volume);
        Self {
            folder: place.held_dir,
            inside_synced_library: place.kind == PlaceKind::InsideLibrary && place.synced.is_some(),
            note: place.note,
        }
    }

    /// The same, asking the real drives.
    pub(crate) fn for_library(library: &Path, app_data: &Path) -> Self {
        Self::choose(library, app_data, same_drive)
    }

    /// Creates the folder with its marker files (so a media server skips it)
    /// before anything is put there.
    pub(crate) fn make(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.folder)
            .map_err(|e| format!("could not create {}: {e}", self.folder.display()))?;
        write_markers(&self.folder)
    }

    pub(crate) fn as_core(&self) -> pubs::HoldPlace {
        let mut place = pubs::HoldPlace::new(&self.folder);
        place.inside_synced_library = self.inside_synced_library;
        place
    }
}

/// Whether two existing paths are on one drive.
pub(crate) fn same_drive(a: &Path, b: &Path) -> bool {
    match (pubs::identity_at(a), pubs::identity_at(b)) {
        (Ok(x), Ok(y)) => x.0 == y.0,
        _ => false,
    }
}

// ============================================================
// Replacing one file and keeping the old one
// ============================================================

/// Why a file was not replaced. The old file is exactly where it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NotReplaced {
    /// Plain words for why.
    pub why: String,
    /// True only when it is certain the old file is exactly as it was. After
    /// a failure part-way (the name taken meanwhile, an old copy that could
    /// not be put back, or anything this code does not know) it is false.
    pub unchanged: bool,
}

impl NotReplaced {
    /// A failure before anything was touched.
    fn untouched(why: String) -> Self {
        Self {
            why,
            unchanged: true,
        }
    }
}

/// What the person chose, and where things live.
pub(crate) struct Keeping<'a> {
    pub store: &'a WriteStore,
    pub place: &'a HoldWhere,
}

/// Writes `bytes` as the new content of `target`, which already exists, after
/// the old file has been given a name in the hidden folder.
///
/// The new content is first written to a temporary name beside `target`; the
/// library then swaps it in. The old file is left alone — and nothing is
/// written — whenever anything is unsure: no hidden folder, a file with
/// several names it cannot account for, a file that is only a placeholder for
/// an online copy, a full drive.
pub(crate) fn replace_keeping_old(
    keeping: &Keeping<'_>,
    target: &Path,
    bytes: &[u8],
) -> Result<Option<pubs::HeldFile>, NotReplaced> {
    keeping.place.make().map_err(NotReplaced::untouched)?;
    let folder = target.parent().unwrap_or(Path::new("."));
    let temp = write_new_copy(folder, target, bytes)
        .map_err(|e| NotReplaced::untouched(format!("could not write: {e}")))?;
    let hold_place = {
        let place = keeping.place.as_core();
        move |_: &Path| Some(place.clone())
    };
    let mut settings = pubs::PublishSettings::default();
    settings.journal = Some(keeping.store);
    settings.overwrite = true;
    settings.hold_place = Some(&hold_place);
    let result = pubs::replace_and_hold(
        &temp,
        target,
        &pubs::Verdict::Passed,
        &meedya_core::metadata::SaveSettings::default(),
        &settings,
    );
    match result {
        Ok(replaced) => Ok(replaced.held),
        Err(e) => {
            // Where the shared library says everything is kept (the name was
            // taken meanwhile, or the original could not be put back), the
            // new file under its temporary name is part of that: it stays.
            // Otherwise nothing was replaced, so take the temporary away.
            let kept = keeps_the_new_copy(&e);
            if !kept {
                let _ = std::fs::remove_file(&temp);
            }
            let mut why = e.to_string();
            if kept {
                // The hidden file stays, so say where it is (#1626 item 3).
                why.push_str(&format!("; the new copy is kept as {}", temp.display()));
            }
            Err(NotReplaced {
                why,
                unchanged: left_untouched(&e),
            })
        }
    }
}

/// Whether this failure is one the shared library reports before it has
/// touched the old file. Anything else, including a failure kind added later,
/// counts as "may have changed".
fn left_untouched(e: &pubs::HoldError) -> bool {
    matches!(
        e,
        pubs::HoldError::NotChecked
            | pubs::HoldError::OverwriteOff
            | pubs::HoldError::NoHoldPlace { .. }
            | pubs::HoldError::CloudOnly { .. }
            | pubs::HoldError::Refused { .. }
            | pubs::HoldError::NotEnoughSpace { .. }
            | pubs::HoldError::CopyDiffers { .. }
            | pubs::HoldError::Cancelled { .. }
    )
}

/// The sentence for a person when a replacement did not happen.
fn not_replaced_sentence(target: &Path, failure: &NotReplaced) -> String {
    if failure.unchanged {
        format!(
            "the old copy could not be kept, so {} was left as it was: {}",
            target.display(),
            failure.why
        )
    } else {
        format!(
            "{} may not be as it was ({}); nothing was deleted, and MeedyaDL checks it again the next time it starts",
            target.display(),
            failure.why
        )
    }
}

/// Whether the shared library keeps the new file in this failure (its rule K5:
/// everything is kept).
fn keeps_the_new_copy(e: &pubs::HoldError) -> bool {
    matches!(
        e,
        pubs::HoldError::NameTakenMeanwhile { .. } | pubs::HoldError::LeftHeld { .. }
    )
}

/// A stable hash (FNV-1a) of a file name, as the shared library makes it for
/// its temporary names.
fn name_hash(name: &std::ffi::OsStr) -> u64 {
    name.as_encoded_bytes()
        .iter()
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        })
}

/// Writes `bytes` beside `target` under one of the shared library's own
/// temporary names (`.meedya-new-<16 hex>-<6>.tmp`), so a crash leaves a
/// file its clean-up and its start-up recovery recognise, never a stray name
/// that a sync program might upload.
fn write_new_copy(folder: &Path, target: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    use std::io::Write as _;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let original = target.file_name().unwrap_or(std::ffi::OsStr::new("file"));
    let prefix = format!(".meedya-new-{:016x}-", name_hash(original));
    let mut seed = u64::from(std::process::id())
        ^ std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
    for _ in 0..32 {
        seed = seed
            .wrapping_add(COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let random: String = (0..6)
            .map(|n| CHARS[((seed >> (n * 8 + 16)) % CHARS.len() as u64) as usize] as char)
            .collect();
        let path = folder.join(format!("{prefix}{random}.tmp"));
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let written = file.write_all(bytes).and_then(|()| file.sync_all());
        if let Err(e) = written {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(e);
        }
        return Ok(path);
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free temporary name",
    ))
}

// ============================================================
// The running app's settings
// ============================================================

static APP: OnceLock<AppHandle> = OnceLock::new();

/// Remembers the app, for the two replacement sites that have no handle.
pub(crate) fn start(app: &AppHandle) {
    let first = APP.set(app.clone()).is_ok();
    if first {
        // Files whose days are up also go to the Trash while the app stays
        // open (the start-up pass alone would wait for the next launch).
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let mut tick = tokio::time::interval(EXPIRY_EVERY);
            // The first tick fires at once and is skipped: the start-up pass is
            // run separately, so this loop only covers the time the app stays open.
            tick.tick().await;
            loop {
                tick.tick().await;
                let stopping = app
                    .try_state::<crate::services::download_queue::ShutdownSignal>()
                    .is_some_and(|s| s.is_triggered());
                if stopping {
                    break;
                }
                let app = app.clone();
                let _ = tokio::task::spawn_blocking(move || expire_at_start(&app)).await;
            }
        });
    }
}

/// How often the app looks for kept files whose days are up while it runs.
const EXPIRY_EVERY: std::time::Duration = std::time::Duration::from_secs(3600);

/// The store the running app uses.
pub(crate) fn store(app: &AppHandle) -> &'static WriteStore {
    static STORE: OnceLock<WriteStore> = OnceLock::new();
    STORE.get_or_init(|| {
        WriteStore::new(
            crate::utils::platform::get_app_data_dir(app)
                .join("saving")
                .join(RECORDS_FILE),
        )
    })
}

/// What start-up recovery is given besides the store: nothing is replaced,
/// nothing is held, only what the records ask to be finished or undone.
pub(crate) fn recovery_settings(store: &WriteStore) -> pubs::PublishSettings<'_> {
    let mut settings = pubs::PublishSettings::default();
    settings.journal = Some(store);
    settings
}

/// Plain sentences for what recovery found that a person should know about
/// (nothing for the ordinary "finished it" and "nothing to do" answers).
pub(crate) fn recovery_lines(report: &pubs::RecoveryReport) -> Vec<String> {
    use pubs::{HoldRecovery as H, PublishRecovery as P, Recovery as R};
    let mut lines = Vec::new();
    for p in &report.publishes {
        match p {
            P::NameTaken { final_name, temp } => lines.push(format!(
                "A file MeedyaDL was moving into your library could not take its name because another file now has it. Both are kept: the new one is at {}, and {} was not changed.",
                temp.display(),
                final_name.display()
            )),
            P::TempChanged { temp } => lines.push(format!(
                "A file MeedyaDL was moving into your library has changed since, so it was left alone at {}.",
                temp.display()
            )),
            P::Failed { final_name, why } => lines.push(format!(
                "A file MeedyaDL was moving into your library as {} could not be finished yet ({why}). It will be tried again at the next start.",
                final_name.display()
            )),
            _ => {}
        }
    }
    for r in &report.reservations {
        match r {
            R::PlaceholderNeedsPerson { final_name, .. } => lines.push(format!(
                "An empty file stands at {}. MeedyaDL cannot tell whether it made it, so it was left in place and the new file kept beside it.",
                final_name.display()
            )),
            R::NameTakenByOthers { final_name, .. } => lines.push(format!(
                "Another program changed {} while MeedyaDL was moving a file there, so both were kept.",
                final_name.display()
            )),
            _ => {}
        }
    }
    for h in &report.holds {
        if let H::KeptEverything {
            final_name,
            hold_name,
            why,
        } = h
        {
            lines.push(format!(
                "MeedyaDL was replacing {} when it stopped, and what is on disk does not show how far it got ({why}). Everything was kept; the old copy is at {}.",
                final_name.display(),
                hold_name.display()
            ));
        }
    }
    if report.unknown_records > 0 {
        lines.push(format!(
            "{} record(s) of moved or kept files were written by a newer MeedyaDL and were left as they are.",
            report.unknown_records
        ));
    }
    lines
}

/// The library folder a kept file's hidden folder belongs with: the saved
/// download folder, else the usual Music folder.
fn library_of(app: &AppHandle) -> Option<PathBuf> {
    let settings = crate::services::download_queue::load_settings_for_queue(app);
    let folder = if settings.output_path.trim().is_empty() {
        crate::services::config_service::get_default_output_path().ok()?
    } else {
        settings.output_path
    };
    Some(PathBuf::from(folder))
}

/// Whether `target` is in a folder where a download is still being put
/// together (or in the kept-files folder): anywhere under one of MeedyaDL's
/// working folders, or under the staging folder in the app's own data folder
/// (used when the library is synced). Nothing there is the person's own copy,
/// so there is no old version worth keeping (#1448).
fn inside_working_folder(target: &Path, app_data: &Path) -> bool {
    target
        .components()
        .any(|c| is_working_folder(c.as_os_str()))
        || target.starts_with(app_data.join("staging"))
}

/// Replaces `target` (which may or may not exist) with `bytes`.
///
/// - Keeping off, `target` not there yet, or `target` inside a working
///   folder: `fallback` writes it as it always did.
/// - Keeping on and `target` there: the old file is kept in the hidden
///   folder. If it cannot be kept the file is NOT replaced and the reason is
///   returned (changing nothing is the safe answer).
pub(crate) fn write_or_replace(
    target: &Path,
    bytes: &[u8],
    fallback: impl FnOnce(&Path, &[u8]) -> Result<(), String>,
) -> Result<(), String> {
    let Some(app) = APP.get() else {
        return fallback(target, bytes);
    };
    let settings = crate::services::download_queue::load_settings_for_queue(app);
    if !settings.hold_replaced_files
        || target.symlink_metadata().is_err()
        || inside_working_folder(target, &crate::utils::platform::get_app_data_dir(app))
    {
        return fallback(target, bytes);
    }
    let Some(library) = library_of(app) else {
        return Err("the music folder could not be found, so the old copy was not kept".into());
    };
    let app_data = crate::utils::platform::get_app_data_dir(app);
    let place = HoldWhere::for_library(&library, &app_data);
    let keeping = Keeping {
        store: store(app),
        place: &place,
    };
    match replace_keeping_old(&keeping, target, bytes) {
        Ok(held) => {
            if held.is_some() && !place.note.is_empty() {
                log::info!("{}", place.note);
            }
            Ok(())
        }
        Err(failure) => Err(not_replaced_sentence(target, &failure)),
    }
}

// ============================================================
// The list on the Settings screen, and expiry
// ============================================================

/// One kept file, as the Settings screen shows it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct KeptFile {
    /// Names the file to Put back and Delete now.
    pub id: String,
    /// The file's own name.
    pub name: String,
    /// The folder it was in.
    pub folder: String,
    /// Seconds since 1 January 1970: when the old copy was set aside.
    pub kept_at: i64,
    /// Seconds since 1 January 1970: when it goes to the Trash.
    pub goes_to_trash_at: i64,
}

/// The kept files in `store`, newest first. A hold whose replacement never
/// finished is not listed (it never expires and the start-up recovery deals
/// with it).
pub(crate) fn list_in(store: &WriteStore, hold_days: u32) -> io::Result<Vec<KeptFile>> {
    use pubs::WriteJournal as _;
    let mut kept: Vec<KeptFile> = store
        .records()?
        .into_iter()
        .filter_map(|r| match r {
            pubs::WriteRecord::Held(h) => Some(KeptFile {
                id: h.id,
                name: h
                    .original_name
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                folder: h
                    .original_name
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                kept_at: h.completed_at,
                goes_to_trash_at: h.completed_at.saturating_add(i64::from(hold_days) * 86_400),
            }),
            _ => None,
        })
        .collect();
    kept.sort_by_key(|k| std::cmp::Reverse(k.kept_at));
    Ok(kept)
}

/// Moves every kept file whose days are up to the Trash, after confirming
/// the new file is still there unchanged. A file that cannot be moved to the
/// Trash is kept and tried again at the next start.
pub(crate) fn expire_in(
    store: &WriteStore,
    now: i64,
    hold_days: u32,
    settings: &pubs::ExpirySettings<'_>,
) -> io::Result<pubs::ExpiryReport> {
    let confirm = |held: &pubs::HeldRecord| {
        if pubs::new_file_unchanged(held) {
            pubs::Confirmed::Yes
        } else {
            pubs::Confirmed::No {
                why: "the new file is not there, or is not the same as when it was kept".into(),
            }
        }
    };
    pubs::expire_holds(
        store,
        now,
        std::time::Duration::from_secs(u64::from(hold_days) * 86_400),
        &confirm,
        settings,
    )
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// The kept files, for the Settings screen.
pub(crate) fn list(app: &AppHandle) -> Result<Vec<KeptFile>, String> {
    let days = crate::services::download_queue::load_settings_for_queue(app).hold_days;
    list_in(store(app), days).map_err(|e| format!("the list of kept files could not be read: {e}"))
}

/// Puts a kept file back where it was (beside the file now there, under the
/// next free number, if the name has been taken).
pub(crate) fn put_back(app: &AppHandle, id: &str) -> Result<String, String> {
    let settings = pubs::PublishSettings::default();
    pubs::put_back(id, store(app), &settings)
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| format!("the file could not be put back: {e}"))
}

/// Deletes a kept file now (the person's own choice).
pub(crate) fn delete_now(app: &AppHandle, id: &str) -> Result<(), String> {
    match pubs::delete_held_now(id, store(app)) {
        Ok(true) => Ok(()),
        Ok(false) => Err("that file is no longer in the list".into()),
        Err(e) => Err(format!("the file could not be deleted: {e}")),
    }
}

/// At start: sends the files whose days are up to the Trash, and says so in
/// the activity log. Runs whether or not keeping is switched on (files kept
/// earlier still expire).
pub(crate) fn expire_at_start(app: &AppHandle) {
    let days = crate::services::download_queue::load_settings_for_queue(app).hold_days;
    match expire_in(
        store(app),
        unix_now(),
        days,
        &pubs::ExpirySettings::default(),
    ) {
        Ok(report) => {
            if !report.trashed.is_empty() {
                crate::utils::activity_log::emit_app_log(
                    app,
                    &format!(
                        "{} old cop{} MeedyaDL had replaced {} moved to the Trash after {days} days.",
                        report.trashed.len(),
                        if report.trashed.len() == 1 { "y" } else { "ies" },
                        if report.trashed.len() == 1 { "was" } else { "were" },
                    ),
                );
            }
            for kept in &report.kept {
                log::warn!(
                    "A kept file could not go to the Trash yet ({:?}): {}",
                    kept.why,
                    kept.hold_name.display()
                );
            }
        }
        Err(e) => log::warn!("Could not look for kept files whose days are up: {e}"),
    }
}

#[cfg(test)]
mod tests;
