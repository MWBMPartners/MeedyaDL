// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Download history service.
// ==========================
//
// Provides persistent download history stored as a JSON file in the
// app data directory (`{app_data_dir}/history.json`). Each completed
// or terminally failed download is recorded as a `HistoryEntry`.
//
// Design decisions:
//   - JSON file (not SQLite) for consistency with `queue.json` and to
//     avoid adding a new dependency (tauri-plugin-sql).
//   - Maximum 1000 entries; oldest are trimmed on save.
//   - All entries are loaded into memory; filtering is done in Rust
//     (no pagination needed for 1000 entries).
//   - Clone-then-release pattern for Mutex-free file I/O (no shared
//     state needed -- the file is the source of truth).

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

/// Maximum number of history entries retained on disk.
/// When this limit is exceeded, the oldest entries are trimmed.
const MAX_HISTORY_ENTRIES: usize = 1000;

/// Turns a link into the form used to spot repeats in the history. It reuses the
/// queue's `normalize_url_for_dedup`, so the two lists agree about what counts as
/// the same link.
fn normalize_url_for_history_dedup(url: &str) -> String {
    crate::services::download_queue::normalize_url_for_dedup(url)
}

// ============================================================
// Data model
// ============================================================

/// A single download history entry.
///
/// Recorded after a download reaches a terminal state (success or
/// failure). Contains enough metadata to identify the download and
/// its outcome without storing the full queue item state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Unique identifier (UUID v4).
    pub id: String,
    /// The Apple Music URL that was downloaded.
    pub url: String,
    /// Track or album title (if known from GAMDL output).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Artist name (if known).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    /// Album name (if known).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    /// Audio codec used (e.g., "alac", "aac", "atmos").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    /// Absolute path to the output file or directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    /// ISO 8601 timestamp when the download was queued.
    pub started_at: String,
    /// ISO 8601 timestamp when the download completed or failed.
    pub completed_at: String,
    /// Outcome: `"success"` or `"failed"`.
    pub status: String,
    /// Error message (only for failed downloads).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
}

// ============================================================
// File I/O helpers
// ============================================================

/// Returns the path to the history JSON file.
fn history_path(app: &AppHandle) -> std::path::PathBuf {
    crate::utils::platform::get_app_data_dir(app).join("history.json")
}

/// Loads all history entries from disk.
///
/// Returns an empty `Vec` on missing or invalid file (graceful
/// degradation for first run or file corruption).
fn load_history_from_disk(app: &AppHandle) -> Vec<HistoryEntry> {
    let path = history_path(app);
    std::fs::read_to_string(&path).map_or_else(
        |_| vec![],
        |json| match serde_json::from_str::<Vec<HistoryEntry>>(&json) {
            Ok(entries) => {
                let original_len = entries.len();
                let entries = dedupe_history_entries(entries);
                if entries.len() != original_len {
                    log::info!(
                        "Cleaned up {} duplicate history {}",
                        original_len - entries.len(),
                        if original_len - entries.len() == 1 {
                            "entry"
                        } else {
                            "entries"
                        }
                    );
                    save_history_to_disk(app, &entries);
                }
                entries
            }
            Err(e) => {
                // Do NOT quietly carry on with an empty history (#1156).
                //
                // This used to log at debug level — which most people never
                // see — and return nothing. From the outside that looks
                // exactly like every download you have ever made vanishing.
                //
                // Worse, nothing was said, so the next save wrote a fresh file
                // over the unreadable one and the contents were gone for good.
                // Moving it aside first means it can still be recovered, and
                // the message below means the person knows to look.
                log::warn!("could not read history.json: {e}");
                let kept = crate::utils::damaged_file::preserve_damaged_file(&path);
                crate::utils::damaged_file::report_damaged_file(
                    app,
                    "download history",
                    kept.as_deref(),
                    "Your history will look empty until it is restored.",
                );
                vec![]
            }
        },
    )
}

