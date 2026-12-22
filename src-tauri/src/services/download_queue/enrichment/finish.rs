// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// The manifest write and the last stage records, moved unchanged out of the task in `mod.rs` (#1209).

use super::*;

/// Write the album's manifest, then the last stage records (song.link and every earlier stage).
// Kept as moved from the old task body (move-only change, D-143), so the argument
// list and borrowed types are not reshaped here.
#[allow(
    clippy::ptr_arg,
    clippy::too_many_arguments,
    clippy::needless_borrow,
    clippy::too_many_lines
)]
pub(super) fn write_manifest_and_record(
    shared: &Shared<'_>,
    set_label: &impl Fn(&str, f32),
    enrich_started_at: &String,
    cross_platform_urls: Option<std::collections::BTreeMap<String, String>>,
    manifest_primary_id: &Option<String>,
    manifest_companion_tiers: Option<Vec<Vec<String>>>,
    songlink_failed: bool,
    songlink_links_found: bool,
    stage_log: &crate::services::enrichment_record::SharedStageLog,
) {
    let Shared {
        app: enrich_app,
        dl_id: enrich_dl_id,
        manifest_urls: enrich_urls,
        settings: enrich_settings,
        album_dir,
        album_metadata,
        ..
    } = *shared;
    // [moved: begin]
    // Write/update manifest.meedyadl in the album folder.
    // Records the source URL and per-track metadata so users
    // can re-download by importing the manifest file.
    set_label(
        "Writing download manifest…",
        ProgressStage::Finalising.weight(),
    );
    // The primary codec's registry ID and the planned
    // companion tiers (#766) were worked out when
    // enrichment began (see `manifest_primary_id`).
    write_manifest(
        &album_dir,
        &enrich_urls,
        album_metadata.as_ref(),
        &enrich_settings,
        &enrich_started_at,
        cross_platform_urls,
        manifest_primary_id.as_deref(),
        manifest_companion_tiers,
    );
    // The last records: song.link, and every earlier
    // stage again, so the manifest just written (which
    // keeps the records saved before) is complete.
    {
        use crate::services::enrichment_gaps::EnrichmentStage as Stage;
        use crate::services::enrichment_record::Outcome;
        let mut log = stage_log.lock().unwrap_or_else(|e| e.into_inner());
        if enrich_settings.odesli_lookup_enabled {
            log.record_whole(
                Stage::SongLinks,
                if songlink_failed {
                    Outcome::Failed
                } else if songlink_links_found {
                    Outcome::Done
                } else {
                    Outcome::NothingAvailable
                },
            );
        }
        record_stages(
            &album_dir,
            &enrich_urls,
            manifest_primary_id.as_deref(),
            &log,
        );
    }
    emit_download_log(
        &enrich_app,
        &enrich_dl_id,
        "Download manifest saved to album folder",
    );
    // [moved: end]
}
