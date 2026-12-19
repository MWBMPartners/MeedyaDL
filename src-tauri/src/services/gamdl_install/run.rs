// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! Installing GAMDL so that nothing can be left half done.
//!
//! The order, which `docs/plans/2026-12-10-verified-gamdl-installs-design.md`
//! (section 4) sets out:
//!
//! 1. [`plan`] picks the checked file list, or says the person must be asked.
//! 2. [`execute`] makes a stage folder in the app data folder, downloads the
//!    files and checks every fingerprint (nothing installed has been touched
//!    yet), copies the Python packages aside, writes an `IN_PROGRESS` marker,
//!    installs from the checked files only, and checks the result.
//! 3. If anything fails after the copy, the copy is put back. If the app dies
//!    part-way, [`recover`] puts it back at the next start.

use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::lock::{self, Lock, NotListed, VENDORED_WHEELS};
use crate::utils::python_env::{pip_command, python_command};

/// Longest a single pip step may take before it is given up on.
const PIP_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Longest a small question to Python may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(60);
/// Space asked for when there is no list to say how big the files are.
const UNLISTED_DOWNLOAD_BYTES: u64 = 150 * 1024 * 1024;
/// piwheels builds the 32-bit Raspberry Pi files PyPI lacks. An extra place
/// to fetch from adds no trust: every file must match a listed fingerprint.
const PIWHEELS: &str = "https://www.piwheels.org/simple";

/// What Python is told to report about itself.
const FACTS_SCRIPT: &str = r#"
import json, platform, sys, sysconfig
from importlib import metadata
try:
    gamdl = metadata.version("gamdl")
except metadata.PackageNotFoundError:
    gamdl = None
print(json.dumps({"minor": "%d.%d" % sys.version_info[:2],
                  "purelib": sysconfig.get_paths()["purelib"], "gamdl": gamdl,
                  "platform": sysconfig.get_platform(), "machine": platform.machine(),
                  "bits": 64 if sys.maxsize > 2**32 else 32}))
"#;

/// Checks every line of the list that applies to this Python: installed, at
/// that version, in this environment's own package folder.
const VERIFY_SCRIPT: &str = r#"
import json, os, sys, sysconfig
from importlib import metadata
try:
    from pip._vendor.packaging.markers import Marker
except ImportError:
    from packaging.markers import Marker
with open(sys.argv[1], encoding="utf-8") as handle:
    lines = handle.read().replace("\\\n", " ").splitlines()
real = lambda p: os.path.normcase(os.path.realpath(p))
site = real(sysconfig.get_paths()["purelib"])
checked, problems = [], []
for line in lines:
    line = line.split("--hash")[0].strip()
    if not line:
        continue
    pin, _, marker = line.partition(";")
    if marker.strip() and not Marker(marker.strip()).evaluate():
        continue
    name, _, want = pin.strip().partition("==")
    try:
        dist = metadata.distribution(name)
    except metadata.PackageNotFoundError:
        problems.append(name + " was not installed")
        continue
    if dist.version != want:
        problems.append("%s is %s, not %s" % (name, dist.version, want))
    elif real(str(dist.locate_file(""))) != site:
        problems.append("%s was installed somewhere else" % name)
    else:
        checked.append(name.lower())
print(json.dumps({"checked": checked, "problems": problems}))
"#;

