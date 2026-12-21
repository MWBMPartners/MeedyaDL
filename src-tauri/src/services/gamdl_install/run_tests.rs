// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! The install steps against a fake Python in a temporary folder. Nothing is
//! installed: the fake only writes small files.

use std::sync::Mutex;

use super::*;

/// A pretend Python whose "packages" are one file per folder.
struct Fake {
    site: PathBuf,
    minor: &'static str,
    /// `sysconfig.get_platform()` of the pretend Python.
    built_for: &'static str,
    fail_download: bool,
    /// The install writes half the new packages, then fails.
    fail_install: bool,
    /// The install succeeds but the result is not as listed.
    wrong_location: bool,
    fail_start: bool,
    calls: Mutex<Vec<Call>>,
}

impl Fake {
    fn version(&self) -> Option<String> {
        std::fs::read_to_string(self.site.join("gamdl.version")).ok()
    }

    fn pip_calls(&self) -> Vec<Vec<String>> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| match c {
                Call::Pip { args, .. } => Some(
                    args.iter()
                        .map(|a| a.to_string_lossy().into_owned())
                        .collect(),
                ),
                _ => None,
            })
            .collect()
    }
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
        self.calls.lock().unwrap().push(call.clone());
        Ok(match call {
            Call::Script { script, .. } if script == VERIFY_SCRIPT => {
                let problems = if self.wrong_location {
                    vec!["gamdl was installed somewhere else"]
                } else {
                    vec![]
                };
                ok(serde_json::json!({"checked": ["gamdl"], "problems": problems}).to_string())
            }
            Call::Script { .. } => ok(serde_json::json!({
                "minor": self.minor, "purelib": self.site, "gamdl": self.version(),
                "platform": self.built_for, "machine": std::env::consts::ARCH, "bits": 64
            })
            .to_string()),
            Call::Python { .. } => {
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
                std::fs::write(self.site.join("gamdl.version"), "3.9.1").unwrap();
                std::fs::remove_file(self.site.join("other.py")).ok();
                if self.fail_install {
                    std::fs::remove_file(self.site.join("gamdl.version")).unwrap();
                    failed("disk error")
                } else {
                    ok(String::new())
                }
            }
        })
    }
}

fn setup() -> (tempfile::TempDir, Paths, Fake) {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        data_dir: dir.path().to_path_buf(),
        python_dir: dir.path().join("python"),
    };
    let site = paths.python_dir.join("lib/python3.12/site-packages");
    std::fs::create_dir_all(site.join("pkg")).unwrap();
    std::fs::write(site.join("gamdl.version"), "3.8.5").unwrap();
    std::fs::write(site.join("other.py"), "old").unwrap();
    std::fs::write(site.join("pkg/inner.py"), "old").unwrap();
    let fake = Fake {
        site,
        minor: "3.12",
        built_for: "macosx-14.0-universal2",
        fail_download: false,
        fail_install: false,
        wrong_location: false,
        fail_start: false,
        calls: Mutex::new(Vec::new()),
    };
    (dir, paths, fake)
}

async fn listed(fake: &Fake) -> Plan {
    match plan(fake, "3.9.1", "macos", false).await.unwrap() {
        Decision::Go(plan) => {
            assert!(plan.lock.is_some());
            plan
        }
        Decision::Ask { reason, .. } => panic!("{reason}"),
    }
}

fn leftovers(paths: &Paths) -> Vec<String> {
    std::fs::read_dir(paths.root())
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with("stage-"))
                .collect()
        })
        .unwrap_or_default()
}

fn assert_old_copy(fake: &Fake) {
    assert_eq!(fake.version().as_deref(), Some("3.8.5"));
    assert_eq!(
        std::fs::read_to_string(fake.site.join("other.py")).unwrap(),
        "old"
    );
    assert_eq!(
        std::fs::read_to_string(fake.site.join("pkg/inner.py")).unwrap(),
        "old"
    );
}

