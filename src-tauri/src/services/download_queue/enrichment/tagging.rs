// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Step 1 (tagging the primary files) and the tagging of other album folders, moved unchanged out of the task in `mod.rs` (#1209).

use super::*;

/// Step 1: write the codec, source and Apple Music tags to the primary files.
// Kept as moved from the old task body (move-only change, D-143), so the argument
// list and borrowed types are not reshaped here.
#[allow(
    clippy::ptr_arg,
    clippy::too_many_arguments,
    clippy::needless_borrow,
    clippy::too_many_lines
)]
pub(super) async fn step_1(
    shared: &Shared<'_>,
    set_label: &impl Fn(&str, f32),
    fresh_files: &std::collections::HashSet<std::path::PathBuf>,
    codec: &Option<SongCodec>,
    download_albums: &super::super::metadata_tag_service::DownloadAlbums,
    enrich_native_priority: bool,
    primary_files: &Vec<std::path::PathBuf>,
    itunes_tracks: &mut Option<Vec<super::super::apple_music_api::ItunesTrackResult>>,
) -> (
    Vec<(std::path::PathBuf, SongCodec)>,
    Vec<std::path::PathBuf>,
    Vec<(std::path::PathBuf, usize)>,
) {
    let Shared {
        app: enrich_app,
        dl_id: enrich_dl_id,
        settings: enrich_settings,
        in_flight: enrich_in_flight,
        album_dir,
        album_metadata,
        ..
    } = *shared;
    // [moved: begin]
    // --- Step 1: Enriched metadata tagging ---
    // Tags the primary download's files. The renames
    // (advisory, format suffix) are deferred until every
    // lyrics step has run, so the lyrics files are built
    // beside the names GAMDL gave and then move with
    // their tracks.
    set_label(
        "Enriching metadata tags…",
        ProgressStage::WordLyrics.weight(),
    );
    emit_download_log(
        &enrich_app,
        &enrich_dl_id,
        "Enriching metadata (codec tags, source tags, channel detection, Apple Music API)…",
    );
    // Each album's last-updated date goes on this
    // download's own files only. With one album that is
    // every fresh file; with several, a file also needs
    // its song number to match one album before it gets
    // that album's date (#1444, #1446).
    let date_stamp_files = fresh_files.clone();
    let (file_codecs, album_matched_files, file_albums) = if let Some(ref codec) = codec {
        match super::metadata_tag_service::apply_enriched_metadata_tags(
            &enrich_app,
            &album_dir,
            codec,
            &download_albums,
            Some((&enrich_app, &enrich_dl_id)),
            enrich_native_priority,
            enrich_settings.content_advisory_in_filenames,
            Some(&primary_files),
            Some(&enrich_in_flight),
            &date_stamp_files,
            false,
            itunes_tracks.as_deref(),
        )
        .await
        {
            Ok(result) => {
                if result.itunes_count > 0 {
                    emit_download_log(
                        &enrich_app,
                        &enrich_dl_id,
                        &format!("iTunes API: enriched {} file(s) with supplementary metadata (country, disc count)", result.itunes_count),
                    );
                }
                let count = result.tagged_count;
                if count > 0 {
                    let api_note = if album_metadata.is_some() {
                        " (including Apple Music API metadata: ISRC, UPC, genre)"
                    } else {
                        " (Apple Music API metadata unavailable)"
                    };
                    log::info!("Enriched {count} file(s) with metadata for {enrich_dl_id}");
                    emit_download_log(
                        &enrich_app,
                        &enrich_dl_id,
                        &format!("Enriched {count} file(s) with metadata tags{api_note}"),
                    );
                }
                (
                    result.file_codecs,
                    result.album_matched_files,
                    result.file_albums,
                )
            }
            Err(e) => {
                log::debug!("Metadata enrichment failed for {enrich_dl_id}: {e}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Metadata enrichment failed: {e}"),
                );
                (Vec::new(), Vec::new(), Vec::new())
            }
        }
    } else {
        // No format to tag for: the iTunes details
        // still go in, on their own. The writes can wait
        // on a slow drive and on the app-wide write lock,
        // so they run on a blocking thread, held in the
        // in-flight tracker like the other writing jobs.
        if let Some(tracks) = itunes_tracks.take() {
            let itunes_dir = album_dir.clone();
            let count = super::lyrics_steps::run_blocking_held(&enrich_in_flight, move || {
                super::metadata_tag_service::apply_itunes_supplementary_tags(&itunes_dir, &tracks)
            })
            .await
            .unwrap_or(0);
            if count > 0 {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("iTunes API: enriched {count} file(s) with supplementary metadata (country, disc count)"),
                );
            }
        }
        (Vec::new(), Vec::new(), Vec::new())
    };
    // [moved: end]
    (file_codecs, album_matched_files, file_albums)
}
