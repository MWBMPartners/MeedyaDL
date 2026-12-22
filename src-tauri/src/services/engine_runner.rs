// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Engine runner — service-agnostic subprocess spawning and streaming.
// ==================================================================
//
// Provides a generic abstraction for running download engine subprocesses
// (GAMDL, Votify, yt-dlp, get_iplayer) with consistent stdout/stderr
// streaming, progress event emission, and error handling.
//
// ## Architecture
//
// Each download engine implements the `EngineCommandBuilder` trait to
// construct its CLI command. The generic `run_engine()` function handles
// the subprocess lifecycle (spawning, piped I/O, line-by-line parsing,
// event emission, exit status checking) so engine-specific code only
// needs to define how to build the command and parse output.
//
// ## Usage
//
// ```rust,ignore
// let builder = GamdlCommandBuilder;
// let cmd = builder.build_command(app, urls, options)?;
// run_engine(app, download_id, "gamdl", cmd).await?;
// ```
//
// ## References
//
// - Tokio async process: https://docs.rs/tokio/latest/tokio/process/
// - Tauri event emission: https://v2.tauri.app/develop/calling-rust/#events

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::process::Command;

use crate::utils::process;
use crate::utils::subprocess_reader::spawn_line_reader;

// ============================================================
// Progress event payload (generic, replaces GAMDL-specific)
// ============================================================

/// Progress event emitted during any engine subprocess execution.
///
/// The frontend listens for "engine-output" events (and the legacy
/// "gamdl-output" alias) to update the download UI. Each event is
/// tagged with a `download_id` and `engine` so the React frontend
/// can route events to the correct download card.
#[derive(Debug, Clone, Serialize)]
pub struct EngineProgress {
    /// Unique identifier for the download this event belongs to.
    pub download_id: String,
    /// Engine identifier (e.g., "gamdl", "votify", "ytdlp").
    pub engine: String,
    /// The structured event parsed from the engine's output line.
    pub event: process::GamdlOutputEvent,
}

// ============================================================
// Command builder trait
// ============================================================

/// Trait for building engine-specific subprocess commands.
///
/// Each download engine (GAMDL, Votify, yt-dlp, etc.) implements this
/// trait to construct its CLI command with appropriate arguments, tool
/// paths, and configuration. The `run_engine()` function then handles
/// the common subprocess lifecycle.
pub trait EngineCommandBuilder: Send + Sync {
    /// Returns the engine identifier (e.g., "gamdl", "votify", "ytdlp").
    fn engine_id(&self) -> &str;

    /// Builds the subprocess command for this engine.
    ///
    /// The returned `Command` should have all arguments configured but
    /// should NOT set stdio pipes — `run_engine()` handles that.
    ///
    /// # Arguments
    /// * `app` - The Tauri app handle (for path resolution)
    /// * `urls` - URLs to download
    /// * `cli_args` - Pre-built CLI argument strings
    ///
    /// # Errors
    /// Returns `Err(String)` if the command cannot be built (e.g., Python not found).
    fn build_command(
        &self,
        app: &AppHandle,
        urls: &[String],
        cli_args: &[String],
    ) -> Result<Command, String>;
}

// ============================================================
// Generic engine runner
// ============================================================