#[tokio::test]
async fn a_listed_install_is_strict_and_records_the_check() {
    let (_dir, paths, fake) = setup();
    let plan = listed(&fake).await;
    execute(&fake, &paths, &plan, Route::Upgrade, "macos")
        .await
        .unwrap();
    let pip = fake.pip_calls();
    assert_eq!(pip.len(), 2);
    for call in &pip {
        for flag in ["--require-hashes", "--no-deps", "--only-binary=:all:"] {
            assert!(call.iter().any(|a| a == flag), "{flag}: {call:?}");
        }
        assert!(!call.iter().any(|a| a.contains("piwheels")));
    }
    assert!(pip[1].iter().any(|a| a == "--no-index"), "{:?}", pip[1]);
    assert!(pip[1].iter().any(|a| a == "--force-reinstall"));
    let record = read_record(&paths.data_dir).unwrap();
    assert!(record.checked && record.version == "3.9.1" && record.lock_sha256.is_some());
    assert!(leftovers(&paths).is_empty());

    mark_unchecked(&paths.data_dir);
    assert!(!read_record(&paths.data_dir).unwrap().checked);
}

#[tokio::test]
async fn a_raspberry_pi_also_asks_piwheels() {
    let (_dir, paths, mut fake) = setup();
    fake.minor = "3.11";
    fake.built_for = "linux-armv7l";
    let Decision::Go(plan) = plan(&fake, "3.8.1", "linux-armv7", false).await.unwrap() else {
        panic!("listed");
    };
    // The fake writes 3.9.1 whatever was asked; only the arguments matter.
    let _ = execute(&fake, &paths, &plan, Route::Upgrade, "linux-armv7").await;
    assert!(fake.pip_calls()[0].iter().any(|a| a == PIWHEELS));
}

#[tokio::test]
async fn a_failed_download_changes_nothing() {
    let (_dir, paths, mut fake) = setup();
    fake.fail_download = true;
    let plan = listed(&fake).await;
    let why = execute(&fake, &paths, &plan, Route::Upgrade, "macos")
        .await
        .unwrap_err();
    assert!(why.contains("did not match MeedyaDL's list"), "{why}");
    assert!(why.contains("3.8.5 is still installed"), "{why}");
    assert_eq!(fake.pip_calls().len(), 1);
    assert_old_copy(&fake);
    assert!(leftovers(&paths).is_empty());
    assert!(read_record(&paths.data_dir).is_none());
}

#[tokio::test]
async fn any_failure_after_the_copy_puts_the_old_one_back() {
    for broken in ["install", "location", "start"] {
        let (_dir, paths, mut fake) = setup();
        match broken {
            "install" => fake.fail_install = true,
            "location" => fake.wrong_location = true,
            _ => fake.fail_start = true,
        }
        let plan = listed(&fake).await;
        let why = execute(&fake, &paths, &plan, Route::Upgrade, "macos")
            .await
            .unwrap_err();
        assert!(
            why.contains("previous GAMDL 3.8.5 has been put back"),
            "{broken}: {why}"
        );
        assert_old_copy(&fake);
        assert!(leftovers(&paths).is_empty(), "{broken}");
        assert!(read_record(&paths.data_dir).is_none(), "{broken}");
    }
}

/// The app dies while pip is writing: the next start puts the copy back.
#[tokio::test]
async fn a_crash_part_way_is_put_back_at_start() {
    let (_dir, paths, fake) = setup();
    let stage = paths.root().join("stage-1");
    let site = std::fs::canonicalize(&fake.site).unwrap();
    copy_tree(&site, &stage.join("previous")).unwrap();
    crate::utils::atomic_write::atomic_write_json(
        &stage.join(MARKER),
        &Marker {
            site_packages: site,
        },
        "test marker",
    )
    .unwrap();
    std::fs::write(fake.site.join("gamdl.version"), "half").unwrap();
    std::fs::remove_file(fake.site.join("other.py")).unwrap();
    // A stage that never reached the copy is only cleared away.
    std::fs::create_dir_all(paths.root().join("stage-0/previous.partial")).unwrap();

    assert!(recover(&paths).unwrap());
    assert_old_copy(&fake);
    assert!(leftovers(&paths).is_empty());
    assert!(!recover(&paths).unwrap());
}

