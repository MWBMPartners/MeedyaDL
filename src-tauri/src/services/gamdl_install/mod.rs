// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! Installing GAMDL from a checked file list (#1582, decision D-117,
//! design `docs/plans/2026-12-10-verified-gamdl-installs-design.md`).
//!
//! [`install`] is the only way the app installs GAMDL. `lock.rs` holds the
//! lists compiled into the app; `run.rs` does the install and puts the
//! previous copy back if it fails. This file adds what needs the running app:
//! one install at a time, no download while the packages are swapped, and the
//! activity-log lines.

pub(crate) mod lock;
pub(crate) mod run;

use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Manager};
use tokio::sync::{Mutex, MutexGuard};

use crate::services::download_queue::{process_queue, InstallWaiting, QueueHandle, ShutdownSignal};
use crate::utils::activity_log::emit_app_log;
use crate::utils::platform;
pub(crate) use run::Route;

/// What an install request came to.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum InstallOutcome {
    Installed {
        version: String,
    },
    /// Nothing was changed. The person is asked, and only their yes sends
    /// the request again with `accept_unchecked`.
    NeedsConsent {
        version: String,
        reason: String,
        /// The GAMDL installed now, which keeping is recommended.
        current: Option<String>,
    },
}

/// One change to MeedyaDL's Python at a time.
static INSTALL: Mutex<()> = Mutex::const_new(());

pub(crate) async fn one_install_at_a_time() -> MutexGuard<'static, ()> {
    INSTALL.lock().await
}

/// The download queue's slot, held while packages are being replaced, so no
/// download is running them (on Windows a running GAMDL holds its files
/// open). Given back, and the queue started again, when dropped.
pub(crate) struct QueueSlot {
    app: AppHandle,
    number: u64,
}

impl Drop for QueueSlot {
    fn drop(&mut self) {
        let (app, number) = (self.app.clone(), self.number);
        let Some(queue) = app.try_state::<QueueHandle>().map(|q| q.inner().clone()) else {
            return;
        };
        tauri::async_runtime::spawn(async move {
            queue.lock().await.release_maintenance(number);
            let stopping = app.state::<ShutdownSignal>().is_triggered();
            if !stopping {
                process_queue(app, queue).await;
            }
        });
    }
}

/// The "an install is waiting" mark. If the wait is given up (the app is
/// closing, or the install is dropped), the queue is started again.
struct Waiting {
    app: AppHandle,
    queue: QueueHandle,
    mark: Option<InstallWaiting>,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        // `None`: the slot was got, and [`QueueSlot`] restarts the queue.
        let Some(mark) = self.mark.take() else {
            return;
        };
        drop(mark);
        let (app, queue) = (self.app.clone(), self.queue.clone());
        tauri::async_runtime::spawn(async move {
            if !app.state::<ShutdownSignal>().is_triggered() {
                process_queue(app, queue).await;
            }
        });
    }
}

/// Waits until no download is running, and keeps it that way. While it
/// waits, the running download finishes and nothing new starts.
pub(crate) async fn reserve_queue(
    app: &AppHandle,
    what: &str,
) -> Result<Option<QueueSlot>, String> {
    let Some(queue) = app.try_state::<QueueHandle>().map(|q| q.inner().clone()) else {
        return Ok(None);
    };
    let mut waiting = Waiting {
        app: app.clone(),
        queue: queue.clone(),
        mark: None,
    };
    loop {
        if app.state::<ShutdownSignal>().is_triggered() {
            return Err("MeedyaDL is closing, so nothing was installed.".to_string());
        }
        let mut say = false;
        let reserved = {
            let mut q = queue.lock().await;
            let reserved = q.reserve_install();
            if reserved.is_none() && waiting.mark.is_none() {
                waiting.mark = Some(q.install_is_waiting());
                say = true;
            }
            reserved
        };
        if let Some(number) = reserved {
            // Got it: the slot itself now keeps downloads out.
            drop(waiting.mark.take());
            return Ok(Some(QueueSlot {
                app: app.clone(),
                number,
            }));
        }
        if say {
            emit_app_log(
                app,
                &format!("Waiting for the current download to finish before installing {what}"),
            );
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

fn paths(app: &AppHandle) -> run::Paths {
    run::Paths {
        data_dir: platform::get_app_data_dir(app),
        python_dir: platform::get_python_dir(app),
    }
}

fn runner(app: &AppHandle) -> Result<run::PythonRunner, String> {
    let python = platform::resolve_managed_python_binary(&platform::get_python_dir(app));
    if !python.exists() {
        return Err(
            "Cannot install GAMDL: Python is not installed. Run the setup wizard first."
                .to_string(),
        );
    }
    Ok(run::PythonRunner { python })
}

/// Installs exactly `version`. The caller has already refused versions that
/// must not be installed.
///
/// From a checked file list when there is one. Otherwise nothing happens and
/// the person is asked, unless `accept_unchecked` says they already agreed.
pub(crate) async fn install(
    app: &AppHandle,
    version: &str,
    route: Route,
    accept_unchecked: bool,
) -> Result<InstallOutcome, String> {
    let _one = one_install_at_a_time().await;
    let runner = runner(app)?;
    let platform = crate::services::gamdl_capabilities::current_platform_id();
    let plan = match run::plan(&runner, version, platform, accept_unchecked).await? {
        run::Decision::Ask { reason, current } => {
            return Ok(InstallOutcome::NeedsConsent {
                version: version.to_string(),
                reason,
                current,
            })
        }
        run::Decision::Go(plan) => plan,
    };
    let _slot = reserve_queue(app, &format!("GAMDL {version}")).await?;
    run::execute(&runner, &paths(app), &plan, route, platform).await?;
    emit_app_log(
        app,
        &if plan.lock.is_some() {
            format!("GAMDL {version} installed; every file matched MeedyaDL's list.")
        } else {
            format!("GAMDL {version} installed without MeedyaDL's file check, as you chose.")
        },
    );
    Ok(InstallOutcome::Installed {
        version: version.to_string(),
    })
}

/// At start-up, before anything uses Python: finishes an install that the
/// last run did not.
pub(crate) fn recover_at_start(app: &AppHandle) {
    match run::recover(&paths(app)) {
        Ok(false) => {}
        Ok(true) => {
            log::warn!("An unfinished GAMDL update was put back at start-up");
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let line = match crate::services::gamdl_service::get_gamdl_version(&app).await {
                    Ok(Some(v)) => format!(
                        "The last GAMDL update did not finish, so your previous GAMDL {v} has \
                         been put back."
                    ),
                    _ => "The last GAMDL update did not finish, so MeedyaDL has put things back \
                          as they were."
                        .to_string(),
                };
                emit_app_log(&app, &line);
            });
        }
        Err(e) => log::error!("An unfinished GAMDL update could not be put back: {e}"),
    }
}

/// Whether the installed GAMDL (`version`) is one MeedyaDL installed without
/// its file check, or whose packages were changed since.
pub(crate) fn installed_without_check(app: &AppHandle, version: &str) -> bool {
    run::read_record(&platform::get_app_data_dir(app))
        .is_some_and(|r| !r.checked && lock::same_version(&r.version, version))
}

/// Another part of the app changed packages in the same Python.
pub(crate) fn mark_unchecked(app: &AppHandle) {
    run::mark_unchecked(&platform::get_app_data_dir(app));
}

/// The Python was replaced: what was kept for the old one no longer applies.
pub(crate) fn forget_records(data_dir: &std::path::Path) {
    run::forget(data_dir);
}
