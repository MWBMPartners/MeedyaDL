// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

use super::*;

fn record(env: &str) -> Record {
    Record {
        version: "1.9.9".into(),
        checked: true,
        lock_sha256: Some("abc".into()),
        env: env.into(),
        base: Base {
            python_version: "3.12.8".into(),
            base_executable: "/p".into(),
        },
        at: "2026-12-21T00:00:00Z".into(),
        rebuild: false,
    }
}

fn make_env(dir: &Path, engine: &str, env: &str) {
    let python = platform::resolve_managed_python_binary(&engine_dir(dir, engine).join(env));
    std::fs::create_dir_all(python.parent().unwrap()).unwrap();
    std::fs::write(python, "").unwrap();
}

#[test]
fn only_other_engines_get_an_environment() {
    assert_eq!(engine_for_package("gamdl"), None);
    assert_eq!(engine_for_package("GAMDL"), None);
    assert_eq!(engine_for_package("votify").as_deref(), Some("votify"));
    assert_eq!(engine_for_package("yt-dlp").as_deref(), Some("ytdlp"));
    assert_eq!(engine_for_package("../x").as_deref(), Some("x"));
    assert_eq!(engine_for_package(""), None);
}

#[test]
fn the_python_is_the_one_the_record_names() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        python_for_dir(dir.path(), VOTIFY),
        Err(EngineEnvError::NotInstalled)
    );
    make_env(dir.path(), VOTIFY, "env-1");
    write_record(dir.path(), VOTIFY, &record("env-1")).unwrap();
    let python = python_for_dir(dir.path(), VOTIFY).unwrap();
    assert!(python.starts_with(engine_dir(dir.path(), VOTIFY).join("env-1")));
    // A record naming an environment that is not there is "broken", not a
    // guess at another one.
    write_record(dir.path(), VOTIFY, &record("env-2")).unwrap();
    assert!(matches!(
        python_for_dir(dir.path(), VOTIFY),
        Err(EngineEnvError::Broken(_))
    ));
}

#[test]
fn a_record_cannot_point_outside_the_engine_folder() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(engine_dir(dir.path(), VOTIFY)).unwrap();
    for name in ["../../etc", "env-../x", "other", "env-1/../../x", ""] {
        write_record(dir.path(), VOTIFY, &record(name)).unwrap();
        assert!(
            matches!(
                python_for_dir(dir.path(), VOTIFY),
                Err(EngineEnvError::Broken(_))
            ),
            "{name}"
        );
    }
}

#[test]
fn a_run_never_falls_back_to_the_shared_python() {
    // No environment: the answer is "not installed", never GAMDL's Python.
    let dir = tempfile::tempdir().unwrap();
    assert!(python_for_dir(dir.path(), VOTIFY).is_err());
}

#[test]
fn leftovers_go_but_the_environment_in_use_stays() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["env-1", "env-2", "stage-3"] {
        make_env(dir.path(), VOTIFY, name);
    }
    std::fs::write(engine_dir(dir.path(), VOTIFY).join("other.txt"), "x").unwrap();
    write_record(dir.path(), VOTIFY, &record("env-2")).unwrap();
    remove_leftovers(dir.path(), VOTIFY);
    let mut left: Vec<_> = std::fs::read_dir(engine_dir(dir.path(), VOTIFY))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["env-2", "installed.json", "other.txt"]);
}

#[test]
fn replacing_the_python_marks_every_engine_and_deletes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    for engine in [VOTIFY, "ofscraper"] {
        make_env(dir.path(), engine, "env-1");
        write_record(dir.path(), engine, &record("env-1")).unwrap();
    }
    python_replaced(dir.path());
    for engine in [VOTIFY, "ofscraper"] {
        assert!(read_record(dir.path(), engine).unwrap().rebuild);
        assert!(python_for_dir(dir.path(), engine).is_ok());
    }
}

#[test]
fn removing_an_engine_removes_its_folder_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    make_env(dir.path(), VOTIFY, "env-1");
    make_env(dir.path(), "ofscraper", "env-1");
    remove_engine(dir.path(), VOTIFY).unwrap();
    assert!(!engine_dir(dir.path(), VOTIFY).exists());
    assert!(engine_dir(dir.path(), "ofscraper").exists());
    // Nothing there is fine.
    remove_engine(dir.path(), VOTIFY).unwrap();
}

#[test]
fn nothing_is_removed_when_the_record_cannot_be_read() {
    let dir = tempfile::tempdir().unwrap();
    make_env(dir.path(), VOTIFY, "env-a");
    make_env(dir.path(), VOTIFY, "env-b");
    std::fs::write(record_path(dir.path(), VOTIFY), "{ not json").unwrap();
    remove_leftovers(dir.path(), VOTIFY);
    assert!(engine_dir(dir.path(), VOTIFY).join("env-a").is_dir());
    assert!(engine_dir(dir.path(), VOTIFY).join("env-b").is_dir());
}
