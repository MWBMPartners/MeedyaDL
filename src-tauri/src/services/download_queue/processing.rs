// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// The queue processing pump: process_queue, download execution, and Spotify dispatch.
//
// Extracted verbatim from the former single-file `download_queue.rs`
// during the behaviour-preserving module split. `use super::*;` pulls in
// the shared imports and sibling items re-exported by the module root.

use super::*;

use super::checking::log_not_checked;

// ============================================================

/// What the queue does when it looks at itself after work has stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DrainAction {
    /// Still busy: nothing is consumed and nothing is announced.
    NotIdle,
    /// Quiet, but nothing ran since the last time: do nothing (#1169).
    NothingRan,
    /// Quiet after an Abort: no "Queue finished", no after-queue action.
    Aborted,
    /// Quiet after real work: announce it and run the after-queue action.
    Finished,
}

/// Decides what a drain does from the facts read under the queue lock.
/// Pure, so every combination can be tested.
#[must_use]
pub(crate) fn decide_drain(idle: bool, ran: bool, was_aborted: bool) -> DrainAction {
    if !idle {
        DrainAction::NotIdle
    } else if !ran {
        DrainAction::NothingRan
    } else if was_aborted {
        DrainAction::Aborted
    } else {
        DrainAction::Finished
    }
}

/// Finishes the queue if it has gone quiet: "Queue finished", the stalled-run
/// lines and the after-queue action, each once. It never checks the internet,
/// the output folder or cookies, and never starts anything, so it is safe to
/// call straight after a Cancel, Delete, Clear or Abort (#1432). The normal
/// queue loop uses the same function when it finds nothing left to start.
pub(crate) async fn finish_queue_if_drained(app: &AppHandle, queue: &QueueHandle) {
    super::staging::live::discard_dropped(app, queue).await;
    let app = app.clone();
    let (is_idle, was_aborted, ran, still_running_stalled) = {
        let mut q = queue.lock().await;
        let idle = q.is_idle();
        // Only consume the record when the queue has actually gone
        // quiet.
        //
        // This function is also reached while a download is still
        // running — another request arrives, the concurrency limit is
        // already met, and nothing is handed out. Clearing the record
        // then would wipe the fact that the queue HAD been busy, and
        // the last item finishing would look like nothing had ever
        // run. Anyone who set "shut down when the downloads are done"
        // would find it silently stopped happening.
        //
        // Consuming it only when idle keeps the two cases apart: the
        // queue was never busy (nothing to act on) versus the queue
        // was busy and has now finished (act on it).
        let ran = if idle {
            q.take_ran_since_drain()
        } else {
            false
        };
        // Runs marked stuck over an hour ago that are still going
        // no longer hold the queue back (#1432, STALLED_RUN_WAIT).
        // Noted now, as this queue run ends, so each is named once
        // and its later result is not counted in the next run.
        let still_running_stalled = if idle && ran {
            q.summarise_live_stalled_runs()
        } else {
            Vec::new()
        };
        // The abort record is taken the same way (#1432 review): only
        // once the queue is really quiet. A stalled run that is still
        // going keeps the queue busy; taking the record then would
        // forget the Abort, and the queue going quiet later would fire
        // "Queue finished" and the after-queue action (which may shut
        // the computer down) straight after the person aborted.
        let was_aborted = if idle {
            q.take_recently_aborted()
        } else {
            false
        };
        (idle, was_aborted, ran, still_running_stalled)
    };
    // One plain line per download that was marked stuck and was
    // still running when the queue finished (#1432), written
    // before any after-queue action (which may be a shut-down).
    // Not after an abort: the person stopped the queue themselves.
    for name in still_running_stalled.iter().filter(|_| !was_aborted) {
        emit_app_log(
            &app,
            &format!(
                "{name}: this download was marked as stuck and was still running \
                     when the queue finished. MeedyaDL waited an hour for it, then \
                     carried on."
            ),
        );
    }
    match decide_drain(is_idle, ran, was_aborted) {
        DrainAction::NotIdle => {}
        DrainAction::NothingRan => {
            // Nothing ran, so nothing drained (#1169).
            //
            // The after-queue action is what happens when downloads
            // finish, and the user can set it to shut down or restart
            // their computer. It used to fire whenever the queue was
            // found idle, including when it had never been busy. So
            // pressing Start Queue on an empty queue could shut the
            // machine down, which reads as the app crashing it.
            log::debug!("Queue idle but nothing ran — not firing the post-queue action");
        }
        DrainAction::Aborted => {
            log::info!("Queue idle after abort — suppressing post-queue action (#620)");
            emit_app_log(&app, "Queue drained by abort — skipping post-queue action");
            // The counts belong to a run that was stopped, not
            // finished; the next run starts from zero (#1431).
            crate::services::notification_service::reset_queue_run_counts();
        }
        DrainAction::Finished => {
            // "Queue finished: 5 downloaded, 1 failed" -- by the
            // one notification rule, before any after-queue action
            // (which may be a shut-down) runs (#1431).
            crate::services::notification_service::notify_queue_finished(&app);
            execute_after_queue_action(&app);
        }
    }
}