/// A copy that cannot be put back is never deleted, and nothing is installed
/// over it.
#[tokio::test]
async fn a_copy_that_cannot_be_put_back_is_kept() {
    let (dir, paths, fake) = setup();
    let stage = paths.root().join("stage-1");
    std::fs::create_dir_all(stage.join("previous")).unwrap();
    crate::utils::atomic_write::atomic_write_json(
        &stage.join(MARKER),
        &Marker {
            site_packages: dir.path().join("elsewhere"),
        },
        "test marker",
    )
    .unwrap();
    assert!(recover(&paths).is_err());
    let plan = listed(&fake).await;
    let why = execute(&fake, &paths, &plan, Route::Upgrade, "macos")
        .await
        .unwrap_err();
    assert!(why.contains("not installing anything over it"), "{why}");
    assert!(stage.join("previous").is_dir());
    assert!(fake.pip_calls().is_empty());
}

#[tokio::test]
async fn without_a_list_the_person_is_asked_and_only_a_yes_installs() {
    let (_dir, paths, mut fake) = setup();
    for (version, minor) in [("9.9.9", "3.12"), ("3.9.1", "3.99")] {
        fake.minor = minor;
        let decision = plan(&fake, version, "macos", false).await.unwrap();
        let Decision::Ask { reason, current } = decision else {
            panic!("{version} on {minor} must be asked about");
        };
        assert!(reason.contains(version), "{reason}");
        assert_eq!(current.as_deref(), Some("3.8.5"));
    }
    assert!(fake.pip_calls().is_empty());

    // Said yes, to a version the fake "installs".
    fake.minor = "3.99";
    let Decision::Go(plan) = plan(&fake, "3.9.1", "macos", true).await.unwrap() else {
        panic!("a yes installs");
    };
    assert!(plan.lock.is_none());
    execute(&fake, &paths, &plan, Route::Reinstall, "macos")
        .await
        .unwrap();
    assert_eq!(
        fake.pip_calls(),
        [[
            "install",
            "--force-reinstall",
            "--only-binary=gamdl,cryptography",
            "gamdl==3.9.1"
        ]]
    );
    assert!(!read_record(&paths.data_dir).unwrap().checked);
}

/// A yes never turns a listed version into an unchecked install.
#[tokio::test]
async fn a_yes_does_not_switch_the_check_off_when_there_is_a_list() {
    let (_dir, _paths, fake) = setup();
    let Decision::Go(plan) = plan(&fake, "3.9.1", "macos", true).await.unwrap() else {
        panic!("listed");
    };
    assert!(plan.lock.is_some());
}

#[tokio::test]
async fn packages_outside_meedyadls_own_python_are_not_touched() {
    let (dir, paths, mut fake) = setup();
    fake.site = dir.path().join("system-site");
    std::fs::create_dir_all(&fake.site).unwrap();
    std::fs::write(fake.site.join("gamdl.version"), "3.8.5").unwrap();
    let plan = listed(&fake).await;
    let why = execute(&fake, &paths, &plan, Route::Upgrade, "macos")
        .await
        .unwrap_err();
    assert!(why.contains("outside its own folder"), "{why}");
    assert!(fake.pip_calls().is_empty());
}

/// An Intel Python on Apple Silicon (or the like) is not what the lists are
/// made for: the person is asked, instead of pip failing.
#[tokio::test]
async fn a_python_built_for_another_kind_of_computer_is_asked_about() {
    let (_dir, _paths, mut fake) = setup();
    fake.built_for = "linux-riscv64";
    let Decision::Ask { reason, .. } = plan(&fake, "3.9.1", "macos", false).await.unwrap() else {
        panic!("must be asked about");
    };
    assert!(reason.contains("linux-riscv64"), "{reason}");
    let Decision::Go(plan) = plan(&fake, "3.9.1", "macos", true).await.unwrap() else {
        panic!("a yes installs");
    };
    assert!(plan.lock.is_none());
}