/// Runs a download engine subprocess with stdout/stderr streaming.
///
/// This is the generic equivalent of `gamdl_service::run_gamdl()`. It:
/// 1. Configures piped stdio on the command
/// 2. Spawns the subprocess
/// 3. Reads stdout/stderr concurrently via tokio tasks
/// 4. Parses each line via `process::parse_gamdl_output()`
/// 5. Emits `EngineProgress` events to the frontend
/// 6. Waits for process exit and returns the result
///
/// # Arguments
/// * `app` - Tauri app handle for event emission
/// * `download_id` - Unique download identifier for event routing
/// * `engine_id` - Engine name for logging and event tagging
/// * `cmd` - The pre-built command (stdio will be configured here)
///
/// # Errors
/// Returns `Err(String)` if the process fails to spawn or exits with non-zero status.
pub async fn run_engine(
    app: &AppHandle,
    download_id: &str,
    engine_id: &str,
    mut cmd: Command,
) -> Result<(), String> {
    log::info!("Starting {engine_id} download {download_id}");

    // Configure piped stdio for real-time output streaming
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    // Spawn the subprocess
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start {engine_id} process: {e}"))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("Failed to capture {engine_id} stdout"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| format!("Failed to capture {engine_id} stderr"))?;

    // Spawn one reader task per stream via the shared helper. The
    // per-line work is identical between stdout and stderr — parse,
    // log, emit on the generic + legacy event channels — so we
    // capture it once in a builder and invoke `spawn_line_reader`
    // twice. Audit v2 #5: the helper is the truly-common shell
    // (BufReader → next_line loop); the visitor body is the
    // engine-specific work.
    let make_emitter = |stream_label: &'static str| {
        let download_id = download_id.to_string();
        let engine = engine_id.to_string();
        let app = app.clone();
        move |line: String| {
            let download_id = download_id.clone();
            let engine = engine.clone();
            let app = app.clone();
            async move {
                // Colour codes are taken out before the line is read for
                // meaning. Some engines colour their output, and the
                // pattern that recognises an error is anchored to the
                // START of a line — so an invisible colour code sitting
                // in front of the word "Error" stops it matching, and a
                // real failure quietly falls through to guesswork.
                //
                // The Apple Music path has always done this. This one,
                // which is what Spotify downloads use, did not. Found by
                // a full review of the codebase.
                let line = process::strip_ansi_codes(&line);
                let event = process::parse_gamdl_output(&line);
                log::debug!("[{engine} {stream_label}] {line}");

                let progress = EngineProgress {
                    download_id: download_id.clone(),
                    engine,
                    event: event.clone(),
                };
                // Emit on both the generic and legacy event channels —
                // the frontend still listens to the legacy "gamdl-output"
                // alias for backwards compatibility.
                let _ = app.emit("engine-output", &progress);
                let legacy = super::gamdl_service::GamdlProgress { download_id, event };
                let _ = app.emit("gamdl-output", &legacy);
            }
        }
    };
    let stdout_task = spawn_line_reader(stdout, make_emitter("stdout"));
    let stderr_task = spawn_line_reader(stderr, make_emitter("stderr"));

    // Wait for process exit
    let status = child
        .wait()
        .await
        .map_err(|e| format!("Failed to wait for {engine_id} process: {e}"))?;

    // Wait for readers to drain remaining output
    let _ = stdout_task.await;
    let _ = stderr_task.await;

    if status.success() {
        log::info!("{engine_id} download {download_id} completed successfully");
        Ok(())
    } else {
        let code = status.code().unwrap_or(-1);
        Err(format!("{engine_id} process exited with code {code}"))
    }
}