/// Processes the next queued download if a slot is available.
///
/// This function is called after enqueueing a new item, after a download
/// completes, or after a retry/fallback. It spawns a background task
/// for the download and sets up event forwarding to the frontend.
///
/// Returns a boxed future to support recursive calls from within
/// `tokio::spawn` (standard pattern for recursive async in Rust).
///
/// # Arguments
/// * `app` - Tauri app handle for event emission and path resolution
/// * `queue` - Shared queue handle
// Monolithic by necessity: this function orchestrates the entire queue lifecycle
// including async closures with complex move semantics, cancellation polling,
// fallback/retry decision trees, companion spawning, and recursive self-calls.
// Extracting helper functions would require passing many Arc/Mutex handles and
// would fragment the sequential orchestration logic without meaningful benefit.
#[allow(clippy::too_many_lines)]
pub fn process_queue(
    app: AppHandle,
    queue: QueueHandle,
) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move {
        // === Pre-flight health checks (once per queue batch) ===
        // Run lightweight health checks before processing to warn the user about
        // potential issues (no internet, expired cookies, wrapper down). These are
        // non-blocking warnings — the queue proceeds regardless. A 60-second
        // cooldown prevents duplicate warnings during cascading process_queue() calls.
        {
            let should_run = {
                let q = queue.lock().await;
                q.should_run_preflight()
            };

            if should_run {
                // Mark as run first to prevent concurrent duplicate checks
                {
                    let mut q = queue.lock().await;
                    q.mark_preflight_run();
                }

                let settings = load_settings_for_queue(&app);

                // Tell the user we're about to verify the prerequisites.
                // The old wording ("Pre-flight checks passed") was flagged
                // in #578 as jargon — even dev-literate users couldn't tell
                // whether something had broken or succeeded. Emitting a
                // user-facing "Checking..." line before the result gives
                // the activity log a clear question-and-answer shape.
                emit_app_log(
                    &app,
                    "Checking internet connection, output folder, and account…",
                );

                // The wrapper checks below pick the newer or older wrapper
                // from the detected GAMDL version (and the decryption
                // address follows it, #1433). On the first run of a session
                // that version may not be known yet, so find it out first;
                // the answer is remembered by `get_gamdl_version`.
                if settings.use_wrapper
                    && crate::services::gamdl_capabilities::detected_version().is_none()
                {
                    let _ = gamdl_service::get_gamdl_version(&app).await;
                }

                // Build every preflight check as a future first, then await
                // them one at a time further down ("Await the async checks").
                // In Rust, a future does nothing until it is awaited — building
                // them all up front does NOT make them run at the same time,
                // it's just where they're built. They still run one after
                // another. The reason to build them all here first, rather
                // than inline with each `.await`, is so every "does this
                // check even apply?" decision (wrapper v1 vs v2, cookies vs
                // wrapper, output path resolution) sits together in one
                // place instead of being interleaved with the awaiting.
                // This is a once-per-batch, queue-wide check (not tied to a
                // single item), and a batch can mix services — so unlike the
                // per-download `check_internet_before_download` IPC command
                // (A1), there's no single unambiguous URL to detect a service
                // from here. Passing `None` preserves the pre-A1 behaviour:
                // Tier 2 always probes the Apple Music API for this
                // queue-wide check.
                let internet_future =
                    crate::services::health_check_service::check_internet_connectivity(None);
                // #853: pick wrapper-v1 vs wrapper-v2 preflights based on the
                // detected GAMDL release. v1 needs the three sockets (account
                // HTTP + m3u8 TCP + decrypt TCP); v2 (≥ 3.6) needs the single
                // HTTP /health endpoint + an authenticated session
                // verification via /me.
                use crate::services::gamdl_capabilities::{supports, GamdlFeature};
                let use_wrapper_v2 = settings.use_wrapper && supports(GamdlFeature::WrapperUrl);
                // Which checks apply is decided from the wrapper era of the
                // installed GAMDL (see `checks_for_era`); the 1.0.0 era
                // (GAMDL 4.1+) has its own `/info` and `/session` checks and
                // never probes a decryption port.
                let era_checks = crate::services::health_check_service::checks_for_era(
                    settings.use_wrapper,
                    crate::services::gamdl_capabilities::detected_wrapper_era(),
                    supports(GamdlFeature::WrapperM3u8Ip),
                    supports(GamdlFeature::WrapperDecryptHostPort),
                );
                // An empty "Wrapper URL" setting means automatic: the
                // standard address for the installed GAMDL.
                let wrapper_url_in_use =
                    crate::utils::wrapper_address::effective_wrapper_url_now(&settings.wrapper_url);

                // -- wrapper-v1 (GAMDL ≤ 3.5.x) --
                let wrapper_future = if era_checks.v1_account {
                    Some(crate::services::health_check_service::check_wrapper_health(
                        &settings.wrapper_account_url,
                    ))
                } else {
                    None
                };
                // GAMDL v3.1+ fetches HLS URLs from the wrapper's m3u8 socket
                // when `--use-wrapper` is set. Skip the probe on older
                // releases (flag is ignored there) and on v3.6+ (replaced by
                // wrapper-v2 single endpoint).
                let wrapper_m3u8_future = if era_checks.v1_m3u8 {
                    Some(
                        crate::services::health_check_service::check_wrapper_m3u8_health(
                            &settings.wrapper_m3u8_ip,
                        ),
                    )
                } else {
                    None
                };
                // Wrapper decryption socket reachability (#743). Needed for
                // every wrapper-v1 release. Cookie downloads still skip the
                // probe (no decrypt socket consulted). wrapper-v2 had no
                // equivalent TCP probe through GAMDL 3.8.1 — decryption was
                // bundled into the single HTTP endpoint — but GAMDL 3.8.2
                // (`GamdlFeature::WrapperDecryptHostPort`) split decryption
                // back out onto its own native TCP host/port pair, so the
                // same probe now also applies to wrapper-v2 on 3.8.2 to 4.0.x (4.1 removed the
                // decryption options, so there is nothing to probe).
                let decrypt_address = crate::utils::wrapper_address::effective_decrypt_address(
                    &settings.wrapper_decrypt_ip,
                    &wrapper_url_in_use,
                    &settings.wrapper_account_url,
                    use_wrapper_v2,
                );
                let wrapper_decrypt_future = if era_checks.decrypt_probe {
                    Some(
                        crate::services::health_check_service::check_wrapper_decrypt_health(
                            &decrypt_address,
                        ),
                    )
                } else {
                    None
                };

                // -- wrapper-v2 (GAMDL ≥ 3.6, #853) --
                let wrapper_v2_health_future = if era_checks.v2_health {
                    Some(
                        crate::services::health_check_service::check_wrapper_v2_health(
                            &wrapper_url_in_use,
                        ),
                    )
                } else {
                    None
                };
                // One future for both: the older `/me` sign-in check, or
                // (Wrapper v2 1.x, GAMDL 4.1+) the `/info` then `/session`
                // check. Both are reported under the same check name, so the
                // screen needs no new case.
                let wrapper_v2_auth_future =
                    crate::services::health_check_service::sign_in_check_for(era_checks).map(
                        |check| {
                            crate::services::health_check_service::run_sign_in_check(
                                check,
                                &wrapper_url_in_use,
                            )
                        },
                    );

                // Output path writability check — verify the resolved output directory
                // is accessible before starting downloads. Catches disconnected cloud
                // mounts, full disks, and permission issues.
                let output_path_for_check = super::run_folder::folder_for_write_check(&settings);
                let output_path_future = output_path_for_check
                    .as_ref()
                    .map(|path| crate::services::health_check_service::check_output_path(path));

                // Cookie check is synchronous (file I/O only) — run when not using wrapper
                let cookie_warning = if !settings.use_wrapper {
                    if let Some(ref path) = settings.cookies_path {
                        crate::services::health_check_service::validate_cookies(path)
                    } else {
                        Some(crate::services::health_check_service::PreflightWarning {
                        check: crate::services::health_check_service::PreflightCheck::Cookies,
                        message: "No cookies file configured. Apple Music downloads require authentication via cookies or wrapper.".to_string(),
                    })
                    }
                } else {
                    None
                };

                // Await the async checks
                let internet_warning = internet_future.await;
                let wrapper_warning = match wrapper_future {
                    Some(fut) => fut.await,
                    None => None,
                };
                let wrapper_m3u8_warning = match wrapper_m3u8_future {
                    Some(fut) => fut.await,
                    None => None,
                };
                let wrapper_decrypt_warning = match wrapper_decrypt_future {
                    Some(fut) => fut.await,
                    None => None,
                };
                let wrapper_v2_health_warning = match wrapper_v2_health_future {
                    Some(fut) => fut.await,
                    None => None,
                };
                let wrapper_v2_auth_warning = match wrapper_v2_auth_future {
                    Some(fut) => fut.await,
                    None => None,
                };
                let output_path_warning = match output_path_future {
                    Some(fut) => fut.await,
                    None => None,
                };

                // Build the list of checks that were actually run, paired with their result.
                // Each entry is (check_type, warning_option). We use this to:
                //   - Emit "preflight-warning" for checks that failed
                //   - Emit "preflight-cleared" for checks that passed (so the frontend
                //     can dismiss stale warning toasts from a previous cycle)
                let checks_run: Vec<(
                    crate::services::health_check_service::PreflightCheck,
                    Option<crate::services::health_check_service::PreflightWarning>,
                )> = {
                    use crate::services::health_check_service::PreflightCheck;
                    let mut v = vec![(PreflightCheck::Internet, internet_warning)];
                    if !settings.use_wrapper {
                        v.push((PreflightCheck::Cookies, cookie_warning));
                    }
                    if era_checks.v1_account {
                        v.push((PreflightCheck::Wrapper, wrapper_warning));
                        // Only checked when GAMDL supports it; when the
                        // capability gate returned `None` above, this entry
                        // carries `None` and the loop emits a "cleared"
                        // event so any stale toast is dismissed.
                        v.push((PreflightCheck::WrapperM3u8, wrapper_m3u8_warning));
                    }
                    if era_checks.v2_health {
                        // wrapper-v2 single-endpoint preflights (#853).
                        v.push((PreflightCheck::WrapperV2Health, wrapper_v2_health_warning));
                        v.push((PreflightCheck::WrapperV2Auth, wrapper_v2_auth_warning));
                    }
                    // Decrypt probe runs on every wrapper-v1 download
                    // regardless of GAMDL version — the decrypt flag exists
                    // in every supported wrapper-v1 release (#743) — and,
                    // from GAMDL 3.8.2 to 4.0.x, on wrapper-v2 too now that
                    // decryption was split back out onto its own native TCP
                    // host/port (`GamdlFeature::WrapperDecryptHostPort`),
                    // closing the same #743 bug class (silently falling
                    // back to the compile-time 127.0.0.1 default on
                    // remote/LAN wrapper setups) for wrapper-v2 users.
                    // Single push site — `use_wrapper_v1` and
                    // `use_wrapper_v2` are mutually exclusive so this
                    // matches the `wrapper_decrypt_future` gate above
                    // exactly and avoids moving `wrapper_decrypt_warning`
                    // from two branches.
                    if era_checks.decrypt_probe {
                        v.push((PreflightCheck::WrapperDecrypt, wrapper_decrypt_warning));
                    }
                    // Always check output path (applies to all auth modes)
                    v.push((PreflightCheck::OutputPath, output_path_warning));
                    v
                };

                let mut any_warnings = false;
                for (check, warning) in checks_run {
                    if let Some(w) = warning {
                        any_warnings = true;
                        log::warn!("Pre-flight warning ({check:?}): {}", w.message);
                        // Warnings keep the "Pre-flight:" prefix — the word
                        // "warning" is more useful context than the technical
                        // phrase on the all-OK path, and the preflight-warning
                        // event below drives a user-visible toast regardless.
                        emit_app_log(&app, &format!("Pre-flight warning: {}", w.message));
                        let _ = app.emit("preflight-warning", &w);
                    } else {
                        // Check passed — dismiss any stale toast for this check.
                        //
                        // The name must be serialised, not printed. The warning
                        // event serialises the same value, and the type asks
                        // serde for lower_snake_case, so a warning arrives as
                        // "internet" and the screen keys its message on that.
                        // Printing the value instead gave "Internet", with a
                        // capital letter, so the two never matched and NO
                        // pre-flight warning has ever cleared itself. A message
                        // saying there is no internet stayed on screen after
                        // the connection came back, for every check, always.
                        let _ =
                            app.emit("preflight-cleared", &serde_json::json!({ "check": check }));
                    }
                }
                if !any_warnings {
                    // Plain-English all-clear message (#578). Describes what
                    // was verified and what happens next, so the user — dev
                    // or otherwise — doesn't have to infer the outcome from
                    // the phrase "Pre-flight checks passed". The explicit
                    // enumeration of the three verified prerequisites matches
                    // the "Checking..." line that fired at the start so the
                    // activity-log pair reads as a coherent question-and-
                    // answer.
                    emit_app_log(
                        &app,
                        "Ready to download — internet, output folder, and account all verified",
                    );
                }
            }
        }

        // Acquire the queue lock briefly to check for the next pending item.
        // The lock is released immediately after to avoid holding it during the download.
        let pending = {
            let mut q = queue.lock().await;
            q.next_pending()
        };

        // If no items are pending (queue empty or max concurrent reached), exit.
        // When the queue is truly idle (no active + no pending), execute the
        // configured after-queue action (e.g., shutdown, close app) — unless
        // the drain was caused by a user-initiated abort (#620), in which
        // case `take_recently_aborted` returns `true` and we suppress the
        // post-queue action this time around.
        let Some(started) = pending else {
            finish_queue_if_drained(&app, &queue).await;
            return;
        };
        let StartedAttempt {
            attempt,
            urls,
            mut options,
            service: item_service,
        } = started;
        let download_id = attempt.id.clone();
        // The guard that gives this attempt's slot back however its work
        // ends (#706, #1432). Made here, the moment the slot is taken, so
        // even a panic in the set-up below cannot leave the queue stuck; it
        // travels with the attempt's work and also starts the queue again
        // if it is the one that frees the slot.
        let slot_guard = ActiveSlotGuard::new(queue.clone(), attempt.clone()).with_app(app.clone());

        // Determine if this is an Apple Music download for service-aware routing.
        // Used to guard Apple Music-specific enrichment and companion features.
        let is_apple_music =
            item_service.as_deref() == Some("apple-music") || item_service.is_none(); // Legacy items default to Apple Music

        log::info!("Processing download {download_id}");

        // Capture download start time for the manifest file. This is when
        // the first file begins downloading, not when enrichment finishes.
        let download_started_at = crate::utils::time_compat::now_rfc3339();
        // The History entry this attempt writes on success; kept so a failed
        // file check changes only that entry, never a newer one for the same
        // link.
        let history_entry_id = uuid::Uuid::new_v4().to_string();

        // M9-7: Look up this item's engine for the new top-of-loop
        // dispatch fork. Branching on engine (not service) is
        // forward-compatible with M10's shared `ytdlp` engine across
        // YouTube + BBC iPlayer; the synthesis agent's "service" key
        // was the right structural intervention point but the
        // adversarial-critique agent's "engine" key is the right
        // semantic key. See the M9-7 design doc.
        let item_engine: Option<String> = {
            let q = queue.lock().await;
            q.items
                .iter()
                .find(|i| i.status.id == download_id)
                .and_then(|i| i.status.engine.clone())
        };

        // M9-7: Spotify (votify) dispatch fork. This block OWNS the
        // entire lifetime of a Spotify queue item — from gate
        // re-validation through votify spawn to set_complete /
        // set_error + counter increment + best-effort manifest
        // write + queue cascade — and never falls through to the
        // GAMDL pipeline below.
        //
        // The four design choices the adversarial-critique agent
        // flagged as ship-blockers are all addressed here:
        //
        // 1. **Cancellation polling**: routed through
        //    `engine_runner::run_engine_with_queue` which holds the
        //    QueueHandle and runs a 250 ms poll loop. Cancel button
        //    actually cancels.
        // 2. **Queue progress updates**: same — `update_item_progress`
        //    fires on every parsed event so the queue row caption /
        //    progress / track counters tick during the download.
        // 3. **Partial-success detection**: post-run audio-file count
        //    is compared against `urls.len()`. Less than half landed
        //    → `set_error` instead of `set_complete`.
        // 4. **Dispatch-gate re-validation**: the four-outcome gate
        //    fires again here, not just at the IPC boundary. Closes
        //    the crash-restore loophole the critique surfaced.
        //
        // Returns (not continues) — `process_queue` is recursive,
        // not loop-bodied; the arm's spawned task cascades back via
        // `process_queue(app, queue).await` when it finishes.
        if item_engine.as_deref() == Some("votify") {
            run_spotify_dispatch_arm(
                app.clone(),
                queue.clone(),
                attempt.clone(),
                slot_guard,
                urls.clone(),
                download_started_at.clone(),
            )
            .await;
            return;
        }

        // Emit a clear separator in the activity log so users can easily
        // distinguish where one queue item ends and the next begins.
        // Includes codec and quality info for debugging.
        let separator_url = urls.first().cloned().unwrap_or_default();
        let separator_codec = options
            .song_codec
            .as_ref()
            .map(|c| c.to_cli_string().to_string())
            .unwrap_or_else(|| "default".to_string());
        let separator_wrapper = if options.use_wrapper == Some(true) {
            "wrapper"
        } else {
            "cookies"
        };
        emit_download_log(
            &app,
            &download_id,
            &format!(
                "[MeedyaDL] ════════════════════════════════════════\n\
                 Starting download: {separator_url}\n\
                 Codec: {separator_codec} | Auth: {separator_wrapper}"
            ),
        );

        // === Early metadata fetch (Apple Music API) ===
        // Fetch album metadata from the Apple Music API BEFORE starting the
        // GAMDL subprocess, so artist_name and album_name are available for
        // the progress bar caption and activity log from the very first track.
        // This is a lightweight API call that completes in <1s on good networks.
        // Failures are silently ignored — the enrichment pipeline will retry later.
        // Captured at this scope so the post-fetch companion-template
        // injection (#528) can read it. `None` when the early metadata
        // fetch failed (offline, API rate-limit) — companions then fall
        // through to the existing folder template, which will produce
        // the sibling-folder bug for that one item; better than blocking
        // the download on a metadata fetch.
        let early_album_content_rating: Option<String> = if is_apple_music {
            let early_metadata = super::metadata_tag_service::try_fetch_metadata(
                &app,
                &urls,
                Some((&app, &download_id)),
            )
            .await;

            let captured_rating = early_metadata
                .as_ref()
                .and_then(|m| m.content_rating.clone());

            if let Some(ref meta) = early_metadata {
                let mut q = queue.lock().await;
                if let Some(item) = q.items.iter_mut().find(|i| i.status.id == download_id) {
                    if let Some(ref name) = meta.artist_name {
                        item.status.artist_name = Some(name.clone());
                    }
                    if let Some(ref name) = meta.album_name {
                        item.status.album_name = Some(name.clone());
                    }
                    // Build the 120×120 JPEG thumbnail URL for the queue
                    // row Tier 1 album-art column (#911-2). Apple Music's
                    // artwork URL template uses `{w}` / `{h}` / `{c}` /
                    // `{f}` placeholders that need concrete values. The
                    // same template feeds the full-size cover write in
                    // `cover_art_fallback::build_artwork_url`; we duplicate
                    // the substitution here to avoid widening that
                    // helper's visibility for one caller. 120 covers a
                    // 60-pixel display at 2× retina.
                    if let Some(ref template) = meta.artwork_url_template {
                        item.status.artwork_url = Some(
                            template
                                .replace("{w}", "120")
                                .replace("{h}", "120")
                                .replace("{c}", "bb")
                                .replace("{f}", "jpg"),
                        );
                    }
                    // Capture the union of audioTraits across every track
                    // for the companion planner (#504). De-duplicate so
                    // the slice handed to plan_companions is compact.
                    let mut traits: Vec<String> = meta
                        .tracks
                        .iter()
                        .flat_map(|t| t.audio_traits.iter().cloned())
                        .collect();
                    traits.sort();
                    traits.dedup();
                    item.status.audio_traits = traits;
                }
                drop(q);
                // Trigger frontend queue refresh so progress bar picks up the metadata
                let _ = app.emit("download-queued", &download_id);
            }
            captured_rating
        } else {
            None
        };

        // === GAMDL version detection (cached, runs once per queue lifetime) ===
        // Detect the installed GAMDL version on the first download so we can
        // decide whether to use native `--song-codec-priority` (>= 2.9.1) or
        // our own `try_fallback` system for older versions.
        //
        // The probe below runs a subprocess (`gamdl --version`) that can take
        // up to ten seconds on a slow machine or a network-mounted install.
        // This used to run WHILE holding the queue lock, which meant every
        // other queue operation — and the watchdog — sat blocked for that
        // whole ten seconds on the first download of a session. We now read
        // whether we already know the version with a brief lock, run the
        // slow probe with NO lock held at all, and take the lock again only
        // long enough to write the answer down.
        // The capability cache is read FIRST: it is refreshed whenever GAMDL
        // is installed or upgraded, while the queue's own copy is written
        // once per session and would otherwise keep an old version after
        // an upgrade. The preflight above may also already have filled the
        // cache, which saves running the slow probe a second time.
        let queued_copy = queue.lock().await.gamdl_version.clone();
        let already_known = crate::services::gamdl_capabilities::detected_version().or(queued_copy);
        let gamdl_version = if let Some(ver) = already_known {
            // Keep the queue's own copy in step (other code reads it).
            let mut q = queue.lock().await;
            if q.gamdl_version.as_deref() != Some(ver.as_str()) {
                q.gamdl_version = Some(ver.clone());
            }
            drop(q);
            Some(ver)
        } else {
            // First download in this queue session — detect version once.
            // Nothing here touches the queue lock, so other queue work can
            // carry on while this subprocess call is in flight.
            let detected = match gamdl_service::get_gamdl_version(&app).await {
                Ok(Some(ver)) => {
                    log::info!("Detected GAMDL version: {ver}");
                    Some(ver)
                }
                Ok(None) => {
                    log::warn!("GAMDL not installed — version detection skipped");
                    None
                }
                Err(e) => {
                    log::warn!("Failed to detect GAMDL version: {e}");
                    None
                }
            };
            // Write the answer down. Guarded by `is_none()` so that if
            // another download slipped in and detected it first while we
            // were probing, we don't clobber a real answer with our own
            // failed one.
            let mut q = queue.lock().await;
            if q.gamdl_version.is_none() {
                q.gamdl_version = detected.clone();
            }
            let stored = q.gamdl_version.clone();
            drop(q);
            stored
        };

        // === Video codec priority line: always sent, so always logged ===
        // `--music-video-codec-priority` is set unconditionally, for every
        // download, back in `merge_options()` (see options.rs) -- it has
        // never depended on GAMDL's version, or on the fallback switch, or
        // on how many audio codecs are configured. This line used to live
        // inside the `if let Some(ref ver) = gamdl_version` block below,
        // which meant a one-off failure to detect GAMDL's version (a slow
        // machine, a flaky first probe) silenced the line even though the
        // exact same video codec order was still being sent to GAMDL as
        // always -- the comment here used to claim independence from the
        // version while the code was structurally dependent on it. Moved
        // out to where that claim is actually true.
        //
        // It also used to print `settings_for_priority.video_codec_priority_cli()`
        // -- the SETTINGS AS THEY ARE NOW -- instead of
        // `options.music_video_codec_priority`, which is the exact string
        // this download's options were fixed to back when it was queued.
        // If the user changes the video codec chain between queueing and
        // the download actually starting (or flips "Step down" off and
        // back on), those two can disagree, and the log would describe an
        // order that was never sent. Reading from `options` -- and
        // deciding whether to print at all from that same value having
        // more than one codec in it -- fixes both problems at once.
        let is_music_video_batch = super::helpers::urls_are_all_music_videos(&urls);
        if is_music_video_batch {
            if let Some(ref sent_priority) = options.music_video_codec_priority {
                if sent_priority.split(',').count() > 1 {
                    emit_download_log(
                        &app,
                        &download_id,
                        &format!(
                            "Using GAMDL video codec priority: {}",
                            sent_priority.replace(',', " → ")
                        ),
                    );
                }
            }
        }

        // === Native codec priority (GAMDL >= 2.9.1) ===
        // When GAMDL supports `--song-codec-priority`, build the priority string
        // from the user's preferred codec + fallback chain. GAMDL tries each codec
        // in order within a single process, which is much more efficient than our
        // `try_fallback` system (which spawns one process per codec attempt).
        // If native priority fails, MeedyaDL's own `try_fallback()` still runs as
        // a safety net, retrying each codec individually via `--song-codec-priority`
        // with a single codec (see `try_fallback()` and the "codec" error handler).
        let uses_native_priority = if let Some(ref ver) = gamdl_version {
            let settings_for_priority = load_settings_for_queue(&app);

            if gamdl_service::is_version_at_least(ver, "2.9.1")
                && settings_for_priority.fallback_enabled
                && !settings_for_priority.music_fallback_chain.is_empty()
                && options.song_codec_priority.is_none()
            {
                // Build priority string: preferred codec first, then remaining
                // fallback chain entries (deduped to avoid redundant attempts)
                let mut seen = HashSet::new();
                let mut priority_codecs: Vec<String> = Vec::new();

                // Start with the preferred codec from the merged options
                if let Some(ref codec) = options.song_codec {
                    let cli_str = codec.to_cli_string().to_string();
                    seen.insert(cli_str.clone());
                    priority_codecs.push(cli_str);
                }

                // Append remaining fallback chain entries, skipping duplicates
                for codec in &settings_for_priority.music_fallback_chain {
                    let cli_str = codec.to_cli_string().to_string();
                    if seen.insert(cli_str.clone()) {
                        priority_codecs.push(cli_str);
                    }
                }

                if priority_codecs.len() > 1 {
                    let priority_str = priority_codecs.join(",");
                    log::info!(
                        "Download {download_id} using native codec priority: {priority_str}"
                    );
                    // What GAMDL is actually SENT here never changes: it always
                    // gets a value for `--song-codec-priority`, music video
                    // included, because the tool wants the audio arguments
                    // regardless of what's being downloaded. This line is
                    // about the AUDIO chain specifically, so only say it for
                    // a non-video batch -- the video's own line, above, has
                    // already covered a music video on its own (video) terms,
                    // and printing both would be confusing at best and wrong
                    // at worst (naming "alac" or "atmos" while a video
                    // downloads has nothing to do with the video).
                    if !is_music_video_batch {
                        emit_download_log(
                            &app,
                            &download_id,
                            &format!(
                                "Using GAMDL native format priority: {}",
                                priority_str.replace(',', " → ")
                            ),
                        );
                    }
                    options.song_codec_priority = Some(priority_str);
                    true
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };

        // === Codec suffix: always apply codec suffix to primary download ===
        // Codec suffixes (e.g., "[Lossless]", "[Dolby Atmos]") are always
        // applied to primary download filenames so users can identify the
        // codec at a glance. Standard AAC has an empty suffix in codecs.toml,
        // so `apply_codec_suffix` is a no-op for it — filenames stay clean.
        //
        // IMPORTANT: When native `--song-codec-priority` is used, we don't know
        // which codec GAMDL will actually select from the priority chain until
        // after the download completes. Applying a suffix based on the REQUESTED
        // codec would be speculative and potentially wrong (e.g., suffixing
        // `[Dolby Atmos]` when GAMDL falls back to AAC). In that case, the
        // primary gets clean filenames and all companions get suffixed filenames
        // (via `force_all_suffixes` in `spawn_companion_downloads`).
        //
        // Keep the original (unsuffixed) options for companion downloads later.
        // A format fallback may have added its suffix to the item's saved
        // options; that exact suffix (and nothing the person typed) is
        // removed, so a "plain" copy can never get the primary's names.
        let mut companion_base_options = options.clone();
        let recorded_suffixes: Vec<&'static str> = {
            let q = queue.lock().await;
            q.items
                .iter()
                .find(|i| i.status.id == download_id)
                .map(|i| i.added_template_suffixes.clone())
                .unwrap_or_default()
        };
        // The format suffix MeedyaDL itself appended to the primary run's
        // templates: the one a format fallback recorded, or (below) the
        // primary's own single-format suffix. Never a label the person
        // typed — used to tell the primary's names from the companions'.
        let mut primary_appended_suffix: Option<&'static str> = recorded_suffixes.last().copied();
        if strip_recorded_codec_suffixes(&mut companion_base_options, &recorded_suffixes) {
            log::info!(
                "Companion base templates for {download_id}: removed the format suffix a format fallback added ({})",
                recorded_suffixes.join(", ")
            );
        }
        let mut download_options = options;
        let settings_for_companion = load_settings_for_queue(&app);

        // Companion-folder advisory-suffix injection (#528).
        //
        // When `content_advisory_in_filenames` is enabled, the primary's
        // post-enrichment `apply_advisory_suffixes` will rename the album
        // folder from `Album/` → `Album [Explicit]/` (or `[Clean]/`).
        // GAMDL has no knowledge of that rename — a companion GAMDL run
        // spawned with the default folder template writes its files to
        // `Album/` again, leaving the user with two sibling folders.
        //
        // We pre-compute the suffix here from the album's content rating
        // (captured during the early metadata fetch a few lines above)
        // and inject it into the companion's `album_folder_template` BEFORE
        // the tokio::spawn that owns these options. The companion's GAMDL
        // run then writes directly into the post-rename folder.
        //
        // Why we predict rather than wait: the spawn block at the bottom
        // of `process_queue` owns the options by move, and the enrichment
        // task (which performs the rename) only kicks off inside that
        // spawn. Waiting for the rename to land would require a fresh
        // synchronisation primitive between two background tasks — A1
        // (predict) avoids that complexity for a quick, low-risk fix.
        //
        // Graceful degradation: if the early metadata fetch returned no
        // rating (offline, API failure) we leave the template alone and
        // the user gets the existing sibling-folder behaviour for that
        // one item. No worse than today.
        if settings_for_companion.content_advisory_in_filenames {
            if let Some(rating) = early_album_content_rating.as_deref() {
                if let Some(suffix) = super::metadata_tag_service::advisory_suffix(rating) {
                    if let Some(new_template) = inject_advisory_suffix_into_template(
                        companion_base_options.album_folder_template.as_deref(),
                        suffix,
                    ) {
                        log::info!(
                            "Companion folder template for {download_id}: \
                             injecting advisory suffix `{suffix}` so companions \
                             land in the primary's renamed folder (#528)"
                        );
                        companion_base_options.album_folder_template = Some(new_template);
                    }
                }
            }
        }
        if !uses_native_priority {
            // Single-codec mode: apply codec suffix to file templates only
            // when companion downloads will produce alternative formats.
            // The suffix prevents filename collisions between primary and
            // companion files. For non-companion downloads, codec suffixes
            // are applied as a post-download rename in the enrichment pipeline
            // (see apply_codec_rename_suffixes in metadata_tag_service.rs).
            if let Some(ref codec) = download_options.song_codec {
                if needs_primary_suffix(
                    codec,
                    &settings_for_companion.companion_mode,
                    &settings_for_companion.custom_companion_codecs,
                ) {
                    if let Some(suffix) =
                        codec_suffix_for_options(&download_options).filter(|s| !s.is_empty())
                    {
                        primary_appended_suffix = Some(suffix);
                    }
                    apply_codec_suffix(&mut download_options);
                    log::info!(
                        "Download {} using codec with file suffix (companion mode: {:?})",
                        download_id,
                        settings_for_companion.companion_mode
                    );
                }
            }
        } else if let Some(ref codec) = download_options.song_codec {
            // Native priority mode: log that we're using clean filenames because
            // the actual codec is TBD (GAMDL picks from the priority chain).
            if needs_primary_suffix(
                codec,
                &settings_for_companion.companion_mode,
                &settings_for_companion.custom_companion_codecs,
            ) {
                log::info!(
                    "Download {} skipping suffix (native priority active, actual codec unknown until download completes)",
                    download_id
                );
                emit_verbose_download_log(
                    &app,
                    &download_id,
                    "Primary uses clean filenames (native priority — actual codec determined by GAMDL from priority chain). Companion downloads will use codec suffixes.",
                );
            }
        }

        // Notify the frontend that this download is starting.
        // The frontend uses this event to transition the download card's UI state.
        let _ = app.emit("download-started", &download_id);

        // Extract the primary codec string for companion planning. This is the
        // codec the user requested (e.g., "atmos"), used to determine which
        // companion tiers to spawn after the download attempt completes.
        let primary_codec_for_companions = download_options
            .song_codec
            .as_ref()
            .map_or_else(String::new, |c| c.to_cli_string().to_string());

        // Capture wrapper URL for logging inside the tokio::spawn block.
        // download_options will be moved into the spawn, so extract this before.
        let wrapper_url_for_logging = wrapper_url_for_log(
            &download_options,
            crate::services::gamdl_capabilities::supports(
                crate::services::gamdl_capabilities::GamdlFeature::WrapperUrl,
            ),
        );

        // Log wrapper URL at download start for troubleshooting connectivity.
        // Redact query parameters to avoid leaking authentication tokens
        // (e.g., ?token=abc) into log files which have no automatic cleanup.
        if let Some(ref url) = wrapper_url_for_logging {
            let safe_url = redact_url_query(url);
            log::info!("Download {download_id} using wrapper at {safe_url}");
            // User-visible Activity Log: show auth mode clearly
            emit_download_log(
                &app,
                &download_id,
                &format!("Authentication: Wrapper ({safe_url})"),
            );
            // The address again, still with its query string removed.
            //
            // This line used to print the address in full, on purpose,
            // "for troubleshooting" — two lines after the code above had
            // gone to the trouble of removing the token from it. Verbose
            // lines are written to the log file on disk whatever the
            // screen is set to show, that file is kept for a week, and
            // the app offers a button to export it and another to reveal
            // it in a folder. So a sign-in token ended up in a file made
            // to be sent to somebody else.
            //
            // Nothing is lost by removing it. What a person needs when a
            // wrapper will not connect is which machine, which port and
            // which path — all of which survive. Found by an independent
            // review of the whole codebase, and it contradicted this
            // project's own written rule that wrapper addresses are
            // redacted before they are logged.
            emit_verbose_download_log(
                &app,
                &download_id,
                &format!("Wrapper address in use: {safe_url}"),
            );
        } else {
            emit_download_log(
                &app,
                &download_id,
                "Authentication: Cookie-based (no wrapper)",
            );
        }

        // Settle the copy-protection question HERE, immediately before the
        // download runs, and let that one answer drive both the command
        // line and what the person is told.
        //
        // `merge_options` already made this decision once, but it made it
        // when the item was ADDED TO THE QUEUE, which can be a long time
        // ago — a queue can sit for hours. Everything the decision rests
        // on can change in between: the setting itself, whether the `.prd`
        // device file is still on disk, even which GAMDL is installed.
        // Deciding again now is not belt-and-braces, it is the only way
        // the two can be the same answer. A review caught the earlier
        // version, which claimed they could not disagree; they could, in
        // both directions, and the worst of them was silent — a device
        // file deleted after queueing still reached GAMDL, which then
        // stopped with a Python traceback.
        //
        // The download is never refused over this. When PlayReady cannot
        // be used, GAMDL's own built-in unlocking is used instead — what
        // every download did before this setting existed — and one plain
        // sentence says why.
        // Both sets of options are updated, not just the one used for this
        // download. The companion downloads (the extra copies in other
        // formats) were copied from the queued options further up, before
        // this point, so leaving them alone would hand GAMDL the stale
        // answer on every companion run — including a device file that has
        // since been deleted, which is the case that ends in a traceback
        // rather than a message.
        let (drm_backend, prd_path, fallback_reason) =
            match super::options::plan_drm_backend_for_now(&settings_for_companion) {
                super::options::DrmPlan::PlayReady { prd_path } => (
                    Some(crate::models::settings::DrmBackend::PlayReady),
                    Some(prd_path),
                    None,
                ),
                super::options::DrmPlan::LeaveToGamdl => (None, None, None),
                super::options::DrmPlan::FallBackToBuiltIn { reason } => (None, None, Some(reason)),
            };
        download_options.drm_backend = drm_backend;
        download_options.prd_path.clone_from(&prd_path);
        companion_base_options.drm_backend = drm_backend;
        companion_base_options.prd_path = prd_path;
        if let Some(reason) = fallback_reason {
            emit_download_log(&app, &download_id, &reason);
        }

        // Per-download GAMDL version + capability flags (#755). The
        // process-global cache populated at startup means we read it
        // here without spawning a `--version` probe. Surfaces in both
        // the Tauri-event activity log AND the on-disk file so any
        // crash report can be correlated to the exact GAMDL release
        // that produced it.
        let gamdl_version_label = crate::services::gamdl_capabilities::detected_version()
            .unwrap_or_else(|| "unknown".to_string());
        let gamdl_capabilities = crate::services::gamdl_capabilities::active_capabilities_summary();
        emit_download_log(
            &app,
            &download_id,
            &format!("GAMDL {gamdl_version_label} — capabilities: {gamdl_capabilities}"),
        );

        // Verbose: log the full download options
        emit_verbose_download_log(
            &app,
            &download_id,
            &format!(
                "URLs: {:?} | Codec: {} | Native priority: {}",
                urls,
                primary_codec_for_companions,
                download_options.song_codec_priority.is_some()
            ),
        );

        // Retrieve the shutdown signal from Tauri managed state.
        // This is checked by fire-and-forget background tasks (companion
        // downloads, lyrics, enrichment) to exit early on app close.
        let shutdown_signal = {
            use tauri::Manager;
            app.state::<ShutdownSignal>().inner().clone()
        };

        // Spawn the download in a separate tokio task so it runs independently.
        // This allows process_queue() to return immediately while the download runs.
        let app_clone = app.clone();
        let queue_clone = queue.clone();
        let dl_id = download_id;
        let shutdown_clone = shutdown_signal;
        // The slot guard moves into the attempt's task (#1432).
        let slot_guard = Some(slot_guard);

        tokio::spawn(async move {
            // Moved into the task; taken out again where the work goes on
            // in another task (the tidying-up, or the wait for a failed
            // item's extra-format copies). If the task ends any other way,
            // dropping it gives this attempt's slot back.
            let mut slot_guard = slot_guard;
            // The GAMDL version and the download folder this primary run
            // uses, recorded as it starts. The word-level lyrics pass after
            // it runs only on the same version and in the same folder, and
            // the extra-format copies are pointed at that folder too.
            let primary_gamdl_version = gamdl_capabilities::detected_version();
            let run_folder = RunFolder::resolve(&app_clone, &download_options);
            // Always `None`, and nothing is looked at, while the staged route
            // is not ready (#1448). Otherwise the files are put together in a
            // working folder, and `staged` lets go of it when dropped.
            let (run_folder, staged) = super::staging::live::begin(
                &app_clone,
                super::staging::live::Start {
                    queue: &queue_clone,
                    attempt: &attempt,
                    shutdown: &shutdown_clone,
                    apple_music: is_apple_music,
                    urls: &urls,
                    options: &mut download_options,
                    companions: &mut companion_base_options,
                },
                run_folder,
            )
            .await;
            if let Ok(folder) = &run_folder {
                if let Some(line) =
                    folder.old_default_folder_note(gamdl_capabilities::detected_cli_generation())
                {
                    emit_download_log(&app_clone, &dl_id, &line);
                }
            }
            let primary_download_folder: Option<String> = run_folder
                .as_ref()
                .ok()
                .and_then(RunFolder::dir_text)
                .map(str::to_string);

            // Snapshot the audio-file count in the configured output base
            // BEFORE spawning GAMDL (#831). This is the primary-path twin
            // of the Phase 3.5h companion-task snapshot. After a clean
            // GAMDL exit we compare against this baseline; if no new audio
            // files have landed in the output tree, the run failed
            // silently (GAMDL exits 0 when every track is skipped due to
            // format unavailability — "Skipping … format is not
            // available" is a warning, not an error from GAMDL's view).
            //
            // Without this check, the recovery path's `find_album_directory`
            // can pick up a previously-downloaded album directory from a
            // prior run and treat its files as evidence this run
            // succeeded — producing the user-visible "Complete" badge on
            // an item where every single track was actually skipped
            // (#831).
            //
            // The music videos already in the download folder are taken at
            // the same moment, so enrichment can tell this download's videos
            // from older ones without trusting file times (#1441). When the
            // counted folder is also the download folder (the usual case),
            // one walk gives both answers. The video list is `None` when the
            // folder is unknown or the walk failed.
            let same_folder = match (
                download_options.output_path.as_deref(),
                primary_download_folder.as_deref(),
            ) {
                (Some(a), Some(b)) => std::path::Path::new(a) == std::path::Path::new(b),
                _ => false,
            };
            // The music files already there are taken in the same walk, so
            // enrichment can tell this run's files in other album folders
            // from older ones without trusting file times alone (#1446).
            type FileSet = Option<std::collections::HashSet<std::path::PathBuf>>;
            let (pre_run_audio_count, videos_before_run, music_before_run): (
                usize,
                FileSet,
                Option<Arc<std::collections::HashSet<std::path::PathBuf>>>,
            ) = if staged.is_some() {
                // Everything in a working folder is this download's own.
                (0, Some(Default::default()), Some(Arc::default()))
            } else if same_folder {
                let folder = primary_download_folder.clone().unwrap_or_default();
                match tokio::task::spawn_blocking(move || {
                    super::lyrics_pass::files_before_run(std::path::Path::new(&folder))
                })
                .await
                {
                    Ok((count, videos, music)) => (count, Some(videos), music),
                    // The walk itself failed: fall back to the plain count,
                    // and no lists.
                    Err(_) => (
                        download_options
                            .output_path
                            .as_deref()
                            .map(std::path::Path::new)
                            .map(count_audio_files_in_directory)
                            .unwrap_or(0),
                        None,
                        None,
                    ),
                }
            } else {
                let count = download_options
                    .output_path
                    .as_deref()
                    .map(std::path::Path::new)
                    .map(count_audio_files_in_directory)
                    .unwrap_or(0);
                let lists = match primary_download_folder.clone() {
                    Some(folder) => tokio::task::spawn_blocking(move || {
                        super::lyrics_pass::files_before_run(std::path::Path::new(&folder))
                    })
                    .await
                    .ok(),
                    None => None,
                };
                match lists {
                    Some((_, videos, music)) => (count, Some(videos), music),
                    None => (count, None, None),
                }
            };

            // The library check (#1448, #1437): what the library already
            // holds of the songs asked for. Not when Overwrite is on (GAMDL
            // then skips nothing) or when where GAMDL saves is not known.
            //
            // Compare only (the default) must not hold the download back, so
            // it runs beside it and looks only at files that were there
            // before (`music_before_run`), so nothing new or half written is
            // counted. Using the check has to know before GAMDL starts.
            let check_mode = load_settings_for_queue(&app_clone).library_check_mode;
            let check_root = run_folder
                .as_ref()
                .ok()
                .map(RunFolder::library_side)
                .and_then(|f| f.folder_for_installed_gamdl().map(PathBuf::from))
                .filter(|_| download_options.overwrite != Some(true));
            let check_search = crate::services::library_check::AlbumSearch::from_templates(&[
                download_options.album_folder_template.as_deref(),
                download_options.compilation_folder_template.as_deref(),
            ]);
            let mut library_check_beside = None;
            let library_check_started = match (check_mode, check_root) {
                (LibraryCheckMode::Shadow, Some(root)) => {
                    // Nothing to compare for a staged run: GAMDL never sees
                    // the library, so it skips nothing.
                    if let Some(before) = music_before_run.clone().filter(|_| staged.is_none()) {
                        library_check_beside = Some(tokio::spawn(look_for_attempt(
                            app_clone.clone(),
                            queue_clone.clone(),
                            attempt.clone(),
                            root,
                            urls.clone(),
                            Some(before),
                            check_search,
                        )));
                    }
                    None
                }
                (LibraryCheckMode::Use, Some(root)) => Some(
                    look_for_attempt(
                        app_clone.clone(),
                        queue_clone.clone(),
                        attempt.clone(),
                        root,
                        urls.clone(),
                        None,
                        check_search,
                    )
                    .await,
                ),
                _ => None,
            };
            // Only when the person chose to use the check: what GAMDL is
            // asked for, and where. Otherwise the link as given.
            let request = match (&library_check_started, &run_folder) {
                (Some(picture), Ok(folder)) if check_mode == LibraryCheckMode::Use => Some(
                    plan_library_request(
                        &app_clone,
                        &queue_clone,
                        &attempt,
                        picture,
                        &mut download_options,
                        &folder.library_side(),
                    )
                    .await,
                ),
                _ => None,
            };
            if let Some(plan) = &request {
                emit_download_log(&app_clone, &dl_id, &plan.route_line);
            }
            // The links the main download's own GAMDL runs are given.
            // Everything else (details, history, extra formats) keeps the
            // person's link.
            let run_urls: Vec<String> = match request.as_ref().map(|p| &p.links) {
                Some(Links::Only(links)) => links.clone(),
                _ => urls.clone(),
            };
            // An existing album folder is downloaded into under its existing
            // name, and is never renamed afterwards.
            let keeps_folder_name = request
                .as_ref()
                .is_some_and(|p| p.existing_folder.is_some());
            // The extra lyrics-format runs follow a narrowed download.
            let narrowed = request
                .as_ref()
                .filter(|p| matches!(p.links, Links::Only(_)))
                .map(|_| NarrowedRun {
                    links: run_urls.clone(),
                    existing_folder_template: download_options
                        .album_folder_template
                        .clone()
                        .filter(|_| keeps_folder_name),
                });
            let library_copies = request
                .as_ref()
                .map(|p| p.already_labelled.clone())
                .unwrap_or_default();

            // A new main download attempt: forget the paths an earlier
            // attempt reported. (The gap-fill run below belongs to the same
            // download, so it does not clear them.)
            // Not if the item was cancelled (or otherwise ended) while the
            // file walk above ran: then leave without starting GAMDL (#1432).
            {
                let mut q = queue_clone.lock().await;
                if let Some(ended) = stop_if_ended_outside(&mut q, &attempt) {
                    drop(q);
                    finish_ended_outside(
                        &app_clone,
                        &queue_clone,
                        &attempt,
                        ended,
                        RunEnd::not_finished(),
                        || {},
                    )
                    .await;
                    return;
                }
                q.begin_run(&attempt);
            }

            if request.as_ref().is_some_and(|p| p.links == Links::Nothing) {
                let folder = library_check_started
                    .as_ref()
                    .and_then(crate::services::library_check::plan::folder_holding_songs)
                    .map(|d| d.to_string_lossy().into_owned());
                finish_already_in_library(
                    &app_clone,
                    &queue_clone,
                    &attempt,
                    slot_guard.take(),
                    folder,
                )
                .await;
                return;
            }

            // Run the GAMDL download with real-time event forwarding.
            // This function handles subprocess spawning, output parsing,
            // and cancellation polling. See run_download_with_events() below.
            // A folder MeedyaDL refuses fails the run here, with the reason.
            // A successful run hands on the folder it wrote into.
            let result: Result<(Vec<String>, RunFolder), String> = match run_folder {
                Ok(folder) => run_download_with_events(
                    &app_clone,
                    &attempt,
                    &run_urls,
                    &download_options,
                    &folder,
                    &queue_clone,
                )
                .await
                .map(|warnings| (warnings, folder)),
                Err(why) => Err(why),
            };

            // The check that ran beside the download is waited for only
            // briefly; a slow one is given up.
            let library_picture = match library_check_beside {
                Some(mut task) if result.is_ok() => {
                    let waited = tokio::time::timeout(
                        crate::services::library_check::COMPARE_ONLY_WAIT,
                        &mut task,
                    )
                    .await;
                    if let Ok(Ok(picture)) = waited {
                        Some(picture)
                    } else {
                        task.abort();
                        emit_verbose_download_log(
                            &app_clone,
                            &dl_id,
                            "Library check: not compared — it had not finished",
                        );
                        None
                    }
                }
                Some(task) => {
                    task.abort();
                    None
                }
                None => library_check_started,
            };
            let library_lookup = library_picture.as_ref().and_then(|p| p.lookup.clone());

            // Before anything renames a file: compare the library check
            // with what GAMDL skipped. Only after a run that ended cleanly,
            // and only when GAMDL was asked for the link as the person gave
            // it, into the usual place (otherwise the answers are not
            // comparable).
            let ran_as_given = request
                .as_ref()
                .is_none_or(|p| p.links == Links::All && p.existing_folder.is_none());
            let comparable = ran_as_given && staged.is_none();
            if let (Some(picture), true, true) = (library_picture, comparable, result.is_ok()) {
                compare_library_check(&app_clone, &queue_clone, &attempt, picture).await;
            }

            // Handle the result of the download attempt
            match result {
                Ok((warnings, run_folder)) => {
                    // === Success path ===
                    // GAMDL exited with code 0. Check whether output files were
                    // actually produced before declaring success.
                    let (
                        output_path_for_artwork,
                        completed_codec,
                        history_track_name,
                        history_created_at,
                    ) = {
                        let mut q = queue_clone.lock().await;

                        // #1431: if the item was already failed by the stall
                        // watchdog, or cancelled, while GAMDL was still
                        // running, this late clean exit must not bring it back
                        // (moving it to Processing and then announcing it
                        // "finished" after it was announced "failed"). Leave
                        // it as it is and move the queue on.
                        // The same check follows every place below that
                        // takes the lock again, or is about to change the
                        // state (`stop_if_ended_outside`).
                        // GAMDL ended cleanly. It counts as "finished after
                        // all" only if this run really saved files (#1432
                        // review): a clean exit with nothing saved is not a
                        // finish, and queueing it again could loop. If the
                        // stall check had marked this attempt failed and it
                        // did save files, the item is queued again once.
                        if let Some(ended) = stop_if_ended_outside(&mut q, &attempt) {
                            let saved_files = q.stalled_run_saved_files(&attempt);
                            drop(q);
                            finish_ended_outside(
                                &app_clone,
                                &queue_clone,
                                &attempt,
                                ended,
                                RunEnd::downloaded(saved_files),
                                || {},
                            )
                            .await;
                            return;
                        }

                        // Did GAMDL report a saved file during THIS attempt?
                        // If not, no files were reported despite a clean exit.
                        // Not judged by `output_path`: that is kept across a
                        // retry for "Open Folder", so it can name a folder an
                        // earlier attempt saved into (#1452).
                        let has_output = q.attempt_saved_files(&attempt);

                        if !has_output {
                            // No "Saved to:" line was emitted by GAMDL despite exit 0.
                            // Classify the warnings to determine the right recovery
                            // strategy: codec fallback, IO error recovery, or terminal.
                            let has_codec_error =
                                warnings.iter().any(|w| process::is_codec_error(w));
                            let has_io_error = warnings.iter().any(|w| process::is_io_error(w));

                            if has_codec_error {
                                // Codec-related failure on success path — try fallback
                                let error_msg = warnings.last().cloned().unwrap_or_else(|| {
                                    "Requested format is not available".to_string()
                                });

                                if uses_native_priority {
                                    // GAMDL >= 2.9.1 used native --song-codec-priority.
                                    // Check for partial success: some tracks downloaded
                                    // but others skipped because experimental codecs
                                    // (Atmos, AC3) don't reliably fall back per-track
                                    // without wrapper auth.
                                    let skip_count = count_codec_skip_warnings(&warnings);
                                    let output_base = q
                                        .items
                                        .iter()
                                        .find(|i| i.status.id == dl_id)
                                        .and_then(|i| i.merged_options.output_path.clone());
                                    let existing_audio = output_base
                                        .as_ref()
                                        .map(|p| {
                                            count_audio_files_in_directory(std::path::Path::new(p))
                                        })
                                        .unwrap_or(0);
                                    let priority_chain = download_options
                                        .song_codec_priority
                                        .as_deref()
                                        .unwrap_or("");
                                    let gapfill_chain =
                                        build_gapfill_priority_chain(priority_chain);
                                    let wrapper_active =
                                        download_options.use_wrapper.unwrap_or(false);

                                    if let Some(chain) = gapfill_chain.filter(|_| {
                                        existing_audio > 0 && skip_count > 0 && !wrapper_active
                                    }) {
                                        log::info!(
                                            "Download {dl_id} partial: {existing_audio} file(s) \
                                             on disk, {skip_count} skip warning(s). \
                                             Gap-fill with: {chain}"
                                        );
                                        emit_download_log(
                                            &app_clone,
                                            &dl_id,
                                            &format!(
                                                "Partial download: {existing_audio} track(s) \
                                                 downloaded, {skip_count} skipped \
                                                 (experimental codec without wrapper). \
                                                 Re-downloading skipped tracks in a \
                                                 format that does not need the wrapper…"
                                            ),
                                        );

                                        // Build gap-fill options: same as original but
                                        // with overwrite=false and the filtered chain.
                                        let mut gapfill_options = download_options.clone();
                                        gapfill_options.overwrite = Some(false);
                                        gapfill_options.song_codec_priority = Some(chain);

                                        // Release lock before async GAMDL call
                                        drop(q);

                                        match run_download_with_events(
                                            &app_clone,
                                            &attempt,
                                            &run_urls,
                                            &gapfill_options,
                                            &run_folder,
                                            &queue_clone,
                                        )
                                        .await
                                        {
                                            Ok(_) => {
                                                emit_download_log(
                                                    &app_clone,
                                                    &dl_id,
                                                    "Gap-fill complete — skipped tracks \
                                                     recovered in a format that does not \
                                                     need the wrapper",
                                                );
                                                log::info!("Download {dl_id} gap-fill succeeded");
                                            }
                                            Err(e) if e == "Download cancelled by user" => {
                                                // The person cancelled during the
                                                // gap-fill pass. Matched on the exact
                                                // sentinel the run returns for a cancel,
                                                // never on the word "cancelled", which
                                                // GAMDL's own error text can contain.
                                                // The shared check releases the slot
                                                // once and moves the queue on. (This
                                                // used to just return: the slot was
                                                // never given back, so a one-at-a-time
                                                // queue stopped until MeedyaDL
                                                // restarted.)
                                                log::info!("Download {dl_id} gap-fill cancelled");
                                                emit_download_log(
                                                    &app_clone,
                                                    &dl_id,
                                                    "Download cancelled by user",
                                                );
                                                let mut q = queue_clone.lock().await;
                                                if let Some(ended) =
                                                    stop_if_ended_outside(&mut q, &attempt)
                                                {
                                                    drop(q);
                                                    finish_ended_outside(
                                                        &app_clone,
                                                        &queue_clone,
                                                        &attempt,
                                                        ended,
                                                        RunEnd::not_finished(),
                                                        || {},
                                                    )
                                                    .await;
                                                    return;
                                                }
                                                // Not actually cancelled: carry on as
                                                // a failed gap-fill pass below.
                                                drop(q);
                                            }
                                            Err(e) => {
                                                log::warn!("Download {dl_id} gap-fill failed: {e}");
                                                emit_download_log(
                                                    &app_clone,
                                                    &dl_id,
                                                    &format!(
                                                        "Gap-fill pass failed ({e}) — \
                                                         continuing with partial download"
                                                    ),
                                                );
                                            }
                                        }

                                        // Re-acquire lock for downstream logic
                                        q = queue_clone.lock().await;
                                        // While the lock was let go, the stall
                                        // watchdog may have failed the item, or
                                        // the person cancelled it (#1431).
                                        if let Some(ended) = stop_if_ended_outside(&mut q, &attempt)
                                        {
                                            drop(q);
                                            finish_ended_outside(
                                                &app_clone,
                                                &queue_clone,
                                                &attempt,
                                                ended,
                                                RunEnd::downloaded(true),
                                                || {},
                                            )
                                            .await;
                                            return;
                                        }
                                    } else {
                                        // No partial success or no viable gap-fill chain
                                        log::info!(
                                            "Download {dl_id} codec error with native priority \
                                             (existing={existing_audio}, skipped={skip_count}, \
                                             wrapper={wrapper_active}): {error_msg}"
                                        );
                                        let content_label = q
                                            .items
                                            .iter()
                                            .find(|i| i.status.id == dl_id)
                                            .map(|i| format_content_label(&i.status))
                                            .unwrap_or_else(|| "unknown content".to_string());
                                        emit_download_log(
                                            &app_clone,
                                            &dl_id,
                                            &format!(
                                                "GAMDL tried all formats in priority chain \
                                                 for {content_label} — none available"
                                            ),
                                        );
                                    }
                                    // Fall through to partial-success recovery below
                                } else {
                                    // GAMDL < 2.9.1 — use MeedyaDL's own fallback system
                                    log::info!(
                                        "Download {dl_id} exited 0 with codec error, \
                                     attempting fallback: {error_msg}"
                                    );
                                    let settings = load_settings_for_queue(&app_clone);
                                    // Part (2) of #1432: the slot is given
                                    // back only when the item really leaves
                                    // (re-queued in the next format). When no
                                    // format is left, nothing changes here:
                                    // the item keeps its state and its slot,
                                    // and the code below either fails it (and
                                    // only then releases) or carries on with
                                    // the files that did land, still holding
                                    // the slot through the tidying-up (#706).
                                    if let Some((new_options, fb_idx, chain_len)) =
                                        q.per_format_retry(&attempt, &settings)
                                    {
                                        // Read the field the fallback actually
                                        // sets. It clears `song_codec` and
                                        // writes the chosen format into
                                        // `song_codec_priority`, so reading
                                        // `song_codec` here always found
                                        // nothing — and every message said
                                        // "trying unknown", which told the
                                        // person nothing at all.
                                        let fallback_codec = new_options
                                            .song_codec_priority
                                            .clone()
                                            .unwrap_or_else(|| "unknown".to_string());
                                        let total_fallbacks = chain_len.saturating_sub(1);
                                        log::info!(
                                        "Download {dl_id} will retry with fallback codec: {fallback_codec} ({fb_idx} of {total_fallbacks})"
                                    );
                                        drop(q);
                                        emit_download_log(
                                        &app_clone,
                                        &dl_id,
                                        &format!("Format not available — trying {fallback_codec} (fallback {fb_idx} of {total_fallbacks})"),
                                    );
                                        save_queue_to_disk(&app_clone, &queue_clone).await;
                                        process_queue(app_clone.clone(), queue_clone.clone()).await;
                                        return;
                                    }
                                    // Fallback chain exhausted — fall through to error below.
                                    //
                                    // A music video never gets a real fallback here in
                                    // the first place — `try_fallback()` refuses one for
                                    // a music video (see `mod.rs`), because this chain
                                    // (`music_fallback_chain`) is the AUDIO codec chain.
                                    // So a music video that hit a codec-shaped warning
                                    // always lands in this branch — but that does NOT
                                    // mean GAMDL tried every codec on the user's list and
                                    // struck out on all of them. `process::is_codec_error()`
                                    // (the check that set `has_codec_error` above) also
                                    // matches the word "drm", so a decryption failure on
                                    // a video that WAS available in the first codec the
                                    // user allows reads as a "codec" problem too, and we
                                    // cannot tell the two apart from the warning text
                                    // alone. Say the right thing for what was actually
                                    // being downloaded (#1155's lesson, applied here too)
                                    // — the "audio formats" wording names a setting with
                                    // no bearing on why a music video failed — and say
                                    // only what is actually known to have happened.
                                    let content_label = q
                                        .items
                                        .iter()
                                        .find(|i| i.status.id == dl_id)
                                        .map(|i| format_content_label(&i.status))
                                        .unwrap_or_else(|| "unknown content".to_string());
                                    let is_music_video =
                                        q.items.iter().find(|i| i.status.id == dl_id).is_some_and(
                                            |i| {
                                                super::helpers::urls_are_all_music_videos(
                                                    &i.status.urls,
                                                )
                                            },
                                        );
                                    let exhausted_msg = if is_music_video {
                                        format!(
                                            "This music video could not be downloaded — \
                                             GAMDL may not have found it in a codec you \
                                             allow, or run into a different problem (such \
                                             as a DRM or decryption failure) that reads \
                                             the same as a missing codec from here — \
                                             {content_label}"
                                        )
                                    } else {
                                        format!(
                                            "All audio formats exhausted for {content_label} \
                                             — no compatible format found"
                                        )
                                    };
                                    emit_download_log(&app_clone, &dl_id, &exhausted_msg);
                                }
                            }

                            // GAMDL reported nothing, so look on disk for what
                            // this run may have saved.
                            let new_files_landed = recover_clean_exit_output(
                                &mut q,
                                &dl_id,
                                has_codec_error,
                                has_io_error,
                                download_options.output_path.as_deref(),
                                pre_run_audio_count,
                            );

                            if !new_files_landed {
                                // Terminal: no output, no IO recovery, no files on
                                // disk despite codec fallback exhausted.
                                //
                                // Distinguish the codec-skips-only case (#698) from
                                // genuine download failures: when every collected
                                // warning is a per-track codec-availability skip,
                                // Apple Music simply doesn't offer this content in
                                // any of the user's requested formats. That's a
                                // catalog limitation, not a download infrastructure
                                // failure, and the user-facing message should say
                                // so honestly instead of "Download completed but no
                                // output files were produced: [WARNING] Skipping ...".
                                let only_codec_skips = !warnings.is_empty()
                                    && warnings.iter().all(|w| process::is_codec_skip_message(w));
                                let error_msg = if has_io_error {
                                    format!(
                                        "Output path may be unreachable or too slow. \
                                     Check your storage connection and try a local \
                                     output path. Details: {}",
                                        warnings.last().cloned().unwrap_or_default()
                                    )
                                } else if only_codec_skips {
                                    // Say the right thing for what was actually
                                    // asked for (#1155). A music video used to be
                                    // told to try other codecs in the Music Codec
                                    // setting — advice about audio, for a video,
                                    // pointing at a setting with no bearing on it.
                                    // Anyone following it would change their music
                                    // format, try again, and get the same result.
                                    let is_music_video =
                                        q.items.iter().find(|i| i.status.id == dl_id).is_some_and(
                                            |i| {
                                                super::helpers::urls_are_all_music_videos(
                                                    &i.status.urls,
                                                )
                                            },
                                        );
                                    if is_music_video {
                                        "This music video is not available in any of \
                                     the video formats you allow. Try adding another \
                                     video codec in Settings > Codec Fallback Order \
                                     > Video Fallback, or check that the video \
                                     exists in your storefront."
                                            .to_string()
                                    } else {
                                        "No audio available: Apple Music does not offer \
                                     this content in any of your requested formats. Try \
                                     alternative codecs in Settings > Codec & Resolution \
                                     > Default Audio Codec, or check that this content \
                                     exists in your storefront."
                                            .to_string()
                                    }
                                } else if let Some(last_warning) = warnings.last() {
                                    format!(
                                        "Download completed but no output files were \
                                     produced: {last_warning}"
                                    )
                                } else {
                                    "Download completed but no output files were produced. \
                                 Check the Activity Log for details."
                                        .to_string()
                                };
                                log::warn!(
                                    "Download {dl_id} exited 0 but produced no output: {error_msg}"
                                );
                                // #1431: announce and count only a real change.
                                // Counted here, inside the lock and before the
                                // slot is released, so the queue summary
                                // cannot miss it -- unless a retry without the
                                // wrapper may still follow, in which case it is
                                // counted below once that is ruled out.
                                //
                                // Not if the item ended from outside this
                                // attempt (#1432). GAMDL produced no files, so
                                // this is not a finish that would queue a
                                // stalled item again.
                                if let Some(ended) = stop_if_ended_outside(&mut q, &attempt) {
                                    drop(q);
                                    finish_ended_outside(
                                        &app_clone,
                                        &queue_clone,
                                        &attempt,
                                        ended,
                                        RunEnd::not_finished(),
                                        || {},
                                    )
                                    .await;
                                    return;
                                }
                                let newly_failed = q.set_error(&attempt, &error_msg);
                                // Read once, and used both for counting and for
                                // the retry decision below, so the two agree.
                                let ar_settings = load_settings_for_queue(&app_clone);
                                let may_retry_without_wrapper = wrapper_url_for_logging.is_some()
                                    && ar_settings.auto_retry_without_wrapper;
                                // Decide the retry inside this same lock, before
                                // the slot is released, so a failure that is not
                                // retried is always counted before anything else
                                // can start the queue and post "Queue finished"
                                // without it (#1431, review round 6).
                                let retried = may_retry_without_wrapper
                                    && q.retry_without_wrapper_auto(&attempt, &ar_settings);
                                let counted_in_lock = newly_failed && !retried;
                                if counted_in_lock {
                                    count_attempt_result(
                                        &mut q,
                                        &attempt,
                                        crate::services::notification_service::NotifyKind::DownloadFailed,
                                    );
                                }
                                // Re-queued: this attempt leaves the item, so
                                // its slot goes back now. Otherwise the slot
                                // is kept until the extra-format copies below
                                // have finished (#1432), so they never run
                                // alongside the next item.
                                if retried {
                                    q.release_slot(&attempt);
                                }
                                drop(q);
                                emit_download_error(
                                    &app_clone,
                                    &dl_id,
                                    &format!("Download failed: {error_msg}"),
                                );

                                // Auto-retry without wrapper on success-path
                                // terminal errors (same logic as the Err path).
                                if may_retry_without_wrapper {
                                    log::info!(
                                        "Auto-retrying download {dl_id} without \
                                     wrapper (success-path terminal error)"
                                    );
                                    emit_download_log(
                                        &app_clone,
                                        &dl_id,
                                        "Wrapper failed — auto-retrying without wrapper",
                                    );
                                    if retried {
                                        save_queue_to_disk(&app_clone, &queue_clone).await;
                                        let _ = app_clone.emit("download-queued", &dl_id);
                                        process_queue(app_clone.clone(), queue_clone.clone()).await;
                                        return;
                                    }
                                }

                                // Save error report for user-reportable diagnostics.
                                // Include a redacted settings snapshot for context.
                                let mut err_ctx = settings_snapshot_for_context(&app_clone);
                                if let Some(ref url) = urls.first() {
                                    err_ctx.insert("url".to_string(), url.to_string());
                                }
                                err_ctx.insert(
                                    "error_category".to_string(),
                                    if has_io_error { "io" } else { "codec" }.to_string(),
                                );
                                let report = CrashReport {
                                    id: uuid::Uuid::new_v4().to_string(),
                                    timestamp: crate::utils::time_compat::now_rfc3339(),
                                    app_version: env!("CARGO_PKG_VERSION").to_string(),
                                    os: std::env::consts::OS.to_string(),
                                    arch: std::env::consts::ARCH.to_string(),
                                    source: "download_error".to_string(),
                                    panic_message: Some(error_msg.clone()),
                                    location: None,
                                    backtrace: None,
                                    context: err_ctx,
                                };
                                if let Err(e) =
                                    crash_report_service::save_error_report(&app_clone, report)
                                {
                                    log::debug!("Failed to save download error report: {e}");
                                }

                                // Record failed download in history
                                {
                                    let q = queue_clone.lock().await;
                                    let created = q
                                        .get_status()
                                        .iter()
                                        .find(|s| s.id == dl_id)
                                        .map(|s| s.created_at.clone())
                                        .unwrap_or_default();
                                    drop(q);
                                    history_service::save_history_entry(
                                        &app_clone,
                                        history_service::HistoryEntry {
                                            id: uuid::Uuid::new_v4().to_string(),
                                            url: urls.first().cloned().unwrap_or_default(),
                                            title: None,
                                            artist: None,
                                            album: None,
                                            codec: None,
                                            file_path: None,
                                            started_at: created,
                                            completed_at: crate::utils::time_compat::now_rfc3339(),
                                            status: "failed".to_string(),
                                            error_message: Some(error_msg.clone()),
                                        },
                                    );
                                }

                                save_queue_to_disk(&app_clone, &queue_clone).await;

                                // Emit error guidance to the activity log
                                let error_category = classify_error_for_installed_gamdl(
                                    &error_msg,
                                    wrapper_url_for_logging.is_some(),
                                );
                                let guidance = guidance_for_installed_gamdl(error_category);
                                emit_download_log(&app_clone, &dl_id, &format!("💡 {guidance}"));

                                let _ = app_clone.emit(
                                    "download-error",
                                    serde_json::json!({
                                        "download_id": dl_id,
                                        "error": error_msg,
                                        "category": error_category,
                                        "guidance": guidance,
                                    }),
                                );

                                // Tell the person (system notification and/or
                                // in-app message, by the one rule, #1431). Only
                                // the category goes on, never the raw error.
                                if newly_failed {
                                    notify_item_failed(
                                        &app_clone,
                                        &queue_clone,
                                        &dl_id,
                                        error_category,
                                    )
                                    .await;
                                }

                                // Spawn companion downloads even on failure —
                                // the companion codec may succeed where the primary
                                // format was unavailable. Not after a wrapper
                                // problem that would stop them too (#1466). The
                                // network and rate-limit skips apply only on the
                                // other failure path, so they are not asked here.
                                let companions =
                                    if let Some(line) = wrapper_copies_skip_line(error_category) {
                                        emit_download_log(&app_clone, &dl_id, line);
                                        None
                                    } else {
                                        let traits = read_audio_traits(&queue_clone, &dl_id).await;
                                        spawn_companion_downloads(
                                            &app_clone,
                                            &queue_clone,
                                            &attempt,
                                            &urls,
                                            &primary_codec_for_companions,
                                            &companion_base_options,
                                            &shutdown_clone,
                                            uses_native_priority,
                                            &traits,
                                            None,
                                            PrimaryNaming::of(
                                                &download_options,
                                                primary_appended_suffix,
                                            ),
                                            narrowed.as_ref(),
                                        )
                                    };

                                // The slot is held until those copies end
                                // (#1432), then given back and the queue moves
                                // on. With no copies, that happens at once.
                                if let Some(run) = staged {
                                    super::staging::live::finish_failed(
                                        app_clone.clone(),
                                        run,
                                        slot_guard.take(),
                                        companions,
                                    );
                                    return;
                                }
                                finish_failed_attempt(
                                    app_clone.clone(),
                                    queue_clone.clone(),
                                    attempt.clone(),
                                    slot_guard.take(),
                                    companions,
                                )
                                .await;
                                return;
                            }
                        }

                        // Not if it ended from outside this attempt (#1431,
                        // #1432): moving a stalled, cancelled or retried item
                        // to Processing would bring it back to life. Files did
                        // land, so a stalled one counts as finished.
                        if let Some(ended) = stop_if_ended_outside(&mut q, &attempt) {
                            drop(q);
                            finish_ended_outside(
                                &app_clone,
                                &queue_clone,
                                &attempt,
                                ended,
                                RunEnd::downloaded(true),
                                || {},
                            )
                            .await;
                            return;
                        }

                        // Mark as processing (enrichment + companions still running).
                        // The item stays in Processing state until all background
                        // tasks complete, keeping the progress bar active.
                        q.set_processing(&attempt);
                        let mut all_warnings = warnings.clone();
                        if warnings.iter().any(|w| process::is_io_error(w)) {
                            all_warnings.push(
                                "Some files may be incomplete due to storage I/O \
                             errors. Consider using a local output path instead \
                             of cloud storage."
                                    .to_string(),
                            );
                        }
                        if !all_warnings.is_empty() {
                            q.add_warnings(&attempt, &all_warnings);
                        }
                        // NOTE (#706, #1432): the slot is deliberately NOT
                        // given back here, even though the primary
                        // GAMDL subprocess has exited. The slot stays
                        // held by this attempt's `ActiveSlotGuard`, which
                        // moves into the completion task spawned below, so the
                        // queue contract from #455 ("ENTIRE pipeline
                        // completes before the next item starts") is
                        // actually enforced. Releasing here would let
                        // any concurrent `process_queue` invocation
                        // (user IPC, fallback retry, startup recovery)
                        // grab the next item while this item's
                        // companions + enrichment are still running.

                        // Extract output_path, codec_used, and history metadata while we have the lock
                        let status = q.get_status();
                        let item = status.iter().find(|s| s.id == dl_id);
                        let saved_to = q
                            .items
                            .iter()
                            .find(|i| i.status.id == dl_id)
                            .and_then(QueueItem::work_path);
                        let result = (
                            saved_to,
                            item.and_then(|s| s.codec_used.clone()),
                            item.and_then(|s| s.current_track.clone()),
                            item.map(|s| s.created_at.clone()),
                        );
                        drop(q);
                        result
                    };
                    // Written to disk, so not while the queue is locked.
                    if let Some(run) = &staged {
                        run.mark_processing(Some(&history_entry_id)).await;
                    }

                    // Verify the output path actually exists on disk. If GAMDL
                    // reported a path but the file/folder is missing, add a warning.
                    if let Some(ref path) = output_path_for_artwork {
                        if !std::path::Path::new(path).exists() {
                            log::warn!("Download {dl_id} output path does not exist: {path}");
                            let mut q = queue_clone.lock().await;
                            q.add_warnings(
                                &attempt,
                                &["Output path reported by GAMDL does not exist on disk"
                                    .to_string()],
                            );
                            drop(q);
                        }
                    }

                    log::info!("Download {dl_id} completed successfully");

                    // Build a display name for the notification body. Prefer the
                    // track name from the queue item, fall back to the URL basename.
                    let _notification_name = history_track_name.clone().unwrap_or_else(|| {
                        urls.first()
                            .and_then(|u| u.rsplit('/').next())
                            .unwrap_or("Download")
                            .to_string()
                    });

                    // Record successful download in history
                    history_service::save_history_entry(
                        &app_clone,
                        history_service::HistoryEntry {
                            id: history_entry_id.clone(),
                            url: urls.first().cloned().unwrap_or_default(),
                            title: history_track_name,
                            artist: None,
                            album: None,
                            codec: completed_codec.clone(),
                            // Set once the files are in the library, when
                            // they are put together elsewhere first (#1448).
                            file_path: output_path_for_artwork.clone().filter(|_| staged.is_none()),
                            started_at: history_created_at.unwrap_or_default(),
                            completed_at: crate::utils::time_compat::now_rfc3339(),
                            status: "success".to_string(),
                            error_message: None,
                        },
                    );

                    // Persist queue state: completed item is now in terminal state,
                    // so it will be excluded from the persistence file (only
                    // Queued/Downloading/Processing items are persisted).
                    save_queue_to_disk(&app_clone, &queue_clone).await;

                    // Notify frontend of successful completion
                    // NOTE: download-complete event and desktop notification are
                    // deferred to the completion task (after enrichment + companions
                    // finish) so they don't fire prematurely.

                    // === Unified post-download enrichment (background, fire-and-forget) ===
                    // After a successful download, run all post-processing in a single
                    // background task:
                    //   1. Metadata enrichment (codec tags + source tags + channel
                    //      detection + API metadata)
                    //   2. Enhanced LRC conversion (TTML → word-by-word LRC, opt-in)
                    //   3. Animated artwork download (reuses API data from step 1)
                    //   4. AcoustID fingerprinting (opt-in, embedded Chromaprint)
                    //   5. ReplayGain loudness analysis (opt-in, uses FFmpeg)
                    //
                    // The enrichment fetches Apple Music API data once and shares it
                    // with animated artwork, avoiding duplicate API calls.
                    //
                    // This runs in a separate tokio task so it doesn't block the queue
                    // from processing the next download. Failures are logged but never
                    // propagate to the user or affect the download status.
                    // The extra-format copies (companions) wait for this gate:
                    // enrichment opens it once its lyrics steps and renames are
                    // done, and dropping it (any early end of enrichment)
                    // opens it too, so they are never stranded.
                    let (companion_gate, companion_gate_waiter) =
                        super::lyrics_pass::companion_gate();
                    // Filled by enrichment when it lets the companions go;
                    // read by the final advisory pass after them.
                    let advisory_scope: Arc<StdMutex<Option<super::lyrics_pass::AdvisoryScope>>> =
                        Arc::new(StdMutex::new(None));
                    // The main download's files whose lyrics steps (Steps 2 to
                    // 2g) have not finished: set at the snapshot (a provisional
                    // list, replaced by the exact one before Step 2), cleared
                    // after Step 2g. If enrichment ends early with it still
                    // set, either the extra-copy task or, failing that, the
                    // completion task finishes the job
                    // (`companion_lyrics::run_main_files_own`, #1441).
                    let pending_main_lyrics: Arc<StdMutex<Option<Vec<std::path::PathBuf>>>> =
                        Arc::new(StdMutex::new(None));
                    // The file-writing jobs enrichment has running on blocking
                    // threads between the snapshot and the end of Step 2g.
                    // They cannot be stopped by aborting enrichment, so the
                    // catch-up waits for them (`lyrics_steps::InFlightWrites`).
                    let in_flight_writes = super::lyrics_steps::new_in_flight_writes();
                    let enrichment_handle =
                        if let Some(output_dir) = output_path_for_artwork.clone() {
                            let enrich_app = app_clone.clone();
                            let enrich_urls = urls.clone();
                            let enrich_urls_rewritten: bool = {
                                let q = queue_clone.lock().await;
                                q.items
                                    .iter()
                                    .find(|i| i.status.id == dl_id)
                                    .is_some_and(|i| i.request.urls_rewritten)
                            };
                            // What GAMDL was asked for: the word-level lyrics
                            // pass must not fetch songs the library check left
                            // out.
                            let enrich_run_urls = run_urls.clone();
                            let enrich_lookup = library_lookup.clone();
                            let enrich_keeps_folder_name = keeps_folder_name;
                            let enrich_dl_id = dl_id.clone();
                            // The attempt this tidying-up belongs to (#1432): it
                            // stops at its next check once the item is
                            // cancelled, retried or removed.
                            let enrich_attempt = attempt.clone();
                            let enrich_codec_str = completed_codec.clone();
                            let enrich_shutdown = shutdown_clone.clone();
                            let enrich_native_priority = uses_native_priority;
                            let enrich_is_apple_music = is_apple_music;
                            let enrich_queue = queue_clone.clone();
                            let enrich_started_at = staged
                                .as_ref()
                                .map_or_else(|| download_started_at.clone(), |r| r.started_at());
                            // Phase 5e (#717): per-item music-video-companion override
                            // captured at spawn time so the enrichment task doesn't
                            // need a fresh queue-lock acquisition just to read one
                            // bool. Set by the Library Scan re-download flow when
                            // the user opts in/out of MVs on a specific gap-fill.
                            // `None` means "inherit settings.music_video_companion".
                            let enrich_mv_override: Option<bool> = {
                                let q = queue_clone.lock().await;
                                q.items
                                    .iter()
                                    .find(|i| i.status.id == dl_id)
                                    .and_then(|i| i.request.mv_companion_override)
                            };
                            // The primary run's own options and whether it reported
                            // anything skipped or failed, for the GAMDL 4.0.2+
                            // word-level lyrics pass (`lyrics_pass`): it reuses the
                            // same sign-in, formats and names, and runs only after a
                            // clean primary run (no gap-fill, nothing skipped).
                            let enrich_primary_options = download_options.clone();
                            let enrich_primary_suffix = primary_appended_suffix;
                            let enrich_primary_clean = warnings.is_empty();
                            let enrich_primary_version = primary_gamdl_version.clone();
                            let enrich_download_folder = primary_download_folder.clone();
                            let enrich_run_folder = run_folder.clone();
                            let enrich_gate = companion_gate;
                            let enrich_advisory_scope = advisory_scope.clone();
                            let enrich_pending_main = pending_main_lyrics.clone();
                            let enrich_in_flight = in_flight_writes.clone();
                            let enrich_videos_before = videos_before_run.clone();
                            let enrich_music_before = music_before_run.clone();
                            Some(tokio::spawn(super::enrichment::run(
                                super::enrichment::EnrichCtx {
                                    enrich_app,
                                    enrich_urls,
                                    enrich_urls_rewritten,
                                    enrich_run_urls,
                                    enrich_lookup,
                                    enrich_keeps_folder_name,
                                    enrich_dl_id,
                                    enrich_attempt,
                                    enrich_codec_str,
                                    enrich_shutdown,
                                    enrich_native_priority,
                                    enrich_is_apple_music,
                                    enrich_queue,
                                    enrich_started_at,
                                    enrich_mv_override,
                                    enrich_primary_options,
                                    enrich_primary_suffix,
                                    enrich_primary_clean,
                                    enrich_primary_version,
                                    enrich_download_folder,
                                    enrich_run_folder,
                                    enrich_gate,
                                    enrich_advisory_scope,
                                    enrich_pending_main,
                                    enrich_in_flight,
                                    enrich_videos_before,
                                    enrich_music_before,
                                    output_dir,
                                },
                            )))
                        } else {
                            // No enrichment: let the companions start at once.
                            drop(companion_gate);
                            None
                        };

                    // Spawn companion downloads (codec + lyrics) as background tasks.
                    // When native priority was used, GAMDL may have silently fallen
                    // back to a different codec (e.g., Atmos requested but ALAC
                    // delivered). Detect the actual codec via ffprobe so companions
                    // are planned against reality, not the request. This prevents
                    // redundant downloads (e.g., ALAC companion when primary is
                    // already ALAC after Atmos fallback).
                    let actual_codec_for_companions = if uses_native_priority {
                        detect_actual_primary_codec(
                            &app_clone,
                            &dl_id,
                            output_path_for_artwork.as_deref(),
                            &primary_codec_for_companions,
                        )
                        .await
                    } else {
                        primary_codec_for_companions.clone()
                    };

                    // When native priority was used, force all companions to
                    // use suffixed filenames (primary has clean filenames).
                    let companion_traits = read_audio_traits(&queue_clone, &dl_id).await;
                    let companion_handle = spawn_companion_downloads(
                        &app_clone,
                        &queue_clone,
                        &attempt,
                        &urls,
                        &actual_codec_for_companions,
                        &companion_base_options,
                        &shutdown_clone,
                        uses_native_priority,
                        &companion_traits,
                        Some(CompanionHold {
                            waiter: companion_gate_waiter,
                            run_folder: run_folder.clone(),
                            library_copies,
                            advisory_scope: advisory_scope.clone(),
                            pending_main_lyrics: pending_main_lyrics.clone(),
                            in_flight_writes: in_flight_writes.clone(),
                        }),
                        PrimaryNaming::of(&download_options, primary_appended_suffix),
                        narrowed.as_ref(),
                    );

                    // Spawn a completion task that waits for ALL background work
                    // (enrichment + companions) before marking the item as Complete.
                    // This keeps the item in Processing state and the progress bar
                    // active until everything finishes.
                    {
                        let completion_app = app_clone.clone();
                        let completion_dl_id = dl_id.clone();
                        let completion_queue = queue_clone.clone();
                        // The attempt this task finishes (#1432).
                        let completion_attempt = attempt.clone();
                        // Take ownership of the queue slot for the lifetime of
                        // the completion task (#706). The guard made when the
                        // slot was taken moves in here, so the slot stays held
                        // until either the explicit release at the bottom of
                        // this task (happy path) or the guard's Drop (panic /
                        // abort / runtime shutdown). This makes the queue
                        // *actually* serial as documented in #455.
                        let active_guard = slot_guard.take();
                        // Copy (bool is `Copy`) so the file check below can
                        // use it after the enrichment closure captured its own
                        // copy (`enrich_is_apple_music`, see #452 / Step 1
                        // above) by move.
                        let completion_is_apple_music = is_apple_music;
                        // The id of the History entry written above, so a failed
                        // file check can turn that entry to failed (#1583).
                        let completion_history_id = history_entry_id.clone();
                        // What tells this run's files from the ones that
                        // were there before, for the check (#1508).
                        let completion_run_files = super::checking::RunFiles {
                            folder: primary_download_folder.clone(),
                            music_before: music_before_run.clone(),
                            videos_before: videos_before_run.clone(),
                            since: crate::utils::time_compat::parse_rfc3339(&download_started_at)
                                .map(std::time::SystemTime::from),
                            overwrite: download_options.overwrite == Some(true),
                        };
                        let completion_run_files = staged
                            .as_ref()
                            .map_or(completion_run_files, |run| run.run_files());
                        let completion_folder_root = completion_run_files.folder.clone();
                        let completion_advisory_scope = advisory_scope.clone();
                        let completion_pending_main = pending_main_lyrics.clone();
                        let completion_in_flight = in_flight_writes.clone();
                        let completion_staged = staged;
                        let completion_shutdown = shutdown_clone.clone();
                        tokio::spawn(async move {
                            // Wait for enrichment to finish with a timeout (#461).
                            // If enrichment hangs (e.g., deadlock, unresponsive API),
                            // we force completion after the deadline to prevent
                            // the queue from stalling indefinitely.
                            //
                            // IMPORTANT: on timeout, abort() the task so it is
                            // actually cancelled rather than merely detached
                            // (dropping a JoinHandle detaches the task and lets
                            // it keep running, which can reintroduce the
                            // cross-contamination #461 was opened to prevent).
                            //
                            // The deadline scales with the number of output
                            // files (#579): a 200-track box set legitimately
                            // needs 15–20 min for ReplayGain + AcoustID + the
                            // other per-track enrichment stages, and the fixed
                            // 10 min from #461 was force-completing mid-
                            // ReplayGain with tracks missing their tags.
                            let (output_path_for_timeout, content_label) = {
                                let q = completion_queue.lock().await;
                                let item = q.items.iter().find(|i| i.status.id == completion_dl_id);
                                let path = item.and_then(QueueItem::work_path);
                                let label = item
                                    .map(|i| format_content_label(&i.status))
                                    .unwrap_or_else(|| "unknown content".to_string());
                                (path, label)
                            };
                            let track_count = output_path_for_timeout
                                .as_deref()
                                .map(std::path::Path::new)
                                .map(|p| {
                                    if p.is_dir() {
                                        count_audio_files_in_directory(p)
                                    } else {
                                        // Single-file output (e.g. direct MV URL) —
                                        // count its parent directory.
                                        p.parent().map(count_audio_files_in_directory).unwrap_or(0)
                                    }
                                })
                                .unwrap_or(0);
                            // Estimate the MV-companion budget from settings (#776).
                            // The enrichment task hasn't yet fetched the
                            // music-video relations, so we don't know the
                            // exact count — but if the user has enabled MV
                            // companions, give the timeout headroom for up to
                            // `min(track_count, 30)` MVs (some tracks may
                            // have an MV, most won't, but cap at 30 so a
                            // 200-track box set doesn't propose 200 extra
                            // minutes on top). Overestimating is harmless;
                            // underestimating risks a false-positive timeout
                            // on an MV-heavy album.
                            let timeout_settings = load_settings_for_queue(&completion_app);
                            let mv_count_estimate = if timeout_settings.music_video_companion {
                                track_count.min(30)
                            } else {
                                0
                            };
                            // The GAMDL 4.0.2+ word-level lyrics pass may run
                            // inside enrichment; give it its own time.
                            let may_run_word_lyrics_pass = timeout_settings.enhanced_lrc
                                && gamdl_capabilities::supports(
                                    gamdl_capabilities::GamdlFeature::GamdlFourWordTimedLyricsFile,
                                );
                            let enrichment_timeout = compute_total_timeout(
                                track_count,
                                0,
                                mv_count_estimate,
                                may_run_word_lyrics_pass,
                            );
                            let timeout_mins = enrichment_timeout.as_secs() / 60;
                            log::info!(
                                "Completion timeout for {}: {} min ({} track(s), ~{} MV companion(s) estimated)",
                                completion_dl_id,
                                timeout_mins,
                                track_count,
                                mv_count_estimate,
                            );
                            // Set when any part of the tidying-up was cut short
                            // (a time limit, or the attempt being replaced), so
                            // a run the stall check marked failed is not
                            // treated as "finished after all" and queued again
                            // (#1432 review): only a tidying-up that reached its
                            // normal end counts.
                            let mut tidy_up_cut_short = false;
                            if let Some(mut handle) = enrichment_handle {
                                // Stops the tidying-up at once if the item
                                // is cancelled, retried or removed (#1432),
                                // rather than at its next check.
                                let waited = wait_for_task_or_stop(
                                    &completion_queue,
                                    &completion_attempt,
                                    enrichment_timeout,
                                    &mut handle,
                                )
                                .await;
                                if waited != AttemptWait::Done {
                                    tidy_up_cut_short = true;
                                }
                                if waited == AttemptWait::TimedOut {
                                    log::warn!(
                                        "Enrichment timed out after {} minutes for {} ({} track(s) in output) — some files may be missing ReplayGain / AcoustID / MusicBrainz tags",
                                        timeout_mins,
                                        completion_dl_id,
                                        track_count,
                                    );
                                    emit_download_log(
                                        &completion_app,
                                        &completion_dl_id,
                                        &format!(
                                            "⚠ Enrichment timed out after {timeout_mins} minutes for {content_label} ({track_count} track(s) in output) — some files may be missing ReplayGain / AcoustID / MusicBrainz tags"
                                        ),
                                    );
                                }
                            }
                            // Wait for companion downloads with a timeout that
                            // scales with the planned tier count (each tier is
                            // a full GAMDL re-download). Reusing the
                            // enrichment-only deadline here was triggering
                            // hard-timeouts on multi-tier "Atmos → all formats"
                            // configurations that were still legitimately
                            // running.
                            if let Some(mut handle) = companion_handle {
                                let tier_count = handle.tier_count();
                                // Now that enrichment has finished, the
                                // exact MV-companion count is on the queue
                                // item (written by the snapshot pass at
                                // the end of enrichment Step 6 + 6b, #776).
                                // Use it if present; fall back to the
                                // pre-enrichment estimate if the item was
                                // tracked-out (empty `output_path`) or if
                                // enrichment was aborted before the count
                                // was written.
                                let mv_count_actual = {
                                    let q = completion_queue.lock().await;
                                    q.items
                                        .iter()
                                        .find(|i| i.status.id == completion_dl_id)
                                        .and_then(|i| i.status.mv_companion_count)
                                };
                                let mv_count_for_companion =
                                    mv_count_actual.unwrap_or(mv_count_estimate);
                                let companion_timeout = compute_total_timeout(
                                    track_count,
                                    tier_count,
                                    mv_count_for_companion,
                                    may_run_word_lyrics_pass,
                                );
                                let companion_timeout_mins = companion_timeout.as_secs() / 60;
                                let mv_source = if mv_count_actual.is_some() {
                                    "actual"
                                } else {
                                    "estimated"
                                };
                                log::info!(
                                    "Companion timeout for {}: {} min ({} tier(s) planned, {} MV companion(s) {})",
                                    completion_dl_id,
                                    companion_timeout_mins,
                                    tier_count,
                                    mv_count_for_companion,
                                    mv_source,
                                );
                                let first_wait = wait_while_attempt_runs(
                                    &completion_queue,
                                    &completion_attempt,
                                    companion_timeout,
                                    &mut handle.handle,
                                )
                                .await;
                                if first_wait == AttemptWait::Replaced {
                                    // Cancelled, retried or removed while the
                                    // extra-format copies ran (#1432): stop them.
                                    tidy_up_cut_short = true;
                                    handle.abort();
                                    let _ = (&mut handle.handle).await;
                                } else if first_wait == AttemptWait::TimedOut {
                                    let pending = handle.describe_pending();
                                    log::warn!(
                                        "Companion downloads still running after {} minutes for {} ({})",
                                        companion_timeout_mins,
                                        completion_dl_id,
                                        pending,
                                    );
                                    emit_download_log(
                                        &completion_app,
                                        &completion_dl_id,
                                        &format!(
                                            "⚠ Companion downloads still running after {companion_timeout_mins} minutes for {content_label} — waiting instead of skipping ({pending}); final tag pass will run afterwards"
                                        ),
                                    );
                                    let second_wait = wait_while_attempt_runs(
                                        &completion_queue,
                                        &completion_attempt,
                                        companion_timeout,
                                        &mut handle.handle,
                                    )
                                    .await;
                                    // The first time limit only means "still
                                    // running"; the copies are cut short only if
                                    // the second wait does not end normally.
                                    if second_wait != AttemptWait::Done {
                                        tidy_up_cut_short = true;
                                    }
                                    if second_wait == AttemptWait::Replaced {
                                        handle.abort();
                                    } else if second_wait == AttemptWait::TimedOut {
                                        let hard_timeout_mins =
                                            companion_timeout_mins.saturating_mul(2);
                                        let skipped = handle.describe_pending();
                                        log::warn!(
                                            "Companion downloads hard-timed-out after {} minutes for {} — skipping {}",
                                            hard_timeout_mins,
                                            completion_dl_id,
                                            skipped,
                                        );
                                        emit_download_log(
                                            &completion_app,
                                            &completion_dl_id,
                                            &format!(
                                                "⚠ Companion downloads hard-timed-out after {hard_timeout_mins} minutes for {content_label} — skipping remaining companions: {skipped}; final tag pass still to run"
                                            ),
                                        );
                                        handle.abort();
                                    }
                                    // Borrow rather than move `handle.handle` out of
                                    // `handle` — `CompanionTaskHandle` now has a
                                    // `Drop` impl (so its abort() safety net still
                                    // fires if this task is ever dropped without
                                    // finishing normally), and Rust will not let you
                                    // move a field out of a value that has a
                                    // destructor. `&mut handle.handle` awaits the
                                    // same underlying task without taking it apart.
                                    let _ = (&mut handle.handle).await;
                                }
                            }

                            // Catch-up for the main files' lyrics (#1441). If
                            // enrichment stopped before it was done with them
                            // (its deadline, an early return) and nothing has
                            // finished them yet, finish them here. This runs
                            // after the extra-copy wait whether or not an
                            // extra-copy task existed, so it is not lost when
                            // that task was cut off by its own deadline; the
                            // list is taken once, so a task that already did
                            // the job leaves nothing to do. First waits (up to
                            // five minutes) for any writing job the abandoned
                            // enrichment left running. Stops for cancel and
                            // shutdown.
                            {
                                let keep_going = !completion_shutdown.is_triggered()
                                    && completion_queue
                                        .lock()
                                        .await
                                        .should_keep_running(&completion_attempt);
                                if keep_going {
                                    let wait = super::lyrics_steps::wait_to_catch_up(
                                        Some(&completion_pending_main),
                                        &completion_in_flight,
                                        super::lyrics_steps::CATCH_UP_WAIT,
                                    )
                                    .await;
                                    match wait {
                                        super::lyrics_steps::CatchUpWait::TimedOut => {
                                            // Lyrics left unfinished.
                                            tidy_up_cut_short = true;
                                            log::debug!(
                                                "Lyrics catch-up skipped for {completion_dl_id}: a writing job was still running"
                                            );
                                        }
                                        other => {
                                            // Held until the catch-up has finished.
                                            let _hold = other;
                                            let (queue_artist, queue_album) = {
                                                let q = completion_queue.lock().await;
                                                q.items
                                                    .iter()
                                                    .find(|i| i.status.id == completion_dl_id)
                                                    .map(|i| {
                                                        (
                                                            i.status.artist_name.clone(),
                                                            i.status.album_name.clone(),
                                                        )
                                                    })
                                                    .unwrap_or((None, None))
                                            };
                                            let (names_artist, names_title) =
                                                super::lyrics_steps::lyricsfile_names_for_catch_up(
                                                    None,
                                                    None,
                                                    queue_artist.as_deref(),
                                                    queue_album.as_deref(),
                                                );
                                            let settings = load_settings_for_queue(&completion_app);
                                            let stop_queue = completion_queue.clone();
                                            let stop_attempt = completion_attempt.clone();
                                            let stop_shutdown = completion_shutdown.clone();
                                            let stop = move || {
                                                stop_shutdown.is_triggered()
                                                    || stop_queue.try_lock().is_ok_and(|q| {
                                                        !q.should_keep_running(&stop_attempt)
                                                    })
                                            };
                                            if let Some(line) =
                                                super::companion_lyrics::recover_pending_locked(
                                                    crate::utils::file_locks::global(),
                                                    Some(&completion_pending_main),
                                                    &settings,
                                                    names_artist.as_deref(),
                                                    names_title.as_deref(),
                                                    &stop,
                                                )
                                                .await
                                                .as_ref()
                                                .and_then(super::companion_lyrics::recovery_line)
                                            {
                                                emit_download_log(
                                                    &completion_app,
                                                    &completion_dl_id,
                                                    &line,
                                                );
                                            }
                                        }
                                    }
                                }
                            }

                            // Post-companion advisory pass (#482).
                            // Re-apply `[Explicit]` / `[Clean]` suffixes now that
                            // companion files have landed. The primary-file pass
                            // runs inside the enrichment task before companions
                            // exist, so companion files never saw it. Reads the
                            // `rtng` atom directly from each file so no extra
                            // metadata plumbing is required.
                            {
                                let completion_settings = load_settings_for_queue(&completion_app);
                                // Not for an attempt that has been cancelled,
                                // retried or removed meanwhile (#1432).
                                let still_running = completion_queue
                                    .lock()
                                    .await
                                    .should_keep_running(&completion_attempt);
                                if completion_settings.content_advisory_in_filenames
                                    && still_running
                                {
                                    let advisory_path = {
                                        let q = completion_queue.lock().await;
                                        q.items
                                            .iter()
                                            .find(|i| i.status.id == completion_dl_id)
                                            .and_then(QueueItem::work_path)
                                    };
                                    if let Some(output_dir) = advisory_path {
                                        // Make the long, otherwise-silent advisory
                                        // pass visible in the activity log (#661)
                                        // AND on the per-item progress bar — Phase
                                        // 3.5g, courtesy of the shared
                                        // `set_stage_with_label` helper from 3.5d
                                        // (this is the completion task, not the
                                        // enrichment task, so the closure-local
                                        // `set_label` was unreachable here pre-3.5d).
                                        // On large box sets this can run for many
                                        // minutes; without a marker, users could
                                        // not tell whether MeedyaDL was hung or
                                        // working.
                                        // Only while this attempt still owns
                                        // the item (#1432 review).
                                        set_stage_with_label_for(
                                            &completion_app,
                                            &completion_queue,
                                            &completion_attempt,
                                            ProgressStage::Finalising,
                                            "Applying [Explicit]/[Clean] suffixes…",
                                        );
                                        emit_download_log(
                                            &completion_app,
                                            &completion_dl_id,
                                            "Final tag pass: applying [Explicit]/[Clean] suffixes…",
                                        );
                                        let dir_for_advisory = {
                                            let p = std::path::Path::new(&output_dir);
                                            if p.is_dir() {
                                                output_dir.clone()
                                            } else {
                                                p.parent()
                                                    .map(|pp| pp.to_string_lossy().to_string())
                                                    .unwrap_or(output_dir.clone())
                                            }
                                        };
                                        // #815 defensive fix: the advisory pass is
                                        // a sync recursive fs walk. On a slow
                                        // network share / disconnected cloud
                                        // mount / pathological tree it can hang
                                        // for hours and block the completion
                                        // task — preventing the set_complete +
                                        // slot release that free the queue
                                        // slot. Wrap in spawn_blocking + timeout
                                        // so:
                                        //   1. The sync walk runs on a dedicated
                                        //      blocking thread (doesn't block the
                                        //      runtime).
                                        //   2. If it doesn't finish in
                                        //      ADVISORY_TIMEOUT, we log a warning
                                        //      and let the completion task
                                        //      proceed. The orphaned blocking
                                        //      thread keeps running on its own
                                        //      — no leak from the runtime's
                                        //      perspective.
                                        //
                                        // Result: even if the advisory pass
                                        // hangs forever, the queue slot still
                                        // gets released and the next item
                                        // starts.
                                        const ADVISORY_TIMEOUT: std::time::Duration =
                                            std::time::Duration::from_secs(300);
                                        // Only this download's files and the copies
                                        // made after its renames — never older files
                                        // sharing the folder. When enrichment never
                                        // got as far as letting the companions go,
                                        // nothing is known to be this download's, so
                                        // nothing is renamed.
                                        let scope = completion_advisory_scope
                                            .lock()
                                            .ok()
                                            .and_then(|s| s.clone());
                                        log::debug!(
                                            "Final advisory pass for {completion_dl_id} in {dir_for_advisory}: {}",
                                            if scope.is_some() { "this download's files only" } else { "skipped (no scope)" }
                                        );
                                        // Counted until it really ends, even
                                        // past the time limit below (#1448).
                                        let writing =
                                            super::staging::writers::begin(&completion_attempt);
                                        let blocking = tokio::task::spawn_blocking(move || {
                                            let _writing = writing;
                                            if let Some(scope) = scope {
                                                super::metadata_tag_service::apply_advisory_suffixes_to_files(
                                                    &super::lyrics_pass::advisory_pass_files(&scope),
                                                );
                                            }
                                        });
                                        match tokio::time::timeout(ADVISORY_TIMEOUT, blocking).await
                                        {
                                            Ok(Ok(())) => {
                                                // Normal completion — advisory pass
                                                // finished in time.
                                            }
                                            Ok(Err(join_err)) => {
                                                tidy_up_cut_short = true;
                                                log::warn!(
                                                    "Advisory pass panicked for {completion_dl_id}: {join_err} — proceeding to set_complete anyway"
                                                );
                                                emit_download_log(
                                                    &completion_app,
                                                    &completion_dl_id,
                                                    "⚠ Final tag pass: internal error — proceeding to completion to keep the queue moving",
                                                );
                                            }
                                            Err(_) => {
                                                tidy_up_cut_short = true;
                                                log::warn!(
                                                    "Advisory pass timed out after {ADVISORY_TIMEOUT:?} for {completion_dl_id} — proceeding to set_complete (orphaned blocking task continues in background)"
                                                );
                                                emit_download_log(
                                                    &completion_app,
                                                    &completion_dl_id,
                                                    &format!(
                                                        "⚠ Final tag pass timed out after {} min — proceeding to completion to keep the queue moving. Already-completed renames are preserved on disk.",
                                                        ADVISORY_TIMEOUT.as_secs() / 60,
                                                    ),
                                                );
                                            }
                                        }
                                    }
                                }
                            }

                            // A staged run's files are checked and moved only
                            // once nothing is writing them (#1448); `Some`
                            // when they stay where they are. `None` for every
                            // other download.
                            let mut staged_end = None;
                            if let Some(run) = &completion_staged {
                                staged_end = run
                                    .wait_for_writers(
                                        &completion_in_flight,
                                        tidy_up_cut_short,
                                        super::staging::writers::WRITERS_WAIT,
                                    )
                                    .await;
                            }

                            // Check the files this run wrote (#1508), after
                            // every extra format, the tagging and the renames,
                            // and repair any that fail. Apple Music only: it
                            // is the one service whose new files can be told
                            // reliably.
                            //
                            // `check_failure`: every checked file is still
                            // damaged, so the item fails. Otherwise anything
                            // left over makes it finish "with warnings"
                            // (#1431).
                            let mut check_failure: Option<String> = None;
                            let mut check_lines: Vec<String> = Vec::new();
                            let mut verdicts = Default::default();
                            if staged_end.is_some() {
                                // Something may still be writing them.
                            } else if completion_is_apple_music {
                                let outcome = super::checking::check_and_repair(
                                    &completion_app,
                                    &completion_queue,
                                    &completion_attempt,
                                    &completion_shutdown,
                                    completion_run_files,
                                )
                                .await;
                                check_failure = outcome.failure;
                                check_lines = outcome.warnings;
                                verdicts = outcome.verdicts;
                                for line in &check_lines {
                                    emit_download_warn(&completion_app, &completion_dl_id, line);
                                }
                            } else {
                                log_not_checked(
                                    &completion_app,
                                    &completion_queue,
                                    &completion_attempt,
                                )
                                .await;
                            }
                            let mut finished_with_warnings = false;
                            let mut files_left_behind = false;

                            // Changes that could not be saved into this
                            // download's files: the item finishes with
                            // warnings. Only problems for this download's own
                            // folders are taken; a stuck run finishing late
                            // cannot take another item's, and a problem nobody
                            // claims is shown on its own after two hours.
                            //
                            // Known limit: a failed save in a music video or
                            // extra copy saved OUTSIDE these folders is not
                            // claimed by timing (it could belong to another
                            // download); it is shown on its own after two
                            // hours. An issue tracks a safer way.
                            let save_roots = {
                                let q = completion_queue.lock().await;
                                let mut roots = q.output_roots_of(&completion_dl_id);
                                if roots.is_empty() {
                                    roots.extend(completion_folder_root.clone().map(PathBuf::from));
                                }
                                roots
                            };
                            let save_problems =
                                crate::utils::tag_save::take_problems_under(&save_roots);
                            for problem in &save_problems {
                                emit_download_warn(
                                    &completion_app,
                                    &completion_dl_id,
                                    &problem.detail,
                                );
                            }

                            // Move a staged run's files into the library.
                            if let Some(run) = &completion_staged {
                                use super::staging::live::End;
                                let end = match staged_end {
                                    Some(end) => end,
                                    None => run.finish(verdicts).await,
                                };
                                if end.end == End::Quitting {
                                    // As after a crash: the item, its slot and
                                    // the working folder stay as they are.
                                    if let Some(guard) = active_guard {
                                        guard.disarm();
                                    }
                                    return;
                                }
                                tidy_up_cut_short |= end.end == End::Later;
                                files_left_behind = end.end == End::Later;
                                check_lines.extend(end.warnings);
                            }

                            // What to announce once the lock is released
                            // (#1431); `None` when nothing really changed.
                            let result_to_announce;

                            // Mark as complete (or errored, when every
                            // probed file came back suspect) and release
                            // the queue slot in the same lock acquisition
                            // (#706). Releasing the slot here — *not* at the
                            // early line 6246 — is what makes the queue
                            // actually serial; the next item cannot start
                            // until set_complete/set_error + the
                            // accompanying decrement land atomically. The
                            // ActiveSlotGuard is then disarmed so its Drop is
                            // a no-op and we don't double-release.
                            {
                                let mut q = completion_queue.lock().await;
                                // #1432: the item ended from outside this
                                // attempt while it was tidying up (cancelled,
                                // retried, removed, or marked failed as stuck).
                                // Leave it as it is; give back only this
                                // attempt's own slot. A stuck one that has now
                                // finished is queued again once.
                                if let Some(ended) =
                                    stop_if_ended_outside(&mut q, &completion_attempt)
                                {
                                    drop(q);
                                    if let Some(guard) = active_guard {
                                        guard.disarm();
                                    }
                                    // The files are already on disk here (the
                                    // run got past the "saved files" check, or
                                    // found them on disk), so only the end of
                                    // the tidying-up is in question. "Nothing
                                    // left to do" only when it reached its
                                    // normal end; a run whose every file failed
                                    // its check did not end cleanly (#1432).
                                    let mut warnings =
                                        crate::utils::tag_save::describe(&save_problems);
                                    warnings.extend(check_lines.iter().cloned());
                                    finish_ended_outside(
                                        &completion_app,
                                        &completion_queue,
                                        &completion_attempt,
                                        ended,
                                        RunEnd {
                                            clean_exit: check_failure.is_none(),
                                            saved_files: true,
                                            cut_short: tidy_up_cut_short,
                                            work_left: tidy_up_cut_short,
                                            warnings,
                                        },
                                        || {},
                                    )
                                    .await;
                                    return;
                                }
                                if add_save_warnings(&mut q, &completion_attempt, &save_problems) {
                                    finished_with_warnings = true;
                                }
                                if add_check_warnings(&mut q, &completion_attempt, &check_lines) {
                                    finished_with_warnings = true;
                                }
                                result_to_announce = finish_item(
                                    &mut q,
                                    &completion_attempt,
                                    check_failure.as_deref(),
                                    finished_with_warnings,
                                );
                                // Only this attempt's slot (#1432).
                                q.release_slot(&completion_attempt);
                                drop(q);
                            }
                            if let Some(guard) = active_guard {
                                guard.disarm();
                            }
                            save_queue_to_disk(&completion_app, &completion_queue).await;

                            if let Some(msg) = check_failure {
                                // History mirrors the queue (D-123): the entry
                                // was written as a success before the check, so
                                // turn it to failed when the item really failed.
                                // A repair turns it back (`mark_repaired`).
                                if result_to_announce.is_some() {
                                    history_service::mark_check_failed(
                                        &completion_app,
                                        &completion_history_id,
                                        &msg,
                                    );
                                }
                                emit_download_warn(&completion_app, &completion_dl_id, &msg);
                                let guidance = process::error_guidance("damaged");
                                let _ = completion_app.emit(
                                    "download-error",
                                    serde_json::json!({
                                        "download_id": completion_dl_id,
                                        "error": msg,
                                        "category": "damaged",
                                        "guidance": guidance,
                                    }),
                                );
                                if result_to_announce.is_some() {
                                    notify_item_failed(
                                        &completion_app,
                                        &completion_queue,
                                        &completion_dl_id,
                                        "damaged",
                                    )
                                    .await;
                                }
                            } else if result_to_announce.is_some() {
                                // Only when the item really finished just now
                                // (#1431): not one the watchdog failed or the
                                // person cancelled during post-processing.
                                if !files_left_behind {
                                    emit_download_log(
                                        &completion_app,
                                        &completion_dl_id,
                                        "All downloads and processing complete",
                                    );
                                }
                                let _ = completion_app.emit("download-complete", &completion_dl_id);

                                // The notification comes AFTER all work finishes,
                                // and names the item (#1431) -- only when it
                                // really finished just now.
                                match result_to_announce {
                                    Some(crate::services::notification_service::NotifyKind::DownloadWarnings) => {
                                        notify_item_warnings(
                                            &completion_app,
                                            &completion_queue,
                                            &completion_dl_id,
                                        )
                                        .await;
                                    }
                                    Some(_) => {
                                        notify_item_complete(
                                            &completion_app,
                                            &completion_queue,
                                            &completion_dl_id,
                                        )
                                        .await;
                                    }
                                    None => {}
                                }
                            }

                            // Cascade: process the next item in the queue (#455).
                            // The slot was already released a few lines above,
                            // so `next_pending()` will accept the next item.
                            process_queue(completion_app, completion_queue).await;
                        });
                    }
                }
                Err(error_msg) => {
                    // === Cancellation short-circuit ===
                    // When the user cancels an active download, the cancellation loop
                    // in run_download_with_events() kills the process and returns
                    // Err("Download cancelled by user"). The queue item's state is
                    // already set to Cancelled by cancel(). We must NOT overwrite it
                    // with Error state or create a spurious error report.
                    //
                    // The run also stops this way when the item was retried
                    // or removed rather than cancelled (#1432); the log line
                    // says which. Only this attempt's own slot is given back.
                    if error_msg == "Download cancelled by user" {
                        let mut q = queue_clone.lock().await;
                        let ended = q.ended_outside(&attempt);
                        q.release_slot(&attempt);
                        drop(q);
                        save_queue_to_disk(&app_clone, &queue_clone).await;
                        match ended {
                            Some(EndedOutside::Replaced) => {
                                log::info!("Download {dl_id}: earlier run stopped (retried)");
                            }
                            Some(EndedOutside::Removed) => {
                                log::info!("Download {dl_id}: run stopped (removed from queue)");
                            }
                            _ => {
                                log::info!("Download {dl_id} cancelled by user");
                                emit_download_log(&app_clone, &dl_id, "Download cancelled by user");
                            }
                        }
                        // Cascade on cancel (#455)
                        process_queue(app_clone, queue_clone).await;
                        return;
                    }

                    // #1431: already failed by the stall watchdog while the
                    // run was still going? Then it has been announced,
                    // counted and its slot released already. Do not retry it
                    // (network, format or wrapper retry) or announce it
                    // again; just move the queue on.
                    {
                        let mut q = queue_clone.lock().await;
                        if let Some(ended) = stop_if_ended_outside(&mut q, &attempt) {
                            drop(q);
                            log::info!("Download {dl_id} errored after it had ended — not retrying: {error_msg}");
                            finish_ended_outside(
                                &app_clone,
                                &queue_clone,
                                &attempt,
                                ended,
                                RunEnd::not_finished(),
                                || {},
                            )
                            .await;
                            return;
                        }
                    }

                    // === Error path ===
                    // Classify the error to determine the appropriate retry strategy.
                    // process::classify_error() returns "codec", "network", or "unknown".
                    let error_category = classify_error_for_installed_gamdl(
                        &error_msg,
                        wrapper_url_for_logging.is_some(),
                    );
                    log::error!("Download {dl_id} failed ({error_category}): {error_msg}");
                    // GAMDL 4.1 treats an argument that is not a web link as the
                    // name of a file of links. MeedyaDL never sends one, so this
                    // is MeedyaDL's fault, and the person should hear that.
                    if process::is_gamdl_url_file_error(&error_msg) {
                        emit_download_log(
                            &app_clone,
                            &dl_id,
                            "GAMDL could not read the link it was given. This is a fault in MeedyaDL, not in the music — please report it from Settings > Advanced > Error Reporting.",
                        );
                    }

                    // Verbose: full error message + classification details
                    emit_verbose_download_log(
                        &app_clone,
                        &dl_id,
                        &format!(
                            "Error classification: category={error_category}, message={error_msg}"
                        ),
                    );

                    // Add wrapper-specific context for network errors to aid troubleshooting.
                    // Surface the wrapper URL in the Activity Log (not just the debug log)
                    // so users can see which endpoint failed.
                    if error_category == "network" {
                        if let Some(ref url) = wrapper_url_for_logging {
                            let safe_url = redact_url_query(url);
                            log::error!(
                                "Wrapper URL was: {safe_url} -- check that the wrapper \
                             service is running and reachable"
                            );
                            emit_download_log(
                                &app_clone,
                                &dl_id,
                                &format!(
                                    "Network error occurred while using wrapper at {safe_url}"
                                ),
                            );
                        }
                    }

                    // Determine if we should retry or fallback based on error category
                    // #1431: whether an arm below really failed the item
                    // just now (not one the watchdog had already failed), so
                    // the failure is announced and counted once.
                    let mut newly_failed = false;
                    let should_retry = match error_category {
                        "codec" => {
                            // Codec/format error: the requested audio codec isn't
                            // available for this track. Try the next codec in the
                            // fallback chain (e.g., atmos -> alac -> aac).
                            //
                            // Even when GAMDL >= 2.9.1 native priority was used
                            // (--song-codec-priority), we still run MeedyaDL's own
                            // fallback as a safety net. GAMDL's native priority
                            // loop may fail without exhausting all codecs (e.g.,
                            // AttributeError on None stream_info, DRM issues, or
                            // partial chain traversal). Per-codec retries via
                            // --song-codec are more reliable as a fallback path.
                            //
                            // Loaded here (rather than just below, where it used
                            // to be) so the log line right after can name the
                            // actual video codec chain when this is a music
                            // video -- reading settings doesn't touch the queue
                            // lock, so moving it earlier changes nothing else.
                            let settings = load_settings_for_queue(&app_clone);

                            if uses_native_priority {
                                // Same reasoning as the "Using GAMDL native
                                // format priority" log at the start of the
                                // download (see the big comment there): what
                                // GAMDL was actually SENT doesn't depend on
                                // whether this is a song or a music video --
                                // it always gets the audio codec priority
                                // flag. But `try_fallback()` right below this
                                // block ONLY ever retries the AUDIO chain, and
                                // now explicitly refuses to run at all for a
                                // music video (see its own comment) -- so for
                                // a video there is no "trying each format
                                // individually" about to happen, and the
                                // warning line right below has to say that
                                // too, not just the activity-log line.
                                //
                                // The chain named here is read from the
                                // QUEUED ITEM's own `merged_options` -- what
                                // was actually handed to GAMDL when this
                                // attempt started -- rather than from current
                                // settings. Settings can be edited by the user
                                // at any time, including while this item sat
                                // waiting in the queue; reading them here
                                // would risk naming a chain that was never
                                // what GAMDL was actually given.
                                let (is_music_video, video_codec_priority_sent) = {
                                    let q = queue_clone.lock().await;
                                    q.items
                                        .iter()
                                        .find(|i| i.status.id == dl_id)
                                        .map(|i| {
                                            (
                                                super::helpers::urls_are_all_music_videos(
                                                    &i.status.urls,
                                                ),
                                                i.merged_options.music_video_codec_priority.clone(),
                                            )
                                        })
                                        .unwrap_or((false, None))
                                };
                                if is_music_video {
                                    log::warn!(
                                        "Download {dl_id} codec error despite native \
                                     priority — no per-codec retry for a music video"
                                    );
                                } else {
                                    log::warn!(
                                        "Download {dl_id} codec error despite native \
                                     priority — trying per-codec fallback as \
                                     safety net"
                                    );
                                }
                                let failure_log_line = if is_music_video {
                                    // Say only what is known. We do NOT know
                                    // GAMDL "exhausted" every codec in the
                                    // sense of trying each one and having it
                                    // refused -- the comment a few lines above
                                    // this whole match arm already says a
                                    // codec-shaped error can come from other
                                    // causes (a broken stream, DRM trouble)
                                    // without the codec order having anything
                                    // to do with it. All that's actually known
                                    // is that the download failed, and that
                                    // MeedyaDL doesn't have a per-codec video
                                    // retry to fall back on.
                                    let chain_desc = video_codec_priority_sent
                                        .as_deref()
                                        .map(|s| s.replace(',', " → "))
                                        .unwrap_or_else(|| "unknown".to_string());
                                    format!(
                                        "GAMDL could not download this music video with \
                                         any codec in the order that was sent ({chain_desc}). \
                                         MeedyaDL does not retry a music video one codec \
                                         at a time."
                                    )
                                } else {
                                    "GAMDL native priority failed — trying each \
                                     format individually"
                                        .to_string()
                                };
                                emit_download_log(&app_clone, &dl_id, &failure_log_line);
                            }
                            // The slot is given back only if the item is
                            // re-queued in the next format (#1432); otherwise
                            // it is kept until this attempt has finished with
                            // the item (see `finish_failed_attempt`).
                            let mut q = queue_clone.lock().await;
                            newly_failed |= q.set_error(&attempt, &error_msg);

                            if let Some((new_options, fb_idx, chain_len)) =
                                q.per_format_retry(&attempt, &settings)
                            {
                                // Same as the other site above: the chosen
                                // format lives in `song_codec_priority`, not
                                // `song_codec`, which the fallback clears.
                                let fallback_codec = new_options
                                    .song_codec_priority
                                    .clone()
                                    .unwrap_or_else(|| "unknown".to_string());
                                let total_fallbacks = chain_len.saturating_sub(1);
                                log::info!(
                                    "Download {dl_id} will retry with \
                                 fallback codec: {fallback_codec} ({fb_idx} of {total_fallbacks})"
                                );
                                drop(q);
                                emit_download_log(
                                &app_clone,
                                &dl_id,
                                &format!("Format not available — trying {fallback_codec} (fallback {fb_idx} of {total_fallbacks})"),
                            );
                                true
                            } else {
                                // Same reasoning as the other "chain exhausted" site
                                // above: a music video never gets a real fallback out
                                // of `try_fallback()` — that chain is the AUDIO codec
                                // chain — so a music video landing here always hit
                                // SOME codec-shaped problem. That does NOT mean GAMDL
                                // tried every codec on the user's list and struck out
                                // on all of them: `process::is_codec_error()` (which
                                // decided `error_category == "codec"` for this whole
                                // match arm) also matches the word "drm", so a
                                // decryption failure on a video that WAS available in
                                // the first codec the user allows reads as a "codec"
                                // problem too, and the two cannot be told apart from
                                // the error text alone. Name the actual setting
                                // (#1155's lesson): "audio formats" points nowhere
                                // useful for a video.
                                //
                                // When `uses_native_priority` is true, the hedged
                                // `failure_log_line` above has already told the user
                                // about this exact failure, in these exact same words
                                // of doubt. Printing a second, more confident-sounding
                                // line here for the same event would contradict the
                                // first one instead of adding anything — so skip it.
                                let content_label = q
                                    .items
                                    .iter()
                                    .find(|i| i.status.id == dl_id)
                                    .map(|i| format_content_label(&i.status))
                                    .unwrap_or_else(|| "unknown content".to_string());
                                let is_music_video = q
                                    .items
                                    .iter()
                                    .find(|i| i.status.id == dl_id)
                                    .is_some_and(|i| {
                                        super::helpers::urls_are_all_music_videos(&i.status.urls)
                                    });
                                drop(q);
                                if !(is_music_video && uses_native_priority) {
                                    let exhausted_msg = if is_music_video {
                                        format!(
                                            "This music video could not be downloaded — \
                                             GAMDL may not have found it in a codec you \
                                             allow, or run into a different problem (such \
                                             as a DRM or decryption failure) that reads \
                                             the same as a missing codec from here — \
                                             {content_label}"
                                        )
                                    } else {
                                        format!(
                                            "All audio formats exhausted for {content_label} \
                                             — download failed"
                                        )
                                    };
                                    emit_download_log(&app_clone, &dl_id, &exhausted_msg);
                                }
                                false
                            }
                        }
                        "network" => {
                            // Network error: transient connection issue.
                            // Retry with the same options (up to max_network_retries times).
                            let mut q = queue_clone.lock().await;
                            newly_failed |= q.set_error(&attempt, &error_msg);

                            // Differentiate wrapper vs direct in activity log messages
                            let mode_context = if wrapper_url_for_logging.is_some() {
                                " (via wrapper)"
                            } else {
                                " (direct to Apple Music)"
                            };

                            if let Some((try_no, total)) = q.try_network_retry(&attempt) {
                                // try_network_retry resets the item to Queued with
                                // same options; this attempt leaves, so its slot
                                // goes back now (#1432).
                                q.release_slot(&attempt);
                                log::info!("Download {dl_id} will retry (network error, attempt {try_no} of {total})");
                                drop(q);
                                emit_download_log(
                                        &app_clone,
                                        &dl_id,
                                        &format!("Network error{mode_context} — retrying (attempt {try_no} of {total})"),
                                    );
                                true
                            } else {
                                drop(q);
                                emit_download_log(
                                    &app_clone,
                                    &dl_id,
                                    &format!("Network error{mode_context} — all retries exhausted"),
                                );
                                false
                            }
                        }
                        "io" => {
                            // I/O error: filesystem issue (disconnected cloud mount,
                            // full disk, stale NFS handle, read-only filesystem).
                            // Not retriable — user needs to fix the underlying issue.
                            let mut q = queue_clone.lock().await;
                            newly_failed |= q.set_error(&attempt, &error_msg);
                            drop(q);
                            // MeedyaDL's own refusal of the download folder
                            // (#1419) is a settings choice, not a disk fault, and
                            // already says what to do, so it is shown as it is.
                            let shown = if error_msg.contains(process::DOWNLOAD_FOLDER_REFUSAL_MARK)
                            {
                                error_msg.clone()
                            } else {
                                format!(
                                    "Filesystem error — check that the output directory \
                                         is accessible and writable: {error_msg}"
                                )
                            };
                            emit_download_error(&app_clone, &dl_id, &shown);
                            false
                        }
                        "io_transient" => {
                            // Transient permission-denied on GAMDL's own temp
                            // staging file (#323) — almost always an antivirus /
                            // file-indexer lock on Windows that clears on a retry.
                            // Reuse the bounded network-retry counter so we retry a
                            // couple of times but never loop forever.
                            let mut q = queue_clone.lock().await;
                            newly_failed |= q.set_error(&attempt, &error_msg);
                            if let Some((try_no, total)) = q.try_network_retry(&attempt) {
                                // Re-queued: this attempt's slot goes back (#1432).
                                q.release_slot(&attempt);
                                drop(q);
                                emit_download_log(
                                    &app_clone,
                                    &dl_id,
                                    &format!(
                                        "Temp file was briefly locked (antivirus/indexer) — \
                                         retrying (attempt {try_no} of {total})"
                                    ),
                                );
                                true
                            } else {
                                drop(q);
                                emit_download_log(
                                    &app_clone,
                                    &dl_id,
                                    "Temp file stayed locked after retries — add MeedyaDL's Temp \
                                     folder (Settings > Tools) to your antivirus exclusions.",
                                );
                                false
                            }
                        }
                        "rate_limit" => {
                            // Apple is throttling license-exchange requests (HTTP
                            // 429) — a server-side, per-account cooldown that
                            // clears in HOURS, not minutes (upstream gamdl#306).
                            // Retrying immediately, or letting the serial queue
                            // march on to the next item, just extends the ban. So
                            // mark this item failed AND pause the queue so the
                            // cascade stops feeding new items into an active 429.
                            // Already-downloaded files are preserved (GAMDL
                            // overwrite=false), so resuming later only fetches the
                            // gap. The `!should_retry` path below additionally
                            // skips the error report, companion spawn, and
                            // auto-retry-without-wrapper for this category.
                            let mut q = queue_clone.lock().await;
                            newly_failed |= q.set_error(&attempt, &error_msg);
                            q.pause();
                            drop(q);
                            emit_app_log(
                                &app_clone,
                                "Apple Music is rate-limiting license requests (HTTP 429). \
                                 Queue paused — this cooldown usually lasts 1–2+ hours. Resume \
                                 from the Queue page once it lifts; already-downloaded files are \
                                 kept, so you'll only re-fetch what's missing.",
                            );
                            let _ = app_clone.emit(
                                "queue-rate-limited",
                                serde_json::json!({ "download_id": dl_id }),
                            );
                            emit_download_error(
                                &app_clone,
                                &dl_id,
                                &format!(
                                    "Rate limited by Apple Music (HTTP 429) — queue paused: \
                                     {error_msg}"
                                ),
                            );
                            false
                        }
                        _ => {
                            // Non-retriable error (e.g., authentication, invalid URL).
                            // Mark as failed and don't retry.
                            let mut q = queue_clone.lock().await;
                            newly_failed |= q.set_error(&attempt, &error_msg);
                            drop(q);
                            emit_download_error(
                                &app_clone,
                                &dl_id,
                                &format!("Download failed ({error_category}): {error_msg}"),
                            );
                            false
                        }
                    };

                    // Persist queue state after error handling (whether retrying or terminal)
                    save_queue_to_disk(&app_clone, &queue_clone).await;

                    // Start the queue again when a retry has been arranged.
                    //
                    // Without this, arranging a retry did nothing (#1155
                    // investigation). The item is put back to Queued and its
                    // slot is released — but the queue is not a loop, it is
                    // started once per item, so something has to ask it to
                    // pick the item up again. Every such request below sits
                    // inside `if !should_retry`, so the one case that needed
                    // it never got it.
                    //
                    // The effect: a download that hit a network problem, or
                    // fell back to another format, sat in "Queued" doing
                    // nothing. On a busy queue it was hidden, because
                    // finishing another item starts the queue anyway, and the
                    // connection watcher does too. On a one-item queue it
                    // simply stopped, which makes the documented "retries four
                    // times" quietly untrue.
                    //
                    // The rule from here on: the slot was released above, so
                    // nothing may return without either starting the queue or
                    // leaving the item in a terminal state and starting the
                    // queue.
                    if should_retry {
                        process_queue(app_clone, queue_clone).await;
                        return;
                    }

                    // #1432: the lock was let go between the first check
                    // and the arm above, so the item may have been cancelled,
                    // retried or removed meanwhile -- the arm then changed
                    // nothing. Leave it as it is: no history entry, no report,
                    // no extra-format copies for an item that is not ours.
                    {
                        let mut q = queue_clone.lock().await;
                        if let Some(ended) = stop_if_ended_outside(&mut q, &attempt) {
                            drop(q);
                            finish_ended_outside(
                                &app_clone,
                                &queue_clone,
                                &attempt,
                                ended,
                                RunEnd::not_finished(),
                                || {},
                            )
                            .await;
                            return;
                        }
                    }

                    // No retry will occur — check auto-retry-without-wrapper
                    // before falling through to the terminal error path.
                    {
                        // Storefront fallback (#666). Try BEFORE wrapper auto-
                        // retry because (a) wrong-storefront and wrapper
                        // failure are different root causes, (b) if the album
                        // simply isn't in the URL's catalog, swapping wrappers
                        // won't help, and (c) we want one user-visible
                        // recovery action per failed item — not two
                        // overlapping retry chains. The detector
                        // `is_storefront_mismatch_error` is narrow (requires
                        // both `404` AND `Resource Not Found`) so we never
                        // burn the budget on a generic 404 from elsewhere.
                        if process::is_storefront_mismatch_error(&error_msg) {
                            let sf_settings = load_settings_for_queue(&app_clone);
                            let swap = {
                                let mut q = queue_clone.lock().await;
                                let swap = q.try_storefront_fallback(&attempt, &sf_settings);
                                // Re-queued: this attempt leaves the item, so
                                // its slot goes back now (#1432).
                                if swap.is_some() {
                                    q.release_slot(&attempt);
                                }
                                swap
                            };
                            if let Some((from, to)) = swap {
                                log::info!(
                                    "Auto-retrying download {dl_id} via storefront \
                                     fallback ({from} -> {to})"
                                );
                                emit_download_log(
                                    &app_clone,
                                    &dl_id,
                                    &format!(
                                        "Storefront '{from}' returned no catalog entry — \
                                         retrying with your account region '{to}'…"
                                    ),
                                );
                                save_queue_to_disk(&app_clone, &queue_clone).await;
                                let _ = app_clone.emit("download-queued", &dl_id);
                                // Skip the terminal error path — the rewritten
                                // URL gets a fresh shot via process_queue.
                                process_queue(app_clone, queue_clone).await;
                                return;
                            }
                        }

                        // Auto-retry without wrapper: if the download used wrapper
                        // auth and the user has opted in, automatically re-queue
                        // with wrapper disabled (cookie-based auth) instead of
                        // treating this as a terminal failure.
                        // The address with its query string removed, like
                        // everywhere else it is written down. This line
                        // printed it whole — and a reviewer pointed out
                        // that this is the failure path, which is exactly
                        // the moment somebody exports the log and sends
                        // it to whoever might help.
                        log::debug!(
                            "Download {dl_id} terminal error path: \
                         wrapper_url={}, error_category={error_category}",
                            wrapper_url_for_logging
                                .as_deref()
                                .map_or_else(|| "none".to_string(), redact_url_query),
                        );
                        // Skip the cookie auto-retry for rate limits — a 429 is a
                        // per-account server-side cooldown, so re-running via
                        // cookies just fires MORE license requests into the ban.
                        if wrapper_url_for_logging.is_some() && error_category != "rate_limit" {
                            let ar_settings = load_settings_for_queue(&app_clone);
                            log::debug!(
                                "Download {dl_id} auto_retry_without_wrapper={}",
                                ar_settings.auto_retry_without_wrapper,
                            );
                            if ar_settings.auto_retry_without_wrapper {
                                log::info!(
                                    "Auto-retrying download {dl_id} without wrapper \
                                 (auto_retry_without_wrapper enabled)"
                                );
                                emit_download_log(
                                    &app_clone,
                                    &dl_id,
                                    "Wrapper failed — auto-retrying without wrapper",
                                );
                                let retried = {
                                    let mut q = queue_clone.lock().await;
                                    let item_state =
                                        q.items.iter().find(|i| i.status.id == dl_id).map(|i| {
                                            (i.status.state.clone(), i.status.used_wrapper)
                                        });
                                    log::debug!(
                                        "Download {dl_id} before retry_without_wrapper: \
                                     state={:?}",
                                        item_state,
                                    );
                                    let retried =
                                        q.retry_without_wrapper_auto(&attempt, &ar_settings);
                                    // Re-queued: this attempt's slot goes back
                                    // now (#1432).
                                    if retried {
                                        q.release_slot(&attempt);
                                    }
                                    retried
                                };
                                log::debug!(
                                    "Download {dl_id} retry_without_wrapper returned {retried}"
                                );
                                if retried {
                                    save_queue_to_disk(&app_clone, &queue_clone).await;
                                    let _ = app_clone.emit("download-queued", &dl_id);
                                    // Skip the terminal error path entirely.
                                    process_queue(app_clone, queue_clone).await;
                                    return;
                                }
                                // If retry_without_wrapper returned false (item not
                                // found or not eligible), fall through to normal
                                // terminal error handling below.
                            }
                        }

                        // Save a download error report so the user can optionally
                        // report it to GitHub Issues via Settings > Advanced.
                        // Skip for network errors — these are connectivity issues,
                        // not application bugs, and would just add noise. Also skip
                        // rate_limit — a 429 is a server-side Apple throttle, not a
                        // MeedyaDL bug, so a crash report is pure noise (gamdl#306).
                        if error_category != "network" && error_category != "rate_limit" {
                            // Start with a redacted settings snapshot, then add
                            // error-specific fields on top.
                            let mut context = settings_snapshot_for_context(&app_clone);
                            context
                                .insert("error_category".to_string(), error_category.to_string());
                            if let Some(ref url) = urls.first() {
                                context.insert("url".to_string(), url.to_string());
                            }
                            if let Some(ref ver) = gamdl_version {
                                context.insert("gamdl_version".to_string(), ver.to_string());
                            }
                            context.insert(
                                "native_priority".to_string(),
                                uses_native_priority.to_string(),
                            );
                            let report = CrashReport {
                                id: uuid::Uuid::new_v4().to_string(),
                                timestamp: crate::utils::time_compat::now_rfc3339(),
                                app_version: env!("CARGO_PKG_VERSION").to_string(),
                                os: std::env::consts::OS.to_string(),
                                arch: std::env::consts::ARCH.to_string(),
                                source: "download_error".to_string(),
                                panic_message: Some(error_msg.clone()),
                                location: None,
                                backtrace: None,
                                context,
                            };
                            if let Err(e) =
                                crash_report_service::save_error_report(&app_clone, report)
                            {
                                log::debug!("Failed to save download error report: {e}");
                            }
                        } // end: skip error reports for network errors

                        // Record failed download in history
                        {
                            let q = queue_clone.lock().await;
                            let created = q
                                .get_status()
                                .iter()
                                .find(|s| s.id == dl_id)
                                .map(|s| s.created_at.clone())
                                .unwrap_or_default();
                            drop(q);
                            history_service::save_history_entry(
                                &app_clone,
                                history_service::HistoryEntry {
                                    id: uuid::Uuid::new_v4().to_string(),
                                    url: urls.first().cloned().unwrap_or_default(),
                                    title: None,
                                    artist: None,
                                    album: None,
                                    codec: None,
                                    file_path: None,
                                    started_at: created,
                                    completed_at: crate::utils::time_compat::now_rfc3339(),
                                    status: "failed".to_string(),
                                    error_message: Some(error_msg.clone()),
                                },
                            );
                        }

                        // Emit error guidance to the activity log
                        let guidance = guidance_for_installed_gamdl(error_category);
                        emit_download_log(&app_clone, &dl_id, &format!("💡 {guidance}"));

                        let _ = app_clone.emit(
                            "download-error",
                            serde_json::json!({
                                "download_id": dl_id,
                                "error": error_msg,
                                "category": error_category,
                                "guidance": guidance,
                            }),
                        );

                        // Tell the person (system notification and/or in-app
                        // message, by the one rule, #1431). Only the category
                        // goes on, never the raw error. Counted here rather
                        // than in the lock above: until this point a format,
                        // storefront or wrapper retry could still have taken
                        // the item back into the queue.
                        if newly_failed {
                            count_attempt_result(
                                &mut *queue_clone.lock().await,
                                &attempt,
                                crate::services::notification_service::NotifyKind::DownloadFailed,
                            );
                            notify_item_failed(&app_clone, &queue_clone, &dl_id, error_category)
                                .await;
                        }

                        // Spawn companion downloads on failure, unless this
                        // kind of failure would stop them too (see
                        // `extra_copies_skip_line`).
                        let companions = if let Some(line) = extra_copies_skip_line(error_category)
                        {
                            emit_download_log(&app_clone, &dl_id, line);
                            None
                        } else {
                            let traits = read_audio_traits(&queue_clone, &dl_id).await;
                            spawn_companion_downloads(
                                &app_clone,
                                &queue_clone,
                                &attempt,
                                &urls,
                                &primary_codec_for_companions,
                                &companion_base_options,
                                &shutdown_clone,
                                uses_native_priority,
                                &traits,
                                None,
                                PrimaryNaming::of(&download_options, primary_appended_suffix),
                                narrowed.as_ref(),
                            )
                        };

                        // Cascade on error path (#455): the slot is held until
                        // the extra-format copies end (#1432), then given back
                        // and the next item started.
                        if let Some(run) = staged {
                            super::staging::live::finish_failed(
                                app_clone.clone(),
                                run,
                                slot_guard.take(),
                                companions,
                            );
                            return;
                        }
                        finish_failed_attempt(
                            app_clone.clone(),
                            queue_clone.clone(),
                            attempt.clone(),
                            slot_guard.take(),
                            companions,
                        )
                        .await;
                    }
                }
            }
        });
    }) // close Box::pin(async move {
}

