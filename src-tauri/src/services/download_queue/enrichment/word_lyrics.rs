// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Step 1b (MeedyaDL's own word-level lyrics lookup) and the GAMDL 4.0.2 word-lyrics pass, moved unchanged out of the task in `mod.rs` (#1209).

use super::*;

/// Step 1b: look up word-by-word lyrics and write them beside the primary files.
// Kept as moved from the old task body (move-only change, D-143), so the argument
// list and borrowed types are not reshaped here.
#[allow(
    clippy::ptr_arg,
    clippy::too_many_arguments,
    clippy::needless_borrow,
    clippy::too_many_lines
)]
pub(super) async fn step_1b(
    shared: &Shared<'_>,
    primary_files: &Vec<std::path::PathBuf>,
    fresh_files: &std::collections::HashSet<std::path::PathBuf>,
    primary_suffix: Option<&'static str>,
    set_label: &(impl Fn(&str, f32) + Sync),
) -> (super::super::lyrics_pass::Step1b, Vec<std::path::PathBuf>) {
    let Shared {
        app: enrich_app,
        dl_id: enrich_dl_id,
        urls: enrich_urls,
        settings: enrich_settings,
        shutdown: enrich_shutdown,
        album_metadata,
        ..
    } = *shared;
    // [moved: begin]
    // --- Step 1b: MeedyaDL's own word-level lyrics lookup ---
    // Runs before Step 1 tagging and before any file is
    // renamed. Writes word-by-word `.ttml` files beside
    // the primary download's tracks, matched by disc AND
    // track number (the old lookup matched the "01 "
    // name prefix, which missed `1-01 Title` names and
    // could pick the wrong disc).
    let lyrics_label = |label: &str| {
        set_label(label, ProgressStage::WordLyrics.weight());
    };
    let step_1b = super::lyrics_pass::run_step_1b(
        &enrich_app,
        &enrich_dl_id,
        &enrich_settings,
        album_metadata.as_ref(),
        &enrich_urls,
        &primary_files,
        &fresh_files,
        primary_suffix,
        &enrich_shutdown,
        &lyrics_label,
    )
    .await;
    // Music files Step 1b wrote a word-by-word `.ttml`
    // beside: the lyrics steps below work on them too.
    let step_1b_wrote = super::lyrics_pass::files_step_1b_wrote_beside(&step_1b, &primary_files);
    // [moved: end]
    (step_1b, step_1b_wrote)
}

/// The GAMDL 4.0.2 word-lyrics pass: fill in what Step 1b could not check.
// Kept as moved from the old task body (move-only change, D-143), so the argument
// list and borrowed types are not reshaped here.
#[allow(
    clippy::ptr_arg,
    clippy::too_many_arguments,
    clippy::needless_borrow,
    clippy::too_many_lines
)]
pub(super) async fn word_pass(
    shared: &Shared<'_>,
    enrich_primary_options: &GamdlOptions,
    enrich_primary_clean: bool,
    enrich_primary_version: &Option<String>,
    enrich_download_folder: &Option<String>,
    enrich_run_folder: &RunFolder,
    enrich_run_urls: &Vec<String>,
    enrich_attempt: &Attempt,
    step_1b: &super::super::lyrics_pass::Step1b,
    primary_files: &Vec<std::path::PathBuf>,
    is_library: bool,
    set_label: &impl Fn(&str, f32),
) {
    let Shared {
        app: enrich_app,
        dl_id: enrich_dl_id,
        urls: enrich_urls,
        settings: enrich_settings,
        shutdown: enrich_shutdown,
        queue: enrich_queue,
        album_dir,
        ..
    } = *shared;
    // The body below uses the version by value, as it did inside the task.
    let enrich_primary_version = enrich_primary_version.clone();
    // [moved: begin]
    // --- Step 1b (GAMDL 4.0.2+): fill in what Step 1b could not check ---
    // Only for tracks Step 1b could not ask about or
    // could not save, never for "Apple Music has none",
    // and not at all when nothing needs it. GAMDL skips
    // every track whose file exists and refreshes its
    // `.ttml`, so no music is downloaded again — which
    // is why it must run before any per-file rename.
    let pass_conditions = super::lyrics_pass::WordLyricsPassConditions {
        gamdl_can: gamdl_capabilities::supports(
            gamdl_capabilities::GamdlFeature::GamdlFourWordTimedLyricsFile,
        ),
        enhanced_lrc: enrich_settings.enhanced_lrc,
        lyrics_files_on: enrich_primary_options.no_synced_lyrics != Some(true),
        links_allow: super::lyrics_pass::links_allow_word_lyrics_pass(&enrich_urls),
        is_library,
        primary_clean: enrich_primary_clean,
        stopping: enrich_shutdown.is_triggered()
            || !enrich_queue
                .lock()
                .await
                .should_keep_running(&enrich_attempt),
        needed: super::lyrics_pass::needs_gamdl_fallback(&step_1b),
        same_gamdl_version: enrich_primary_version.is_some()
            && gamdl_capabilities::detected_version() == enrich_primary_version,
        download_folder_known: enrich_download_folder.is_some(),
    };
    if super::lyrics_pass::should_run_word_lyrics_pass(&pass_conditions) {
        // Checked right before the run: GAMDL would
        // download again any track whose file moved.
        if let (true, true) = (
            super::lyrics_pass::primary_files_unmoved(&primary_files),
            enrich_download_folder.is_some(),
        ) {
            set_label(
                "Adding word-level lyrics…",
                ProgressStage::WordLyrics.weight(),
            );
            let pass_options = super::lyrics_pass::plan_word_lyrics_pass(
                &enrich_primary_options,
                &enrich_run_folder,
            );
            super::lyrics_pass::run_word_lyrics_pass(
                &enrich_app,
                &enrich_attempt,
                &enrich_run_urls,
                &pass_options,
                &enrich_run_folder,
                &enrich_queue,
                &enrich_shutdown,
                &album_dir,
                &primary_files,
            )
            .await;
        } else {
            log::info!(
                "Word-level lyrics pass skipped for {enrich_dl_id}: a downloaded file has moved, so GAMDL would download it again"
            );
        }
    }
    // [moved: end]
}