#[test]
fn a_swap_that_fails_part_way_leaves_the_live_folder_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let live = dir.path().join("live");
    std::fs::create_dir_all(&live).unwrap();
    std::fs::write(live.join("a"), "live").unwrap();
    // The copy cannot be renamed into place: it is not there.
    let why = swap_in(&dir.path().join("copy"), &live, &dir.path().join("aside")).unwrap_err();
    assert!(why.contains("Could not put back"), "{why}");
    assert_eq!(std::fs::read_to_string(live.join("a")).unwrap(), "live");
    assert!(!dir.path().join("aside").exists());
}

/// "4.1" typed by a person is the "4.1.0" Python reports.
#[tokio::test]
async fn an_unlisted_version_typed_short_passes_the_check_after_installing() {
    let (_dir, paths, mut fake) = setup();
    fake.minor = "3.99";
    // The pretend install writes this as the installed version.
    let Decision::Go(mut plan) = plan(&fake, "3.9.1", "macos", true).await.unwrap() else {
        panic!("a yes installs");
    };
    plan.version = "3.9.1.0".into();
    execute(&fake, &paths, &plan, Route::Reinstall, "macos")
        .await
        .unwrap();
}

/// 5.x also loads its compiled part at install time (`gamdl._native`, the
/// module whose absence makes GAMDL 5.0 say "The bundled Apple Account
/// client is unavailable", `api/apple_music/app/client.py` at tag `v5.0`).
/// 3.x and 4.x checks are unchanged.
#[test]
fn the_start_check_loads_the_compiled_part_only_on_gamdl_five() {
    let words = |v: &str| -> Vec<String> {
        start_check(v)
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    };
    assert_eq!(words("5.0"), ["-c", "import gamdl.cli, gamdl._native"]);
    assert_eq!(words("4.1.3"), ["-c", "import gamdl.cli"]);
    assert_eq!(words("3.9.1"), ["-m", "gamdl", "--version"]);
}

/// The exact words handed to pip for GAMDL. Written down before votify got its
/// own environment (#1584), to prove that work changes none of them: if one of
/// these has to change, it is a decision about GAMDL's installs, not a side
/// effect.
fn words(list: Vec<OsString>) -> Vec<String> {
    list.iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn the_download_arguments_for_gamdl_are_fixed() {
    let (stage, req) = (Path::new("/s"), Path::new("/s/requirements.txt"));
    assert_eq!(
        words(download_args(stage, req, "macos")),
        [
            "download",
            "--require-hashes",
            "--no-deps",
            "--only-binary=:all:",
            "--no-input",
            "--disable-pip-version-check",
            "--find-links",
            "/s/vendored",
            "-d",
            "/s/wheels",
            "-r",
            "/s/requirements.txt",
        ]
    );
    // Only the 32-bit Raspberry Pi adds piwheels.
    let armv7 = words(download_args(stage, req, "linux-armv7"));
    assert!(armv7
        .windows(2)
        .any(|w| w == ["--extra-index-url", "https://www.piwheels.org/simple"]));
    assert_eq!(armv7.len(), 14);
}

#[test]
fn the_offline_install_arguments_for_gamdl_are_fixed() {
    assert_eq!(
        words(offline_install_args(
            Path::new("/s"),
            Path::new("/s/requirements.txt")
        )),
        [
            "install",
            "--require-hashes",
            "--no-deps",
            "--only-binary=:all:",
            "--no-index",
            "--force-reinstall",
            "--no-input",
            "--disable-pip-version-check",
            "--find-links",
            "/s/wheels",
            "-r",
            "/s/requirements.txt",
        ]
    );
}

#[test]
fn the_unchecked_install_arguments_for_gamdl_are_fixed() {
    let up = words(unlisted_install_args("3.9.1", Route::Upgrade));
    assert_eq!(
        &up[..3],
        ["install", "--upgrade", "--only-binary=gamdl,cryptography"]
    );
    assert_eq!(up.len(), 4);
    let re = words(unlisted_install_args("3.9.1", Route::Reinstall));
    assert_eq!(&re[..2], ["install", "--force-reinstall"]);
}
