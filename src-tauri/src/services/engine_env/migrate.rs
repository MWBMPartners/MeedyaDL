// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! Moving an engine out of the shared Python (D-128), and rebuilding an
//! environment that was lost. Nothing here asks the person to do anything
//! (D-103), and nothing deletes until the replacement works:
//!
//! 1. an engine found in the shared Python and with no environment of its own
//!    gets one, at the same version, built beside the shared Python;
//! 2. only after that environment starts, the engine is removed from the
//!    shared Python (its own files only; packages it brought are left, since
//!    removing one could break GAMDL);
//! 3. if that left GAMDL marked "not checked" and a checked list covers the
//!    installed GAMDL, that same GAMDL version is installed again from its
//!    list, through the existing install code.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::LazyLock;
use std::time::Duration;

use tokio::sync::Notify;

use tauri::AppHandle;

use super::install::{self, Decision, Request, VERSION_SCRIPT};
use super::{read_record, service};
use crate::services::gamdl_install::run::{Call, Runner};
use crate::utils::platform;

/// The engines that can be found in the shared Python.
const KNOWN: &[(&str, &str)] = &[("votify", "votify"), ("ofscraper", "ofscraper")];

#[derive(serde::Deserialize)]
struct Found {
    version: Option<String>,
}

/// Builds the engine's own environment if the shared Python has the engine and
/// no environment exists yet. Returns the version and whether it was checked.
pub(crate) async fn move_out<M: Runner, E: Runner>(
    managed: &M,
    make_runner: impl Fn(&Path) -> E + Sync,
    data_dir: &Path,
    platform_id: &str,
    engine: &str,
    package: &str,
    recommended: Option<&str>,
) -> Result<Option<(String, bool)>, String> {
    if read_record(data_dir, engine).is_some() {
        return Ok(None);
    }
    let out = managed
        .run(Call::Script {
            script: VERSION_SCRIPT,
            args: vec![package.into()],
        })
        .await?;
    let found: Found = crate::services::gamdl_install::run::json_line(&out)?;
    let Some(found) = found.version else {
        return Ok(None);
    };

    // The same version from a checked list if there is one; else the tested
    // version from a list; else the same version unchecked, which is no worse
    // than the shared install it replaces.
    let mut chosen = None;
    for version in std::iter::once(found.as_str()).chain(recommended) {
        let request = Request {
            engine,
            package,
            version: Some(version),
            accept_unchecked: false,
        };
        if let Decision::Go(plan) = install::plan(managed, &request, platform_id).await? {
            chosen = Some(plan);
            break;
        }
    }
    let plan = match chosen {
        Some(plan) => plan,
        None => {
            let request = Request {
                engine,
                package,
                version: Some(&found),
                accept_unchecked: true,
            };
            match install::plan(managed, &request, platform_id).await? {
                Decision::Go(plan) => plan,
                Decision::Ask { reason } => return Err(reason),
            }
        }
    };
    let version = install::execute(managed, make_runner, data_dir, &plan, platform_id).await?;
    Ok(Some((version, plan.lock.is_some())))
}

/// Removes `package` from the shared Python. Only call this once its own
/// environment works.
pub(crate) async fn uninstall_from_shared<M: Runner>(
    managed: &M,
    package: &str,
) -> Result<(), String> {
    let out = managed
        .run(Call::Pip {
            args: ["uninstall", "-y", package].map(Into::into).to_vec(),
            offline: false,
        })
        .await?;
    if out.success {
        Ok(())
    } else {
        Err(format!(
            "pip uninstall {package} failed: {}",
            out.stderr.trim()
        ))
    }
}

/// Rebuilds an environment that was marked after the Python was replaced, or
/// that no longer starts, at the version recorded. Returns that version.
pub(crate) async fn repair<M: Runner, E: Runner>(
    managed: &M,
    make_runner: impl Fn(&Path) -> E + Sync,
    data_dir: &Path,
    platform_id: &str,
    engine: &str,
    package: &str,
) -> Result<Option<String>, String> {
    let Some(record) = read_record(data_dir, engine) else {
        // Only leftovers of an install that stopped part-way.
        super::remove_leftovers(data_dir, engine);
        return Ok(None);
    };
    super::remove_leftovers(data_dir, engine);
    let works = match super::python_for_dir(data_dir, engine) {
        Ok(python) => make_runner(&python)
            .run(Call::Python {
                args: ["-c", "pass"].map(Into::into).to_vec(),
            })
            .await
            .is_ok_and(|o| o.success),
        Err(_) => false,
    };
    if works && !record.rebuild {
        return Ok(None);
    }
    let request = Request {
        engine,
        package,
        version: Some(&record.version),
        // It was installed before, so a missing list changes nothing.
        accept_unchecked: true,
    };
    let Decision::Go(plan) = install::plan(managed, &request, platform_id).await? else {
        return Err("the rebuild could not be planned".into());
    };
    install::execute(managed, make_runner, data_dir, &plan, platform_id)
        .await
        .map(Some)
}