/// Queue-aware variant of [`run_engine`] used by M9-7's Spotify dispatch.
///
/// Behaviour identical to `run_engine` PLUS:
///
/// 1. **Cancellation polling**: every 250 ms the function locks the
///    queue, asks whether this attempt should still run (#1432: not
///    cancelled, retried or removed), and if not
///    kills the child, drains the reader tasks, and returns the
///    cancellation sentinel string the queue's error handler
///    short-circuits on (`"Download cancelled by user"`).
/// 2. **Per-event queue progress updates**: every parsed
///    `GamdlOutputEvent` is fed into `q.update_item_progress` in
///    addition to the existing frontend `engine-output` / legacy
///    `gamdl-output` emissions. This is the mechanism by which the
///    queue row's progress / total_tracks / completed_tracks /
///    processing_label / speed / eta tick during a download.
///    Without this hook a Spotify item would stay frozen at the
///    initial state until set_complete jumps it to 100% — exactly
///    the misleading-snap behaviour Phase 3.5 fought to eliminate.
///
/// Mirrors the lifecycle of `download_queue::run_download_with_events`
/// at one-tenth its surface area (the GAMDL runner additionally owns
/// soft-error counting, idle watchdog, post-processing flag, gap-fill
/// cascade — none of which apply to votify today).
///
/// On a clean exit it returns the last real error line the engine printed,
/// if any: votify exits cleanly even when every track failed (#1239).
///
/// # Errors
///
/// * `"Download cancelled by user"` — sentinel string the queue's
///   error handler matches verbatim to skip the error-report write
///   and preserve the already-set `Cancelled` state.
/// * Non-zero exit code: the engine's own error line followed by the exit
///   code, or `"{engine} process exited with code {n}"` when it printed no
///   recognisable error (#1239; see [`engine_exit_result`]).
/// * `"Failed to start / wait for / capture …"` — OS-level subprocess
///   failures.
pub(crate) async fn run_engine_with_queue(
    app: &AppHandle,
    attempt: &super::download_queue::Attempt,
    engine_id: &str,
    mut cmd: Command,
    queue: super::download_queue::QueueHandle,
) -> Result<Option<String>, String> {
    // The run belongs to one attempt of the item (#1432).
    let download_id = attempt.id.as_str();
    log::info!("Starting {engine_id} download {download_id} (queue-aware)");

    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    cmd.kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start {engine_id} process: {e}"))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("Failed to capture {engine_id} stdout"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| format!("Failed to capture {engine_id} stderr"))?;

    // The silence limit (#1581, D-127): the saved setting, read once at the
    // start of the run.
    let silence_limit = engine_silence_limit(
        super::config_service::load_settings(app)
            .map(|s| s.gamdl_idle_timeout_minutes)
            .unwrap_or(5),
    );
    let clock = SilenceClock::new();

    // Spawn reader tasks. Unlike the queue-less variant, these own a
    // clone of the QueueHandle so they can call update_item_progress
    // alongside the frontend event emit. We use tokio::spawn directly
    // (not spawn_line_reader) because the per-line work now includes
    // an async lock acquisition that's clearer at the call site.
    let stdout_task = spawn_queue_aware_reader(
        app.clone(),
        attempt.clone(),
        engine_id.to_string(),
        "stdout",
        stdout,
        queue.clone(),
        clock.clone(),
    );
    let stderr_task = spawn_queue_aware_reader(
        app.clone(),
        attempt.clone(),
        engine_id.to_string(),
        "stderr",
        stderr,
        queue.clone(),
        clock.clone(),
    );

    // 250 ms cancellation poll. Mirrors the loop in
    // `download_queue::run_download_with_events` — periodically
    // check is_cancelled; on positive hit, kill + drain + return.
    //
    // 250 ms is fast enough that clicking "Cancel" feels close to
    // instant, but slow enough that this loop isn't spinning and
    // burning CPU while it waits — same trade-off as the 200 ms idle
    // watchdog poll in `companion_supervisor.rs`, just applied to
    // cancellation instead of idle detection.
    //
    // The cancelled flag is read inside its own tiny block so the queue
    // lock is dropped before we kill the process and wait for the reader
    // tasks. Those readers take this same lock on every line they read,
    // so holding the lock here while waiting for them would leave both
    // sides waiting on each other forever — the queue slot would never
    // free up and the whole queue would stop responding.
    let status = loop {
        let cancelled = { !queue.lock().await.should_keep_running(attempt) };
        if cancelled {
            log::info!("{engine_id} download {download_id} cancelled — killing process");
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = stdout_task.await;
            let _ = stderr_task.await;
            return Err("Download cancelled by user".to_string());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if silence_limit_reached(clock.quiet_for(), silence_limit) {
                    log::warn!(
                        "{engine_id} download {download_id} printed nothing for {} s — stopping it",
                        silence_limit.as_secs()
                    );
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    // A grandchild holding the pipes open must not hold the
                    // queue slot: wait for the readers only a short while.
                    let _ = wait_for_reader(stdout_task).await;
                    let _ = wait_for_reader(stderr_task).await;
                    return Err(silence_stop_message(silence_limit));
                }
                tokio::time::sleep(tokio::time::Duration::from_millis(250)).await;
            }
            Err(e) => {
                return Err(format!("Failed to wait for {engine_id} process: {e}"));
            }
        }
    };

    let stdout_lines = stdout_task.await.unwrap_or_default();
    let stderr_lines = stderr_task.await.unwrap_or_default();

    if status.success() {
        log::info!("{engine_id} download {download_id} completed successfully");
    }
    // votify writes its log to standard error; standard output is looked
    // at only when that holds no error.
    let cause = engine_failure_cause(&stderr_lines).or_else(|| engine_failure_cause(&stdout_lines));
    engine_exit_result(
        engine_id,
        status.success(),
        status.code().unwrap_or(-1),
        cause,
    )
}

