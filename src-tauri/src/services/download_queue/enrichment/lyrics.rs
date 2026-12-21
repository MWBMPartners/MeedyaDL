// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// The lyrics steps (Steps 2 to 2g), moved unchanged out of the task in
// `mod.rs` (#1209). The checks for "is the app shutting down" between them
// stay in the task, where they can end it.

use super::*;

/// Steps 2 to 2f: Enhanced LRC, the lyrics fallback, WebVTT, rich SRT,
/// embedded subtitles and ASS.
// Kept as moved from the old task body (move-only change, D-143), so the argument
// list and borrowed types are not reshaped here.
#[allow(clippy::ptr_arg, clippy::too_many_arguments, clippy::needless_borrow)]
pub(super) async fn steps_2_to_2f(
    enrich_app: &AppHandle,
    enrich_dl_id: &String,
    enrich_run_urls: &Vec<String>,
    enrich_settings: &AppSettings,
    enrich_shutdown: &ShutdownSignal,
    enrich_primary_options: &GamdlOptions,
    enrich_run_folder: &RunFolder,
    enrich_in_flight: &super::super::lyrics_steps::InFlightWrites,
    lyrics_targets: &Vec<std::path::PathBuf>,
    set_label: &impl Fn(&str, f32),
    album_context: &impl Fn() -> String,
) {
    // The body below uses the id by value, as it did inside the task.
    let enrich_dl_id = enrich_dl_id.clone();
    // A closure below takes a switch out of the settings by move, which needs
    // the settings to be owned here, as they were inside the task.
    let enrich_settings = enrich_settings.clone();
    // [moved: begin]
    // `pending_main_lyrics` has held these files since
    // they were known (above); it is cleared after
    // Step 2g, before the renames.
    set_label(
        "Converting lyrics (Enhanced LRC)…",
        ProgressStage::LyricsConversion.weight(),
    );
    emit_download_log(
        &enrich_app,
        &enrich_dl_id,
        &format!("▶ Lyrics processing started{}", album_context()),
    );
    // --- Step 2: Enhanced LRC conversion (opt-in, default on) ---
    // When enabled, converts TTML sidecar files to Enhanced LRC
    // with word-by-word timestamps. Saves a `.lrc` sidecar file
    // and embeds the Enhanced LRC in M4A/M4V metadata.
    // Falls back to standard line-level LRC for songs without
    // word-level timing in their TTML.
    if enrich_settings.enhanced_lrc {
        set_label(
            "Generating Enhanced LRC…",
            ProgressStage::LyricsConversion.weight(),
        );
        emit_download_log(
            &enrich_app,
            &enrich_dl_id,
            "Converting TTML lyrics to Enhanced LRC (word-by-word sync)…",
        );
        // Offload Enhanced LRC processing to a blocking thread.
        // The function is pure sync I/O (std::fs + mp4ameta Tag)
        // that would starve tokio on slow FUSE mounts.
        let lrc_files = lyrics_targets.clone();
        match super::lyrics_steps::run_blocking_held(&enrich_in_flight, move || {
            super::lyrics_steps::enhanced_lrc_for_files(
                &lrc_files,
                enrich_settings.keep_lyrics_sidecar,
            )
        })
        .await
        .unwrap_or_else(|e| Err(format!("LRC task panicked: {e}")))
        {
            Ok(count) if count > 0 => {
                log::info!("Enhanced LRC generated for {count} file(s) for {enrich_dl_id}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Enhanced LRC generated for {count} file(s)"),
                );
            }
            Ok(_) => {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    "No TTML lyrics files found for Enhanced LRC conversion",
                );
            }
            Err(e) => {
                log::debug!("Enhanced LRC conversion skipped for {enrich_dl_id}: {e}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Enhanced LRC conversion skipped: {e}"),
                );
            }
        }
    }

    // --- Step 2b: Lyrics format fallback ---
    // If the primary lyrics format (TTML when Enhanced LRC is
    // active) didn't produce lyrics for all tracks, retry with
    // fallback formats. Audio: TTML → LRC → SRT.
    // Video: TTML → SRT → LRC. The chain stops as soon as
    // lyrics coverage matches the number of media files.
    tokio::task::yield_now().await;
    if enrich_settings.lyrics_fallback_enabled
        && !enrich_settings.no_synced_lyrics
        && !enrich_shutdown.is_triggered()
    {
        run_lyrics_fallback(
            &enrich_app,
            &enrich_dl_id,
            &lyrics_targets,
            &enrich_run_urls,
            &enrich_settings,
            &enrich_primary_options,
            &enrich_run_folder,
        )
        .await;
    }

    // --- Step 2c: WebVTT subtitle generation (opt-in) ---
    // When enabled, converts existing lyrics sidecars (TTML, SRT,
    // or LRC) to WebVTT (.vtt) format for web video player
    // compatibility. Source priority: TTML → SRT → LRC.
    // Runs after lyrics fallback so all available sources are present.
    tokio::task::yield_now().await;
    if enrich_settings.generate_webvtt
        && enrich_settings.keep_lyrics_sidecar
        && !enrich_shutdown.is_triggered()
    {
        set_label(
            "Generating WebVTT subtitles…",
            ProgressStage::LyricsConversion.weight(),
        );
        emit_download_log(&enrich_app, &enrich_dl_id, "Generating WebVTT subtitles…");
        let vtt_files = lyrics_targets.clone();
        match super::lyrics_steps::run_blocking_held(&enrich_in_flight, move || {
            super::lyrics_steps::webvtt_for_files(&vtt_files)
        })
        .await
        .unwrap_or_else(|e| Err(format!("VTT task panicked: {e}")))
        {
            Ok(count) if count > 0 => {
                log::info!("Generated {count} WebVTT file(s) for {enrich_dl_id}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Generated {count} WebVTT subtitle(s)"),
                );
            }
            Ok(_) => {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    "No lyrics files found for WebVTT conversion",
                );
            }
            Err(e) => {
                log::debug!("WebVTT generation skipped for {enrich_dl_id}: {e}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("WebVTT generation skipped: {e}"),
                );
            }
        }
    }

    // --- Step 2d: Rich SRT generation (opt-in, default on) ---
    // When enabled, converts TTML files to format-rich SRT with
    // styling tags (bold, italic, underline, colour). If a plain
    // SRT already exists (from GAMDL or lyrics fallback), the
    // rich SRT replaces it since TTML has richer data.
    tokio::task::yield_now().await;
    if enrich_settings.generate_rich_srt
        && enrich_settings.keep_lyrics_sidecar
        && !enrich_shutdown.is_triggered()
    {
        set_label(
            "Generating Rich SRT…",
            ProgressStage::LyricsConversion.weight(),
        );
        emit_download_log(
            &enrich_app,
            &enrich_dl_id,
            "Generating rich SRT subtitles from TTML…",
        );
        let srt_files = lyrics_targets.clone();
        match super::lyrics_steps::run_blocking_held(&enrich_in_flight, move || {
            super::lyrics_steps::rich_srt_for_files(&srt_files)
        })
        .await
        .unwrap_or_else(|e| Err(format!("Rich SRT task panicked: {e}")))
        {
            Ok(count) if count > 0 => {
                log::info!("Generated {count} rich SRT file(s) for {enrich_dl_id}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Generated {count} rich SRT subtitle(s)"),
                );
            }
            Ok(_) => {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    "No TTML files found for rich SRT generation",
                );
            }
            Err(e) => {
                log::debug!("Rich SRT generation skipped for {enrich_dl_id}: {e}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Rich SRT generation skipped: {e}"),
                );
            }
        }
    }

    // --- Step 2e: Subtitle embedding (opt-in) ---
    // When enabled, embeds SRT and WebVTT sidecar content into
    // MP4/M4A/M4V containers as freeform atoms.
    tokio::task::yield_now().await;
    if enrich_settings.embed_subtitles && !enrich_shutdown.is_triggered() {
        set_label(
            "Embedding subtitle sidecars…",
            ProgressStage::LyricsConversion.weight(),
        );
        emit_download_log(
            &enrich_app,
            &enrich_dl_id,
            "Embedding subtitles in media files…",
        );
        let embed_files = lyrics_targets.clone();
        match super::lyrics_steps::run_blocking_held(&enrich_in_flight, move || {
            super::lyrics_steps::embed_subtitles_for_files(&embed_files)
        })
        .await
        .unwrap_or_else(|e| Err(format!("Subtitle embed task panicked: {e}")))
        {
            Ok(count) if count > 0 => {
                log::info!("Embedded subtitles in {count} file(s) for {enrich_dl_id}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Embedded subtitles in {count} file(s)"),
                );
            }
            Ok(_) => {}
            Err(e) => {
                log::debug!("Subtitle embedding skipped for {enrich_dl_id}: {e}");
            }
        }
    }

    // --- Step 2f: ASS subtitle generation (opt-in) ---
    // When enabled, generates ASS (Advanced SubStation Alpha)
    // subtitle files from TTML or WebVTT with rich styling
    // (colours, bold, italic, positioning, background vocals).
    tokio::task::yield_now().await;
    if enrich_settings.generate_ass
        && enrich_settings.keep_lyrics_sidecar
        && !enrich_shutdown.is_triggered()
    {
        set_label(
            "Generating ASS subtitles…",
            ProgressStage::LyricsConversion.weight(),
        );
        emit_download_log(&enrich_app, &enrich_dl_id, "Generating ASS subtitles…");
        let ass_files = lyrics_targets.clone();
        match super::lyrics_steps::run_blocking_held(&enrich_in_flight, move || {
            super::lyrics_steps::ass_for_files(&ass_files)
        })
        .await
        .unwrap_or_else(|e| Err(format!("ASS task panicked: {e}")))
        {
            Ok(count) if count > 0 => {
                log::info!("Generated {count} ASS file(s) for {enrich_dl_id}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Generated {count} ASS subtitle(s)"),
                );
            }
            Ok(_) => {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    "No source files found for ASS generation",
                );
            }
            Err(e) => {
                log::debug!("ASS generation skipped for {enrich_dl_id}: {e}");
            }
        }
    }
    // [moved: end]
}