/// Runs at start-up, after GAMDL's own recovery: repairs and moves engines,
/// then puts GAMDL's check right if the move left it unchecked.
pub(crate) fn start(app: &AppHandle) {
    let app = app.clone();
    // Set before the task starts, so nothing that begins right after start-up
    // can slip in ahead of the move.
    MOVING.store(true, Ordering::SeqCst);
    tauri::async_runtime::spawn(async move {
        // Clears the flag however this task ends, a panic included, so a
        // Spotify download never waits the full ten minutes (#1626 item 7).
        let _settled = MovingGuard;
        for (engine, package) in KNOWN {
            if let Err(e) = one(&app, engine, package).await {
                log::warn!("Engine environment for {package}: {e}");
            }
        }
    });
}

/// Clears [`MOVING`] and tells the waiters when dropped.
struct MovingGuard;

impl Drop for MovingGuard {
    fn drop(&mut self) {
        MOVING.store(false, Ordering::SeqCst);
        SETTLED.notify_waiters();
    }
}

/// True from [`start`] until the repairs and moves have all finished.
static MOVING: AtomicBool = AtomicBool::new(false);
static SETTLED: LazyLock<Notify> = LazyLock::new(Notify::new);

/// How long a Spotify download waits for the move before going ahead anyway.
const SETTLE_LIMIT: Duration = Duration::from_secs(600);

/// Waits until the start-up move of the engines has finished, so a Spotify
/// download never starts in an environment that is being replaced. Returns at
/// once when nothing is moving; gives up after ten minutes.
pub(crate) async fn wait_until_settled() {
    let wait = async {
        loop {
            // Ask to be told BEFORE looking, so a finish in between is not missed.
            let told = SETTLED.notified();
            tokio::pin!(told);
            told.as_mut().enable();
            if !MOVING.load(Ordering::SeqCst) {
                return;
            }
            told.await;
        }
    };
    if tokio::time::timeout(SETTLE_LIMIT, wait).await.is_err() {
        log::warn!("The engine move is taking long; going ahead");
    }
}

async fn one(app: &AppHandle, engine: &str, package: &str) -> Result<(), String> {
    use crate::utils::activity_log::emit_app_log;
    let Ok(managed) = service::managed_runner(app) else {
        return Ok(());
    };
    let data_dir = platform::get_app_data_dir(app);
    let platform_id = crate::services::gamdl_capabilities::current_platform_id();
    let recommended = (engine == super::VOTIFY).then(|| {
        crate::services::votify_capabilities::support_window()
            .recommended
            .clone()
    });

    let guard = crate::services::gamdl_install::one_install_at_a_time().await;
    if let Some(version) = repair(
        &managed,
        service::env_runner,
        &data_dir,
        platform_id,
        engine,
        package,
    )
    .await?
    {
        emit_app_log(
            app,
            &format!("{package} {version} was rebuilt in its own environment."),
        );
    }
    let moved = move_out(
        &managed,
        service::env_runner,
        &data_dir,
        platform_id,
        engine,
        package,
        recommended.as_deref(),
    )
    .await?;
    let Some((version, checked)) = moved else {
        return Ok(());
    };
    // Its own environment works; now it can leave the shared Python.
    let removed = uninstall_from_shared(&managed, package).await;
    drop(guard);
    emit_app_log(
        app,
        &format!(
            "{package} {version} moved into its own environment{}.",
            if checked {
                ", checked against MeedyaDL's list"
            } else {
                ""
            }
        ),
    );
    if let Err(e) = removed {
        log::warn!("{e}");
        return Ok(());
    }

    // Its install may have left GAMDL marked "not checked": put that right
    // from GAMDL's own list, the same version, when a list covers it.
    if let Ok(Some(gamdl)) = crate::services::gamdl_service::get_gamdl_version(app).await {
        if crate::services::gamdl_install::installed_without_check(app, &gamdl) {
            match crate::services::gamdl_install::install(
                app,
                &gamdl,
                crate::services::gamdl_install::Route::Reinstall,
                false,
            )
            .await
            {
                Ok(crate::services::gamdl_install::InstallOutcome::Installed { version }) => {
                    emit_app_log(
                        app,
                        &format!(
                            "GAMDL {version} was installed again from MeedyaDL's checked list."
                        ),
                    );
                }
                // No list covers it: the record honestly stays "not checked".
                Ok(_) => {}
                Err(e) => log::warn!("GAMDL could not be re-checked: {e}"),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "migrate_tests.rs"]
mod tests;