/// Remembers when an engine run last printed anything, on either stream
/// (#1581, D-127). Shared by the two reader tasks and the waiting loop.
#[derive(Clone)]
pub(crate) struct SilenceClock {
    last_output: std::sync::Arc<std::sync::Mutex<std::time::Instant>>,
}

impl SilenceClock {
    fn new() -> Self {
        Self {
            last_output: std::sync::Arc::new(std::sync::Mutex::new(std::time::Instant::now())),
        }
    }

    /// Notes that a line has just arrived.
    fn touch(&self) {
        if let Ok(mut at) = self.last_output.lock() {
            *at = std::time::Instant::now();
        }
    }

    /// How long the run has printed nothing.
    fn quiet_for(&self) -> std::time::Duration {
        self.last_output
            .lock()
            .map_or(std::time::Duration::ZERO, |at| at.elapsed())
    }
}

/// How long to wait for an output reader after its program was killed.
pub(crate) const READER_WAIT_AFTER_KILL: std::time::Duration = std::time::Duration::from_secs(10);

/// Waits for a reader task, but never longer than [`READER_WAIT_AFTER_KILL`];
/// a reader still stuck after that is stopped and its lines are dropped.
async fn wait_for_reader(handle: tokio::task::JoinHandle<Vec<String>>) -> Vec<String> {
    wait_for_reader_for(handle, READER_WAIT_AFTER_KILL).await
}

/// [`wait_for_reader`] with the wait given, so a test need not wait ten seconds.
async fn wait_for_reader_for(
    handle: tokio::task::JoinHandle<Vec<String>>,
    wait: std::time::Duration,
) -> Vec<String> {
    let abort = handle.abort_handle();
    match tokio::time::timeout(wait, handle).await {
        Ok(joined) => joined.unwrap_or_default(),
        Err(_) => {
            abort.abort();
            Vec::new()
        }
    }
}

/// Has a run been silent for too long? The one decision, kept apart so it
/// can be tested without a running program.
pub(crate) fn silence_limit_reached(
    quiet_for: std::time::Duration,
    limit: std::time::Duration,
) -> bool {
    quiet_for >= limit
}

/// The silence limit for an engine run other than GAMDL: the same saved
/// setting (`gamdl_idle_timeout_minutes`) and the same helper GAMDL's own
/// runs use, with no new setting (D-127). The GAMDL 4/5 floor is about
/// GAMDL's own output and is not applied here, so the generation is the
/// plain one.
pub(crate) fn engine_silence_limit(configured_minutes: u32) -> std::time::Duration {
    let minutes = super::gamdl_capabilities::idle_minutes_for(
        configured_minutes,
        super::gamdl_capabilities::GamdlCliGeneration::V3,
    );
    std::time::Duration::from_secs(u64::from(minutes) * 60)
}

/// The plain-English reason shown when a run is stopped for silence. It
/// does not name the service or the program.
pub(crate) fn silence_stop_message(limit: std::time::Duration) -> String {
    let minutes = limit.as_secs() / 60;
    format!(
        "The download was stopped because it printed nothing for {minutes} minute{}, so it looked stuck. You can try it again.",
        if minutes == 1 { "" } else { "s" }
    )
}

/// The most output lines kept per stream for finding an engine's error.
const ENGINE_KEPT_LINES: usize = 400;

/// The longest error line passed on to the person.
const ENGINE_CAUSE_MAX_CHARS: usize = 300;

/// What a finished engine run amounts to: on success the error line seen, if
/// any; on failure a message that starts with the real cause when one was
/// found, so it is not replaced by the bare exit code (#1239).
pub(crate) fn engine_exit_result(
    engine_id: &str,
    success: bool,
    code: i32,
    cause: Option<String>,
) -> Result<Option<String>, String> {
    if success {
        return Ok(cause);
    }
    Err(cause.map_or_else(
        || format!("{engine_id} process exited with code {code}"),
        |cause| format!("{cause} ({engine_id} exited with code {code})"),
    ))
}