/// One thing to run with MeedyaDL's Python.
#[derive(Debug, Clone)]
pub(crate) enum Call {
    /// `python -c <script> <args>`
    Script {
        script: &'static str,
        args: Vec<OsString>,
    },
    /// `python <args>`
    Python { args: Vec<OsString> },
    /// `python -m pip <args>`. `offline` also ignores pip's settings files:
    /// nothing is fetched, so none of them is needed, and none can redirect
    /// the install.
    Pip { args: Vec<OsString>, offline: bool },
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Out {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs a [`Call`]; a fake one stands in for tests.
pub(crate) trait Runner: Send + Sync {
    fn run(&self, call: Call) -> impl Future<Output = Result<Out, String>> + Send;
}

/// The real runner.
pub(crate) struct PythonRunner {
    pub python: PathBuf,
}

impl Runner for PythonRunner {
    async fn run(&self, call: Call) -> Result<Out, String> {
        let (mut cmd, limit) = match call {
            Call::Script { script, args } => {
                let mut cmd = python_command(&self.python);
                cmd.arg("-c").arg(script).args(args);
                (cmd, PROBE_TIMEOUT)
            }
            Call::Python { args } => {
                let mut cmd = python_command(&self.python);
                cmd.args(args);
                (cmd, PROBE_TIMEOUT)
            }
            Call::Pip { args, offline } => {
                let mut cmd = pip_command(&self.python);
                if offline {
                    cmd.env(
                        "PIP_CONFIG_FILE",
                        if cfg!(windows) { "nul" } else { "/dev/null" },
                    );
                }
                cmd.args(args);
                (cmd, PIP_TIMEOUT)
            }
        };
        cmd.stdin(std::process::Stdio::null());
        cmd.kill_on_drop(true);
        let output = tokio::time::timeout(limit, cmd.output())
            .await
            .map_err(|_| "Python did not answer in time".to_string())?
            .map_err(|e| format!("Python could not be started: {e}"))?;
        Ok(Out {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

/// Where things are.
#[derive(Debug, Clone)]
pub(crate) struct Paths {
    /// The app data folder.
    pub data_dir: PathBuf,
    /// MeedyaDL's own Python (portable or a venv), inside the app data folder.
    pub python_dir: PathBuf,
}

impl Paths {
    fn root(&self) -> PathBuf {
        self.data_dir.join("gamdl-install")
    }
}

/// How the unchecked install (after the person said yes) treats what is
/// already there: the same flag each button used before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Route {
    Upgrade,
    Reinstall,
}

/// What was installed, and whether it was checked.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Record {
    pub version: String,
    pub checked: bool,
    pub lock_sha256: Option<String>,
    pub at: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Marker {
    site_packages: PathBuf,
}

#[derive(Deserialize)]
struct Facts {
    minor: String,
    purelib: PathBuf,
    gamdl: Option<String>,
    platform: String,
    machine: String,
    bits: u8,
}

#[derive(Deserialize)]
struct Verified {
    checked: Vec<String>,
    problems: Vec<String>,
}

/// What [`plan`] decided.
#[derive(Debug)]
pub(crate) enum Decision {
    /// Nothing may be installed until the person has said yes.
    Ask {
        reason: String,
        current: Option<String>,
    },
    Go(Plan),
}

#[derive(Debug)]
pub(crate) struct Plan {
    pub version: String,
    /// `None`: no list, and the person said yes.
    pub lock: Option<&'static Lock>,
    pub current: Option<String>,
}

fn json_line<T: serde::de::DeserializeOwned>(out: &Out) -> Result<T, String> {
    if !out.success {
        return Err(format!("Python reported: {}", out.stderr.trim()));
    }
    let line = out.stdout.lines().rev().find(|l| l.starts_with('{'));
    serde_json::from_str(line.unwrap_or_default())
        .map_err(|e| format!("Python's answer could not be read: {e}"))
}

async fn facts<R: Runner>(runner: &R) -> Result<Facts, String> {
    let out = runner
        .run(Call::Script {
            script: FACTS_SCRIPT,
            args: Vec::new(),
        })
        .await?;
    json_line(&out)
}

/// Picks the list for `version`. Without one, the answer is to ask, unless
/// the person already has.
pub(crate) async fn plan<R: Runner>(
    runner: &R,
    version: &str,
    platform: &str,
    accept_unchecked: bool,
) -> Result<Decision, String> {
    let facts = facts(runner).await?;
    let listed = if lock::python_fits(
        platform,
        std::env::consts::ARCH,
        &facts.platform,
        &facts.machine,
        facts.bits,
    ) {
        lock::choose(version, platform, &facts.minor)
    } else {
        Err(NotListed::OtherPlatform {
            platform: facts.platform.clone(),
        })
    };
    match listed {
        Ok(lock) => Ok(Decision::Go(Plan {
            // The list's own spelling, for a version typed short.
            version: lock.version.clone(),
            lock: Some(lock),
            current: facts.gamdl,
        })),
        Err(_) if accept_unchecked => Ok(Decision::Go(Plan {
            version: version.to_string(),
            lock: None,
            current: facts.gamdl,
        })),
        Err(why) => Ok(Decision::Ask {
            reason: why.reason(version),
            current: facts.gamdl,
        }),
    }
}

// ------------------------------------------------------------
// Files
// ------------------------------------------------------------

fn io(what: &str, path: &Path, error: std::io::Error) -> String {
    format!("{what} {}: {error}", path.display())
}

/// Copies a folder, keeping links as links.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&source, &target)?;
        } else if kind.is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(std::fs::read_link(&source)?, &target)?;
            #[cfg(not(unix))]
            std::fs::copy(&source, &target).map(drop)?;
        } else {
            std::fs::copy(&source, &target)?;
        }
    }
    Ok(())
}

fn tree_size(folder: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => tree_size(&entry.path()),
            _ => entry.metadata().map(|m| m.len()).unwrap_or(0),
        })
        .sum()
}

