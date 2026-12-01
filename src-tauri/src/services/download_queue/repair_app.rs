// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Repairing a damaged download in the running app (#1508): the real
// downloader, FFmpeg and safe swap behind `repair::RepairTools`, installing
// FFmpeg when it is missing, and the start-up run over what earlier runs
// left to do. The rules themselves are in `repair.rs`.

use super::*;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use meedya_core::metadata::PendingRetry;
use tauri::{AppHandle, Manager};

use super::repair::{self, FetchError, RepairEnv, RepairTarget, RepairTools, Signature, Wanted};
use crate::services::{download_check, gamdl_service};
use crate::utils::tag_save::{self, FileFacts, NotReplaced};

/// A repair download is stopped after this long without a line of output...
const SILENCE_LIMIT: Duration = Duration::from_secs(10 * 60);
/// ...or after this long altogether.
const TOTAL_LIMIT: Duration = Duration::from_secs(60 * 60);

/// The options a repair download runs with: the download's own, narrowed to
/// the one format of the damaged file. No other format is tried, no extra
/// copies or lyrics-only runs are asked for, and nothing is overwritten (the
/// private folder is empty).
pub(crate) fn repair_options(mut options: GamdlOptions, wanted: &Wanted) -> GamdlOptions {
    match wanted {
        Wanted::Song(codec) => {
            options.song_codec = Some(codec.clone());
            options.song_codec_priority = Some(codec.to_cli_string().to_string());
        }
        Wanted::Video(codec) => {
            options.music_video_codec_priority = Some(codec.to_cli_string().to_string());
        }
    }
    options.overwrite = Some(false);
    options.save_playlist = Some(false);
    options.synced_lyrics_only = None;
    options.artist_auto_select = None;
    options
}

/// The one media file of the wanted kind a repair download wrote under
/// `folder`.
pub(crate) fn downloaded_file(folder: &Path, wanted: &Wanted) -> Result<PathBuf, String> {
    let extensions: &[&str] = match wanted {
        Wanted::Song(_) => &["m4a"],
        Wanted::Video(_) => &["m4v", "mp4"],
    };
    let mut found = crate::utils::fs_walk::walk_dir_depth(folder, 8, |path| {
        let wanted = path.is_file()
            && !crate::utils::fs_safe::is_filesystem_sidecar(path)
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| extensions.iter().any(|x| e.eq_ignore_ascii_case(x)));
        wanted.then(|| path.to_path_buf())
    });
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err("the download wrote no file".to_string()),
        n => Err(format!("the download wrote {n} files, not one")),
    }
}

struct AppTools {
    app: AppHandle,
}

impl AppTools {
    /// Runs GAMDL for one link into `folder`.
    async fn run_gamdl(
        &self,
        target: &RepairTarget,
        folder: &Path,
        cancel: Arc<AtomicBool>,
    ) -> Result<(), FetchError> {
        let settings = load_settings_for_queue(&self.app);
        let service = crate::models::media_service::MediaServiceId::from_url(&target.link);
        let options = repair_options(
            merge_options(target.overrides.as_ref(), &settings, service),
            &target.identity.wanted,
        );
        let run = super::run_folder::RunFolder::private(folder, &target.id);
        let mut command = gamdl_service::build_gamdl_command_public(
            &self.app,
            std::slice::from_ref(&target.link),
            &options,
            &run,
        )
        .map_err(FetchError::Failed)?;
        command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // no console window
        let mut child = command
            .spawn()
            .map_err(|e| FetchError::Failed(format!("the download could not start: {e}")))?;
        let heard = Arc::new(std::sync::Mutex::new((
            tokio::time::Instant::now(),
            String::new(),
        )));
        let reader = |stream: Box<dyn tokio::io::AsyncRead + Unpin + Send>| {
            let (app, id, heard) = (self.app.clone(), target.download.clone(), heard.clone());
            crate::utils::subprocess_reader::spawn_line_reader(stream, move |line| {
                let line = crate::services::crash_report_service::redact_urls_in_text(&line);
                emit_verbose_download_log(&app, &id, &format!("Repair: {line}"));
                if let Ok(mut heard) = heard.lock() {
                    *heard = (tokio::time::Instant::now(), line);
                }
                async {}
            })
        };
        let readers = [
            child.stdout.take().map(|s| reader(Box::new(s))),
            child.stderr.take().map(|s| reader(Box::new(s))),
        ];
        let started = tokio::time::Instant::now();
        let status = loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill().await;
                return Err(FetchError::Cancelled);
            }
            let silent = heard.lock().map_or(Duration::ZERO, |h| h.0.elapsed());
            if silent > SILENCE_LIMIT || started.elapsed() > TOTAL_LIMIT {
                let _ = child.kill().await;
                return Err(FetchError::Failed("the download stopped moving".into()));
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => tokio::time::sleep(Duration::from_millis(250)).await,
                Err(e) => {
                    return Err(FetchError::Failed(format!(
                        "the download could not be followed: {e}"
                    )))
                }
            }
        };
        for reader in readers.into_iter().flatten() {
            let _ = tokio::time::timeout(Duration::from_secs(5), reader).await;
        }
        if status.success() {
            return Ok(());
        }
        let last = heard.lock().map_or_else(|_| String::new(), |h| h.1.clone());
        Err(FetchError::Failed(format!("the download failed: {last}")))
    }

    /// Whether Apple Music cannot be reached at all just now.
    async fn offline() -> bool {
        crate::services::health_check_service::check_internet_connectivity(Some(
            crate::models::media_service::MediaServiceId::AppleMusic,
        ))
        .await
        .is_some()
    }
}