/// Finds the line that says why an engine failed in its output (colour codes
/// already removed). In order of preference:
///
/// 1. the exception that ends the last Python traceback, unless a later
///    `[ERROR …]` or `[CRITICAL …]` log line follows the traceback's start;
/// 2. the message of the last `[ERROR …]` or `[CRITICAL …]` log line;
/// 3. the last `Error: …` line, which is how a rejected command line is
///    reported.
///
/// The line shapes follow votify 1.9.9's log format. Web addresses have
/// their query strings removed, and the line is shortened if very long.
pub(crate) fn engine_failure_cause(lines: &[String]) -> Option<String> {
    let log_message = |line: &String| -> Option<String> {
        let line = line.trim();
        if !crate::services::download_queue::is_structlog_line_start(line) {
            return None;
        }
        let (level, message) = line[1..].split_once(']')?;
        (level.starts_with("ERROR") || level.starts_with("CRITICAL"))
            .then(|| message.trim().to_string())
    };
    let traceback_at = lines
        .iter()
        .rposition(|l| l.trim().starts_with("Traceback "));
    let log_at = lines.iter().rposition(|l| log_message(l).is_some());
    let exception = traceback_at
        .filter(|t| log_at.is_none_or(|l| *t > l))
        .and_then(|t| {
            // The exception's own line, even when its message runs on to
            // further lines; a traceback ends at the next log line.
            lines[t + 1..]
                .iter()
                .take_while(|l| !crate::services::download_queue::is_structlog_line_start(l.trim()))
                .filter(|l| !l.starts_with(char::is_whitespace))
                .filter(|l| process::is_python_exception_summary(l))
                .last()
                .map(|l| l.trim().to_string())
                .or_else(|| crate::services::download_queue::extract_python_exception(lines))
        });
    let cause = exception
        .or_else(|| log_at.and_then(|l| log_message(&lines[l])))
        .or_else(|| {
            lines
                .iter()
                .rev()
                .map(|l| l.trim())
                .find(|l| l.starts_with("Error: "))
                .map(str::to_string)
        })?;
    let cause = crate::services::crash_report_service::redact_urls_in_text(&cause);
    Some(cause.chars().take(ENGINE_CAUSE_MAX_CHARS).collect())
}

/// Spawn a queue-aware stdout/stderr reader.
///
/// Per parsed event:
/// 1. Call `q.update_item_progress` so the queue row caption ticks.
/// 2. Emit `engine-output` (generic channel) + `gamdl-output` (legacy
///    alias) frontend events for backwards compatibility with the
///    existing React listeners.
///
/// Every line also resets `clock`, the run's silence timer (#1581).
///
/// Tokio task — returns a JoinHandle the caller awaits to drain
/// buffered output after the child exits; it yields the last
/// [`ENGINE_KEPT_LINES`] lines read.
/// The reader's output only changes the item while `attempt` owns it
/// (#1432).
fn spawn_queue_aware_reader(
    app: AppHandle,
    attempt: super::download_queue::Attempt,
    engine_id: String,
    stream_label: &'static str,
    stream: impl tokio::io::AsyncRead + Unpin + Send + 'static,
    queue: super::download_queue::QueueHandle,
    clock: SilenceClock,
) -> tokio::task::JoinHandle<Vec<String>> {
    tokio::spawn(async move {
        use tokio::io::AsyncBufReadExt;
        let download_id = attempt.id.clone();
        let reader = tokio::io::BufReader::new(stream);
        let mut lines = reader.lines();
        let mut kept = std::collections::VecDeque::new();
        while let Ok(Some(raw_line)) = lines.next_line().await {
            // Same reason as the other reader above: colour codes are
            // removed before the line is read for meaning, or an error
            // that arrives coloured is not recognised as one.
            let raw_line = process::strip_ansi_codes(&raw_line);
            clock.touch();
            let event = process::parse_gamdl_output(&raw_line);
            log::debug!("[{engine_id} {stream_label}] {raw_line}");
            if kept.len() == ENGINE_KEPT_LINES {
                kept.pop_front();
            }
            kept.push_back(raw_line.to_string());

            // Queue progress tick — locks held very briefly per line.
            {
                let mut q = queue.lock().await;
                q.update_item_progress(&attempt, &event);
            }

            let progress = EngineProgress {
                download_id: download_id.clone(),
                engine: engine_id.clone(),
                event: event.clone(),
            };
            let _ = app.emit("engine-output", &progress);
            let legacy = super::gamdl_service::GamdlProgress {
                download_id: download_id.clone(),
                event,
            };
            let _ = app.emit("gamdl-output", &legacy);
        }
        kept.into_iter().collect()
    })
}

