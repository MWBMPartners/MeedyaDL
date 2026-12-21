// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! Building an engine's own Python environment, beside the one in use.
//!
//! The order:
//!
//! 1. [`plan`] picks the checked file list, or says the person must be asked.
//! 2. [`execute`] makes `env-<stamp>` (a standard Python environment that
//!    cannot see GAMDL's packages), downloads the listed files and checks
//!    every fingerprint, installs from those files only, checks the result
//!    and that the engine starts.
//! 3. Only then is `installed.json` switched to the new environment (one
//!    atomic write) and the old environment deleted.
//!
//! Any failure deletes the new environment and leaves the old environment and
//! record exactly as they were, so nothing needs putting back. Nothing here
//! touches GAMDL's Python.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{lock, Base, Record};
use crate::services::gamdl_install::lock::{same_version, Lock, NotListed, VENDORED_WHEELS};
use crate::services::gamdl_install::run::{
    download_args, json_line, offline_install_args, Call, Runner, VERIFY_SCRIPT,
};
use crate::utils::platform;

/// Space asked for when there is no list to say how big the files are.
const UNLISTED_DOWNLOAD_BYTES: u64 = 150 * 1024 * 1024;

/// What the managed Python says about itself.
const FACTS_SCRIPT: &str = r#"
import json, platform, sys, sysconfig
print(json.dumps({"minor": "%d.%d" % sys.version_info[:2],
                  "full": "%d.%d.%d" % sys.version_info[:3],
                  "executable": sys.executable,
                  "platform": sysconfig.get_platform(), "machine": platform.machine(),
                  "bits": 64 if sys.maxsize > 2**32 else 32}))
"#;

/// The installed version of one package, or `null`.
pub(crate) const VERSION_SCRIPT: &str = r#"
import json, sys
from importlib import metadata
try:
    found = metadata.version(sys.argv[1])
except metadata.PackageNotFoundError:
    found = None
print(json.dumps({"version": found}))
"#;

#[derive(Deserialize)]
struct Facts {
    minor: String,
    full: String,
    executable: String,
    platform: String,
    machine: String,
    bits: u8,
}

#[derive(Deserialize)]
struct Found {
    version: Option<String>,
}

#[derive(Deserialize)]
struct Verified {
    checked: Vec<String>,
    problems: Vec<String>,
}

/// What to install.
#[derive(Debug, Clone)]
pub(crate) struct Request<'a> {
    /// The folder name under `engines/`.
    pub engine: &'a str,
    /// The PyPI package.
    pub package: &'a str,
    /// The exact version. `None`: no version is known, so no list can apply.
    pub version: Option<&'a str>,
    /// The person (or the migration of something already unchecked) agreed to
    /// install without a list.
    pub accept_unchecked: bool,
}

#[derive(Debug)]
pub(crate) enum Decision {
    Ask { reason: String },
    Go(Plan),
}

#[derive(Debug)]
pub(crate) struct Plan {
    pub engine: String,
    pub package: String,
    pub version: Option<String>,
    pub lock: Option<&'static Lock>,
    pub(crate) base: Base,
}

async fn facts<R: Runner>(managed: &R) -> Result<Facts, String> {
    let out = managed
        .run(Call::Script {
            script: FACTS_SCRIPT,
            args: Vec::new(),
        })
        .await?;
    json_line(&out)
}

/// Picks the list for the request, or says to ask.
pub(crate) async fn plan<R: Runner>(
    managed: &R,
    request: &Request<'_>,
    platform_id: &str,
) -> Result<Decision, String> {
    let facts = facts(managed).await?;
    let base = Base {
        python_version: facts.full.clone(),
        base_executable: facts.executable.clone(),
    };
    let make = |version: Option<String>, lock: Option<&'static Lock>| Plan {
        engine: request.engine.to_string(),
        package: request.package.to_string(),
        version,
        lock,
        base: base.clone(),
    };
    let listed = match request.version {
        None => Err(NotListed::Version),
        Some(version) => {
            if crate::services::gamdl_install::lock::python_fits(
                platform_id,
                std::env::consts::ARCH,
                &facts.platform,
                &facts.machine,
                facts.bits,
            ) {
                lock::choose(request.engine, version, platform_id, &facts.minor)
            } else {
                Err(NotListed::OtherPlatform {
                    platform: facts.platform.clone(),
                })
            }
        }
    };
    Ok(match listed {
        Ok(lock) => Decision::Go(make(Some(lock.version.clone()), Some(lock))),
        Err(_) if request.accept_unchecked => {
            Decision::Go(make(request.version.map(str::to_string), None))
        }
        Err(why) => Decision::Ask {
            reason: why.reason(&format!(
                "{} {}",
                request.package,
                request.version.unwrap_or("")
            )),
        },
    })
}

fn args(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

/// The arguments that make the environment. A plain, standard environment:
/// no `--system-site-packages`, so GAMDL's packages cannot be seen from it.
pub(crate) fn venv_args(env: &Path) -> Vec<OsString> {
    let mut out = args(&["-m", "venv"]);
    out.push(env.into());
    out
}

/// The command that installs without a list. `--only-binary` keeps pip from
/// building a package from source, which would run its code during install.
pub(crate) fn unlisted_install_args(package: &str, version: Option<&str>) -> Vec<OsString> {
    let mut out = args(&[
        "install",
        "--upgrade",
        "--only-binary=:all:",
        "--no-input",
        "--disable-pip-version-check",
    ]);
    out.push(match version {
        Some(v) => format!("{package}=={v}").into(),
        None => package.into(),
    });
    out
}

fn stamp() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}

fn io(what: &str, path: &Path, error: std::io::Error) -> String {
    format!("{what} {}: {error}", path.display())
}

