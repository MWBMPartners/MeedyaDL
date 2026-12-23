// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! The environment install against a fake Python in a temporary folder.
//! Nothing is installed: the fake only writes small files.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use super::*;
use crate::services::gamdl_install::run::Out;

#[derive(Default)]
struct Shared {
    calls: Mutex<Vec<(String, Call)>>,
    /// What `installed.json` named when the last step (the start check) ran.
    record_at_start_check: Mutex<Option<Option<String>>>,
}

#[derive(Clone)]
pub(in crate::services::engine_env) struct Fake {
    pub(in crate::services::engine_env) role: &'static str,
    shared: Arc<Shared>,
    data_dir: PathBuf,
    pub(in crate::services::engine_env) fail_venv: bool,
    fail_download: bool,
    fail_install: bool,
    problems: bool,
    pub(in crate::services::engine_env) fail_start: bool,
    pub(in crate::services::engine_env) installed_version: &'static str,
    /// What the shared (managed) Python has installed, for the migration.
    pub(in crate::services::engine_env) managed_version: Option<&'static str>,
}

fn ok(stdout: String) -> Out {
    Out {
        success: true,
        stdout,
        stderr: String::new(),
    }
}

fn failed(stderr: &str) -> Out {
    Out {
        success: false,
        stdout: String::new(),
        stderr: stderr.to_string(),
    }
}

impl Runner for Fake {
    async fn run(&self, call: Call) -> Result<Out, String> {
        self.shared
            .calls
            .lock()
            .unwrap()
            .push((self.role.to_string(), call.clone()));
        Ok(match call {
            Call::Script { script, .. } if script == VERIFY_SCRIPT => ok(serde_json::json!({
                "checked": ["votify"],
                "problems": if self.problems { vec!["votify was installed somewhere else"] } else { vec![] }
            })
            .to_string()),
            Call::Script { script, .. } if script == VERSION_SCRIPT => {
                let version = if self.role == "managed" {
                    self.managed_version
                } else {
                    Some(self.installed_version)
                };
                ok(serde_json::json!({"version": version}).to_string())
            }
            Call::Script { .. } => ok(serde_json::json!({
                "minor": "3.12", "full": "3.12.8", "executable": "/managed/python3",
                "platform": "macosx-14.0-universal2", "machine": std::env::consts::ARCH,
                "bits": 64
            })
            .to_string()),
            Call::Python { args } if args.first().is_some_and(|a| a == "-m") => {
                if self.fail_venv {
                    return Ok(failed("no venv module"));
                }
                let env = PathBuf::from(&args[2]);
                let python = platform::resolve_managed_python_binary(&env);
                std::fs::create_dir_all(python.parent().unwrap()).unwrap();
                std::fs::write(python, "").unwrap();
                ok(String::new())
            }
            Call::Python { .. } => {
                *self.shared.record_at_start_check.lock().unwrap() = Some(
                    read_record(&self.data_dir, "votify").map(|r| r.env),
                );
                if self.fail_start {
                    failed("ImportError")
                } else {
                    ok(String::new())
                }
            }
            Call::Pip { args, .. } if args[0] == "download" => {
                if self.fail_download {
                    failed("THESE PACKAGES DO NOT MATCH THE HASHES FROM THE REQUIREMENTS FILE")
                } else {
                    ok(String::new())
                }
            }
            Call::Pip { .. } => {
                if self.fail_install {
                    failed("disk error")
                } else {
                    ok(String::new())
                }
            }
        })
    }
}

use super::super::read_record;

pub(in crate::services::engine_env) fn setup() -> (tempfile::TempDir, Fake) {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake {
        role: "managed",
        shared: Arc::new(Shared::default()),
        data_dir: dir.path().to_path_buf(),
        fail_venv: false,
        fail_download: false,
        fail_install: false,
        problems: false,
        fail_start: false,
        installed_version: "1.9.9",
        managed_version: None,
    };
    (dir, fake)
}

pub(in crate::services::engine_env) fn the_env(fake: &Fake) -> impl Fn(&Path) -> Fake + Sync {
    let fake = fake.clone();
    move |_python| Fake {
        role: "env",
        ..fake.clone()
    }
}