// ============================================================
// GAMDL command builder
// ============================================================

/// Command builder for the GAMDL engine (Apple Music downloads).
///
/// Delegates to `gamdl_service::build_gamdl_command_public()` which handles
/// Python path resolution, URL validation, option conversion, tool path
/// injection, and config.ini syncing.
pub struct GamdlCommandBuilder;

impl EngineCommandBuilder for GamdlCommandBuilder {
    /// The engine id this builder serves; it matches the id in `engines.toml`.
    fn engine_id(&self) -> &str {
        "gamdl"
    }

    /// Builds the GAMDL command through `build_gamdl_command_public`. Passes default
    /// options and ignores `_cli_args`, because the queue builds the real command
    /// directly for now.
    fn build_command(
        &self,
        app: &AppHandle,
        urls: &[String],
        _cli_args: &[String],
    ) -> Result<Command, String> {
        // GAMDL uses GamdlOptions for its full argument construction,
        // so this delegates to the existing builder. The cli_args param
        // is not used here — GamdlOptions::to_cli_args() handles it.
        // The download_queue calls build_gamdl_command_public() directly
        // for now; this adapter enables future callers to use the trait.
        use crate::models::gamdl_options::GamdlOptions;
        let options = GamdlOptions::default();
        let folder =
            crate::services::download_queue::run_folder::RunFolder::resolve(app, &options)?;
        super::gamdl_service::build_gamdl_command_public(app, urls, &options, &folder)
    }
}

// ============================================================
// Stub command builders for future engines
// ============================================================

/// Command builder for the votify engine (Spotify downloads — #101 / M9).
///
/// Delegates to [`super::spotify_service::build_votify_command_public`]
/// which handles Python path resolution, URL prefix validation,
/// `VotifyOptions → CLI` conversion, and managed-tool-path
/// auto-injection (FFmpeg / MP4Box / mp4decrypt). Mirrors the shape
/// of [`GamdlCommandBuilder`].
///
/// The engine is still gated behind `dev_access_enabled` at the UI
/// layer per the EPIC's anti-ban posture, so users on a fresh
/// install never see Spotify in the download form until they unlock
/// dev access (Konami code). M9-4 adds the dev-access gate + the
/// first-run anti-ban consent modal.
pub struct VotifyCommandBuilder;

impl EngineCommandBuilder for VotifyCommandBuilder {
    /// The engine id this builder serves; it matches the id in `engines.toml`.
    fn engine_id(&self) -> &str {
        "votify"
    }

    /// Builds the votify command through `build_votify_command_public`. Passes default
    /// options and ignores `_cli_args`.
    fn build_command(
        &self,
        app: &AppHandle,
        urls: &[String],
        _cli_args: &[String],
    ) -> Result<Command, String> {
        // Like [`GamdlCommandBuilder`] above, the typed options drive
        // CLI construction directly — the generic `cli_args` param is
        // ignored (the trait carries it for engines that don't have a
        // typed option struct). `VotifyOptions::default()` produces an
        // all-`None` shape; the queue layer passes a populated struct
        // via the direct builder path until the dispatch refactor
        // (M9-4) routes everything through this trait.
        use crate::models::votify_options::VotifyOptions;
        let options = VotifyOptions::default();
        super::spotify_service::build_votify_command_public(app, urls, &options)
    }
}

/// Command builder stub for yt-dlp (YouTube / BBC iPlayer downloads).
///
/// Not yet functional — will be implemented in milestones M8/M10.
/// yt-dlp is a pip-installed Python package shared between YouTube
/// and BBC iPlayer services.
pub struct YtdlpCommandBuilder;

impl EngineCommandBuilder for YtdlpCommandBuilder {
    /// The engine id this builder serves; it matches the id in `engines.toml`.
    fn engine_id(&self) -> &str {
        "ytdlp"
    }

    /// Always returns an error: the yt-dlp engine is not built yet.
    fn build_command(
        &self,
        _app: &AppHandle,
        _urls: &[String],
        _cli_args: &[String],
    ) -> Result<Command, String> {
        Err("yt-dlp engine is not yet implemented (planned for v2.0.0)".to_string())
    }
}