/// For a clean GAMDL exit where this attempt reported no saved file: looks
/// on disk for the album folder and says whether this run really produced new
/// music files.
///
/// The folder search is used because GAMDL 2.9.1 and later does not report a
/// saved path for albums. It can find a folder from an earlier run, so the
/// result counts only if the number of music files under the download folder
/// went up from `pre_run_audio_count`, taken before GAMDL started (#831).
///
/// `status.output_path` is set to the folder found when the answer is yes.
/// Otherwise it is left as it was before the search, so "Open Folder" still
/// opens what an earlier attempt saved (#1452).
pub(super) fn recover_clean_exit_output(
    q: &mut DownloadQueue,
    dl_id: &str,
    has_codec_error: bool,
    has_io_error: bool,
    download_folder: Option<&str>,
    pre_run_audio_count: usize,
) -> bool {
    let Some(item) = q.items.iter_mut().find(|i| i.status.id == dl_id) else {
        return false;
    };
    let earlier = (
        item.status.output_path.clone(),
        item.status.output_is_directory,
    );
    let base_dir = item.merged_options.output_path.clone();
    // The album folder under the download folder, found by the artist and
    // album names when the item has them (#452).
    let album_dir = base_dir.as_deref().and_then(|base| {
        find_album_directory(
            std::path::Path::new(base),
            item.status.artist_name.as_deref(),
            item.status.album_name.as_deref(),
        )
    });
    let found = if let Some(album_dir) = album_dir {
        log::info!(
            "Download {dl_id}: found an album folder on disk although GAMDL \
             reported no saved file"
        );
        Some(album_dir)
    } else if has_io_error && !has_codec_error {
        // Filesystem errors (e.g., a cloud folder timing out while writing
        // Cover.jpg) with no format errors: the music was likely saved, so
        // fall back to the download folder itself.
        log::warn!(
            "Download {dl_id} completed with IO errors — recovering with configured output path"
        );
        base_dir
    } else {
        None
    };
    let Some(found) = found else {
        return false;
    };
    // Even with a folder found, check that this run actually produced NEW
    // music files (#831). Without this, retrying a failed item with the same
    // unavailable format would show "Complete" for an older album folder.
    let post_run_count = download_folder
        .map(std::path::Path::new)
        .map(count_audio_files_in_directory)
        .unwrap_or(0);
    if post_run_count <= pre_run_audio_count {
        log::info!(
            "Download {dl_id}: no new audio files landed (pre={pre_run_audio_count}, \
             post={post_run_count}) — treating as no-files-produced failure (#831)"
        );
        (item.status.output_path, item.status.output_is_directory) = earlier;
        return false;
    }
    let staged = item.staging_run.is_some();
    item.note_saved_at(found);
    if !staged {
        item.status.output_is_directory = true;
    }
    true
}