fn a_list() -> &'static Lock {
    let text: &'static str = Box::leak(
        format!("votify==1.9.9 \\\n    --hash=sha256:{}\n", "0".repeat(64)).into_boxed_str(),
    );
    Box::leak(Box::new(Lock {
        version: "1.9.9".into(),
        covers: BTreeMap::from([("macos".to_string(), vec!["3.12".to_string()])]),
        download_bytes: 5,
        text,
        sha256: "abc".into(),
    }))
}

fn a_plan(lock: Option<&'static Lock>) -> Plan {
    Plan {
        engine: "votify".into(),
        package: "votify".into(),
        version: Some("1.9.9".into()),
        lock,
        base: Base {
            python_version: "3.12.8".into(),
            base_executable: "/managed/python3".into(),
        },
    }
}

pub(in crate::services::engine_env) fn pip_calls(
    fake: &Fake,
    first_word: &str,
) -> Vec<Vec<String>> {
    fake.shared
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter_map(|(_, c)| match c {
            Call::Pip { args, .. } if args[0] == first_word => Some(
                args.iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect(),
            ),
            _ => None,
        })
        .collect()
}

pub(in crate::services::engine_env) fn environments(data_dir: &Path) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(super::super::engine_dir(data_dir, "votify"))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

/// A first install, so there is an "old" environment to protect.
async fn first_install(dir: &Path, fake: &Fake) -> String {
    execute(fake, the_env(fake), dir, &a_plan(None), "macos")
        .await
        .unwrap();
    read_record(dir, "votify").unwrap().env
}

#[tokio::test]
async fn a_listed_install_downloads_checked_files_and_installs_only_from_them() {
    let (dir, fake) = setup();
    let version = execute(
        &fake,
        the_env(&fake),
        dir.path(),
        &a_plan(Some(a_list())),
        "macos",
    )
    .await
    .unwrap();
    assert_eq!(version, "1.9.9");

    let download = &pip_calls(&fake, "download")[0];
    for flag in ["--require-hashes", "--no-deps", "--only-binary=:all:"] {
        assert!(download.iter().any(|a| a == flag), "{flag}");
    }
    let install = &pip_calls(&fake, "install")[0];
    for flag in [
        "--require-hashes",
        "--no-deps",
        "--only-binary=:all:",
        "--no-index",
    ] {
        assert!(install.iter().any(|a| a == flag), "{flag}");
    }
    let record = read_record(dir.path(), "votify").unwrap();
    assert!(record.checked);
    assert_eq!(record.lock_sha256.as_deref(), Some("abc"));
    // The pip steps ran in the new environment, not the managed Python.
    let roles: Vec<_> = fake
        .shared
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, c)| matches!(c, Call::Pip { .. }))
        .map(|(r, _)| r.clone())
        .collect();
    assert_eq!(roles, ["env", "env"]);
    assert!(python_for_dir_ok(dir.path()));
}

fn python_for_dir_ok(dir: &Path) -> bool {
    super::super::python_for_dir(dir, "votify").is_ok()
}

#[tokio::test]
async fn an_install_with_no_list_is_binary_only_and_recorded_as_not_checked() {
    let (dir, fake) = setup();
    execute(&fake, the_env(&fake), dir.path(), &a_plan(None), "macos")
        .await
        .unwrap();
    let install = &pip_calls(&fake, "install")[0];
    assert!(install.iter().any(|a| a == "--only-binary=:all:"));
    assert!(install.iter().any(|a| a == "votify==1.9.9"));
    assert!(pip_calls(&fake, "download").is_empty());
    let record = read_record(dir.path(), "votify").unwrap();
    assert!(!record.checked);
    assert_eq!(record.lock_sha256, None);
}

