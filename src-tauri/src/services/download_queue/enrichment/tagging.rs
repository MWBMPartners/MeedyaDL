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

/// Step 1 for the songs this download wrote into other album folders (#1446).
// Kept as moved from the old task body (move-only change, D-143), so the argument
// list and borrowed types are not reshaped here.
#[allow(
    clippy::ptr_arg,
    clippy::too_many_arguments,
    clippy::needless_borrow,
    clippy::too_many_lines
)]
pub(super) async fn other_folders(
    shared: &Shared<'_>,
    codec: &Option<SongCodec>,
    download_albums: &super::super::metadata_tag_service::DownloadAlbums,
    is_library: bool,
    other_album_refs: &Vec<(String, String)>,
    enrich_attempt: &Attempt,
    enrich_download_folder: &Option<String>,
    enrich_started_at: &String,
    enrich_primary_options: &GamdlOptions,
    enrich_primary_version: &Option<String>,
    enrich_music_before: &Option<Arc<std::collections::HashSet<std::path::PathBuf>>>,
    enrich_reported_paths: Vec<std::path::PathBuf>,
    enrich_native_priority: bool,
) -> Vec<std::path::PathBuf> {
    let Shared {
        app: enrich_app,
        dl_id: enrich_dl_id,
        settings: enrich_settings,
        shutdown: enrich_shutdown,
        queue: enrich_queue,
        in_flight: enrich_in_flight,
        album_dir,
        ..
    } = *shared;
    // [moved: begin]
    // --- Other album folders (#1446): Step 1 only ---
    // A download can write songs into more than one album
    // folder. This download's files in the folders other
    // than the main one get the same Step 1 tags (each
    // from its own album) and the date, and nothing else:
    // no renames, no lyrics steps, no advisory pass. They
    // are found from the paths the runs reported and,
    // for GAMDL 3.x (which reports none), one look through
    // the download folder for files written since the
    // download started — in both cases only files whose
    // own song number belongs to this download. Their
    // results never reach the main folder's lists below.
    let mut other_album_dirs: Vec<std::path::PathBuf> = Vec::new();
    let spans_several_albums =
        !is_library && (download_albums.albums.len() > 1 || !other_album_refs.is_empty());
    let cancelled_now = enrich_shutdown.is_triggered()
        || !enrich_queue
            .lock()
            .await
            .should_keep_running(&enrich_attempt);
    if spans_several_albums && !cancelled_now {
        if let (Some(codec), Some(root)) = (codec.as_ref(), enrich_download_folder.as_deref()) {
            let root = std::path::PathBuf::from(root);
            let started: Option<std::time::SystemTime> =
                crate::utils::time_compat::parse_rfc3339(&enrich_started_at)
                    .map(std::time::SystemTime::from);
            // Only GAMDL can rewrite an existing file,
            // and only with overwrite on.
            let run_overwrote = enrich_primary_options.overwrite == Some(true);
            // Only files THIS run wrote are ever touched
            // here: not in the list taken before the run,
            // or modified since it started. A file GAMDL
            // skipped as already there is never one.
            let walked =
                if super::lyrics_pass::needs_fresh_walk(enrich_primary_version.as_deref(), true) {
                    super::lyrics_pass::walk_fresh_m4a_stoppable(
                        &root,
                        enrich_music_before.clone(),
                        started,
                        run_overwrote,
                        &enrich_queue,
                        &enrich_attempt,
                        &enrich_shutdown,
                    )
                    .await
                } else {
                    Some(Vec::new())
                };
            // `None`: the look-through was stopped.
            if let Some(walked) = walked {
                // Only albums actually looked up count.
                let song_ids = super::lyrics_pass::download_song_ids(&download_albums.albums);
                let main_dir = std::path::PathBuf::from(&album_dir);
                let reported = enrich_reported_paths.clone();
                let find_root = root.clone();
                let before = enrich_music_before.clone();
                let (by_folder, left_out) = tokio::task::spawn_blocking(move || {
                    super::lyrics_pass::other_album_files(
                        &main_dir,
                        &find_root,
                        &reported,
                        &walked,
                        before.as_deref(),
                        started,
                        run_overwrote,
                        &song_ids,
                        super::metadata_tag_service::song_id_of_path,
                    )
                })
                .await
                .unwrap_or_default();
                let other_files: Vec<std::path::PathBuf> =
                    by_folder.values().flatten().cloned().collect();
                if !other_files.is_empty() && !enrich_shutdown.is_triggered() {
                    // Every file here was written by this
                    // run, so each may get the date.
                    let other_fresh: std::collections::HashSet<std::path::PathBuf> =
                        other_files.iter().cloned().collect();
                    // `Some(&other_files)`: only these files
                    // are tagged and nothing is renamed. The
                    // per-file lock and the in-flight hold
                    // are taken inside. `true`: no line per
                    // unmatched file (one summary below).
                    match super::metadata_tag_service::apply_enriched_metadata_tags(
                        &enrich_app,
                        &root.to_string_lossy(),
                        codec,
                        &download_albums,
                        Some((&enrich_app, &enrich_dl_id)),
                        enrich_native_priority,
                        enrich_settings.content_advisory_in_filenames,
                        Some(&other_files),
                        Some(&enrich_in_flight),
                        &other_fresh,
                        true,
                        None,
                    )
                    .await
                    {
                        Ok(result) => {
                            emit_download_log(
                                &enrich_app,
                                &enrich_dl_id,
                                &format!(
                                    "Tagged {} song(s) in {} other album folder(s) of this download.",
                                    result.tagged_count,
                                    by_folder.len()
                                ),
                            );
                            let unmatched =
                                result.tagged_count.saturating_sub(result.file_albums.len());
                            if unmatched > 0 {
                                emit_download_log(
                                    &enrich_app,
                                    &enrich_dl_id,
                                    &format!(
                                        "{unmatched} song(s) in other album folders could not be matched to one album, so they got no album details."
                                    ),
                                );
                            }
                            if left_out {
                                emit_download_log(
                                    &enrich_app,
                                    &enrich_dl_id,
                                    &format!(
                                        "Only the first {} songs in other album folders were tagged; the rest were left as they are.",
                                        super::lyrics_pass::MAX_OTHER_FOLDER_FILES
                                    ),
                                );
                            }
                            // Only the folders are used from
                            // here: the pass's file lists are
                            // dropped on purpose.
                            other_album_dirs = by_folder.keys().cloned().collect();
                        }
                        Err(e) => {
                            log::debug!(
                                "Tagging other album folders failed for {enrich_dl_id}: {e}"
                            );
                        }
                    }
                }
            }
        }
    }
    drop(enrich_reported_paths);
    // [moved: end]
    other_album_dirs
}