/// Everything up to success, inside `env` and `stage`. Returns the version
/// that ended up installed.
async fn build<M: Runner, E: Runner>(
    managed: &M,
    make_runner: &(impl Fn(&Path) -> E + Sync),
    plan: &Plan,
    platform_id: &str,
    dir: &Path,
    env: &Path,
    stage: &Path,
) -> Result<String, String> {
    std::fs::create_dir_all(stage.join("vendored"))
        .map_err(|e| io("Could not create", stage, e))?;
    let download = plan
        .lock
        .map_or(UNLISTED_DOWNLOAD_BYTES, |l| l.download_bytes);
    // The new files, the unpacked environment, and some room.
    let needed = download / 5 * 18;
    if let Ok(free) = fs2::available_space(dir) {
        if free < needed {
            return Err(format!(
                "There is not enough free disk space: about {} MB is needed.",
                needed / 1_000_000 + 1
            ));
        }
    }

    let out = managed
        .run(Call::Python {
            args: venv_args(env),
        })
        .await?;
    if !out.success {
        return Err(format!(
            "The environment could not be made: {}",
            out.stderr.trim()
        ));
    }
    let python = platform::resolve_managed_python_binary(env);
    if !python.exists() {
        return Err(format!(
            "The environment was made, but {} is not in it.",
            python.display()
        ));
    }
    let runner = make_runner(&python);

    let requirements = stage.join("requirements.txt");
    let (pip_args, offline) = if let Some(lock) = plan.lock {
        std::fs::write(&requirements, lock.text)
            .map_err(|e| io("Could not write", &requirements, e))?;
        // The wheel MeedyaDL ships itself (a dependency of pywidevine).
        for (name, bytes) in VENDORED_WHEELS {
            let path = stage.join("vendored").join(name);
            std::fs::write(&path, bytes).map_err(|e| io("Could not write", &path, e))?;
        }
        let out = runner
            .run(Call::Pip {
                args: download_args(stage, &requirements, platform_id),
                offline: false,
            })
            .await?;
        if !out.success {
            return Err(format!("pip download failed: {}", out.stderr.trim()));
        }
        (offline_install_args(stage, &requirements), true)
    } else {
        (
            unlisted_install_args(&plan.package, plan.version.as_deref()),
            false,
        )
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
                    args: vec![requirements.clone().into()],
                })
                .await?,
        )?;
        if !verified.problems.is_empty()
            || !verified
                .checked
                .iter()
                .any(|n| n.eq_ignore_ascii_case(&plan.package))
        {
            return Err(format!(
                "The result was not as listed: {}",
                verified.problems.join("; ")
            ));
        }
    }
    let found: Found = json_line(
        &runner
            .run(Call::Script {
                script: VERSION_SCRIPT,
                args: vec![plan.package.clone().into()],
            })
            .await?,
    )?;
    let Some(version) = found.version else {
        return Err(format!("{} was not installed", plan.package));
    };
    if let Some(want) = &plan.version {
        if !same_version(&version, want) {
            return Err(format!("{want} was expected, but {version} is installed"));
        }
    }

    // The engine's own code must load in its own environment.
    let out = runner
        .run(Call::Python {
            args: args(&["-c", &format!("import {}", plan.package.replace('-', "_"))]),
        })
        .await?;
    if !out.success {
        return Err(format!(
            "{} did not start: {}",
            plan.package,
            out.stderr.trim()
        ));
    }
    Ok(version)
}

/// Installs what [`plan`] decided. On any failure the previous environment
/// and record are as they were. Returns the installed version.
pub(crate) async fn execute<M: Runner, E: Runner>(
    managed: &M,
    make_runner: impl Fn(&Path) -> E + Sync,
    data_dir: &Path,
    plan: &Plan,
    platform_id: &str,
) -> Result<String, String> {
    let dir = super::engine_dir(data_dir, &plan.engine);
    std::fs::create_dir_all(&dir).map_err(|e| io("Could not create", &dir, e))?;
    // Leftovers of an earlier run that stopped part-way.
    super::remove_leftovers(data_dir, &plan.engine);

    let name = stamp();
    let (env, stage): (PathBuf, PathBuf) = (
        dir.join(format!("env-{name}")),
        dir.join(format!("stage-{name}")),
    );
    let cleanup = || {
        let _ = std::fs::remove_dir_all(&env);
        let _ = std::fs::remove_dir_all(&stage);
    };
    let version = match build(managed, &make_runner, plan, platform_id, &dir, &env, &stage).await {
        Ok(version) => version,
        Err(error) => {
            cleanup();
            let first = if error.contains("DO NOT MATCH THE HASHES") {
                "A downloaded file did not match MeedyaDL's list, so it was not installed."
                    .to_string()
            } else {
                format!("MeedyaDL could not install {}.", plan.package)
            };
            return Err(format!(
                "{first} Anything already installed is unchanged.\n\nDetails:\n{error}"
            ));
        }
    };

    // The switch: one write, last.
    let record = Record {
        version: version.clone(),
        checked: plan.lock.is_some(),
        lock_sha256: plan.lock.map(|l| l.sha256.clone()),
        env: format!("env-{name}"),
        base: plan.base.clone(),
        at: crate::utils::time_compat::now_rfc3339(),
        rebuild: false,
    };
    if let Err(error) = super::write_record(data_dir, &plan.engine, &record) {
        cleanup();
        return Err(format!(
            "MeedyaDL could not install {}. Anything already installed is unchanged.\n\n\
             Details:\n{error}",
            plan.package
        ));
    }
    // The old environment, and the stage.
    super::remove_leftovers(data_dir, &plan.engine);
    Ok(version)
}

#[cfg(test)]
#[path = "install_tests.rs"]
pub(in crate::services::engine_env) mod tests;