#[tokio::test]
async fn without_a_list_the_person_is_asked_and_only_a_yes_installs() {
    let (_dir, fake) = setup();
    let ask = |accept| Request {
        engine: "votify",
        package: "votify",
        // A version no list is kept for.
        version: Some("1.9.8"),
        accept_unchecked: accept,
    };
    match plan(&fake, &ask(false), "macos").await.unwrap() {
        Decision::Ask { reason } => assert!(reason.contains("checked list"), "{reason}"),
        Decision::Go(_) => panic!("no list, no yes: must ask"),
    }
    match plan(&fake, &ask(true), "macos").await.unwrap() {
        Decision::Go(p) => assert!(p.lock.is_none()),
        Decision::Ask { .. } => panic!("a yes installs"),
    }
    // With no version known, no list can apply.
    let unversioned = Request {
        version: None,
        ..ask(false)
    };
    assert!(matches!(
        plan(&fake, &unversioned, "macos").await.unwrap(),
        Decision::Ask { .. }
    ));
}

#[tokio::test]
async fn any_failure_leaves_the_old_environment_and_record_as_they_were() {
    for step in ["venv", "download", "install", "verify", "start", "version"] {
        let (dir, mut fake) = setup();
        let old = first_install(dir.path(), &fake).await;
        let before = read_record(dir.path(), "votify").unwrap();
        match step {
            "venv" => fake.fail_venv = true,
            "download" => fake.fail_download = true,
            "install" => fake.fail_install = true,
            "verify" => fake.problems = true,
            "start" => fake.fail_start = true,
            _ => fake.installed_version = "1.0.0",
        }
        let lock = (step == "download" || step == "verify").then(a_list);
        let error = execute(&fake, the_env(&fake), dir.path(), &a_plan(lock), "macos")
            .await
            .unwrap_err();
        assert!(error.contains("unchanged"), "{step}: {error}");
        assert_eq!(read_record(dir.path(), "votify").unwrap(), before, "{step}");
        assert!(python_for_dir_ok(dir.path()), "{step}");
        // Only the old environment and its record remain.
        assert_eq!(
            environments(dir.path()),
            [old.clone(), "installed.json".to_string()],
            "{step}"
        );
    }
}

#[tokio::test]
async fn a_changed_file_is_reported_in_plain_words() {
    let (dir, mut fake) = setup();
    fake.fail_download = true;
    let error = execute(
        &fake,
        the_env(&fake),
        dir.path(),
        &a_plan(Some(a_list())),
        "macos",
    )
    .await
    .unwrap_err();
    assert!(error.starts_with("A downloaded file did not match MeedyaDL's list"));
}

#[tokio::test]
async fn the_record_is_switched_last_and_the_old_environment_goes_after() {
    let (dir, fake) = setup();
    let old = first_install(dir.path(), &fake).await;
    execute(&fake, the_env(&fake), dir.path(), &a_plan(None), "macos")
        .await
        .unwrap();
    // While the new environment's last check ran, the record still named the old one.
    assert_eq!(
        fake.shared.record_at_start_check.lock().unwrap().clone(),
        Some(Some(old.clone()))
    );
    let new = read_record(dir.path(), "votify").unwrap().env;
    assert_ne!(new, old);
    assert_eq!(
        environments(dir.path()),
        [new, "installed.json".to_string()]
    );
}

#[test]
fn the_environment_cannot_see_the_shared_python_and_the_arguments_are_fixed() {
    let words: Vec<String> = venv_args(Path::new("/e/env-1"))
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(words, ["-m", "venv", "/e/env-1"]);
    let unlisted: Vec<String> = unlisted_install_args("votify", Some("1.9.9"))
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        unlisted,
        [
            "install",
            "--upgrade",
            "--only-binary=:all:",
            "--no-input",
            "--disable-pip-version-check",
            "votify==1.9.9"
        ]
    );
}

/// The point of the change: an engine install never touches GAMDL's record.
#[test]
fn no_engine_install_marks_gamdl_as_not_checked() {
    for (name, source) in [
        ("install.rs", include_str!("install.rs")),
        ("migrate.rs", include_str!("migrate.rs")),
    ] {
        let code = source
            .replace("\r\n", "\n")
            .split("#[cfg(test)]\n#[path")
            .next()
            .unwrap_or_default()
            .to_string();
        assert!(!code.contains("mark_unchecked"), "{name}");
    }
}
