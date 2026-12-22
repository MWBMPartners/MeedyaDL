// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Steps 4, 5 and the MusicBrainz lookup (AcoustID, ReplayGain, MusicBrainz), which run together, moved unchanged out of the task in `mod.rs` (#1209).

use super::*;

/// Steps 4, 5 and 6b's lookup: AcoustID, ReplayGain and the MusicBrainz lookup, started together.
// Kept as moved from the old task body (move-only change, D-143), so the argument
// list and borrowed types are not reshaped here.
#[allow(
    clippy::ptr_arg,
    clippy::too_many_arguments,
    clippy::needless_borrow,
    clippy::too_many_lines
)]
pub(super) async fn parallel_lookups(
    shared: &Shared<'_>,
    enrich_mv_override: Option<bool>,
    is_song_link: bool,
    this_download_paths: &Vec<std::path::PathBuf>,
    stage_log: &crate::services::enrichment_record::SharedStageLog,
    set_label: &(impl Fn(&str, f32) + Sync),
    album_context: &(impl Fn() -> String + Sync),
) -> (
    bool,
    Option<Vec<crate::services::musicbrainz_service::MusicVideoUrl>>,
    Arc<crate::utils::file_locks::FileWriteLocks>,
) {
    let Shared {
        app: enrich_app,
        dl_id: enrich_dl_id,
        urls: enrich_urls,
        settings: enrich_settings,
        shutdown: enrich_shutdown,
        in_flight: enrich_in_flight,
        album_dir,
        album_metadata,
        ..
    } = *shared;
    // [moved: begin]
    // --- Steps 4 + 5 + 6b lookup: AcoustID + ReplayGain + MusicBrainz lookup (all three together) ---
    //
    // These three stages have independent I/O domains:
    //   - AcoustID:    chromaprint fingerprint (CPU/I/O) →
    //                  acoustid.org HTTP lookup → freeform-atom
    //                  write via mp4ameta.
    //   - ReplayGain:  FFmpeg ebur128 loudness analysis (CPU/I/O) →
    //                  freeform-atom write via mp4ameta.
    //   - MusicBrainz: musicbrainz.org HTTP lookup, rate-limited
    //                  at 1.1 sec/req. No audio file writes.
    //
    // All three are started together via `tokio::join!` below
    // (see `acoustid_task` / `musicbrainz_lookup_task` /
    // `replaygain_task`), which saves up to two stages' worth of
    // wall-clock time on heavy albums where all are enabled
    // (#779). For the user-reported 19-track live album, the
    // dominant per-track cost was ReplayGain + AcoustID running
    // one after the other; this fix overlaps them so neither has
    // to wait for the other.
    //
    // AcoustID and ReplayGain both rewrite the SAME M4A files, so
    // running them at the same time on their own would race —
    // two saves of one file at the same time would lose each
    // other's changes even though they're setting different
    // atoms. What actually makes this safe is a per-file lock
    // (`enrich_file_locks`, built a little further down and
    // explained where it's used) that makes each file's
    // read-modify-write a single uninterrupted step. So only the
    // slow analysis work (fingerprinting, loudness measurement)
    // truly overlaps — the moment either stage needs to write a
    // given file, it waits its turn for that one file's lock.
    // Do not "restore" a sequential ordering here to avoid the
    // race — the lock is what prevents it, and removing the lock
    // instead of the concurrency would bring the race back.
    //
    // The MusicBrainz video DOWNLOADS (separate GAMDL processes
    // per video) are kept after Step 6 (MV companion via Apple
    // Music API) so the per-video downloader sees the full set
    // of discovered MV URLs in one pass.

    // Pre-resolve mv_companion_enabled here so both the parallel
    // pair AND the sequential MV/MusicBrainz-download stages
    // below can share the same value. Originally lived in Step 6.
    let mv_companion_enabled = enrich_mv_override.unwrap_or(enrich_settings.music_video_companion);

    // Pre-compute the MusicBrainz lookup inputs once so the
    // async block doesn't re-borrow nested Option chains.
    let run_musicbrainz_lookup = (enrich_settings.musicbrainz_lookup || mv_companion_enabled)
        && !enrich_shutdown.is_triggered();
    // Built as `TrackLookupInfo` (not the legacy
    // `(song_id, isrc)` pair) so the lookup task
    // below can drive the full T1-T3 + S1/S2 chain
    // (`lookup_videos_for_tracks_enhanced`,
    // Tranche E migration off the now-deleted
    // legacy compat wrapper — m2). `artist` is the
    // per-track artist with an
    // album-artist fallback (M2a) — using the album
    // artist alone would reject every genuine S1
    // match on a compilation/various-artists album,
    // where per-track artists legitimately differ
    // from the album artist. `apple_music_url` (T1)
    // and `musicbrainz_recording_id` (T3) stay
    // `None` here — both tiers remain latent until a
    // caller threads those identifiers through,
    // unchanged by this migration.
    let mb_isrc_tracks: Option<Vec<super::musicbrainz_service::TrackLookupInfo>> =
        if run_musicbrainz_lookup {
            album_metadata.as_ref().map(|metadata| {
                // A song link looks up that song only,
                // never the whole album (#1210).
                let requested_songs = super::apple_music_api::requested_song_ids(&enrich_urls);
                metadata
                    .tracks
                    .iter()
                    .filter(|t| {
                        super::lyrics_pass::track_is_requested(
                            requested_songs.as_deref(),
                            &t.song_id,
                        )
                    })
                    .map(|t| super::musicbrainz_service::TrackLookupInfo {
                        song_id: t.song_id.clone(),
                        apple_music_url: None,
                        isrc: t.isrc.clone(),
                        musicbrainz_recording_id: None,
                        artist: t
                            .artist_name
                            .clone()
                            .or_else(|| metadata.artist_name.clone()),
                        title: Some(t.name.clone()),
                    })
                    .collect()
            })
        } else {
            None
        };
    // S2's once-per-album URL search input (§0.2
    // M3/m4) — the queue item's own Apple Music URL,
    // mirroring the `enrich_urls.first()` idiom used
    // for the Odesli cross-platform lookup below.
    // `AlbumLookupContext::search_fallback` is the
    // Tranche F kill switch: `false` makes S1/S2
    // completely inert, bit-for-bit identical to
    // today's T1/T2/T3-only chain.
    let mb_album_ctx = super::musicbrainz_service::AlbumLookupContext {
        album_url: enrich_urls.first().cloned(),
        search_fallback: enrich_settings.musicbrainz_search_fallback,
    };

    set_label(
        "AcoustID + MusicBrainz lookup + ReplayGain (parallel)…",
        ProgressStage::AcoustId.weight(),
    );
    emit_download_log(
        &enrich_app,
        &enrich_dl_id,
        &format!(
            "▶ AcoustID + MusicBrainz lookup + ReplayGain started in parallel{}",
            album_context()
        ),
    );

    // Per-file write-coordination map (#779 Option 2).
    // AcoustID and ReplayGain both write freeform
    // atoms to the SAME M4A files
    // (`utils::tag_save`). The locks
    // serialise their writes at the granularity of a
    // single file so the slow per-file analyses
    // (chromaprint, FFmpeg ebur128) can run truly in
    // parallel without racing on the tag-write
    // critical section. MusicBrainz doesn't touch
    // audio files at all, so it never contends.
    //
    // This is the ONE app-wide lock map, not a map made for
    // this download: the failure path's extra copies, the
    // next queued item and actions such as a Library
    // re-download can all be writing the same files.
    let enrich_file_locks = crate::utils::file_locks::global().clone();
    // A song link changes this download's files only,
    // never the whole folder (#1210); an album link
    // keeps the folder-wide pass.
    let song_link_files: Option<Vec<std::path::PathBuf>> =
        is_song_link.then(|| this_download_paths.clone());
    let acoustid_file_locks = enrich_file_locks.clone();
    let replaygain_file_locks = enrich_file_locks.clone();

    // --- AcoustID async block (Step 4, opt-in) ---
    // Generates Chromaprint fingerprints via the embedded
    // rusty-chromaprint library and looks up AcoustID
    // identifiers from acoustid.org. API key resolution
    // priority: user override → compile-time embedded key → none.
    let acoustid_task = async {
        if !enrich_settings.acoustid_enabled {
            return;
        }
        let Some(api_key) =
            super::acoustid_service::resolve_api_key(&enrich_settings.acoustid_api_key)
        else {
            emit_download_log(
                &enrich_app,
                &enrich_dl_id,
                "AcoustID skipped: no API key available",
            );
            return;
        };
        emit_download_log(
            &enrich_app,
            &enrich_dl_id,
            "Running AcoustID fingerprinting…",
        );
        let scope_files: Vec<std::path::PathBuf> = song_link_files
            .clone()
            .unwrap_or_else(|| super::metadata_tag_service::collect_m4a_files(&album_dir));
        let acoustid_result = super::acoustid_service::process_acoustid_for_scope(
            &album_dir,
            song_link_files.as_deref(),
            &api_key,
            // Per-track caption update (#574). Both
            // AcoustID and ReplayGain now race to
            // update the caption (they run in
            // parallel post #779 Option 2). User
            // sees whichever stage updated last —
            // still better than the previous static
            // label, and both labels name the stage
            // so the caption is always meaningful.
            |current, total| {
                set_label(
                    &format!("AcoustID fingerprinting: track {current} of {total}"),
                    ProgressStage::AcoustId.weight(),
                );
            },
            Some(&acoustid_file_locks),
            Some(&enrich_in_flight),
        )
        .await;
        stage_log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record_counted(
                crate::services::enrichment_gaps::EnrichmentStage::AcoustId,
                &scope_files,
                acoustid_result.as_ref().ok().copied(),
            );
        match acoustid_result {
            Ok(count) if count > 0 => {
                log::info!("AcoustID tagged {count} file(s) for {enrich_dl_id}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("AcoustID tagged {count} file(s)"),
                );
            }
            Ok(_) => {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    "AcoustID: no matches found for any files",
                );
            }
            Err(e) => {
                log::debug!("AcoustID skipped for {enrich_dl_id}: {e}");
                emit_download_log(&enrich_app, &enrich_dl_id, &format!("AcoustID failed: {e}"));
            }
        }
    };

    // --- MusicBrainz lookup async block (Step 6b lookup, opt-in) ---
    // Returns Option<Vec<MusicVideoUrl>> with the discovered
    // video URLs. The actual GAMDL download of any Apple Music
    // videos is deferred to a sequential step BELOW Step 5/6
    // so it doesn't race with the per-track audio file writes.
    let musicbrainz_lookup_task = async {
        let lookup_tracks = mb_isrc_tracks?;
        if lookup_tracks.is_empty() {
            return None;
        }
        emit_download_log(
            &enrich_app,
            &enrich_dl_id,
            &format!(
                "MusicBrainz: looking up {} track(s) via ISRC…",
                lookup_tracks.len()
            ),
        );
        // Tranche E: migrated off the deleted
        // legacy compat wrapper (m2 — this was its
        // only caller) onto the enhanced T1-T3 +
        // S1/S2 chain directly.
        match super::musicbrainz_service::lookup_videos_for_tracks_enhanced(
            &enrich_app,
            &enrich_dl_id,
            &lookup_tracks,
            &mb_album_ctx,
        )
        .await
        {
            Ok(videos) if !videos.is_empty() => {
                stage_log
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .record_whole(
                        crate::services::enrichment_gaps::EnrichmentStage::MusicBrainz,
                        crate::services::enrichment_record::Outcome::Done,
                    );
                // Log all discovered platform URLs for future reference
                for video in &videos {
                    log::info!(
                        "MusicBrainz video for {}: {} → {}",
                        enrich_dl_id,
                        video.platform,
                        video.url,
                    );
                }
                let am_count = videos
                    .iter()
                    .filter(|v| v.platform == "apple_music")
                    .count();
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!(
                        "MusicBrainz: found {} video(s) ({} on Apple Music)",
                        videos.len(),
                        am_count,
                    ),
                );
                Some(videos)
            }
            Ok(_) => {
                stage_log
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .record_whole(
                        crate::services::enrichment_gaps::EnrichmentStage::MusicBrainz,
                        crate::services::enrichment_record::Outcome::NothingAvailable,
                    );
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    "MusicBrainz: no music videos found",
                );
                None
            }
            Err(e) => {
                // Structurally unreachable today (m3):
                // `lookup_videos_for_tracks_enhanced`
                // handles every per-tier error
                // internally (verbose-logged, tier
                // falls through) and always returns
                // `Ok`. Retained as defensive
                // belt-and-braces in case a future
                // change to the fn's error contract
                // reintroduces an `Err` path.
                stage_log
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .record_whole(
                        crate::services::enrichment_gaps::EnrichmentStage::MusicBrainz,
                        crate::services::enrichment_record::Outcome::Failed,
                    );
                log::debug!("MusicBrainz lookup failed for {enrich_dl_id}: {e}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("MusicBrainz lookup failed: {e}"),
                );
                None
            }
        }
    };

    // --- ReplayGain async block (Step 5, opt-in) ---
    // Started with the other lookups by the `tokio::join!` below (#779 Option 2) so
    // its per-file FFmpeg ebur128 decode overlaps
    // with AcoustID's chromaprint + API work. The
    // tag-write race against AcoustID is prevented
    // by `enrich_file_locks` — both stages acquire
    // the per-file lock before mp4ameta touches the
    // file. The slow analysis (which is what
    // actually takes 5-10 sec/track on long-form
    // audio) runs without holding the lock.
    let replaygain_task = async {
        if !enrich_settings.replaygain_enabled {
            return;
        }
        emit_download_log(
            &enrich_app,
            &enrich_dl_id,
            &format!(
                "Analysing loudness (ReplayGain, ref={:.1} LUFS, clipping prevention={}, album gain={})…",
                enrich_settings.replaygain_reference_level,
                if enrich_settings.replaygain_prevent_clipping { "on" } else { "off" },
                if enrich_settings.replaygain_album_gain { "on" } else { "off" }
            ),
        );
        let scope_files: Vec<std::path::PathBuf> = song_link_files
            .clone()
            .unwrap_or_else(|| super::metadata_tag_service::collect_m4a_files(&album_dir));
        let replaygain_result = super::replaygain_service::process_replaygain_for_scope(
            &enrich_app,
            &album_dir,
            song_link_files.as_deref(),
            enrich_settings.replaygain_reference_level,
            enrich_settings.replaygain_prevent_clipping,
            // One song says nothing about the album's
            // loudness: track gain only (#1210).
            enrich_settings.replaygain_album_gain && !is_song_link,
            |current, total| {
                set_label(
                    &format!("ReplayGain analysis: track {current} of {total}"),
                    ProgressStage::ReplayGain.weight(),
                );
            },
            Some(&replaygain_file_locks),
            Some(&enrich_in_flight),
        )
        .await;
        stage_log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record_counted(
                crate::services::enrichment_gaps::EnrichmentStage::ReplayGain,
                &scope_files,
                replaygain_result.as_ref().ok().copied(),
            );
        match replaygain_result {
            Ok(count) if count > 0 => {
                log::info!("ReplayGain analysed {count} file(s) for {enrich_dl_id}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("ReplayGain analysed {count} file(s)"),
                );
            }
            Ok(_) => {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    "ReplayGain: no audio files to analyse",
                );
            }
            Err(e) => {
                log::debug!("ReplayGain skipped for {enrich_dl_id}: {e}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("ReplayGain failed: {e}"),
                );
            }
        }
    };

    let ((), musicbrainz_videos, ()) =
        tokio::join!(acoustid_task, musicbrainz_lookup_task, replaygain_task);
    // [moved: end]
    (mv_companion_enabled, musicbrainz_videos, enrich_file_locks)
}