/// The activity-log line for extra-format copies that are skipped because
/// the main download hit a wrapper problem that would stop them too
/// (#1466), or `None` when the copies may still run.
///
/// The copies use the same wrapper, so a wrapper of the wrong version, one
/// that does not answer as expected, or one that is not signed in would
/// fail each of them the same way. `wrapper_decrypt_unavailable` is not in
/// the list: only some formats need the wrapper's decryptor (AAC
/// downloads without it), so a copy in another format may still succeed.
pub(super) fn wrapper_copies_skip_line(category: &str) -> Option<&'static str> {
    match category {
        "wrapper_version_mismatch"
        | "wrapper_session_failed"
        | "wrapper_unreachable"
        | "wrapper_sign_in_needed" => {
            Some("Companion downloads skipped — the same wrapper problem would stop them")
        }
        _ => None,
    }
}

/// The activity-log line for extra-format copies skipped after a failure
/// that reaches the error path, or `None` when they may run. A network
/// failure would stop the copies too, and after a rate limit they would
/// only send more requests into it (gamdl#306). The wrapper cases are
/// [`wrapper_copies_skip_line`].
pub(super) fn extra_copies_skip_line(category: &str) -> Option<&'static str> {
    match category {
        "network" => Some("Companion downloads skipped — network unavailable"),
        "rate_limit" => Some("Companion downloads skipped — Apple Music asked to slow down"),
        _ => wrapper_copies_skip_line(category),
    }
}