/// Writes the history entries to disk as a JSON array.
///
/// Migrated to the shared `utils::atomic_write::atomic_write_json`
/// helper (#716/8, v1.0.4 prep). This is a small **durability
/// upgrade** over the pre-migration code: the previous implementation
/// did a non-atomic `fs::write`, which on crash / power-loss could
/// leave a truncated history.json that the load path would refuse to
/// parse (and silently start with an empty history). The new helper
/// uses the canonical write-tmp + rename pattern that's atomic on
/// APFS / ext4 / NTFS — either the old history is intact or the new
/// one is fully written.
fn save_history_to_disk(app: &AppHandle, entries: &[HistoryEntry]) {
    let path = history_path(app);
    if let Err(e) = crate::utils::atomic_write::atomic_write_json(&path, entries, "history") {
        log::warn!("{e}");
    }

    // Restrict history.json to owner-only read/write on Unix — entries
    // include per-download file paths, so it shouldn't be world-readable
    // (mirrors the settings.json 0600 hardening, #459).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)) {
            log::debug!("Failed to set history.json permissions: {e}");
        }
    }
}

/// Keeps one entry per link, the most recently completed one, newest first.
///
/// Sorting first means `retain` meets the newest entry of each link first;
/// `HashSet::insert` returns `false` for a link already seen, so older repeats
/// are dropped.
///
/// See: https://doc.rust-lang.org/std/collections/struct.HashSet.html#method.insert
fn dedupe_history_entries(mut entries: Vec<HistoryEntry>) -> Vec<HistoryEntry> {
    entries.sort_by(|a, b| b.completed_at.cmp(&a.completed_at));

    let mut seen = std::collections::HashSet::new();
    entries.retain(|entry| seen.insert(normalize_url_for_history_dedup(&entry.url)));
    entries
}

/// Held over every read-change-write of the history file, so that bringing a
/// published download's path up to date cannot drop another writer's change.
static HISTORY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn hold_history() -> std::sync::MutexGuard<'static, ()> {
    // The write is atomic, so the lock is still good after a panic.
    HISTORY_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Points the entry `id` at `new`, but only while it names no path or one
/// inside `was_under` (the working folder the files were published from).
/// Only that one field changes; fields this build does not know are kept. An
/// entry that is gone is left gone. Safe to repeat.
///
/// # Errors
///
/// The history cannot be read or written. It is then left exactly as it is
/// (never moved aside and replaced from here).
pub(crate) fn set_file_path(
    data_dir: &std::path::Path,
    id: &str,
    was_under: &std::path::Path,
    new: &std::path::Path,
) -> Result<(), String> {
    let _held = hold_history();
    let fail = |e: String| format!("Could not update the download history: {e}");
    let path = data_dir.join("history.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(fail(e.to_string())),
    };
    serde_json::from_str::<Vec<HistoryEntry>>(&text).map_err(|e| fail(e.to_string()))?;
    let mut entries: Vec<serde_json::Value> =
        serde_json::from_str(&text).map_err(|e| fail(e.to_string()))?;
    let new = new.to_string_lossy();
    let mut any = false;
    for entry in &mut entries {
        let ours = entry["id"].as_str() == Some(id)
            && entry["file_path"]
                .as_str()
                .is_none_or(|p| std::path::Path::new(p).starts_with(was_under));
        if ours && entry["file_path"].as_str() != Some(&*new) {
            entry["file_path"] = new.clone().into_owned().into();
            any = true;
        }
    }
    if !any {
        return Ok(());
    }
    let bytes = serde_json::to_vec_pretty(&entries).map_err(|e| fail(e.to_string()))?;
    crate::utils::atomic_write::atomic_write_private(&path, &bytes, "history")
}

// ============================================================
// Public API
// ============================================================

/// Returns all history entries, sorted newest first.
pub fn list_history(app: &AppHandle) -> Vec<HistoryEntry> {
    let _held = hold_history();
    let mut entries = load_history_from_disk(app);
    // Sort by completed_at descending (newest first)
    entries.sort_by(|a, b| b.completed_at.cmp(&a.completed_at));
    entries
}

/// Turns the failed entry for `url` into a success, when it failed only
/// because its files were damaged. Returns whether anything changed.
fn mark_repaired_in(entries: &mut [HistoryEntry], url: &str) -> bool {
    let url = normalize_url_for_history_dedup(url);
    let mut changed = false;
    for entry in entries {
        if entry.status == "failed"
            && entry
                .error_message
                .as_deref()
                .is_some_and(|e| e.starts_with(crate::services::download_check::ALL_FAILED_PREFIX))
            && normalize_url_for_history_dedup(&entry.url) == url
        {
            entry.status = "success".to_string();
            entry.error_message = None;
            changed = true;
        }
    }
    changed
}

