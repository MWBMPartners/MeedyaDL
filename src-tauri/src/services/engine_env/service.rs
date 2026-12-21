// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! What needs the running app: one install at a time, no download while an
//! engine is switched, and the answer for "which Python runs this engine".

use std::path::{Path, PathBuf};

use tauri::AppHandle;

use super::install::{self, Decision, Request, VERSION_SCRIPT};
use crate::services::gamdl_install::run::{Call, PythonRunner, Runner};
use crate::utils::platform;

/// MeedyaDL's own Python, which makes the new environments.
pub(crate) fn managed_runner(app: &AppHandle) -> Result<PythonRunner, String> {
    let python = platform::resolve_managed_python_binary(&platform::get_python_dir(app));
    if !python.exists() {
        return Err("Python is not installed. Run the setup wizard first.".to_string());
    }
    Ok(PythonRunner { python })
}

pub(crate) fn env_runner(python: &Path) -> PythonRunner {
    PythonRunner {
        python: python.to_path_buf(),
    }
}

/// Installs `package` in its own environment, switching to it only once it
/// works. `version` is the exact one wanted (`None`: whatever is newest, which
/// no list can cover). `accept_unchecked`: install without a list when there
/// is none.
///
/// Returns the version installed.
pub(crate) async fn install_engine(
    app: &AppHandle,
    engine: &str,
    package: &str,
    version: Option<&str>,
    accept_unchecked: bool,
) -> Result<String, String> {
    let managed = managed_runner(app).map_err(|e| format!("Cannot install {package}: {e}"))?;
    let platform_id = crate::services::gamdl_capabilities::current_platform_id();
    // One change to a Python at a time: this one makes environments from the
    // managed Python, and GAMDL's installs use it too.
    let _one = crate::services::gamdl_install::one_install_at_a_time().await;
    let request = Request {
        engine,
        package,
        version,
        accept_unchecked,
    };
    let plan = match install::plan(&managed, &request, platform_id).await? {
        Decision::Ask { reason } => {
            return Err(format!(
                "{reason} Nothing was installed, because that needs your agreement."
            ))
        }
        Decision::Go(plan) => plan,
    };
    // No download may be running the environment that is about to be replaced.
    let _slot = crate::services::gamdl_install::reserve_queue(app, package).await?;
    let data_dir = platform::get_app_data_dir(app);
    let version = install::execute(&managed, env_runner, &data_dir, &plan, platform_id).await?;
    crate::utils::activity_log::emit_app_log(
        app,
        &if plan.lock.is_some() {
            format!("{package} {version} installed in its own environment; every file matched MeedyaDL's list.")
        } else {
            format!(
                "{package} {version} installed in its own environment without MeedyaDL's file check."
            )
        },
    );
    Ok(version)
}

/// The version of `package` that its own environment really has, or `None`
/// when it is not installed there.
pub(crate) async fn version_in_env(app: &AppHandle, engine: &str, package: &str) -> Option<String> {
    let python: PathBuf = super::python_for(app, engine).ok()?;
    let out = env_runner(&python)
        .run(Call::Script {
            script: VERSION_SCRIPT,
            args: vec![package.into()],
        })
        .await
        .ok()?;
    #[derive(serde::Deserialize)]
    struct Found {
        version: Option<String>,
    }
    crate::services::gamdl_install::run::json_line::<Found>(&out)
        .ok()?
        .version
}