/// Extracts the actual Python exception message from raw stderr lines.
///
/// Python tracebacks have this structure:
/// ```text
/// Traceback (most recent call last):
///   File "foo.py", line 42, in bar
///     some_call()
/// TypeError: 'NoneType' object has no attribute 'x'
/// ```
///
/// The actual exception is the LAST non-empty, non-indented line after
/// the "Traceback" header. This function finds the last traceback block
/// in the stderr output and extracts that exception line.
///
/// ## GAMDL 3.1 format note (#607)
///
/// Upstream replaced `traceback.print_exc()` with structlog's
/// `ExceptionPrettyPrinter`, which prints the traceback **before** the
/// `[ERROR HH:MM:SS] …` log line (the processor runs earlier in
/// structlog's pipeline than the formatter). So the output order on
/// v3.1 is:
/// ```text
/// Traceback (most recent call last):
///   File "…/downloader.py", line 123, in download
/// KeyError: 'title'
/// [ERROR    17:09:23] [Track 1/14] Error downloading "Lavender Haze"
/// ```
///
/// Without the structlog-line detection below, the walker would pick up
/// the trailing `[ERROR …]` log line as the "last non-indented line"
/// and return it instead of the real exception. The stop rule treats
/// any line that looks like a fresh structlog entry
/// (`[LEVEL   HH:MM:SS]`) as the end of the traceback block.
///
/// Returns `None` if no traceback is found in the stderr lines.
pub(crate) fn extract_python_exception(stderr_lines: &[String]) -> Option<String> {
    // Find the last occurrence of "Traceback" in stderr
    let traceback_idx = stderr_lines
        .iter()
        .rposition(|line| line.trim().to_lowercase().contains("traceback"))?;

    // Walk forward from the traceback line to find the exception.
    // The exception is the last non-empty, non-indented line in the
    // traceback block — but we stop as soon as a line clearly belongs
    // to a new structlog log entry (see GAMDL 3.1 note above).
    let mut exception_line: Option<&str> = None;
    for line in &stderr_lines[traceback_idx + 1..] {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            // Empty line after we've found an exception means end of traceback
            if exception_line.is_some() {
                break;
            }
            continue;
        }
        // Structlog-formatted log line ends the traceback block (v3.1).
        // Match `[LEVEL...]` where LEVEL is one of the standard log levels
        // GAMDL emits. We don't match bare `[...]` since Python exception
        // messages can contain square brackets (`[Errno 60] Operation timed
        // out`).
        if is_structlog_line_start(trimmed) {
            break;
        }
        // Exception lines are NOT indented (don't start with space/tab).
        // Indented lines are stack frame details (File "...", code).
        if !line.starts_with(' ') && !line.starts_with('\t') {
            exception_line = Some(trimmed);
        }
    }

    exception_line.map(std::string::ToString::to_string)
}

