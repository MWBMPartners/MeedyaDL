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
use tauri::{AppHandle, Emitter, Manager};

use super::repair::{
    self, FetchError, Packet, RepairEnv, RepairTarget, RepairTools, Signature, Wanted,
};
use super::run_folder::RunFolder;
use crate::services::{download_check, gamdl_service};
use crate::utils::tag_save::{self, FileFacts, NotReplaced};

/// A repair download is stopped after this long altogether, and after the
/// same silence as any other download ([`silence_limit`]).
const TOTAL_LIMIT: Duration = Duration::from_secs(60 * 60);

/// Reading a file's sound packets is given up after this long.
const FINGERPRINT_LIMIT: Duration = Duration::from_secs(5 * 60);

/// How long a repair download may print nothing: the main download's limit
/// for the installed GAMDL.
fn silence_limit(configured_minutes: u32) -> Duration {
    let minutes =
        crate::services::gamdl_capabilities::idle_minutes_for_installed(configured_minutes);
    Duration::from_secs(u64::from(minutes) * 60)
}

/// The private folder a repair runs in. The run is refused when that folder
/// cannot be named to GAMDL: told nothing, GAMDL would choose a folder of
/// its own, which can be the library.
fn private_run(folder: &Path, run_id: &str) -> Result<RunFolder, String> {
    let run = RunFolder::private(folder, run_id);
    if run.folder_for_installed_gamdl().is_none() {
        return Err(
            "the private folder cannot be passed to GAMDL, so nothing was downloaded".to_string(),
        );
    }
    Ok(run)
}

/// One line per packet of the first sound track of `file`, without decoding
/// it: `ffmpeg -map 0:a:0 -c copy -f framemd5 -`. The file is only read.
/// `None` when FFmpeg fails, takes too long or is cancelled.
pub(crate) fn packet_fingerprints(
    ffmpeg: &Path,
    file: &Path,
    cancel: &AtomicBool,
) -> Option<Vec<Packet>> {
    use std::io::Read;
    let mut command = std::process::Command::new(ffmpeg);
    command
        .args(["-v", "error", "-nostdin", "-protocol_whitelist", "file"])
        .arg("-i")
        .arg(file)
        .args(["-map", "0:a:0", "-c", "copy", "-f", "framemd5", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().ok()?;
    let mut output = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut listing = String::new();
        output.read_to_string(&mut listing).map(|_| listing)
    });
    let started = std::time::Instant::now();
    let status = loop {
        if cancel.load(Ordering::Relaxed) || started.elapsed() > FINGERPRINT_LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                let _ = child.kill();
                return None;
            }
        }
    };
    let listing = reader.join().ok()?.ok()?;
    if !status.success() {
        return None;
    }
    Some(repair::parse_framemd5(&listing))
}