/// Finds the entry that says `url` was downloaded: only a success counts, so
/// a download that failed its file check is not "already downloaded" (#1583).
pub fn previous_success<'a>(entries: &'a [HistoryEntry], url: &str) -> Option<&'a HistoryEntry> {
    let url = normalize_url_for_history_dedup(url);
    entries
        .iter()
        .find(|e| e.status == "success" && normalize_url_for_history_dedup(&e.url) == url)
}

/// True when History knows `url` only as a download that failed its file
/// check (the entry's message starts with `ALL_FAILED_PREFIX`), so the
/// download index must not call it already downloaded. Links are compared
/// in their normalised form, as History's own repeat check does. A link History has never heard of,
/// or one that failed for another reason, is not counted (#1583).
pub fn is_known_only_as_failed(entries: &[HistoryEntry], url: &str) -> bool {
    let url = normalize_url_for_history_dedup(url);
    let mut seen = false;
    for entry in entries
        .iter()
        .filter(|e| normalize_url_for_history_dedup(&e.url) == url)
    {
        if entry.status == "success" {
            return false;
        }
        if entry.status == "failed"
            && entry
                .error_message
                .as_deref()
                .is_some_and(|m| m.starts_with(crate::services::download_check::ALL_FAILED_PREFIX))
        {
            seen = true;
        }
    }
    seen
}

/// Turns the success entry with this `id` into a failed one, because every
/// file of that download failed its check. Only that entry changes: a newer
/// success for the same link is left alone. The message must start with
/// `ALL_FAILED_PREFIX`, which is how a later repair finds the entry again.
/// Returns whether anything changed.
fn mark_check_failed_in(entries: &mut [HistoryEntry], id: &str, message: &str) -> bool {
    let mut changed = false;
    for entry in entries {
        if entry.status == "success" && entry.id == id {
            entry.status = "failed".to_string();
            entry.error_message = Some(message.to_string());
            changed = true;
        }
    }
    changed
}

/// Records in History that a download failed its file check (D-123, #1583).
///
/// Known limit: it runs only when the item fails. If MeedyaDL quits between
/// the success entry being written and this call, History keeps showing
/// success. Marking by link at start-up was rejected because it could turn a
/// later good download of the same link to failed for ever.
pub fn mark_check_failed(app: &AppHandle, id: &str, message: &str) {
    let _held = hold_history();
    let mut entries = load_history_from_disk(app);
    if mark_check_failed_in(&mut entries, id, message) {
        save_history_to_disk(app, &entries);
    }
}

/// Records in History that a failed download's damaged files were repaired.
pub fn mark_repaired(app: &AppHandle, url: &str) {
    let _held = hold_history();
    let mut entries = load_history_from_disk(app);
    if mark_repaired_in(&mut entries, url) {
        save_history_to_disk(app, &entries);
    }
}

/// Appends a new entry to the history file.
///
/// If the total number of entries exceeds `MAX_HISTORY_ENTRIES`, the
/// oldest entries are trimmed to stay within the limit.
pub fn save_history_entry(app: &AppHandle, entry: HistoryEntry) {
    let _held = hold_history();
    let mut entries = load_history_from_disk(app);
    let incoming_url = normalize_url_for_history_dedup(&entry.url);
    entries.retain(|existing| normalize_url_for_history_dedup(&existing.url) != incoming_url);
    entries.push(entry);

    // Sort newest first, then trim to the limit
    entries.sort_by(|a, b| b.completed_at.cmp(&a.completed_at));
    entries.truncate(MAX_HISTORY_ENTRIES);

    save_history_to_disk(app, &entries);
}

/// Removes any history rows whose URL matches one of the supplied URLs.
///
/// Used when a history row is retried/requeued: the fresh queue attempt
/// becomes the live source of truth, and the new terminal result will write
/// back a single replacement history row when it finishes.
pub fn remove_entries_for_urls(app: &AppHandle, urls: &[String]) {
    if urls.is_empty() {
        return;
    }
    let _held = hold_history();

    let incoming: std::collections::HashSet<String> = urls
        .iter()
        .map(|url| normalize_url_for_history_dedup(url))
        .collect();
    let mut entries = load_history_from_disk(app);
    let original_len = entries.len();
    entries.retain(|entry| !incoming.contains(&normalize_url_for_history_dedup(&entry.url)));

    if entries.len() != original_len {
        save_history_to_disk(app, &entries);
    }
}

