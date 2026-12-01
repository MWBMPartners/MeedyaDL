// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// A developer's recorder of file details (#1521, for check B1 in #1522).
//
// Repair only replaces a damaged file whose details are still those noted
// when it was checked. This answers, on a real drive: do those details stay
// the same over a day, and does the drive report a change time at all?
//
// The first run records the details of every music and video file under a
// folder, using the same `file_facts` function repair uses. Later runs list
// what differs. The measured files are never written to, and a file that is
// only in the cloud is never opened.
//
//     MEEDYADL_FACTS_DIR=<folder> MEEDYADL_FACTS_FILE=<record.json> \
//         cargo test --lib record_file_facts -- --ignored --nocapture

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::services::library_check::read::is_cloud_only;
use crate::utils::fs_walk::walk_dir_depth_reporting;
use crate::utils::tag_save::{file_facts, FileFacts};

/// How many folders deep the recorder looks.
const DEPTH: u32 = 32;

/// What could be learned about one file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum Seen {
    Facts(FileFacts),
    /// Only in the cloud, so not opened.
    CloudOnly,
    Unreadable(String),
}

#[derive(Debug, Serialize, Deserialize)]
struct Record {
    made_at: SystemTime,
    folder: PathBuf,
    /// Keyed by the path inside the folder.
    files: BTreeMap<String, Seen>,
    /// False when some folder could not be read.
    complete: bool,
}

/// Reads the details of every music and video file under `folder`.
fn measure(folder: &Path) -> Record {
    let (paths, complete) = walk_dir_depth_reporting(folder, DEPTH, |path| {
        let hidden = path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'));
        let media = crate::services::download_check::expect_for(path, None).is_some();
        (!hidden && media && path.is_file()).then(|| path.to_path_buf())
    });
    let files = paths
        .into_iter()
        .map(|path| {
            let seen = if is_cloud_only(&path) {
                Seen::CloudOnly
            } else {
                match file_facts(&path) {
                    Ok(facts) => Seen::Facts(facts),
                    Err(e) => Seen::Unreadable(e.to_string()),
                }
            };
            let inside = path.strip_prefix(folder).unwrap_or(&path);
            (inside.to_string_lossy().into_owned(), seen)
        })
        .collect();
    Record {
        made_at: SystemTime::now(),
        folder: folder.to_path_buf(),
        files,
        complete,
    }
}

/// Which details of a file differ.
fn differences(was: &Seen, now: &Seen) -> Vec<&'static str> {
    let (Seen::Facts(was), Seen::Facts(now)) = (was, now) else {
        return match (was, now) {
            _ if was == now => Vec::new(),
            (_, Seen::CloudOnly) => vec!["now only in the cloud"],
            (_, Seen::Unreadable(_)) => vec!["can no longer be read"],
            _ => vec!["could not be read when recorded"],
        };
    };
    [
        (was.len != now.len, "size"),
        (was.modified != now.modified, "last-changed time"),
        (was.identity != now.identity, "file number"),
        (was.changed != now.changed, "change time"),
    ]
    .into_iter()
    .filter_map(|(differs, name)| differs.then_some(name))
    .collect()
}

/// One line for each file that is not as recorded.
fn compare(was: &Record, now: &Record) -> Vec<String> {
    let mut lines = Vec::new();
    for (name, old) in &was.files {
        match now.files.get(name) {
            None => lines.push(format!("{name}: not found now")),
            Some(new) => {
                let differ = differences(old, new);
                if !differ.is_empty() {
                    lines.push(format!("{name}: {}", differ.join(", ")));
                }
            }
        }
    }
    for name in now.files.keys().filter(|n| !was.files.contains_key(*n)) {
        lines.push(format!("{name}: new since the record"));
    }
    lines
}

/// What the drive reports, in one paragraph.
fn summary(record: &Record) -> String {
    let count = |wanted: fn(&Seen) -> bool| record.files.values().filter(|s| wanted(s)).count();
    format!(
        "{} music and video file(s); {} with details read; {} only in the cloud (not opened); \
         {} unreadable.\nWith no change time: {}. With no last-changed time: {}. With no file \
         number: {}.{}",
        record.files.len(),
        count(|s| matches!(s, Seen::Facts(_))),
        count(|s| matches!(s, Seen::CloudOnly)),
        count(|s| matches!(s, Seen::Unreadable(_))),
        count(|s| matches!(s, Seen::Facts(f) if f.changed.is_none())),
        count(|s| matches!(s, Seen::Facts(f) if f.modified.is_none())),
        count(|s| matches!(s, Seen::Facts(f) if f.identity == (0, 0))),
        if record.complete {
            ""
        } else {
            "\nSome folders could not be read, so the list is not complete."
        }
    )
}