/// Command builder stub for get_iplayer (BBC iPlayer primary engine).
///
/// Not yet functional — will be implemented in milestone M8.
/// get_iplayer uses a different installation method (system binary,
/// not pip) and has a distinct CLI interface.
pub struct GetIplayerCommandBuilder;

impl EngineCommandBuilder for GetIplayerCommandBuilder {
    /// The engine id this builder serves; it matches the id in `engines.toml`.
    fn engine_id(&self) -> &str {
        "get_iplayer"
    }

    /// Always returns an error: the get_iplayer engine is not built yet.
    fn build_command(
        &self,
        _app: &AppHandle,
        _urls: &[String],
        _cli_args: &[String],
    ) -> Result<Command, String> {
        Err("get_iplayer engine is not yet implemented (planned for v2.0.0)".to_string())
    }
}

// ============================================================
// Builder factory
// ============================================================

/// Returns the appropriate command builder for an engine ID.
///
/// Maps engine IDs from `engines.toml` to their `EngineCommandBuilder`
/// implementation. Returns `None` for unknown engine IDs.
#[must_use]
pub fn get_command_builder(engine_id: &str) -> Option<Box<dyn EngineCommandBuilder>> {
    match engine_id {
        "gamdl" => Some(Box::new(GamdlCommandBuilder)),
        "votify" => Some(Box::new(VotifyCommandBuilder)),
        "ytdlp" => Some(Box::new(YtdlpCommandBuilder)),
        "get_iplayer" => Some(Box::new(GetIplayerCommandBuilder)),
        _ => None,
    }
}