/// Step 2g, and clearing the list of main files whose lyrics were still
/// unfinished (every lyrics step has now run).
// Kept as moved from the old task body (move-only change, D-143).
#[allow(clippy::ptr_arg, clippy::too_many_arguments, clippy::needless_borrow)]
pub(super) async fn step_2g(
    enrich_app: &AppHandle,
    enrich_dl_id: &String,
    enrich_settings: &AppSettings,
    enrich_shutdown: &ShutdownSignal,
    enrich_in_flight: &super::super::lyrics_steps::InFlightWrites,
    enrich_pending_main: &Arc<StdMutex<Option<Vec<std::path::PathBuf>>>>,
    album_metadata: &Option<super::super::apple_music_api::AlbumMetadata>,
    lyrics_targets: &Vec<std::path::PathBuf>,
    set_label: &impl Fn(&str, f32),
) {
    // The body below uses the id by value, as it did inside the task.
    let enrich_dl_id = enrich_dl_id.clone();
    // [moved: begin]
    // --- Step 2g: Lyricsfile (.lyrics) generation (opt-in, #596) ---
    // When enabled, converts the TTML sidecar GAMDL emitted
    // into a Lyricsfile YAML sidecar via the shared
    // `meedya_lyrics::Lyricsfile::from_ttml` upstream crate
    // (MeedyaSuite-core#34). Preserves Apple Music's
    // word-level timing in a vendor-neutral format that
    // LRCGET + LRCLIB consume directly. Default off — the
    // format is officially experimental per LRCGET 2.0
    // release notes.
    if enrich_settings.generate_lyricsfile
        && enrich_settings.keep_lyrics_sidecar
        && !enrich_shutdown.is_triggered()
    {
        set_label(
            "Generating Lyricsfile (.lyrics) sidecars…",
            ProgressStage::LyricsConversion.weight(),
        );
        emit_download_log(
            &enrich_app,
            &enrich_dl_id,
            "Generating Lyricsfile (.lyrics) sidecars…",
        );
        let lf_files = lyrics_targets.clone();
        let lf_default_title = album_metadata
            .as_ref()
            .and_then(|m| m.tracks.first())
            .map(|t| t.name.clone())
            .unwrap_or_else(|| "Untitled".to_string());
        let lf_default_artist = album_metadata
            .as_ref()
            .and_then(|m| m.artist_name.clone())
            .unwrap_or_else(|| "Unknown Artist".to_string());
        match super::lyrics_steps::run_blocking_held(&enrich_in_flight, move || {
            super::lyrics_steps::lyricsfile_for_files(
                &lf_files,
                &lf_default_title,
                &lf_default_artist,
            )
        })
        .await
        .unwrap_or_else(|e| Err(format!("Lyricsfile task panicked: {e}")))
        {
            Ok(count) if count > 0 => {
                log::info!("Generated {count} Lyricsfile sidecar(s) for {enrich_dl_id}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Generated {count} Lyricsfile (.lyrics) sidecar(s)"),
                );
            }
            Ok(_) => {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    "No TTML sources found for Lyricsfile generation",
                );
            }
            Err(e) => {
                log::debug!("Lyricsfile generation skipped for {enrich_dl_id}: {e}");
            }
        }
    }

    // Every lyrics step has run: nothing is left for the
    // extra-copy task to finish. Cleared BEFORE the
    // renames, so the paths it held are never stale.
    if let Ok(mut pending) = enrich_pending_main.lock() {
        *pending = None;
    }
    // [moved: end]
}