/// Records `folder` into `record`, or compares it with what `record` holds.
/// The record is written once and never changed.
fn record_or_compare(folder: &Path, record: &Path) -> Result<String, String> {
    let folder = folder
        .canonicalize()
        .map_err(|e| format!("the folder cannot be read: {e}"))?;
    let parent = match record.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let parent = parent
        .canonicalize()
        .map_err(|e| format!("the record's folder does not exist: {e}"))?;
    if parent.starts_with(&folder) {
        return Err("keep the record file outside the folder being measured".into());
    }
    if !record.exists() {
        let now = measure(&folder);
        let text = serde_json::to_vec_pretty(&now).map_err(|e| e.to_string())?;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(record)
            .and_then(|mut f| f.write_all(&text))
            .map_err(|e| format!("the record could not be written: {e}"))?;
        return Ok(format!(
            "Recorded.\n{}\nRun the same command later to compare.",
            summary(&now)
        ));
    }
    let was: Record = std::fs::read(record)
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
        .map_err(|e| format!("that file is not a record, so it was left alone: {e}"))?;
    if was.folder != folder {
        return Err(format!(
            "that record is of another folder: {}",
            was.folder.display()
        ));
    }
    let now = measure(&folder);
    let lines = compare(&was, &now);
    let age = now
        .made_at
        .duration_since(was.made_at)
        .map_or(0.0, |d| d.as_secs_f64() / 3600.0);
    let verdict = if lines.is_empty() {
        "Every file is as recorded.".to_string()
    } else {
        format!("{} file(s) differ:\n{}", lines.len(), lines.join("\n"))
    };
    Ok(format!(
        "Compared with the record made {age:.1} hour(s) ago.\n{}\n{verdict}",
        summary(&now)
    ))
}

#[test]
#[ignore = "measures the folder named in environment variables"]
fn record_file_facts() {
    let named =
        |name: &str| PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("set {name}")));
    match record_or_compare(&named("MEEDYADL_FACTS_DIR"), &named("MEEDYADL_FACTS_FILE")) {
        Ok(report) => println!("{report}"),
        Err(why) => panic!("{why}"),
    }
}

#[test]
fn facts_recorder_records_then_lists_what_differs() {
    let library = tempfile::tempdir().unwrap();
    let notes = tempfile::tempdir().unwrap();
    let record = notes.path().join("record.json");
    let album = library.path().join("Artist/Album");
    std::fs::create_dir_all(&album).unwrap();
    for name in [
        "same.m4a",
        "grows.m4a",
        "goes.mp4",
        "cover.jpg",
        "._same.m4a",
    ] {
        std::fs::write(album.join(name), b"sound").unwrap();
    }

    let first = record_or_compare(library.path(), &record).unwrap();
    assert!(first.contains("3 music and video file(s)"), "{first}");
    let saved = std::fs::read(&record).unwrap();
    // Measuring changed nothing, so an immediate second run finds no difference.
    let again = record_or_compare(library.path(), &record).unwrap();
    assert!(again.contains("Every file is as recorded."), "{again}");

    std::fs::write(album.join("grows.m4a"), b"more sound").unwrap();
    std::fs::remove_file(album.join("goes.mp4")).unwrap();
    std::fs::write(album.join("new.m4v"), b"sound").unwrap();
    let after = record_or_compare(library.path(), &record).unwrap();
    assert!(after.contains("3 file(s) differ"), "{after}");
    assert!(after.contains("grows.m4a: size"), "{after}");
    assert!(after.contains("goes.mp4: not found now"), "{after}");
    assert!(after.contains("new.m4v: new since the record"), "{after}");
    assert!(!after.contains("same.m4a:"), "{after}");
    assert_eq!(std::fs::read(&record).unwrap(), saved, "the record is kept");
    assert_eq!(std::fs::read(album.join("same.m4a")).unwrap(), b"sound");
}

#[test]
fn facts_recorder_names_each_detail_that_differs() {
    let was = FileFacts {
        len: 1,
        modified: Some(SystemTime::UNIX_EPOCH),
        identity: (1, 2),
        changed: Some(SystemTime::UNIX_EPOCH),
    };
    let later = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1);
    let now = FileFacts {
        len: 2,
        modified: Some(later),
        identity: (1, 3),
        changed: None,
    };
    assert_eq!(
        differences(&Seen::Facts(was), &Seen::Facts(now)),
        ["size", "last-changed time", "file number", "change time"]
    );
    assert_eq!(
        differences(&Seen::Facts(was), &Seen::CloudOnly),
        ["now only in the cloud"]
    );
    assert!(differences(&Seen::CloudOnly, &Seen::CloudOnly).is_empty());
}

#[test]
fn facts_recorder_refuses_to_write_into_the_folder_or_over_another_file() {
    let library = tempfile::tempdir().unwrap();
    let notes = tempfile::tempdir().unwrap();
    let inside = library.path().join("record.json");
    assert!(record_or_compare(library.path(), &inside).is_err());
    assert!(!inside.exists());
    let other = notes.path().join("notes.txt");
    std::fs::write(&other, b"mine").unwrap();
    assert!(record_or_compare(library.path(), &other).is_err());
    assert_eq!(std::fs::read(&other).unwrap(), b"mine");
}