impl RepairTools for AppTools {
    fn fetch<'a>(
        &'a self,
        target: &'a RepairTarget,
        folder: &'a Path,
        cancel: Arc<AtomicBool>,
    ) -> Pin<Box<dyn Future<Output = Result<PathBuf, FetchError>> + Send + 'a>> {
        Box::pin(async move {
            let fetched = match self.run_gamdl(target, folder, cancel).await {
                Ok(()) => {
                    downloaded_file(folder, &target.identity.wanted).map_err(FetchError::Failed)
                }
                Err(e) => Err(e),
            };
            match fetched {
                Err(FetchError::Failed(_)) if Self::offline().await => Err(FetchError::Offline),
                other => other,
            }
        })
    }

    fn signature(&self, path: &Path) -> Option<Signature> {
        let ffprobe = crate::services::metadata_tag_service::get_ffprobe_path(&self.app).ok()?;
        let mut command = std::process::Command::new(ffprobe);
        command
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-show_streams",
                "-of",
                "json",
                "--",
            ])
            .arg(path)
            .stdin(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let output = command.output().ok()?;
        if !output.status.success() {
            return None;
        }
        repair::parse_signature(&String::from_utf8_lossy(&output.stdout))
    }

    fn copy_tags(&self, from: &Path, to: &Path) -> Result<(), String> {
        tag_save::copy_all_tags(from, to)
    }

    fn replace(
        &self,
        path: &Path,
        copy: &Path,
        expected: &FileFacts,
        previous: Option<&PendingRetry>,
    ) -> Result<(), NotReplaced> {
        tag_save::replace_damaged(path, copy, expected, previous)
    }

    fn cloud_only(&self, path: &Path) -> bool {
        crate::services::library_check::read::is_cloud_only(path)
    }
}

/// MeedyaDL's own cache folder.
fn cache_dir(app: &AppHandle) -> PathBuf {
    app.path()
        .app_cache_dir()
        .unwrap_or_else(|_| crate::utils::platform::get_app_data_dir(app).join("cache"))
}

/// Installs FFmpeg when it is missing, so that files can be checked and
/// repaired without the person doing anything.
pub(crate) async fn ensure_ffmpeg(app: &AppHandle, download_id: Option<&str>) {
    if download_check::ffmpeg_checker(app).is_some() {
        return;
    }
    let say = |line: &str| match download_id {
        Some(id) => emit_download_log(app, id, line),
        None => emit_app_log(app, line),
    };
    say("FFmpeg is missing, so MeedyaDL is installing it to check your files…");
    match crate::services::dependency_manager::install_tool(app, "ffmpeg").await {
        Ok(_) => say("FFmpeg is installed."),
        Err(e) => {
            log::warn!("FFmpeg could not be installed: {e}");
            say("FFmpeg could not be installed yet; MeedyaDL will try again later.");
        }
    }
}

/// What repairs run with in the app, or `None` while there is no FFmpeg.
pub(crate) fn app_env(app: &AppHandle, cancel: Arc<AtomicBool>) -> Option<RepairEnv> {
    let settings = load_settings_for_queue(app);
    Some(RepairEnv {
        tools: Arc::new(AppTools { app: app.clone() }),
        checker: download_check::ffmpeg_checker(app)?,
        depths: settings.download_check_depths,
        data_dir: crate::utils::platform::get_app_data_dir(app),
        cache_dir: cache_dir(app),
        immediate: settings.save_retries_immediate.min(5),
        cancel,
    })
}

/// At start-up: finishes what earlier runs left to do. It takes the queue's
/// slot, so no download runs alongside, and stops when MeedyaDL quits.
pub async fn run_pending_repairs(app: AppHandle, queue: QueueHandle) {
    let shutdown = app.state::<ShutdownSignal>().inner().clone();
    let data_dir = crate::utils::platform::get_app_data_dir(&app);
    // Restored downloads go first.
    tokio::time::sleep(Duration::from_secs(10)).await;
    let nothing_to_do =
        repair::load(&data_dir).is_ok_and(|p| p.repairs.is_empty() && p.checks.is_empty());
    if nothing_to_do {
        repair::remove_unowned_folders(&data_dir, &cache_dir(&app));
        return;
    }
    let slot = loop {
        if shutdown.is_triggered() {
            return;
        }
        if let Some(slot) = queue.lock().await.reserve_maintenance() {
            break slot;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    };
    ensure_ffmpeg(&app, None).await;
    let cancel = Arc::new(AtomicBool::new(false));
    let watcher = {
        let (shutdown, cancel) = (shutdown.clone(), cancel.clone());
        tokio::spawn(async move {
            while !shutdown.is_triggered() {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            cancel.store(true, Ordering::Relaxed);
        })
    };
    if let Some(env) = app_env(&app, cancel) {
        let repair_on = load_settings_for_queue(&app).repair_damaged_downloads;
        for line in env.run_pending(repair_on).await {
            emit_app_log(&app, &line);
        }
    }
    watcher.abort();
    queue.lock().await.release_maintenance(slot);
    if !shutdown.is_triggered() {
        process_queue(app, queue).await;
    }
}