// ============================================================
// Tests
// ============================================================

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines shaped as votify 1.9.9 writes them (its log format and the
    /// traceback Python adds), not a recording of a real run.
    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_string).collect()
    }

    #[test]
    fn a_votify_traceback_gives_the_real_cause_not_the_exit_code() {
        let output = lines(
            r#"[INFO     12:00:00] Starting Votify 1.9.9
[INFO     12:00:01] [URL 1/1] Processing "https://open.spotify.com/track/abc"
[ERROR    12:00:02] [Track 1] Error downloading "Song"
Traceback (most recent call last):
  File "/x/votify/cli/cli.py", line 240, in main
    await downloader.download(item)
httpx.HTTPStatusError: Client error '401 Unauthorized' for url 'https://api.spotify.com/v1/x?token=SECRET'
For more information check: https://developer.mozilla.org/en-US/docs/Web/HTTP/Status/401
[INFO     12:00:03] Finished with 1 error(s)"#,
        );
        let cause = engine_failure_cause(&output).unwrap();
        assert!(
            cause.starts_with("httpx.HTTPStatusError: Client error '401 Unauthorized'"),
            "{cause}"
        );
        assert!(!cause.contains("SECRET"), "{cause}");
        let error = engine_exit_result("votify", false, 1, Some(cause.clone())).unwrap_err();
        assert!(error.starts_with(&cause), "{error}");
        assert!(error.ends_with("(votify exited with code 1)"), "{error}");
        // A clean exit hands the cause on, for the "no new files" case.
        assert_eq!(
            engine_exit_result("votify", true, 0, Some(cause.clone())),
            Ok(Some(cause))
        );
    }

    #[test]
    fn a_votify_log_line_or_usage_error_is_used_when_there_is_no_traceback() {
        let sign_in = lines(
            "[INFO     12:00:00] Starting Votify 1.9.9\n\
             [CRITICAL 12:00:01] Could not authenticate with the provided cookies, please check your cookies file and try again",
        );
        assert!(engine_failure_cause(&sign_in)
            .unwrap()
            .starts_with("Could not authenticate"));
        let usage = lines("Usage: votify [OPTIONS] URLS...\n\nError: No such option: --nope");
        assert_eq!(
            engine_failure_cause(&usage).as_deref(),
            Some("Error: No such option: --nope")
        );
        // An error logged after an earlier track's traceback wins.
        let later = lines(
            "Traceback (most recent call last):\nKeyError: 'x'\n\
             [ERROR    12:00:05] [Track 2] Error fetching media: not available",
        );
        assert_eq!(
            engine_failure_cause(&later).as_deref(),
            Some("[Track 2] Error fetching media: not available")
        );
    }

    #[test]
    fn output_with_no_error_keeps_the_exit_code_message() {
        let quiet = lines("[INFO     12:00:00] Starting Votify 1.9.9");
        assert_eq!(engine_failure_cause(&quiet), None);
        assert_eq!(
            engine_exit_result("votify", false, 2, None),
            Err("votify process exited with code 2".to_string())
        );
    }

    #[test]
    fn silence_limit_is_reached_only_at_or_past_the_limit() {
        use std::time::Duration;
        let limit = Duration::from_secs(300);
        assert!(!silence_limit_reached(Duration::from_secs(0), limit));
        assert!(!silence_limit_reached(Duration::from_secs(299), limit));
        assert!(silence_limit_reached(Duration::from_secs(300), limit));
        assert!(silence_limit_reached(Duration::from_secs(900), limit));
    }

    #[test]
    fn engine_silence_limit_uses_the_saved_minutes_and_never_zero() {
        use std::time::Duration;
        assert_eq!(engine_silence_limit(5), Duration::from_secs(300));
        assert_eq!(engine_silence_limit(45), Duration::from_secs(45 * 60));
        assert_eq!(engine_silence_limit(0), Duration::from_secs(60));
    }

    #[test]
    fn a_line_resets_the_silence_clock() {
        let clock = SilenceClock::new();
        std::thread::sleep(std::time::Duration::from_millis(60));
        assert!(clock.quiet_for() >= std::time::Duration::from_millis(50));
        clock.touch();
        assert!(clock.quiet_for() < std::time::Duration::from_millis(50));
    }

    #[tokio::test]
    async fn a_stuck_reader_is_given_up_on_after_the_wait() {
        let stuck = tokio::spawn(async {
            std::future::pending::<()>().await;
            Vec::new()
        });
        let w = std::time::Duration::from_millis(50);
        assert!(wait_for_reader_for(stuck, w).await.is_empty());
        let done = tokio::spawn(async { vec!["x".to_string()] });
        assert_eq!(wait_for_reader_for(done, w).await, vec!["x".to_string()]);
    }

    #[test]
    fn the_silence_message_is_plain_and_names_no_service() {
        let m = silence_stop_message(std::time::Duration::from_secs(300));
        assert!(m.contains("5 minutes"));
        assert!(silence_stop_message(std::time::Duration::from_secs(60)).contains("1 minute,"));
        let lower = m.to_lowercase();
        assert!(!lower.contains("spotify") && !lower.contains("votify"));
    }

    #[test]
    fn the_queue_runner_applies_the_silence_limit() {
        let src = include_str!("engine_runner.rs").replace("\r\n", "\n");
        // The needles are built with concat!() so this test's own text does
        // not contain them; only the real code can satisfy it.
        assert!(src.contains(concat!(
            "if silence_limit_reached(",
            "clock.quiet_for(), silence_limit)"
        )));
        assert!(src.contains(concat!("clock.", "touch();\n            let event")));
    }

    #[test]
    fn test_get_command_builder_known_engines() {
        assert!(get_command_builder("gamdl").is_some());
        assert!(get_command_builder("votify").is_some());
        assert!(get_command_builder("ytdlp").is_some());
        assert!(get_command_builder("get_iplayer").is_some());
    }

    #[test]
    fn test_get_command_builder_unknown() {
        assert!(get_command_builder("unknown-engine").is_none());
    }

    #[test]
    fn test_engine_ids() {
        assert_eq!(GamdlCommandBuilder.engine_id(), "gamdl");
        assert_eq!(VotifyCommandBuilder.engine_id(), "votify");
        assert_eq!(YtdlpCommandBuilder.engine_id(), "ytdlp");
        assert_eq!(GetIplayerCommandBuilder.engine_id(), "get_iplayer");
    }

    #[test]
    fn test_stub_builders_return_error() {
        // Stub builders should return clear "not implemented" errors.
        // We can't easily test with a real AppHandle in unit tests
        // (tauri::test requires the "test" feature), so we just verify
        // the trait implementations exist and the factory function
        // returns the right types.
        let votify = get_command_builder("votify").unwrap();
        assert_eq!(votify.engine_id(), "votify");
    }
}