/// Renames, trying a few times: on Windows a virus scanner can hold a folder
/// for a moment.
fn rename_patiently(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Err(_) if tries < 4 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(500));
            }
            other => return other,
        }
    }
}

const MARKER: &str = "IN_PROGRESS";

/// A name part that differs each time.
fn stamp() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}

/// Moves `live` (if there) to `aside` and `copy` to where `live` was. If the
/// second move fails, `live` goes back, so something is always in place.
fn swap_in(copy: &Path, live: &Path, aside: &Path) -> Result<(), String> {
    let had_live = live.exists();
    if had_live {
        rename_patiently(live, aside).map_err(|e| io("Could not move", live, e))?;
    }
    rename_patiently(copy, live).map_err(|e| {
        let mut why = io("Could not put back", live, e);
        if had_live {
            if let Err(back) = rename_patiently(aside, live) {
                why = format!("{why}\n{}", io("Could not move back", aside, back));
            }
        }
        why
    })
}

/// Puts the copy aside back where the packages were. Never deletes the copy
/// unless it has become the live folder.
fn restore(paths: &Paths, stage: &Path) -> Result<(), String> {
    let marker_path = stage.join(MARKER);
    let marker: Marker = std::fs::read_to_string(&marker_path)
        .map_err(|e| io("Could not read", &marker_path, e))
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))?;
    let site = marker.site_packages;
    let previous = stage.join("previous");
    if previous.is_dir() {
        let python_dir = std::fs::canonicalize(&paths.python_dir)
            .map_err(|e| io("Could not find", &paths.python_dir, e))?;
        let parent = site.parent().filter(|p| p.is_dir());
        if !site.starts_with(&python_dir) || parent.is_none() {
            return Err(format!(
                "{} is not this Python's package folder",
                site.display()
            ));
        }
        swap_in(&previous, &site, &stage.join(format!("failed-{}", stamp())))?;
    }
    // No `previous` folder with a marker means it was already put back.
    std::fs::remove_file(&marker_path).map_err(|e| io("Could not remove", &marker_path, e))?;
    let _ = std::fs::remove_dir_all(stage);
    Ok(())
}