/// Returns `true` when `trimmed` looks like the start of a GAMDL v3.x
/// structlog log entry, i.e. `[LEVEL    HH:MM:SS] …`. Used by
/// [`extract_python_exception`] to detect the end of an exception
/// block on v3.1 where the traceback appears **before** its
/// accompanying log line.
pub(crate) fn is_structlog_line_start(trimmed: &str) -> bool {
    // Fast path: must start with `[` and contain `]`.
    let Some(rest) = trimmed.strip_prefix('[') else {
        return false;
    };
    let Some(close_idx) = rest.find(']') else {
        return false;
    };
    let inside = &rest[..close_idx];
    // Recognised level tokens GAMDL emits via structlog.
    for level in ["DEBUG", "INFO", "WARNING", "ERROR", "CRITICAL"] {
        if let Some(after_level) = inside.strip_prefix(level) {
            // Ensure the next char is whitespace (structlog pads with
            // `{level:<8}`) — this guards against false positives like
            // `[ERROR] some bracketed exception text` that isn't actually
            // a log line.
            if after_level.starts_with(' ') || after_level.is_empty() {
                return true;
            }
        }
    }
    false
}

// ============================================================
// M9-7: Spotify (votify) dispatch arm
// ============================================================
//
// The Apple-Music-shaped surface of `run_download_with_events`
// (warnings vector return, idle-watchdog, GamdlOutputEvent parsing
// nuances, soft-error counting, gap-fill cascade) is a wrong fit
// for votify. M9-7 instead routes Spotify items through this
// short, focused arm — re-evaluate the dispatch gate, spawn votify
// via `engine_runner::run_engine_with_queue` (which owns the
// cancellation poll + per-event queue progress update), then on
// success do the post-run count check, increment the daily-cap
// counter, and best-effort write_manifest. Failure path is symmetric.
//
// `process_queue`'s top-of-loop fork (see line ~7180) invokes this
// arm and `continue`s; the arm itself is fire-and-forget — its
// spawned task drives the cascade back into `process_queue` so the
// next item dispatches.

/// Run the entire M9-7 Spotify dispatch lifecycle for one queue item.
///
/// Synchronous (non-spawning) work performed in the caller's task:
///
/// * Load settings.
/// * Re-evaluate the four-outcome dispatch gate. A non-`Allowed`
///   outcome marks the item Error with the gate's message (clearer
///   than a generic "votify failed" surfacing inside the spawned
///   task), releases the queue slot, and triggers the next-item
///   cascade. This closes the crash-restore loophole — restored
///   Spotify items go through the gate again, not just at IPC entry.
/// * Snapshot the pre-run audio-file count for partial-success
///   detection.
/// * Build VotifyOptions from settings.
/// * Build the votify command via `spotify_service::build_votify_command_public`.
///
/// Spawned to a tokio task (so `process_queue` can `continue`):
///
/// * `engine_runner::run_engine_with_queue` — owns the 250 ms
///   cancellation poll loop AND `update_item_progress` per parsed
///   event. The queue row caption ticks during the run.
/// * On `Ok(())`: re-snapshot the audio-file count; if zero new
///   files landed (or the post-run scan failed), mark Error;
///   otherwise mark Complete.
/// * Increment the daily-cap counter by the new-file count.
/// * Write a best-effort manifest (`album_metadata: None`).
/// * `release_slot()` gives back this attempt's slot; `ActiveSlotGuard` is
///   disarmed; `process_queue` cascade fires the next item.
pub(crate) async fn run_spotify_dispatch_arm(
    app: AppHandle,
    queue: QueueHandle,
    attempt: Attempt,
    guard: ActiveSlotGuard,
    urls: Vec<String>,
    download_started_at: String,
) {
    // The attempt and the guard of the slot it holds (#1432): every state
    // change below is checked against the attempt, and only its own slot is
    // given back.
    let download_id = attempt.id.clone();
    // At start-up votify's environment may still be being moved or rebuilt:
    // wait for that rather than start in an environment about to be replaced.
    crate::services::engine_env::migrate::wait_until_settled().await;
    // Emit the standard download separator (Spotify-flavoured — the
    // generic separator includes a GAMDL "Codec / Auth" line that
    // would be meaningless for a Spotify item).
    let first_url = urls.first().cloned().unwrap_or_default();
    emit_download_log(
        &app,
        &download_id,
        &format!(
            "[MeedyaDL] ════════════════════════════════════════\n\
             Starting Spotify download: {first_url}\n\
             Engine: votify"
        ),
    );
    emit_download_log(
        &app,
        &download_id,
        "Enrichment skipped — Spotify items use votify-native tagging \
         (Apple Music's metadata pipeline does not apply here)",
    );

    // Load settings for the gate re-validation + VotifyOptions build.
    let settings = match crate::services::config_service::load_settings(&app) {
        Ok(s) => s,
        Err(e) => {
            log::error!("Failed to load settings for Spotify dispatch: {e}");
            spotify_arm_terminate_error(
                &app,
                &queue,
                &attempt,
                guard,
                &format!("Failed to load settings: {e}"),
            )
            .await;
            return;
        }
    };

    // Re-evaluate the dispatch gate. Crash-restored Spotify items
    // bypass the IPC gate at start_download, so the only correct
    // mitigation is to evaluate the same four-outcome gate at the
    // dispatch site too.
    let counter = crate::services::spotify_anti_ban::load_counter(&app);
    let gate_result =
        crate::commands::spotify_anti_ban::evaluate_dispatch_gate(&settings, &counter);
    use crate::commands::spotify_anti_ban::DispatchGateOutcome;
    let gate_error: Option<String> = match gate_result {
        DispatchGateOutcome::Allowed => None,
        // A Spotify item restored from a previous run, after developer
        // access was switched off. Same words as everywhere else (see
        // SPOTIFY_NOT_AVAILABLE), plus what happened to this item.
        DispatchGateOutcome::DevAccessRequired => Some(format!(
            "{} This download was not started.",
            crate::services::spotify_anti_ban::SPOTIFY_NOT_AVAILABLE
        )),
        DispatchGateOutcome::ConsentRequired => {
            Some("Spotify dispatch blocked — first-run consent not acknowledged.".to_string())
        }
        DispatchGateOutcome::MissingSpotifyDll => Some(
            "Spotify dispatch blocked — `session_type=desktop` selected \
             but Spotify desktop DLL path is unset or missing on disk."
                .to_string(),
        ),
        DispatchGateOutcome::MissingWvd => Some(
            "Spotify dispatch blocked — `session_type=web` selected but \
             Widevine `.wvd` path is unset or missing on disk."
                .to_string(),
        ),
        DispatchGateOutcome::DailyCapReached { count, cap } => Some(format!(
            "Spotify dispatch blocked — daily cap reached ({count} / {cap}). \
             Counter resets at local midnight."
        )),
    };
    if let Some(msg) = gate_error {
        emit_download_log(&app, &download_id, &msg);
        spotify_arm_terminate_error(&app, &queue, &attempt, guard, &msg).await;
        return;
    }

    // Snapshot the audio-file count in the output base BEFORE
    // running votify. Mirrors the GAMDL primary-path snapshot
    // (#831) — used to detect partial / total failure via the
    // post-run count delta.
    // The destination comes from the same place as every other run
    // (#1512): the saved folder, else the usual Music folder. votify is told
    // it as well, so it never decides for itself.
    let spotify_folder = match super::run_folder::RunFolder::resolve(
        &app,
        &crate::models::gamdl_options::GamdlOptions::default(),
    ) {
        Ok(f) => f,
        Err(e) => {
            emit_download_log(&app, &download_id, &e);
            spotify_arm_terminate_error(&app, &queue, &attempt, guard, &e).await;
            return;
        }
    };
    let output_path = spotify_folder.dir_text().unwrap_or_default().to_string();
    let pre_run_audio_count = count_audio_files_in_directory(std::path::Path::new(&output_path));

    // Build VotifyOptions from settings (per-download overrides are
    // M9-9 work — today's queue items dispatch with global settings).
    let mut votify_options = crate::models::votify_options::VotifyOptions::from_settings(
        &settings.service_settings.spotify,
    );
    votify_options.output_path = spotify_folder.dir_text().map(str::to_string);

    // Build the actual command. Spawn failures (Python missing, etc.)
    // are surfaced inline rather than wrapped in the spawned task —
    // a "Python isn't installed" error shouldn't live inside an
    // async block the user can't see clearly.
    let cmd = match crate::services::spotify_service::build_votify_command_public(
        &app,
        &urls,
        &votify_options,
    ) {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("Failed to build votify command: {e}");
            emit_download_log(&app, &download_id, &msg);
            spotify_arm_terminate_error(&app, &queue, &attempt, guard, &msg).await;
            return;
        }
    };

    // Spawn the actual download + post-processing work. The arm
    // returns immediately so `process_queue` can `continue` and
    // pick up the next item.
    let app_clone = app;
    let queue_clone = queue;
    let dl_id = download_id;
    tokio::spawn(async move {
        // The guard moved in here gives this attempt's slot back even if
        // this task panics — preventing a permanent queue stall.
        let guard = guard;

        // Run votify via the queue-aware runner (cancellation poll +
        // per-event update_item_progress).
        let result = crate::services::engine_runner::run_engine_with_queue(
            &app_clone,
            &attempt,
            "votify",
            cmd,
            queue_clone.clone(),
        )
        .await;

        // How many new audio files landed (only meaningful on a clean exit).
        let new_files = if result.is_ok() {
            let post_run_audio_count =
                count_audio_files_in_directory(std::path::Path::new(&output_path));
            post_run_audio_count.saturating_sub(pre_run_audio_count)
        } else {
            0
        };

        // The item may have ended from outside this attempt while votify
        // ran (#1432 review): cancelled, retried, removed, or marked failed
        // as stuck. The one rule in `stuck_runs.rs` says what happens (the
        // same for every service). votify has no tidying-up, so nothing is
        // left to do: a run that really finished makes the item complete, and
        // it then gets what a normal Spotify completion gets (once).
        {
            let mut q = queue_clone.lock().await;
            if let Some(ended) = stop_if_ended_outside(&mut q, &attempt) {
                drop(q);
                guard.disarm();
                let run = RunEnd {
                    clean_exit: result.is_ok(),
                    saved_files: new_files > 0,
                    cut_short: false,
                    work_left: false,
                    warnings: Vec::new(),
                };
                let on_marked_complete = {
                    let app = app_clone.clone();
                    let dl_id = dl_id.clone();
                    move || {
                        emit_download_log(
                            &app,
                            &dl_id,
                            &crate::services::download_check::not_checked_service_line("Spotify"),
                        );
                        record_spotify_daily_cap(&app, &dl_id, &settings, new_files);
                        write_spotify_manifest_best_effort(
                            &app,
                            &dl_id,
                            &urls,
                            &output_path,
                            &settings,
                            &download_started_at,
                        );
                    }
                };
                // The closure took copies of what it needs; the rest of the
                // task is not reached.
                finish_ended_outside(
                    &app_clone,
                    &queue_clone,
                    &attempt,
                    ended,
                    run,
                    on_marked_complete,
                )
                .await;
                return;
            }
        }

        match result {
            Ok(cause) => {
                if new_files == 0 {
                    // Zero new files despite a clean exit — partial-
                    // success critique-amendment case. Mark Error so
                    // the user sees the failure rather than a "Complete"
                    // badge on an empty folder.
                    // votify's own error line is shown when it printed one
                    // (#1239).
                    let msg = spotify_no_files_message(cause.as_deref());
                    emit_download_log(&app_clone, &dl_id, &msg);
                    let mut q = queue_clone.lock().await;
                    // Announced and counted like any failed download, and
                    // only if it really failed just now (#1431). Counted in
                    // the lock, before the slot is released further down.
                    let newly_failed = q.set_error(&attempt, &msg);
                    if newly_failed {
                        count_attempt_result(
                            &mut q,
                            &attempt,
                            crate::services::notification_service::NotifyKind::DownloadFailed,
                        );
                    }
                    drop(q);
                    // The lock is dropped first: the label lookup takes it.
                    if newly_failed {
                        let category = cause
                            .as_deref()
                            .map_or("unknown", spotify_notification_category);
                        notify_item_failed(&app_clone, &queue_clone, &dl_id, category).await;
                    }
                } else {
                    emit_download_log(
                        &app_clone,
                        &dl_id,
                        &format!(
                            "Spotify download complete — {new_files} new audio file(s) landed"
                        ),
                    );

                    // Increment the daily-cap counter by the actual
                    // landed-file count.
                    record_spotify_daily_cap(&app_clone, &dl_id, &settings, new_files);
                    log_not_checked(&app_clone, &queue_clone, &attempt).await;

                    // Best-effort manifest write so Library Scan sees
                    // the album. We can only resolve the album_dir
                    // via deepest-audio-dir heuristics today (votify
                    // writes to its own template); when that fails,
                    // skip the manifest with a WARN — Library Scan
                    // misses the entry but the download is still
                    // complete.
                    write_spotify_manifest_best_effort(
                        &app_clone,
                        &dl_id,
                        &urls,
                        &output_path,
                        &settings,
                        &download_started_at,
                    );

                    let mut q = queue_clone.lock().await;
                    let newly_complete = q.set_complete(&attempt);
                    if newly_complete {
                        count_attempt_result(
                            &mut q,
                            &attempt,
                            crate::services::notification_service::NotifyKind::DownloadComplete,
                        );
                    }
                    drop(q);
                    if newly_complete {
                        notify_item_complete(&app_clone, &queue_clone, &dl_id).await;
                    }
                }
            }
            Err(msg) => {
                // The cancellation sentinel is short-circuited by the
                // existing set_error guard — Cancelled state is
                // preserved (#661). All other errors flip to Error.
                if msg != "Download cancelled by user" {
                    emit_download_log(
                        &app_clone,
                        &dl_id,
                        &format!("Spotify download failed: {msg}"),
                    );
                }
                let mut q = queue_clone.lock().await;
                // `false` for a cancellation (the item is already
                // Cancelled) or an item already failed (#1431).
                let newly_failed = q.set_error(&attempt, &msg);
                if newly_failed {
                    count_attempt_result(
                        &mut q,
                        &attempt,
                        crate::services::notification_service::NotifyKind::DownloadFailed,
                    );
                }
                drop(q);
                if newly_failed && msg != "Download cancelled by user" {
                    notify_item_failed(
                        &app_clone,
                        &queue_clone,
                        &dl_id,
                        spotify_notification_category(&msg),
                    )
                    .await;
                }
            }
        }

        // Give back this attempt's slot (and only that one, #1432), then
        // disarm the guard so its Drop has nothing left to do.
        {
            let mut q = queue_clone.lock().await;
            q.release_slot(&attempt);
        }
        guard.disarm();

        // Cascade — fire-and-forget process_queue so the next item
        // dispatches. Spawn (not await) to avoid stack-deepening
        // recursion through long Spotify queues.
        tokio::spawn(async move {
            process_queue(app_clone, queue_clone).await;
        });
    });
}