/// The options a repair download runs with: the download's own, narrowed to
/// the one format of the damaged file. No other format is tried, no extra
/// copies or lyrics-only runs are asked for, and nothing is overwritten (the
/// private folder is empty).
pub(crate) fn repair_options(mut options: GamdlOptions, wanted: &Wanted) -> GamdlOptions {
    match wanted {
        Wanted::Song(codec) => {
            options.song_codec = Some(codec.clone());
            // The name the installed GAMDL knows (the web kinds were renamed).
            options.song_codec_priority = Some(codec.to_runtime_cli_string().to_string());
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
    /// Runs GAMDL for one link into `folder`. `not_offered` is set if GAMDL
    /// says the format asked for is not available.
    async fn run_gamdl(
        &self,
        target: &RepairTarget,
        folder: &Path,
        cancel: Arc<AtomicBool>,
        not_offered: Arc<AtomicBool>,
    ) -> Result<(), FetchError> {
        let settings = load_settings_for_queue(&self.app);
        let service = crate::models::media_service::MediaServiceId::from_url(&target.link);
        let options = repair_options(
            merge_options(target.overrides.as_ref(), &settings, service),
            &target.asking(),
        );
        let silence = silence_limit(settings.gamdl_idle_timeout_minutes);
        let run = private_run(folder, &target.id).map_err(FetchError::Failed)?;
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
            let not_offered = not_offered.clone();
            crate::utils::subprocess_reader::spawn_line_reader(stream, move |line| {
                if crate::utils::process::is_format_not_offered_line(&line) {
                    not_offered.store(true, Ordering::Relaxed);
                }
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
            if silent > silence || started.elapsed() > TOTAL_LIMIT {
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
            let not_offered = Arc::new(AtomicBool::new(false));
            let ran = self
                .run_gamdl(target, folder, cancel, not_offered.clone())
                .await;
            let fetched = match ran {
                Ok(()) => downloaded_file(folder, &target.asking()).map_err(FetchError::Failed),
                Err(e) => Err(e),
            };
            match fetched {
                Err(FetchError::Failed(_)) if Self::offline().await => Err(FetchError::Offline),
                Err(FetchError::Failed(_)) if not_offered.load(Ordering::Relaxed) => {
                    Err(FetchError::NotOffered)
                }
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

    fn aac_high_efficiency(&self, path: &Path) -> Option<bool> {
        let ffprobe = crate::services::metadata_tag_service::get_ffprobe_path(&self.app).ok()?;
        let mut command = std::process::Command::new(ffprobe);
        command
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-select_streams",
                "a:0",
                "-show_entries",
                "stream=profile",
                "-of",
                "default=nw=1:nk=1",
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
        match String::from_utf8_lossy(&output.stdout).trim() {
            "LC" => Some(false),
            profile if profile.starts_with("HE-AAC") => Some(true),
            _ => None,
        }
    }

    fn packets(&self, path: &Path, cancel: &AtomicBool) -> Option<Vec<Packet>> {
        let ffmpeg = crate::services::metadata_tag_service::get_ffmpeg_path(&self.app).ok()?;
        packet_fingerprints(&ffmpeg, path, cancel)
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

/// The History message for a download found at start-up still waiting for
/// repair. It starts with the shared prefix so a repair can find it again.
fn startup_check_failed_message() -> String {
    format!(
        "{}some files were damaged and are waiting to be repaired.",
        crate::services::download_check::ALL_FAILED_PREFIX
    )
}

/// At start-up: finishes what earlier runs left to do. It takes the queue's
/// slot, so no download runs alongside, and stops when MeedyaDL quits.
pub async fn run_pending_repairs(app: AppHandle, queue: QueueHandle) {
    let shutdown = app.state::<ShutdownSignal>().inner().clone();
    let data_dir = crate::utils::platform::get_app_data_dir(&app);
    // Restored downloads go first.
    tokio::time::sleep(Duration::from_secs(10)).await;
    let no_repairs = repair::load(&data_dir).is_ok_and(|p| {
        p.repairs.is_empty()
            && p.checks.is_empty()
            && p.failed_items.is_empty()
            && p.subtitles.is_empty()
    });
    let no_saves = !crate::utils::tag_save::has_changes_to_redo();
    if no_repairs && no_saves {
        repair::remove_unowned_folders(&data_dir, &cache_dir(&app));
        return;
    }
    // The entry in History is written as a success before the check, so a
    // quit between that and the failure being recorded would leave a failed
    // download shown as a success. Every download still waiting for repair
    // is failed, so say so in History now (D-123). A repair turns it back.
    if let Ok(pending) = repair::load(&data_dir) {
        for item in &pending.failed_items {
            crate::services::history_service::mark_check_failed(
                &app,
                &item.url,
                &startup_check_failed_message(),
            );
        }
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
    if no_repairs {
        // Only saves to redo: no FFmpeg is needed.
        repair::remove_unowned_folders(&data_dir, &cache_dir(&app));
        crate::utils::tag_save::run_pending_saves(
            app.clone(),
            crate::utils::tag_save::RedoWhen::Start,
        )
        .await;
        queue.lock().await.release_maintenance(slot);
        if !shutdown.is_triggered() {
            process_queue(app, queue).await;
        }
        return;
    }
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
        let run = env.run_pending(repair_on).await;
        for line in run.lines {
            emit_app_log(&app, &line);
        }
        for item in run.repaired {
            crate::services::history_service::mark_repaired(&app, &item.url);
            if queue.lock().await.mark_repaired_later(&item.download) {
                save_queue_to_disk(&app, &queue).await;
                let _ = app.emit("queue-updated", ());
            }
        }
    }
    watcher.abort();
    retry_subtitles(&app, &data_dir, &shutdown).await;
    // After the repairs: a repaired file has new facts, so a change noted for
    // it is dropped, never the repair.
    crate::utils::tag_save::run_pending_saves(app.clone(), crate::utils::tag_save::RedoWhen::Start)
        .await;
    queue.lock().await.release_maintenance(slot);
    if !shutdown.is_triggered() {
        process_queue(app, queue).await;
    }
}

/// Tries again each subtitle that could not be saved. Extraction only ever
/// adds files, never replacing one.
async fn retry_subtitles(app: &AppHandle, data_dir: &Path, shutdown: &ShutdownSignal) {
    let Ok(pending) = repair::load(data_dir) else {
        return;
    };
    if pending.subtitles.is_empty() {
        return;
    }
    let (Ok(ffprobe), Ok(ffmpeg)) = (
        crate::services::metadata_tag_service::get_ffprobe_path(app),
        crate::services::metadata_tag_service::get_ffmpeg_path(app),
    ) else {
        return;
    };
    for entry in pending.subtitles {
        if shutdown.is_triggered() {
            return;
        }
        let video = entry.video;
        // Its drive or folder is away: look again later.
        if !video.is_file() && !video.parent().is_some_and(Path::is_dir) {
            continue;
        }
        let failed = if video.is_file() {
            match crate::services::music_video_subtitle_service::extract_subtitles_to_sidecars(
                &ffprobe, &ffmpeg, &video,
            )
            .await
            {
                Ok(report) => {
                    for notice in &report.notices {
                        emit_app_log(app, notice);
                    }
                    report.failed
                }
                Err(e) => {
                    log::warn!("Subtitle retry for {}: {e}", video.display());
                    true
                }
            }
        } else {
            false
        };
        if let Some(line) = repair::subtitle_tried(data_dir, &video, failed) {
            emit_app_log(app, &line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_up_history_message_can_be_found_by_a_repair() {
        assert!(startup_check_failed_message()
            .starts_with(crate::services::download_check::ALL_FAILED_PREFIX));
    }

    #[test]
    fn start_up_marks_history_for_downloads_still_waiting_for_repair() {
        let source = include_str!("repair_app.rs");
        let body = &source[source.find("pub async fn run_pending_repairs").unwrap()..];
        assert!(body.contains("history_service::mark_check_failed"));
    }

    #[test]
    fn a_repair_waits_through_silence_as_long_as_any_download() {
        use crate::services::gamdl_capabilities::idle_minutes_for_installed;
        for configured in [0, 5, 45] {
            assert_eq!(
                silence_limit(configured),
                Duration::from_secs(u64::from(idle_minutes_for_installed(configured)) * 60)
            );
        }
        let source = include_str!("repair_app.rs");
        assert!(source.contains("silence_limit(settings.gamdl_idle_timeout_minutes)"));
    }

    /// A folder that cannot be written as text cannot be named to GAMDL.
    #[cfg(unix)]
    #[test]
    fn a_repair_is_refused_when_its_folder_cannot_be_named() {
        use std::os::unix::ffi::OsStrExt;
        let folder = Path::new(std::ffi::OsStr::from_bytes(b"/cache/\xff/repair"));
        assert!(private_run(folder, "id").is_err());
        let run = private_run(Path::new("/cache/repair"), "id").unwrap();
        assert_eq!(
            run.folder_for_installed_gamdl(),
            Some(Path::new("/cache/repair"))
        );
    }

    /// Makes an AAC file of the noise `source`, or says why not.
    fn make_aac(source: &str, to: &Path) -> bool {
        std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", source])
            .args(["-c:a", "aac", "-movflags", "+faststart"])
            .arg(to)
            .status()
            .is_ok_and(|s| s.success())
    }

    /// Eight and more seconds of noise; each `seed` is a different sound.
    fn noise(seed: u32) -> String {
        format!("anoisesrc=d=12:seed={seed}:a=0.3")
    }

    fn read(path: &Path) -> Option<Vec<Packet>> {
        packet_fingerprints(Path::new("ffmpeg"), path, &AtomicBool::new(false))
    }

    /// Real FFmpeg on tiny made-up files. Skipped where there is none.
    #[test]
    fn real_ffmpeg_tells_one_encoding_from_another() {
        use repair::Encoding;
        let dir = tempfile::tempdir().unwrap();
        let [one, retagged, other, cut] =
            ["one.m4a", "retagged.m4a", "other.m4a", "cut.m4a"].map(|n| dir.path().join(n));
        if !make_aac(&noise(1), &one) {
            eprintln!("skipped: no FFmpeg that can make an AAC file");
            return;
        }
        assert!(make_aac(&noise(2), &other));
        assert!(std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-y", "-i"])
            .arg(&one)
            .args(["-c", "copy", "-metadata", "title=Another"])
            .arg(&retagged)
            .status()
            .unwrap()
            .success());
        let bytes = std::fs::read(&one).unwrap();
        std::fs::write(&cut, &bytes[..bytes.len() * 3 / 4]).unwrap();

        let original = read(&one).unwrap();
        assert!(original.len() > 400, "{}", original.len());
        // The same sound with other tags is the same encoding.
        assert_eq!(
            repair::same_encoding(&original, &read(&retagged).unwrap()),
            Encoding::Same
        );
        // Other sound is not.
        assert_eq!(
            repair::same_encoding(&original, &read(&other).unwrap()),
            Encoding::Different
        );
        // A damaged (here cut short) file still matches for what it has.
        let short = read(&cut).unwrap();
        assert!(short.len() < original.len());
        assert_eq!(
            repair::same_encoding(&short, &original),
            Encoding::Same,
            "{}",
            short.len()
        );
        // Nothing to read, or cancelled: no answer at all.
        let junk = dir.path().join("junk.m4a");
        std::fs::write(&junk, b"junk").unwrap();
        assert_eq!(read(&junk), None);
        assert_eq!(
            packet_fingerprints(Path::new("ffmpeg"), &one, &AtomicBool::new(true)),
            None
        );
    }

    /// Two different sounds that both start with three seconds of silence
    /// share their first packets. Skipped where there is no FFmpeg.
    #[test]
    fn real_ffmpeg_a_silent_start_confirms_nothing_by_itself() {
        use repair::Encoding;
        let dir = tempfile::tempdir().unwrap();
        let [one, again, other, cut] =
            ["one.m4a", "again.m4a", "other.m4a", "cut.m4a"].map(|n| dir.path().join(n));
        let silent_start = |seed| format!("{},adelay=3000:all=1", noise(seed));
        if !make_aac(&silent_start(1), &one) {
            eprintln!("skipped: no FFmpeg that can make an AAC file");
            return;
        }
        assert!(make_aac(&silent_start(1), &again));
        assert!(make_aac(&silent_start(2), &other));
        let (original, same, different) = (
            read(&one).unwrap(),
            read(&again).unwrap(),
            read(&other).unwrap(),
        );
        // Cut off inside the silence: 600 bytes into the sound data.
        let bytes = std::fs::read(&one).unwrap();
        let data = bytes.windows(4).position(|w| w == b"mdat").unwrap() + 4;
        std::fs::write(&cut, &bytes[..data + 600]).unwrap();
        let short = read(&cut).unwrap();

        // The trap: what is left of the cut file is also how the other sound
        // starts (all but the packet the cut went through).
        let whole = short.len() - 1;
        assert!(whole > 50, "{whole}");
        assert_eq!(short[..whole], different[..whole]);
        for copy in [&different, &original] {
            assert_eq!(repair::same_encoding(&short, copy), Encoding::TooLittle);
        }
        // Whole files: the same encoding confirms, another does not.
        assert_eq!(repair::same_encoding(&original, &same), Encoding::Same);
        assert_eq!(
            repair::same_encoding(&original, &different),
            Encoding::Different
        );
    }

    /// For a developer: do two real downloads of the same song in the same
    /// AAC format hold the same sound packets? (Not yet measured, D-104.)
    ///
    /// `MEEDYADL_PACKETS_A=/path/one.m4a MEEDYADL_PACKETS_B=/path/two.m4a
    /// cargo test --lib compare_two_files_sound_packets -- --ignored
    /// --nocapture`
    #[test]
    #[ignore = "compares two files named in environment variables"]
    fn compare_two_files_sound_packets() {
        let never = AtomicBool::new(false);
        let read = |name: &str| {
            let path = std::env::var_os(name).unwrap_or_else(|| panic!("set {name}"));
            packet_fingerprints(Path::new("ffmpeg"), Path::new(&path), &never)
                .unwrap_or_else(|| panic!("FFmpeg could not read the file in {name}"))
        };
        let (a, b) = (read("MEEDYADL_PACKETS_A"), read("MEEDYADL_PACKETS_B"));
        let common = a.len().min(b.len());
        let matching = a.iter().zip(&b).filter(|(x, y)| x == y).count();
        let first = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
        println!(
            "packets: {} and {}; identical from the start: {first}; identical in all: \
             {matching} of {common}; verdict: {:?}",
            a.len(),
            b.len(),
            repair::same_encoding(&a, &b)
        );
    }
}