/// Finishes anything an earlier run left: puts back packages an install was
/// part-way through replacing, and removes other leftovers. Returns whether
/// something was put back.
pub(crate) fn recover(paths: &Paths) -> Result<bool, String> {
    let Ok(entries) = std::fs::read_dir(paths.root()) else {
        return Ok(false);
    };
    let mut restored = false;
    for stage in entries.flatten().map(|e| e.path()) {
        let is_stage = stage
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("stage-"));
        if !is_stage {
            continue;
        }
        if stage.join(MARKER).exists() {
            restore(paths, &stage)?;
            restored = true;
        } else {
            let _ = std::fs::remove_dir_all(&stage);
        }
    }
    Ok(restored)
}

// ------------------------------------------------------------
// The record of what was installed
// ------------------------------------------------------------

fn record_path(data_dir: &Path) -> PathBuf {
    data_dir.join("gamdl-install").join("installed.json")
}

pub(crate) fn read_record(data_dir: &Path) -> Option<Record> {
    serde_json::from_str(&std::fs::read_to_string(record_path(data_dir)).ok()?).ok()
}

fn write_record(data_dir: &Path, record: &Record) {
    let path = record_path(data_dir);
    if let Err(e) = crate::utils::atomic_write::atomic_write_json(&path, record, "install record") {
        log::warn!("Could not record what was installed: {e}");
    }
}

/// Something else changed packages in the same Python, so the record may no
/// longer say they were checked.
pub(crate) fn mark_unchecked(data_dir: &Path) {
    if let Some(mut record) = read_record(data_dir) {
        record.checked = false;
        record.lock_sha256 = None;
        write_record(data_dir, &record);
    }
}

/// The Python was replaced: nothing kept for the old one applies.
pub(crate) fn forget(data_dir: &Path) {
    let _ = std::fs::remove_dir_all(data_dir.join("gamdl-install"));
}

// ------------------------------------------------------------
// The install
// ------------------------------------------------------------