/// What a Spotify item shows when votify exited cleanly but no new music
/// appeared: votify's own error line when it printed one (#1239).
pub(crate) fn spotify_no_files_message(cause: Option<&str>) -> String {
    cause.map_or_else(
        || {
            "votify exited cleanly but produced no new audio files — every track failed \
             (likely auth, region lock, or premium-only content)"
                .to_string()
        },
        |cause| format!("votify produced no new audio files: {cause}"),
    )
}

/// The error category used for a failed Spotify download's notification.
/// Only categories whose notification line does not mention Apple Music are
/// passed on; any other gives the general line.
pub(crate) fn spotify_notification_category(message: &str) -> &'static str {
    match process::classify_error(message) {
        category @ ("network" | "io" | "tool") => category,
        _ => "unknown",
    }
}

/// Helper for `run_spotify_dispatch_arm`: handle the inline
/// terminate-error path (gate block, settings load failure, command
/// build failure). Sets Error state, releases the slot, cascades.
///
/// Only for the attempt's own item and slot (#1432).
pub(crate) async fn spotify_arm_terminate_error(
    app: &AppHandle,
    queue: &QueueHandle,
    attempt: &Attempt,
    guard: ActiveSlotGuard,
    msg: &str,
) {
    let download_id = attempt.id.as_str();
    let newly_failed = {
        let mut q = queue.lock().await;
        // This run ends here; if the stall check had marked it failed, it
        // no longer holds back the queue's "finished" (#1432 review).
        q.end_live_stalled_run(attempt.number);
        let newly_failed = q.set_error(attempt, msg);
        if newly_failed {
            // Counted before the slot is released (#1431).
            count_attempt_result(
                &mut q,
                attempt,
                crate::services::notification_service::NotifyKind::DownloadFailed,
            );
        }
        q.release_slot(attempt);
        newly_failed
    };
    guard.disarm();
    // Announced like any failed download, once (#1431).
    if newly_failed {
        notify_item_failed(app, queue, download_id, process::classify_error(msg)).await;
    }
    let app_clone = app.clone();
    let queue_clone = queue.clone();
    tokio::spawn(async move {
        process_queue(app_clone, queue_clone).await;
    });
}

/// Adds a Spotify download's new files to the daily-cap count, warning in
/// the activity log when the cap is now exceeded. The cap-check at the IPC
/// gate ran ONCE per batch and can be overshot by hundreds of tracks on a
/// near-cap dispatch (critique amendment 3 — known limitation; rich
/// per-track instrumentation lands in M9-8).
fn record_spotify_daily_cap(
    app: &AppHandle,
    dl_id: &str,
    settings: &crate::models::settings::AppSettings,
    new_files: usize,
) {
    let cap = settings
        .service_settings
        .spotify
        .anti_ban
        .daily_download_cap;
    let new_files_u32 = u32::try_from(new_files).unwrap_or(u32::MAX);
    match crate::services::spotify_anti_ban::increment_counter(app, new_files_u32) {
        Ok(counter) => {
            if cap != 0 && counter.count > cap {
                log::warn!(
                    "Spotify daily-cap overshoot: counter={} cap={cap} (M9-8 will add per-track cap enforcement)",
                    counter.count
                );
                emit_download_log(
                    app,
                    dl_id,
                    &format!(
                        "⚠ Daily cap exceeded ({}/{cap}) — \
                         next Spotify download will be blocked until midnight",
                        counter.count
                    ),
                );
            }
        }
        Err(e) => {
            log::warn!("Failed to persist daily-cap counter: {e}");
        }
    }
}

/// Best-effort manifest write for a Spotify item.
///
/// Tries to resolve the album_dir via `find_deepest_audio_dir`
/// rooted at the output path. If resolution fails, logs at WARN and
/// returns — the download is still complete; Library Scan just
/// won't index this album.
///
/// `album_metadata: None` means the manifest carries no per-track
/// ISRC / song_id / Apple-Music-specific fields. Full Spotify
/// metadata-aware manifests land in M9-9 alongside the queue-row
/// artist/album pre-fetch.
pub(crate) fn write_spotify_manifest_best_effort(
    _app: &AppHandle,
    _download_id: &str,
    urls: &[String],
    output_path: &str,
    settings: &crate::models::settings::AppSettings,
    download_started_at: &str,
) {
    let base = std::path::Path::new(output_path);
    // find_deepest_audio_dir uses in-out style: caller declares the
    // `best` accumulator, the function recurses and mutates it.
    // Mirrors the GAMDL recovery-path locator pattern.
    let mut best: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
    find_deepest_audio_dir(base, &mut best, 0);
    let Some((_, album_dir)) = best else {
        log::warn!(
            "Spotify manifest write skipped: could not resolve album_dir under {}",
            base.display()
        );
        return;
    };

    let Some(album_dir_str) = album_dir.to_str() else {
        log::warn!(
            "Spotify manifest write skipped: album_dir path is not valid UTF-8: {}",
            album_dir.display()
        );
        return;
    };
    // write_manifest returns `()` and logs failures internally —
    // we don't need to handle a Result here.
    write_manifest(
        album_dir_str,
        urls,
        None, // album_metadata — Spotify items have none today
        settings,
        download_started_at,
        None, // cross_platform_urls — M9-3 best-cover-art only populates this for the album-art path
        // primary_codec_id — votify ships Ogg Vorbis by default. Must be the
        // canonical codec-registry ID ("ogg-vorbis", the `[audio.ogg-vorbis]`
        // section key in codecs.toml — see its `services.votify = "ogg-vorbis"`
        // mapping), not the bare format name ("vorbis"), so any future
        // codec-registry lookup against `ManifestSource.codec` (e.g. Library
        // Scan's codec badge, a future Spotify companion-tier diff) resolves
        // instead of silently missing (A2 fix).
        Some("ogg-vorbis"),
        None, // companion_tiers — votify has no codec companions
    );
}

/// The wrapper address to name in the activity log: on GAMDL 3.6 and newer
/// (`GamdlFeature::WrapperUrl`) the Wrapper URL actually in use (an empty
/// setting means the standard address), on older releases the account
/// address, as before. `None` when the wrapper is off.
pub(super) fn wrapper_url_for_log(
    options: &GamdlOptions,
    uses_wrapper_url: bool,
) -> Option<String> {
    if options.use_wrapper != Some(true) {
        return None;
    }
    if uses_wrapper_url {
        Some(crate::utils::wrapper_address::effective_wrapper_url_now(
            options.wrapper_url.as_deref().unwrap_or(""),
        ))
    } else {
        options.wrapper_account_url.clone()
    }
}

/// The advice for an error kind, naming the wrapper version or versions
/// the installed GAMDL needs when the kind is a wrapper problem and that
/// is known.
fn guidance_for_installed_gamdl(category: &str) -> String {
    let required =
        crate::services::gamdl_capabilities::detected_wrapper_requirement().map(|r| r.label());
    process::error_guidance_for_wrapper(category, required.as_deref())
}

/// Sorts a download error into a kind (see `process::classify_error`).
///
/// GAMDL 4.x puts the song title in front of its error (`Login: Network
/// request failed`), so for 4.x only the error's own words are read —
/// otherwise a title could decide which retry runs (review round 5).
/// 3.x messages are read exactly as before.
fn classify_error_for_installed_gamdl(error_msg: &str, use_wrapper: bool) -> &'static str {
    // GAMDL 5 is refused, so no download runs on it yet.
    if crate::services::gamdl_capabilities::detected_cli_generation()
        == crate::services::gamdl_capabilities::GamdlCliGeneration::V5
    {
        return classify_error_for_gamdl_5(error_msg);
    }
    classify_error_for_generation(
        error_msg,
        use_wrapper,
        // 5.x puts the title first in the same way.
        crate::services::gamdl_capabilities::uses_rip_command(
            crate::services::gamdl_capabilities::detected_cli_generation(),
        ),
    )
}

/// The sorting for GAMDL 5. It has no wrapper, so the wrapper setting plays
/// no part; the sign-in failures are looked for first.
pub(super) fn classify_error_for_gamdl_5(error_msg: &str) -> &'static str {
    if error_msg.contains(process::DOWNLOAD_FOLDER_REFUSAL_MARK) {
        return "io";
    }
    let core = process::gamdl_v5_error_core(error_msg);
    if process::is_gamdl_v4_drm_setup_error(core) {
        return "unknown";
    }
    process::classify_gamdl_v5_session_failure(error_msg, core)
        .unwrap_or_else(|| process::classify_error(core))
}

/// The sorting itself, with the facts passed in so it can be tested without
/// a GAMDL installed.
pub(super) fn classify_error_for_generation(
    error_msg: &str,
    use_wrapper: bool,
    is_gamdl_4: bool,
) -> &'static str {
    if is_gamdl_4 {
        // MeedyaDL's own folder refusal (#1419) is sorted on the whole
        // message: trimming it to a GAMDL 4 error "core" could cut away the
        // marker if the folder's name happened to contain GAMDL error text.
        if error_msg.contains(process::DOWNLOAD_FOLDER_REFUSAL_MARK) {
            return "io";
        }
        let core = process::gamdl_v4_error_core(error_msg);
        // A broken unlocking set-up fails every format the same way, so it
        // must not be read as a codec problem (which retries each format).
        if process::is_gamdl_v4_drm_setup_error(core) {
            return "unknown";
        }
        // A failure to start talking to Apple Music or the wrapper, with the
        // wrapper on: GAMDL 4 hides the real cause, so say "the wrapper did
        // not answer as expected" rather than "content removed".
        if let Some(category) =
            process::classify_gamdl_v4_session_failure(error_msg, core, use_wrapper)
        {
            return category;
        }
        process::classify_error(core)
    } else {
        process::classify_error(error_msg)
    }
}