/// Compacts history on startup after upgrades that may have produced
/// duplicate rows in earlier versions.
pub fn cleanup_duplicate_entries(app: &AppHandle) {
    let _held = hold_history();
    let _ = load_history_from_disk(app);
}

/// Removes a single history entry by its ID.
///
/// Returns `true` if an entry matched and was removed, `false` if no entry
/// with the given ID was found (the file is left untouched in the latter
/// case to avoid an unnecessary disk write).
pub fn delete_entry(app: &AppHandle, id: &str) -> bool {
    let _held = hold_history();
    let mut entries = load_history_from_disk(app);
    let original_len = entries.len();
    entries.retain(|entry| entry.id != id);

    if entries.len() != original_len {
        save_history_to_disk(app, &entries);
        true
    } else {
        false
    }
}

/// Deletes all history entries.
pub fn clear_history(app: &AppHandle) {
    let _held = hold_history();
    let path = history_path(app);
    if let Err(e) = std::fs::remove_file(&path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            log::warn!("Failed to remove history.json: {e}");
        }
    }
}

/// Searches history entries by a case-insensitive substring match
/// on the title, artist, album, and URL fields.
///
/// Returns matching entries sorted newest first.
pub fn search_history(app: &AppHandle, query: &str) -> Vec<HistoryEntry> {
    let _held = hold_history();
    let query_lower = query.to_lowercase();
    let entries = load_history_from_disk(app);

    let mut results: Vec<HistoryEntry> = entries
        .into_iter()
        .filter(|e| {
            e.url.to_lowercase().contains(&query_lower)
                || e.title
                    .as_deref()
                    .is_some_and(|t| t.to_lowercase().contains(&query_lower))
                || e.artist
                    .as_deref()
                    .is_some_and(|a| a.to_lowercase().contains(&query_lower))
                || e.album
                    .as_deref()
                    .is_some_and(|a| a.to_lowercase().contains(&query_lower))
        })
        .collect();

    results.sort_by(|a, b| b.completed_at.cmp(&a.completed_at));
    results
}