fn args(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

/// Step 3: fetch every listed file and check it. Nothing installed changes.
fn download_args(stage: &Path, requirements: &Path, platform: &str) -> Vec<OsString> {
    let mut out = args(&[
        "download",
        "--require-hashes",
        "--no-deps",
        "--only-binary=:all:",
        "--no-input",
        "--disable-pip-version-check",
        "--find-links",
    ]);
    out.push(stage.join("vendored").into());
    if platform == "linux-armv7" {
        out.extend(args(&["--extra-index-url", PIWHEELS]));
    }
    out.push("-d".into());
    out.push(stage.join("wheels").into());
    out.push("-r".into());
    out.push(requirements.into());
    out
}

/// Step 5: install from the checked files and nothing else.
fn offline_install_args(stage: &Path, requirements: &Path) -> Vec<OsString> {
    let mut out = args(&[
        "install",
        "--require-hashes",
        "--no-deps",
        "--only-binary=:all:",
        "--no-index",
        "--force-reinstall",
        "--no-input",
        "--disable-pip-version-check",
        "--find-links",
    ]);
    out.push(stage.join("wheels").into());
    out.push("-r".into());
    out.push(requirements.into());
    out
}

/// The command MeedyaDL used before lists, only after the person said yes.
/// `--only-binary` keeps pip from building `gamdl` or `cryptography` from
/// source in a Python with no compiler.
fn unlisted_install_args(version: &str, route: Route) -> Vec<OsString> {
    let flag = match route {
        Route::Upgrade => "--upgrade",
        Route::Reinstall => "--force-reinstall",
    };
    let mut out = args(&["install", flag, "--only-binary=gamdl,cryptography"]);
    out.push(crate::services::gamdl_capabilities::pip_target_spec(version).into());
    out
}

fn start_check(version: &str) -> Vec<OsString> {
    use crate::services::gamdl_capabilities::{
        cli_generation_of, uses_rip_command, GamdlCliGeneration,
    };
    let generation = cli_generation_of(version);
    if generation == GamdlCliGeneration::V5 {
        // 5.x keeps its sign-in and unlocking code in a compiled part,
        // `gamdl._native`. When that part cannot be loaded, GAMDL only says
        // "The bundled Apple Account client is unavailable" at the first
        // download, so load it here, at install time.
        args(&["-c", "import gamdl.cli, gamdl._native"])
    } else if uses_rip_command(generation) {
        args(&["-c", "import gamdl.cli"])
    } else {
        args(&["-m", "gamdl", "--version"])
    }
}

fn previous_words(current: Option<&str>) -> String {
    match current {
        Some(v) => format!("Your previous GAMDL {v} is still installed."),
        None => "Nothing was installed.".to_string(),
    }
}

/// Steps 3 to 5: everything that can fail once the copy aside exists.
async fn install_and_check<R: Runner>(
    runner: &R,
    plan: &Plan,
    stage: &Path,
    requirements: &Path,
    route: Route,
) -> Result<(), String> {
    let (pip_args, offline) = match plan.lock {
        Some(_) => (offline_install_args(stage, requirements), true),
        None => (unlisted_install_args(&plan.version, route), false),
    };
    let out = runner
        .run(Call::Pip {
            args: pip_args,
            offline,
        })
        .await?;
    if !out.success {
        return Err(format!("pip install failed: {}", out.stderr.trim()));
    }

    if plan.lock.is_some() {
        let verified: Verified = json_line(
            &runner
                .run(Call::Script {
                    script: VERIFY_SCRIPT,
                    args: vec![requirements.into()],
                })
                .await?,
        )?;
        if !verified.problems.is_empty() || !verified.checked.iter().any(|n| n == "gamdl") {
            return Err(format!(
                "The result was not as listed: {}",
                verified.problems.join("; ")
            ));
        }
    } else {
        let found = facts(runner).await?.gamdl;
        let expected = |v: &str| lock::same_version(v, &plan.version);
        if !found.as_deref().is_some_and(expected) {
            return Err(format!(
                "GAMDL {} was expected, but {} is installed",
                plan.version,
                found.as_deref().unwrap_or("none")
            ));
        }
    }

    let out = runner
        .run(Call::Python {
            args: start_check(&plan.version),
        })
        .await?;
    if !out.success {
        return Err(format!("GAMDL did not start: {}", out.stderr.trim()));
    }
    Ok(())
}

/// Installs what [`plan`] decided. On any failure the previous packages are
/// as they were.
pub(crate) async fn execute<R: Runner>(
    runner: &R,
    paths: &Paths,
    plan: &Plan,
    route: Route,
    platform: &str,
) -> Result<(), String> {
    let current = plan.current.as_deref();
    // An earlier install that could not be put back comes first.
    recover(paths).map_err(|e| {
        format!(
            "MeedyaDL has not yet been able to put back the GAMDL from an unfinished update, \
             so it is not installing anything over it.\n\nDetails:\n{e}"
        )
    })?;

    let root = paths.root();
    let stage = root.join(format!("stage-{}", stamp()));
    let result = staged(runner, paths, plan, route, platform, &stage).await;
    match result {
        Ok(()) => {
            write_record(
                &paths.data_dir,
                &Record {
                    version: plan.version.clone(),
                    checked: plan.lock.is_some(),
                    lock_sha256: plan.lock.map(|l| l.sha256.clone()),
                    at: crate::utils::time_compat::now_rfc3339(),
                },
            );
            let _ = std::fs::remove_dir_all(&stage);
            Ok(())
        }
        Err(error) if !stage.join(MARKER).exists() => {
            let _ = std::fs::remove_dir_all(&stage);
            let first = if error.contains("DO NOT MATCH THE HASHES") {
                "A downloaded file did not match MeedyaDL's list, so it was not installed.".into()
            } else {
                format!("MeedyaDL could not install GAMDL {}.", plan.version)
            };
            Err(format!(
                "{first} {}\n\nDetails:\n{error}",
                previous_words(current)
            ))
        }
        Err(error) => match restore(paths, &stage) {
            Ok(()) => {
                let words = match current {
                    Some(v) => format!(
                        "The GAMDL update did not finish, so your previous GAMDL {v} has been \
                         put back."
                    ),
                    None => "The GAMDL installation did not finish, so MeedyaDL has put things \
                             back as they were."
                        .to_string(),
                };
                // Say so only after Python itself agrees.
                match facts(runner).await {
                    Ok(f) if f.gamdl.as_deref() == current => {
                        Err(format!("{words}\n\nDetails:\n{error}"))
                    }
                    _ => Err(format!(
                        "The GAMDL update did not finish. The previous files were put back, but \
                         MeedyaDL could not confirm that GAMDL works.\n\nDetails:\n{error}"
                    )),
                }
            }
            Err(why) => Err(format!(
                "The GAMDL update did not finish, and the previous copy could not be put back \
                 yet. It is kept, and MeedyaDL will try again when it next starts.\n\n\
                 Details:\n{error}\n{why}"
            )),
        },
    }
}

/// Everything up to success. A marker left in `stage` on error means the
/// live packages may have changed.
async fn staged<R: Runner>(
    runner: &R,
    paths: &Paths,
    plan: &Plan,
    route: Route,
    platform: &str,
    stage: &Path,
) -> Result<(), String> {
    std::fs::create_dir_all(stage.join("vendored"))
        .map_err(|e| io("Could not create", stage, e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(stage, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| io("Could not protect", stage, e))?;
    }

    let site = facts(runner).await?.purelib;
    let site = std::fs::canonicalize(&site).map_err(|e| io("Could not find", &site, e))?;
    let python_dir = std::fs::canonicalize(&paths.python_dir)
        .map_err(|e| io("Could not find", &paths.python_dir, e))?;
    if !site.starts_with(&python_dir) {
        return Err(format!(
            "MeedyaDL's Python keeps its packages outside its own folder ({}), so MeedyaDL \
             will not change them.",
            site.display()
        ));
    }

    // Room for the new files and the copy aside, and a little more.
    let download = plan
        .lock
        .map_or(UNLISTED_DOWNLOAD_BYTES, |l| l.download_bytes);
    let needed = (tree_size(&site) + download) / 5 * 6;
    if let Ok(free) = fs2::available_space(stage) {
        if free < needed {
            return Err(format!(
                "There is not enough free disk space: about {} MB is needed.",
                needed / 1_000_000 + 1
            ));
        }
    }

    let requirements = stage.join("requirements.txt");
    if let Some(lock) = plan.lock {
        std::fs::write(&requirements, lock.text)
            .map_err(|e| io("Could not write", &requirements, e))?;
        for (name, bytes) in VENDORED_WHEELS {
            let path = stage.join("vendored").join(name);
            std::fs::write(&path, bytes).map_err(|e| io("Could not write", &path, e))?;
        }
        let out = runner
            .run(Call::Pip {
                args: download_args(stage, &requirements, platform),
                offline: false,
            })
            .await?;
        if !out.success {
            return Err(format!("pip download failed: {}", out.stderr.trim()));
        }
    }

    // The copy aside. It is renamed into place only once complete, and the
    // marker is written only after that.
    let partial = stage.join("previous.partial");
    copy_tree(&site, &partial).map_err(|e| io("Could not copy", &site, e))?;
    std::fs::rename(&partial, stage.join("previous"))
        .map_err(|e| io("Could not keep a copy of", &site, e))?;
    let marker = Marker {
        site_packages: site,
    };
    crate::utils::atomic_write::atomic_write_json(&stage.join(MARKER), &marker, "install marker")
        .map_err(|e| format!("Could not write the install marker: {e}"))?;

    install_and_check(runner, plan, stage, &requirements, route).await?;

    // The point of no return: from here the new packages are the good ones.
    std::fs::remove_file(stage.join(MARKER))
        .map_err(|e| io("Could not remove", &stage.join(MARKER), e))
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