/// The library check for one attempt (`library_check::look`), given up (and
/// its walk through the download folder stopped) as soon as the attempt is
/// cancelled, aborted or replaced, or MeedyaDL is quitting. Records it when
/// the folder was not read because an earlier walk had not finished.
async fn look_for_attempt(
    app: AppHandle,
    queue: QueueHandle,
    attempt: Attempt,
    root: PathBuf,
    links: Vec<String>,
    only: Option<Arc<std::collections::HashSet<PathBuf>>>,
    search: crate::services::library_check::AlbumSearch,
) -> crate::services::library_check::LibraryPicture {
    let shutdown = tauri::Manager::state::<ShutdownSignal>(&app)
        .inner()
        .clone();
    let stopped = async {
        while !shutdown.is_triggered() && queue.lock().await.should_keep_running(&attempt) {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
    };
    let picture = crate::services::library_check::look(root, &links, only, search, stopped).await;
    if picture.skipped_busy {
        emit_download_log(
            &app,
            &attempt.id,
            "Library check skipped: an earlier look through the download folder has not \
             finished yet",
        );
    }
    picture
}

/// The plan for one download from the library check (`library_check::plan`),
/// when the person chose to use it. When the plan is to write into an
/// existing album folder, `options` is pointed at it. When it is to download
/// nothing but something else the download makes may be missing, the whole
/// link is asked for instead.
async fn plan_library_request(
    app: &AppHandle,
    queue: &QueueHandle,
    attempt: &Attempt,
    picture: &crate::services::library_check::LibraryPicture,
    options: &mut GamdlOptions,
    folder: &RunFolder,
) -> crate::services::library_check::plan::RequestPlan {
    use crate::services::library_check::plan;
    let settings = load_settings_for_queue(app);
    // A lyrics-only run is for the lyrics of songs that are already there:
    // leaving songs out would leave their lyrics out.
    if options.synced_lyrics_only == Some(true) {
        return plan::RequestPlan::all("only lyrics are being downloaded");
    }
    let formats = formats_asked_for(options, &settings);
    let root = folder.folder_for_installed_gamdl().map(PathBuf::from);
    let templates_allow = super::lyrics_pass::file_templates_allow_fixed_folder(options);
    let request = plan::plan_request(picture, &formats, |dir| {
        templates_allow
            && root.as_deref().is_some_and(|root| {
                super::lyrics_pass::literal_folder_template(dir, root).is_some()
            })
    });
    if request.links == Links::Nothing {
        let mv_override = {
            let q = queue.lock().await;
            q.items
                .iter()
                .find(|i| i.status.id == attempt.id)
                .and_then(|i| i.request.mv_companion_override)
        };
        let extras = plan::Extras {
            music_videos: mv_override.unwrap_or(settings.music_video_companion),
            extra_lyrics_formats: !settings.companion_lyrics_formats.is_empty(),
            animated_artwork: settings.animated_artwork_enabled,
            artist_video: settings.artist_promo_video_enabled,
            cover_stem: settings
                .save_cover
                .then(|| settings.cover_art_name.to_filename_stem().to_string()),
        };
        let missing = plan::extras_that_could_be_missing(picture, &extras);
        if !missing.is_empty() {
            return plan::RequestPlan::all(format!(
                "every song is already there, but {}",
                missing.join(" and ")
            ));
        }
    }
    if let (Some(dir), Some(root)) = (request.existing_folder.as_deref(), root.as_deref()) {
        if let Some(template) = super::lyrics_pass::literal_folder_template(dir, root) {
            options.album_folder_template = Some(template.clone());
            options.compilation_folder_template = Some(template);
        }
    }
    request
}

/// The format the main download asks for first, then the first format of
/// each extra-copy download. Empty when the first cannot be told.
pub(super) fn formats_asked_for(
    options: &GamdlOptions,
    settings: &crate::models::settings::AppSettings,
) -> Vec<SongCodec> {
    let Some(primary) = requested_format_cli_values(options).first().cloned() else {
        return Vec::new();
    };
    let Some(codec) = SongCodec::from_cli_string(&primary) else {
        return Vec::new();
    };
    std::iter::once(codec)
        .chain(
            plan_companions(
                &settings.companion_mode,
                &primary,
                &settings.custom_companion_codecs,
            )
            .into_iter()
            .filter_map(|tier| tier.codecs_to_try.into_iter().next()),
        )
        .collect()
}

/// Finishes an item whose files are all in the library already: no GAMDL
/// run and no tidying-up. So nothing on disk is touched: no details (tags)
/// are updated, no lyrics are fetched, converted or added where one is
/// missing, no artwork, download record or file name is changed. Doing the
/// missing lyrics alone would mean running the tidying-up over files that
/// were not just downloaded, which is not done. It counts as downloaded, goes into History, and
/// gives its slot back so the queue moves on.
async fn finish_already_in_library(
    app: &AppHandle,
    queue: &QueueHandle,
    attempt: &Attempt,
    slot_guard: Option<ActiveSlotGuard>,
    folder: Option<String>,
) {
    let (newly_complete, history) = {
        let mut q = queue.lock().await;
        if let Some(folder) = folder {
            q.set_library_folder(attempt, &folder);
        }
        let newly_complete = q.set_complete(attempt);
        let history = newly_complete
            .then(|| finished_history_entry(&q, attempt))
            .flatten();
        if newly_complete {
            count_attempt_result(
                &mut q,
                attempt,
                crate::services::notification_service::NotifyKind::DownloadComplete,
            );
        }
        q.release_slot(attempt);
        (newly_complete, history)
    };
    if let Some(guard) = slot_guard {
        guard.disarm();
    }
    if let Some(entry) = history {
        history_service::save_history_entry(app, entry);
    }
    if newly_complete {
        let _ = app.emit("download-complete", &attempt.id);
        notify_item_complete(app, queue, &attempt.id).await;
    }
    save_queue_to_disk(app, queue).await;
    process_queue(app.clone(), queue.clone()).await;
}

/// Writes the activity-log line comparing the library check (taken before the
/// run) with the files GAMDL said it skipped as already there. Changes
/// nothing else.
async fn compare_library_check(
    app: &AppHandle,
    queue: &QueueHandle,
    attempt: &Attempt,
    picture: crate::services::library_check::LibraryPicture,
) {
    use crate::services::library_check;
    if !picture.certain {
        emit_verbose_download_log(
            app,
            &attempt.id,
            &format!(
                "Library check: not compared — {}",
                picture.reason.as_deref().unwrap_or("it could not be sure")
            ),
        );
        return;
    }
    let skipped = queue.lock().await.already_there_of(attempt);
    let comparison = tokio::task::spawn_blocking(move || {
        let skipped: Vec<_> = skipped
            .iter()
            .map(|p| library_check::read::read_found_file(p))
            .collect();
        library_check::judge::compare(&picture.songs, &skipped)
    })
    .await;
    if let Ok(comparison) = comparison {
        emit_download_log(
            app,
            &attempt.id,
            &library_check::comparison_line(&comparison),
        );
    }
}

/// Runs a GAMDL download while forwarding parsed events to both
/// the queue item (for status tracking) and the frontend (for UI updates).
///
/// This is the queue's version of `gamdl_service::run_gamdl()`, with two
/// key differences:
/// 1. It updates the queue item's progress (for status queries)
/// 2. It polls for cancellation every 250ms (for user cancel support)
///
/// The function builds the GAMDL command, spawns it with piped stdio,
/// starts two reader tasks (stdout + stderr), and enters a poll loop
/// that alternates between checking for process exit and cancellation.
///
/// Error messages from GAMDL's output are collected in a Vec<String>
/// (behind Arc<Mutex>) so the last error can be used as the failure
/// message if the process exits with a non-zero code. On success, returns
/// any non-fatal warning messages collected during the run (error-pattern
/// lines from GAMDL output that didn't cause a non-zero exit).
// Monolithic by necessity: manages subprocess lifecycle (spawn, stdout/stderr
// readers, cancellation polling loop, exit status handling) with shared
// Arc<Mutex> state that makes extraction impractical.
#[allow(clippy::too_many_lines)]
pub(crate) async fn run_download_with_events(
    app: &AppHandle,
    attempt: &Attempt,
    urls: &[String],
    options: &GamdlOptions,
    folder: &RunFolder,
    queue: &QueueHandle,
) -> Result<Vec<String>, String> {
    // The run belongs to one attempt of the item (#1432): its output only
    // updates the item while that attempt owns it, and the run is stopped
    // as soon as the item is cancelled, retried or removed.
    let download_id = attempt.id.as_str();
    log::info!(
        "Starting GAMDL download {} for {} URL(s)",
        download_id,
        urls.len()
    );

    // Build the command with all arguments
    let mut cmd = gamdl_service::build_gamdl_command_public(app, urls, options, folder)?;
    let requested_format_context = requested_format_cli_values(options);
    // Verbose: log CLI args for debugging
    emit_verbose_download_log(
        app,
        download_id,
        &format!(
            "GAMDL CLI args: {:?}",
            crate::utils::process::redact_cli_args(
                // Log only. (A 5.x never gets this far: building its
                // command is refused above.)
                &if crate::services::gamdl_capabilities::uses_rip_command(
                    crate::services::gamdl_capabilities::detected_cli_generation(),
                ) {
                    options.to_cli_args_v4()
                } else {
                    options.to_cli_args()
                }
            )
        ),
    );

    // Configure piped stdout/stderr for real-time parsing
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    // Reap the child automatically if the supervising task is aborted
    // (e.g., app shutdown, 10-min completion timeout in process_queue).
    // Prevents zombie GAMDL processes that would otherwise keep running
    // and writing log lines long after the queue item is "done" (#508).
    cmd.kill_on_drop(true);

    // Spawn the GAMDL subprocess
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start GAMDL process: {e}"))?;

    // Idle-watchdog + post-processing shared state (#508).
    //
    // - `last_activity_ms` is bumped on every stdout/stderr line so the
    //   cancellation poll loop can compute idle time against the
    //   configured `gamdl_idle_timeout_minutes` and kill the child when
    //   exceeded.
    // - `post_processing_flag` flips to true once the parser reports a
    //   `ProcessingStep` or we see a `100% of` progress line. While
    //   set, the idle watchdog stands down (remux / decrypt is silent
    //   by design). The queue UI also picks up the flag via a
    //   processing-label update so the caption flips from
    //   `DOWNLOADING…` to `Post-processing (remux / decrypt)`.
    // - `soft_error_count` tallies `Finished with N error(s)` from
    //   GAMDL's stdout so an exit-0 with N>0 is downgraded to an
    //   error at status-check time instead of being silently swallowed
    //   (the same symptom the companion supervisor guards against
    //   in #500).
    let last_activity_ms = Arc::new(std::sync::atomic::AtomicU64::new(now_epoch_ms_primary()));
    let post_processing_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let soft_error_count = Arc::new(std::sync::atomic::AtomicU32::new(0));

    // Take stdout/stderr handles
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed to capture GAMDL stdout".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Failed to capture GAMDL stderr".to_string())?;

    // Collect error messages from GAMDL's output for post-process error reporting.
    // These are shared between the stdout and stderr reader tasks via Arc<Mutex>.
    // After the process exits, the last collected error is used as the failure message,
    // which is more informative than just the exit code.
    //
    // **Bounded as of #893.** Pre-#893 this was an unbounded `Vec<String>`;
    // for verbose / multi-album downloads with thousands of codec-skip
    // warnings the Vec could grow into the MB range per download.
    // The bounded ring buffer retains the last
    // `DEFAULT_LINE_CAP_ERRORS` lines and truncates any individual
    // line past `DEFAULT_LINE_BYTE_CAP`.
    let collected_errors: Arc<Mutex<crate::utils::bounded_log::BoundedLineBuffer>> = Arc::new(
        Mutex::new(crate::utils::bounded_log::BoundedLineBuffer::for_errors()),
    );

    // Collect ALL output lines (raw) from BOTH stdout and stderr for
    // post-mortem analysis: Python traceback extraction, soft-error
    // friendly-message generation, and storefront-mismatch detection
    // for the #666 fallback path.
    //
    // Originally stderr-only; expanded to cover stdout in a fix to the
    // #666 blind spot exposed by GAMDL v3.4 (2026-04-27), which moved
    // its logging output stream from stderr → stdout via
    // `structlog.PrintLoggerFactory(file=CustomOutputWriter([sys.stdout]))`.
    // Tracebacks and the AMP `Resource Not Found` shape that
    // `is_storefront_mismatch_error` keys on now arrive on stdout, so a
    // stderr-only buffer leaves the detector seeing empty input and the
    // storefront fallback never fires.
    //
    // **Bounded as of #893.** Pre-#893 this was an unbounded
    // `Vec<String>` that the 2026-05-28 memory audit identified as
    // the largest single contributor to RSS growth (~50 MB per
    // verbose multi-album download). Retains the last
    // `DEFAULT_LINE_CAP_RAW` lines; all consumers
    // (`traceback_diagnostic::write_diagnostic_if_any`,
    // `is_storefront_mismatch_error`, soft-error classifier) scan the
    // newest lines so the eviction policy doesn't hide signal.
    let raw_output_lines: Arc<Mutex<crate::utils::bounded_log::BoundedLineBuffer>> = Arc::new(
        Mutex::new(crate::utils::bounded_log::BoundedLineBuffer::for_raw_output()),
    );

    // Deduplication set for Activity Log emissions.
    // GAMDL and its Python dependencies (yt-dlp, tqdm) may write the same
    // output to both stdout and stderr, causing each line to appear twice
    // in the Activity Log. This shared set tracks lines already emitted
    // so the second reader skips duplicates. The set is bounded by the
    // total GAMDL output size (typically a few hundred to a few thousand
    // lines per album) so memory usage is negligible.
    let seen_lines: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));

    // Spawn stdout reader
    let stdout_task = {
        let download_id = download_id.to_string();
        let reader_attempt = attempt.clone();
        let app = app.clone();
        let queue = queue.clone();
        let errors = collected_errors.clone();
        let seen = seen_lines.clone();
        let last_activity = last_activity_ms.clone();
        let post_proc = post_processing_flag.clone();
        let soft_errors = soft_error_count.clone();
        // GAMDL v3.4+ logs to stdout, so stdout must also feed the
        // raw output buffer used by the soft-error friendly-message
        // generator and the storefront-mismatch detector (#666).
        let raw_output = raw_output_lines.clone();
        let requested_formats = requested_format_context.clone();
        tokio::spawn(async move {
            let reader = tokio::io::BufReader::new(stdout);
            let mut lines = tokio::io::AsyncBufReadExt::lines(reader);
            while let Ok(Some(raw_line)) = lines.next_line().await {
                // #508: bump the idle watchdog on every line and scan
                // for GAMDL's end-of-run summary. Parsing is cheap
                // (byte search) and runs once per stdout line.
                last_activity.store(now_epoch_ms_primary(), std::sync::atomic::Ordering::Relaxed);
                if let Some(n) = process::parse_gamdl_error_count(&raw_line) {
                    if n > 0 {
                        soft_errors.store(n, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                // Split on \r to handle yt-dlp download progress updates.
                // yt-dlp uses \r (carriage return) for in-place terminal
                // updates, but AsyncBufReadExt::lines() only splits on \n.
                // Without this split, all \r-separated progress updates
                // concatenate into one massive line (~127KB for albums).
                let segments: Vec<&str> = raw_line.split('\r').collect();

                // For \r-separated progress lines (e.g., yt-dlp), only
                // emit the LAST non-empty segment to activity-log since
                // earlier segments are overwritten in a real terminal.
                // This reduces activity-log event volume by 5-10x during
                // downloads. All segments are still parsed for gamdl-output
                // progress tracking.
                //
                // When verbose logging is enabled, bypass coalescing and
                // emit ALL segments so users get complete progress detail
                // for debugging (speeds, ETAs, percentages at every step).
                let verbose = crate::utils::activity_log::is_verbose_logging();
                let last_segment_idx = segments.iter().rposition(|s| !s.trim().is_empty());

                for (idx, segment) in segments.iter().enumerate() {
                    let segment = segment.trim();
                    if segment.is_empty() {
                        continue;
                    }

                    // Strip ANSI escape codes (e.g., \x1b[32m) that GAMDL
                    // outputs for terminal colouring but render as garbage
                    // in the Activity Log's HTML view.
                    let clean_line = process::strip_ansi_codes(segment);
                    let display_line =
                        annotate_unavailable_format_line(&clean_line, &requested_formats);
                    log::debug!("[gamdl stdout] {clean_line}");

                    // Emit to activity-log: last \r segment only (normal),
                    // or ALL segments when verbose logging is enabled for
                    // full debugging detail.
                    if verbose || Some(idx) == last_segment_idx {
                        let should_emit = if verbose {
                            // Verbose: bypass dedup — emit every line for
                            // complete progress history
                            true
                        } else {
                            let mut set = seen.lock().await;
                            set.insert(clean_line.clone())
                        };
                        if should_emit {
                            // Suppress Python traceback noise from the user-
                            // facing activity-log feed when verbose is off
                            // (#660). Same gate for ffprobe demuxing noise
                            // (#847). The helper unconditionally writes to
                            // disk so support requests stay debuggable.
                            let is_known_noise = process::is_python_traceback_noise(&clean_line)
                                || process::is_ffprobe_demux_noise(&clean_line);
                            // Phase 3.5h: humanise GAMDL "codec skip" lines
                            // — strip "(media ID: NNN)" and the Python-repr
                            // codec list. Idempotent + safe on non-matching
                            // lines.
                            let humanised = process::humanise_codec_skip_line(&display_line);
                            crate::utils::activity_log::emit_subprocess_line(
                                &app,
                                &download_id,
                                "stdout",
                                humanised,
                                verbose || !is_known_noise,
                            );
                        }
                    }

                    // Mirror clean_line into the shared raw-output buffer so
                    // GAMDL v3.4+'s stdout-emitted tracebacks and AMP 404s
                    // are visible to `is_storefront_mismatch_error` (#666)
                    // and `classify_gamdl_traceback` (#660 friendly path).
                    {
                        let mut raw = raw_output.lock().await;
                        raw.push(clean_line.clone()); // #893: bounded ring buffer
                    }

                    let event = process::parse_gamdl_output(&clean_line);

                    // Emit a clear per-track separator when GAMDL starts
                    // downloading a new track. This makes it easy to identify
                    // which track's [download] progress lines belong to which
                    // song in the activity log. Includes artist and album context
                    // from the queue item metadata (populated by early API fetch).
                    if let process::GamdlOutputEvent::TrackInfo {
                        ref title,
                        track_number,
                        track_total,
                        ..
                    } = event
                    {
                        let track_label = match (track_number, track_total) {
                            (Some(n), Some(t)) => format!("[Track {n}/{t}]"),
                            (Some(n), None) => format!("[Track {n}]"),
                            _ => "[Track]".to_string(),
                        };
                        // Look up artist/album from the queue item for context
                        let (artist_ctx, album_ctx) = {
                            if let Ok(q) = queue.try_lock() {
                                let item = q.items.iter().find(|i| i.status.id == download_id);
                                (
                                    item.and_then(|i| i.status.artist_name.clone())
                                        .unwrap_or_default(),
                                    item.and_then(|i| i.status.album_name.clone())
                                        .unwrap_or_default(),
                                )
                            } else {
                                (String::new(), String::new())
                            }
                        };
                        // Build context: "Artist — Album — " prefix when available
                        let context = {
                            let mut parts = Vec::new();
                            if !artist_ctx.is_empty() {
                                parts.push(artist_ctx);
                            }
                            if !album_ctx.is_empty() {
                                parts.push(album_ctx);
                            }
                            if parts.is_empty() {
                                String::new()
                            } else {
                                format!("{} — ", parts.join(" — "))
                            }
                        };
                        // Phase 3.5e: track-separator banner now goes through
                        // `emit_subprocess_line` with `stream: "internal"` so
                        // it's consistent with every other internal event.
                        // Disk mirror happens unconditionally inside the
                        // helper.
                        crate::utils::activity_log::emit_subprocess_line(
                            &app,
                            &download_id,
                            "internal",
                            format!("──── {track_label} Downloading {context}\"{title}\" ────"),
                            true,
                        );
                    }

                    // Update the queue item's progress
                    {
                        let mut q = queue.lock().await;
                        q.update_item_progress(&reader_attempt, &event);
                        if let Some(path) = already_there_path(&clean_line) {
                            q.record_already_there(&reader_attempt, path);
                        }
                    }

                    // Collect errors for fallback decisions. CodecSkip events
                    // (#698) are also pushed so the existing `is_codec_error`
                    // / `count_codec_skip_warnings` checks in the terminal
                    // block keep working unchanged — the queue's classifier
                    // distinguishes "all errors are codec skips" via
                    // `is_codec_skip_message` at decision time.
                    match event {
                        process::GamdlOutputEvent::Error { ref message }
                        | process::GamdlOutputEvent::CodecSkip { ref message } => {
                            let mut errs = errors.lock().await;
                            errs.push(message.clone());
                        }
                        _ => {}
                    }

                    // #508: detect the transition into the silent
                    // post-processing phase. The parser returns
                    // `ProcessingStep` for remux/tag/decrypt steps, and
                    // yt-dlp's final `100% of` progress line signals the
                    // HLS download is complete. Either path flips the
                    // shared flag; first flip also updates the queue's
                    // processing_label so the UI caption flips to
                    // `Post-processing (remux / decrypt)`.
                    let is_processing_transition =
                        matches!(event, process::GamdlOutputEvent::ProcessingStep { .. })
                            || clean_line.contains("100% of");
                    if is_processing_transition
                        && !post_proc.swap(true, std::sync::atomic::Ordering::Relaxed)
                    {
                        let mut q = queue.lock().await;
                        // Only while this run still owns the item (#1432
                        // review).
                        q.set_processing_label_for(
                            &reader_attempt,
                            "Post-processing (remux / decrypt)",
                        );
                    }

                    // Emit parsed event to frontend
                    let progress = gamdl_service::GamdlProgress {
                        download_id: download_id.clone(),
                        event: super::staging::live::for_the_page(event),
                    };
                    let _ = app.emit("gamdl-output", &progress);
                }
            }
        })
    };

    // Spawn stderr reader
    let stderr_task = {
        let download_id = download_id.to_string();
        let reader_attempt = attempt.clone();
        let app = app.clone();
        let queue = queue.clone();
        let errors = collected_errors.clone();
        let raw_output = raw_output_lines.clone();
        let seen = seen_lines.clone();
        let last_activity = last_activity_ms.clone();
        let requested_formats = requested_format_context.clone();
        tokio::spawn(async move {
            let reader = tokio::io::BufReader::new(stderr);
            let mut lines = tokio::io::AsyncBufReadExt::lines(reader);
            while let Ok(Some(raw_line)) = lines.next_line().await {
                last_activity.store(now_epoch_ms_primary(), std::sync::atomic::Ordering::Relaxed);
                // Split on \r for yt-dlp progress updates (same as stdout)
                let segments: Vec<&str> = raw_line.split('\r').collect();

                // Same coalescing logic as stdout: emit only last \r segment
                // in normal mode, or ALL segments when verbose logging is on.
                let verbose = crate::utils::activity_log::is_verbose_logging();
                let last_segment_idx = segments.iter().rposition(|s| !s.trim().is_empty());

                for (idx, segment) in segments.iter().enumerate() {
                    let segment = segment.trim();
                    if segment.is_empty() {
                        continue;
                    }

                    // Strip ANSI escape codes before display and parsing
                    let clean_line = process::strip_ansi_codes(segment);
                    let display_line =
                        annotate_unavailable_format_line(&clean_line, &requested_formats);
                    log::debug!("[gamdl stderr] {clean_line}");

                    // Emit to activity-log: last \r segment only (normal),
                    // or ALL segments when verbose logging is enabled.
                    if verbose || Some(idx) == last_segment_idx {
                        let should_emit = if verbose {
                            true
                        } else {
                            let mut set = seen.lock().await;
                            set.insert(clean_line.clone())
                        };
                        if should_emit {
                            // Suppress Python traceback noise (#660) and
                            // recurring ffprobe demuxing-error lines (#847)
                            // from the user-facing activity-log feed in
                            // non-verbose mode. The helper unconditionally
                            // writes to disk so support requests stay
                            // debuggable.
                            let is_known_noise = process::is_python_traceback_noise(&clean_line)
                                || process::is_ffprobe_demux_noise(&clean_line);
                            // Phase 3.5h: humanise GAMDL "codec skip" lines
                            // (strips "(media ID: NNN)" + Python-repr codec
                            // list).
                            let humanised = process::humanise_codec_skip_line(&display_line);
                            crate::utils::activity_log::emit_subprocess_line(
                                &app,
                                &download_id,
                                "stderr",
                                humanised,
                                verbose || !is_known_noise,
                            );
                        }
                    }

                    let event = process::parse_gamdl_output(&clean_line);

                    // Mirror to the shared raw output buffer (#666 detector
                    // and #660 friendly-traceback path read this on the
                    // soft-error gate). The stdout reader writes to the
                    // same Arc<Mutex>, so the buffer ends up containing
                    // both streams, which is what the consumers need.
                    {
                        let mut raw = raw_output.lock().await;
                        raw.push(clean_line.clone());
                    }

                    {
                        let mut q = queue.lock().await;
                        q.update_item_progress(&reader_attempt, &event);
                        if let Some(path) = already_there_path(&clean_line) {
                            q.record_already_there(&reader_attempt, path);
                        }
                    }

                    // Collect errors + codec-skips for fallback decisions
                    // (#698 — same compatibility-shim rationale as the stdout
                    // reader above).
                    match event {
                        process::GamdlOutputEvent::Error { ref message }
                        | process::GamdlOutputEvent::CodecSkip { ref message } => {
                            let mut errs = errors.lock().await;
                            errs.push(message.clone());
                        }
                        _ => {}
                    }

                    let progress = gamdl_service::GamdlProgress {
                        download_id: download_id.clone(),
                        event: super::staging::live::for_the_page(event),
                    };
                    let _ = app.emit("gamdl-output", &progress);
                }
            }
        })
    };

    // Idle watchdog configuration (#508). Read once before the loop —
    // changing it mid-download has no effect until the next item.
    // `.max(1)` clamps a pathological 0 to one minute.
    // At least 30 minutes for GAMDL 4.x, which is silent while an item
    // downloads; unchanged for 3.x. See `idle_minutes_for`.
    let idle_minutes = crate::services::gamdl_capabilities::idle_minutes_for_installed(
        load_settings_for_queue(app).gamdl_idle_timeout_minutes,
    );
    let idle_limit_ms = u64::from(idle_minutes) * 60_000;

    // Cancellation polling loop: alternate between checking for user cancellation
    // and checking if the GAMDL process has exited naturally.
    // This loop runs every 250ms and provides responsive cancellation support
    // without consuming excessive CPU.
    let status = loop {
        // Step 1: Check if the user cancelled this download.
        // The cancel() method on the queue sets the item's state to Cancelled,
        // which we detect here.
        //
        // We read the flag inside its own tiny block so the queue lock is
        // dropped straight away, BEFORE we kill the process and wait for
        // the reader tasks below. Those reader tasks take this same lock
        // on every line they read from the process. If we still held the
        // lock while waiting for them, and a line arrived just before the
        // kill, the reader would be stuck waiting for the lock while we
        // were stuck waiting for the reader — neither side can move, the
        // queue slot never frees up, and the whole app's queue stops
        // responding to anything.
        //
        // "Cancelled" here covers every way the run stops being wanted
        // (#1432): the person cancelled, the item was retried (even inside
        // one quarter-second gap after a cancel, which the old state check
        // missed), or it was removed. The stall check is NOT one of them:
        // it leaves the run going (maintainer decision, 17 Nov 2026).
        let cancelled = { !queue.lock().await.should_keep_running(attempt) };
        if cancelled {
            log::info!("Download {download_id} cancelled, killing process");
            // Kill the GAMDL process and wait for cleanup
            let _ = child.kill().await;
            let _ = child.wait().await;
            // Wait for reader tasks to finish draining any buffered output.
            // The lock from above is already released, so these can
            // freely take it themselves without deadlocking against us.
            let _ = stdout_task.await;
            let _ = stderr_task.await;
            return Err("Download cancelled by user".to_string());
        }

        // Step 1b (#508): idle watchdog. When the post-processing flag
        // isn't set, kill the child if no stdout/stderr line has arrived
        // for `gamdl_idle_timeout_minutes`. The flag pause is important
        // — remux / decrypt can run silently for minutes on a network
        // volume without being stuck.
        if !post_processing_flag.load(std::sync::atomic::Ordering::Relaxed) {
            let elapsed = now_epoch_ms_primary()
                .saturating_sub(last_activity_ms.load(std::sync::atomic::Ordering::Relaxed));
            if elapsed >= idle_limit_ms {
                let mins = idle_limit_ms / 60_000;
                log::warn!("GAMDL idle for {mins} min on download {download_id} — terminating");
                emit_download_log(
                    app,
                    download_id,
                    &format!("⚠ GAMDL was idle for {mins} min — terminated by watchdog"),
                );
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = stdout_task.await;
                let _ = stderr_task.await;
                return Err(format!(
                    "GAMDL idle for {mins} min — terminated by watchdog"
                ));
            }
        }

        // Step 2: Check if the process has exited (non-blocking check).
        // try_wait() returns Ok(Some(status)) if the process has exited,
        // Ok(None) if it's still running, or Err on OS-level error.
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                // Process still running — sleep briefly before next poll iteration.
                // 250ms provides a good balance between responsiveness and CPU usage.
                tokio::time::sleep(tokio::time::Duration::from_millis(250)).await;
            }
            Err(e) => return Err(format!("Failed to wait for GAMDL process: {e}")),
        }
    };

    // Wait for output reader tasks to finish
    let _ = stdout_task.await;
    let _ = stderr_task.await;

    // Python traceback diagnostic capture (#758). Runs once per GAMDL
    // invocation regardless of exit status — some traceback patterns
    // (notably the cover-bytes fetch failure on `cover_format = raw`)
    // fire on successful downloads too. The helper is a no-op when no
    // tracebacks are present, so the healthy-download fast path is
    // a single buffer scan + an early return. The URL is redacted to
    // strip wrapper auth tokens before being stored in the report.
    {
        let raw_snapshot = raw_output_lines.lock().await.snapshot(); // #893: bounded
        let item_state = if status.success() {
            "complete"
        } else {
            "error"
        };
        let url_for_report = urls
            .first()
            .map(|u| redact_url_query(u))
            .unwrap_or_default();
        let gamdl_version = crate::services::gamdl_capabilities::detected_version();
        // `url_for_report` is an owned `String` (redact_url_query now
        // delegates to `crash_report_service::redact_single_url`, which
        // also strips `user:pass@` userinfo and therefore must return an
        // owned value). `write_diagnostic_if_any` takes `url: &str`, so
        // borrow here.
        let outcome = crate::services::traceback_diagnostic::write_diagnostic_if_any(
            app,
            download_id,
            &url_for_report,
            gamdl_version.as_deref(),
            item_state,
            &raw_snapshot,
        );
        match outcome {
            Ok(0) => {
                // Healthy path — no tracebacks observed.
            }
            Ok(n) => {
                emit_download_log(
                    app,
                    download_id,
                    &format!(
                        "Captured {n} distinct Python traceback(s) — see Settings → Advanced → Crash Reporting for the diagnostic report"
                    ),
                );
            }
            Err(e) => {
                log::warn!("Traceback diagnostic write failed for {download_id}: {e}");
            }
        }
    }

    // Check the exit status and construct an appropriate error message.
    //
    // #508 soft-error gate: GAMDL exits 0 even when a per-track download
    // crashed internally (e.g., `AttributeError: 'NoneType' object has
    // no attribute 'audio_track'` when a codec isn't offered for the
    // track). The `Finished with N error(s)` summary line is the
    // authoritative failure signal in that case. When soft errors
    // occurred, translate the tracebacks we can recognise and return
    // an error instead of swallowing them.
    let soft_errors = soft_error_count.load(std::sync::atomic::Ordering::Relaxed);
    if status.success() && soft_errors > 0 {
        // #893: snapshot the bounded ring buffer to a Vec we own,
        // then drop the lock before scanning. The traceback /
        // storefront detectors are CPU-bound on the joined string;
        // we don't need to hold the buffer lock while they run.
        let raw_lines = raw_output_lines.lock().await.snapshot();
        let combined = raw_lines.join("\n");

        // GAMDL music-video cover-template bug detection. Checked
        // BEFORE the storefront detector because the bug's symptom
        // (400 Bad Request on a literal `{w}x{h}` URL) is highly
        // specific and gives the user a clear, actionable message
        // instead of the generic per-track-error count. Storefront
        // fallback wouldn't help here — the URL works fine, GAMDL's
        // template engine is at fault.
        //
        // **v3.5.2 status (#774, 2026-05-15)**: still NOT fixed
        // upstream. The previous client-side retry that appended
        // `cover` to `--exclude-tags` (#715) was removed once we
        // verified against GAMDL 3.5.2 source that `--exclude-tags`
        // only filters which tag KEYS get embedded — it doesn't
        // skip the per-track cover URL FETCH that triggers the
        // bug (`gamdl/downloader/music_video.py:202-208` runs the
        // fetch unconditionally for non-RAW cover formats; the RAW
        // path also fetches via `_get_cover_file_extension`). No
        // GAMDL CLI flag combination can avoid the bad request, so
        // we now report the failure clearly and stop. MeedyaDL's
        // own `animated_artwork_service` still attaches the
        // album-level cover during enrichment, so the album cover
        // is preserved — only the per-track music-video frame
        // thumbnail is lost.
        if process::is_gamdl_mv_cover_template_bug(&combined) {
            // The message text lives in one place —
            // `process::gamdl_mv_cover_template_bug_message` — so a test
            // can pin the exact wording (including the `GAMDL_BUG_MARKER`
            // prefix that lets the History/Queue error display offer
            // "Report this bug to GAMDL" for it, #1231) without
            // duplicating the sentence here.
            return Err(process::gamdl_mv_cover_template_bug_message(soft_errors));
        }

        // Storefront-mismatch detection (#666). The friendly soft-error
        // message would otherwise hide the AMP "Resource Not Found" signal
        // that the storefront-fallback retry path keys on. When the raw
        // output looks like a wrong-storefront failure, prepend the
        // marker so `is_storefront_mismatch_error` matches downstream.
        // Reads from `raw_output_lines` (both stdout and stderr) since
        // GAMDL v3.4+ emits its log lines to stdout, not stderr.
        let storefront_signal = if process::is_storefront_mismatch_error(&combined) {
            " — AMP API returned 404 Resource Not Found (likely wrong storefront)"
        } else {
            ""
        };
        let friendly = process::classify_gamdl_traceback(&combined)
            .map(std::string::ToString::to_string)
            .unwrap_or_else(|| {
                format!(
                    "GAMDL reported {soft_errors} per-track error(s) even though the process exited 0{storefront_signal}"
                )
            });
        return Err(friendly);
    }

    // GAMDL 4.x exits with a failure code when any item is not offered in
    // the formats asked for; 3.x warned and exited 0. A 4.x run that saved
    // what was available and failed only on that is treated the way 3.x's
    // was: done, with the gaps as warnings — not a failed download that
    // the format fallback would then download again in full (review
    // round 5). Never consulted for 3.x.
    let v4_partial_success = !status.success()
        // 5.x has the same summary line, error list and exit code.
        && crate::services::gamdl_capabilities::uses_rip_command(
            crate::services::gamdl_capabilities::detected_cli_generation(),
        )
        && {
            let raw = raw_output_lines.lock().await.snapshot();
            process::gamdl_v4_run_was_partial_success(raw.iter().map(String::as_str))
        };
    if v4_partial_success {
        emit_download_log(
            app,
            download_id,
            "Some tracks were not available in the chosen formats — the rest were saved",
        );
    }

    if status.success() || v4_partial_success {
        // Return any error-pattern lines as non-fatal warnings.
        // These are issues GAMDL logged during the run but didn't consider
        // fatal enough to exit with a non-zero code.
        // #893: snapshot the bounded buffer so the return value owns
        // its strings — the buffer's lock guard can't escape this
        // function and we want the Vec<String> shape for callers.
        let warnings = collected_errors.lock().await.snapshot();
        Ok(warnings)
    } else {
        // Use the last collected error message from GAMDL's output for a meaningful
        // error message. This is more informative than just "exited with code N".
        // The error message is also used by classify_error() to determine the
        // retry/fallback strategy (codec error vs network error vs unknown).
        //
        // #893: lock both buffers in scope, then snapshot to Vec<String>
        // so we can `join` / pass slices to `extract_python_exception`
        // without retaining the locks across the analysis.
        let last_error_opt = collected_errors.lock().await.last().cloned();
        let raw_lines = raw_output_lines.lock().await.snapshot();

        last_error_opt.map_or_else(
            || {
                // Fallback to exit code if no error messages were collected
                // (e.g., GAMDL crashed without printing an error)
                let code = status.code().unwrap_or(-1);
                Err(format!("GAMDL process exited with code {code}"))
            },
            |last_error| {
                // Always try to extract the actual Python exception from raw
                // stderr. The output parser captures lines independently, so:
                //   - The "Traceback" header may be the last captured error
                //   - A traceback FRAME (e.g., `File "...map_httpcore_exceptions"`)
                //     may be the last error if the "exception" keyword matched
                //     a function name in the stack frame
                //   - The actual exception line may not have been captured at
                //     all (process killed mid-traceback, buffering issue)
                //
                // extract_python_exception scans raw stderr for the last
                // non-indented line after a "Traceback" header, which is the
                // actual exception (e.g., "httpx.ConnectError: Connection refused").
                // This gives classify_error() the real error text.
                //
                // #508: first try the friendly classifier on the combined
                // raw stderr so `NoneType.audio_track` and similar
                // "codec not available" patterns surface as a single
                // actionable line instead of a Python traceback.
                let combined = raw_lines.join("\n");
                if let Some(friendly) = process::classify_gamdl_traceback(&combined) {
                    Err(friendly.to_string())
                } else if let Some(extracted) = extract_python_exception(&raw_lines) {
                    Err(extracted)
                } else {
                    Err(last_error)
                }
            },
        )
    }
}