// ============================================================
// Unit tests
// ============================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_check_turns_success_to_failed_and_a_repair_turns_it_back() {
        let prefix = crate::services::download_check::ALL_FAILED_PREFIX;
        let ok = make_entry("one", "success");
        let link = ok.url.clone();
        let id = ok.id.clone();
        let mut entries = vec![ok, make_entry("two", "success")];
        let message = format!("{prefix}1 file(s)");
        assert!(mark_check_failed_in(&mut entries, &id, &message));
        assert_eq!(entries[0].status, "failed");
        assert_eq!(entries[0].error_message.as_deref(), Some(message.as_str()));
        // Other links are untouched, and it is not done twice.
        assert_eq!(entries[1].status, "success");
        assert!(!mark_check_failed_in(&mut entries, &id, &message));
        // The repair step finds it again and turns it back.
        assert!(mark_repaired_in(&mut entries, &link));
        assert_eq!(entries[0].status, "success");
    }

    #[test]
    fn a_check_failed_entry_is_not_already_downloaded() {
        let ok = make_entry("one", "success");
        let link = ok.url.clone();
        let id = ok.id.clone();
        let mut entries = vec![ok];
        assert!(previous_success(&entries, &link).is_some());
        mark_check_failed_in(&mut entries, &id, "All files failed their check: x");
        assert!(previous_success(&entries, &link).is_none());
    }

    #[test]
    fn a_newer_success_for_the_same_link_is_not_flipped() {
        let old = make_entry("one", "success");
        let mut newer = make_entry("one again", "success");
        newer.url = old.url.clone();
        let old_id = old.id.clone();
        let mut entries = vec![old, newer];
        assert!(mark_check_failed_in(
            &mut entries,
            &old_id,
            "All files failed their check: x"
        ));
        assert_eq!(entries[0].status, "failed");
        assert_eq!(entries[1].status, "success");
    }

    #[test]
    fn two_forms_of_the_same_link_agree() {
        let mut failed = make_entry("one", "failed");
        failed.url = "https://music.apple.com/gb/album/x/1?i=2".to_string();
        failed.error_message = Some(format!(
            "{}x",
            crate::services::download_check::ALL_FAILED_PREFIX
        ));
        let other_form = "https://MUSIC.apple.com/gb/album/x/1/?i=2&utm=a#top";
        let entries = vec![failed];
        assert!(is_known_only_as_failed(&entries, other_form));

        let mut ok = make_entry("two", "success");
        ok.url = "https://music.apple.com/gb/album/y/9".to_string();
        let entries = vec![ok];
        assert!(previous_success(&entries, "https://MUSIC.apple.com/gb/album/y/9/?x=1").is_some());
    }

    #[test]
    fn a_link_known_only_as_failed_is_not_trusted_from_the_index() {
        let mut failed = make_entry("one", "failed");
        failed.error_message = Some(format!(
            "{}x",
            crate::services::download_check::ALL_FAILED_PREFIX
        ));
        let link = failed.url.clone();
        let mut network = make_entry("three", "failed");
        network.error_message = Some("the network went away".to_string());
        let network_link = network.url.clone();
        let ok = make_entry("two", "success");
        let ok_link = ok.url.clone();
        let entries = vec![failed, ok, network];
        assert!(is_known_only_as_failed(&entries, &link));
        assert!(!is_known_only_as_failed(&entries, &ok_link));
        assert!(!is_known_only_as_failed(&entries, &network_link));
        assert!(!is_known_only_as_failed(&entries, "https://never.seen/x"));
    }

    #[test]
    fn only_a_failed_by_check_entry_of_that_link_becomes_a_success() {
        let prefix = crate::services::download_check::ALL_FAILED_PREFIX;
        let mut by_check = make_entry("one", "failed");
        by_check.error_message = Some(format!("{prefix}1 file(s)"));
        let mut other = make_entry("two", "failed");
        other.error_message = Some("the network went away".to_string());
        let link = by_check.url.clone();
        let other_link = other.url.clone();
        let mut entries = vec![by_check, other, make_entry("three", "success")];
        assert!(!mark_repaired_in(&mut entries, &other_link));
        assert!(mark_repaired_in(&mut entries, &link));
        assert_eq!(entries[0].status, "success");
        assert_eq!(entries[0].error_message, None);
        assert_eq!(entries[1].status, "failed");
        assert!(!mark_repaired_in(&mut entries, &link));
    }

    /// Creates a test `HistoryEntry` with the given title and status.
    fn make_entry(title: &str, status: &str) -> HistoryEntry {
        HistoryEntry {
            id: uuid::Uuid::new_v4().to_string(),
            url: format!("https://music.apple.com/us/album/{title}/123"),
            title: Some(title.to_string()),
            artist: Some("Test Artist".to_string()),
            album: Some("Test Album".to_string()),
            codec: Some("alac".to_string()),
            file_path: None,
            started_at: crate::utils::time_compat::now_rfc3339(),
            completed_at: crate::utils::time_compat::now_rfc3339(),
            status: status.to_string(),
            error_message: None,
        }
    }

    #[test]
    fn max_entries_constant_is_reasonable() {
        assert_eq!(MAX_HISTORY_ENTRIES, 1000);
    }

    #[test]
    fn history_entry_serialization_roundtrip() {
        let entry = make_entry("Test Song", "success");
        let json = serde_json::to_string(&entry).expect("serialize");
        let deserialized: HistoryEntry = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(deserialized.id, entry.id);
        assert_eq!(deserialized.url, entry.url);
        assert_eq!(deserialized.title, entry.title);
        assert_eq!(deserialized.status, entry.status);
    }

    #[test]
    fn optional_fields_can_be_omitted() {
        let json = r#"{
            "id": "test-id",
            "url": "https://example.com",
            "started_at": "2024-01-01T00:00:00Z",
            "completed_at": "2024-01-01T00:01:00Z",
            "status": "success"
        }"#;
        let entry: HistoryEntry = serde_json::from_str(json).expect("deserialize");
        assert!(entry.title.is_none());
        assert!(entry.artist.is_none());
        assert!(entry.album.is_none());
        assert!(entry.codec.is_none());
        assert!(entry.file_path.is_none());
        assert!(entry.error_message.is_none());
    }

    #[test]
    fn dedupe_history_entries_keeps_newest_matching_url() {
        let mut older = make_entry("Older", "failed");
        older.url = "https://music.apple.com/us/album/test/123?ls=1".to_string();
        older.completed_at = "2026-05-04T10:00:00Z".to_string();

        let mut newer = make_entry("Newer", "success");
        newer.url = "https://Music.Apple.Com/us/album/test/123/".to_string();
        newer.completed_at = "2026-05-04T11:00:00Z".to_string();

        let entries = dedupe_history_entries(vec![older, newer.clone()]);

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, newer.id);
    }
}
