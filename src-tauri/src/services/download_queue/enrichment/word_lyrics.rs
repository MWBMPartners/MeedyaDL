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
