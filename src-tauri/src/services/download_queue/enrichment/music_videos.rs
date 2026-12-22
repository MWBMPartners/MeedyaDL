// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Music video downloads after the audio steps (Steps 6 and 6b), moved unchanged out of
// the task in `mod.rs` (#1209).

use super::*;

/// Steps 6 and 6b: music videos found through Apple Music and through
/// MusicBrainz, then the count of new video files written to the queue item.
// Kept as moved from the old task body (move-only change, D-143), so the argument
// list and borrowed types are not reshaped here.
#[allow(clippy::ptr_arg, clippy::too_many_arguments, clippy::needless_borrow)]
pub(super) async fn companions_and_count(
    shared: &Shared<'_>,
    enrich_run_folder: &RunFolder,
    mv_companion_enabled: bool,
    musicbrainz_videos: Option<Vec<crate::services::musicbrainz_service::MusicVideoUrl>>,
    mv_root: &Option<String>,
    mv_pre_count: Option<usize>,
) {
    let Shared {
        app: enrich_app,
        dl_id: enrich_dl_id,
        urls: enrich_urls,
        settings: enrich_settings,
        shutdown: enrich_shutdown,
        queue: enrich_queue,
        album_dir,
        album_metadata,
        ..
    } = *shared;
    // The body below compares the id by value, as it did inside the task.
    let enrich_dl_id = enrich_dl_id.clone();
    // [moved: begin]
    // --- Step 6: Music video companion downloads via MusicKit (opt-in) ---
    // When `music_video_companion` is enabled, queries the Apple Music
    // API for music videos related to the downloaded tracks (requires
    // MusicKit credentials). Each found video is downloaded as a
    // separate GAMDL subprocess. Reuses album_metadata from Step 1
    // (avoids duplicate API calls). Fire-and-forget: API failures or
    // video download failures do NOT affect the primary download status
    // or queue progression. Gracefully skips if MusicKit credentials
    // are not configured — Step 6b (MusicBrainz) provides a
    // credential-free fallback path.
    //
    // `mv_companion_enabled` was resolved earlier (above the
    // AcoustID || MusicBrainz join) so it could be shared between
    // the parallel lookup gate and this sequential download stage.
    if mv_companion_enabled && !enrich_shutdown.is_triggered() {
        // Tier 3 (#559): pass the resolved on-disk
        // album directory so MVs land alongside
        // the album's audio tracks instead of in
        // a generic Music Videos/ bucket.
        spawn_music_video_companion_inner(
            &enrich_app,
            &enrich_dl_id,
            &enrich_urls,
            album_metadata.as_ref(),
            &enrich_settings,
            &enrich_shutdown,
            &enrich_run_folder,
            Some(album_dir.as_str()),
        )
        .await;
    }

    // --- Step 6b: Download MusicBrainz-discovered videos (opt-in) ---
    // The MusicBrainz lookup itself was started with the AcoustID one
    // (Steps 4 + 6b lookup, above). This block consumes the videos
    // it discovered and downloads any Apple Music URLs via GAMDL.
    // Cross-platform URLs (YouTube, Spotify, etc.) were already
    // logged at lookup time for future reference.
    //
    // Phase 5e (#717): per-item override applies here too — when
    // the user opted out of MVs for THIS gap-fill, MusicBrainz-
    // discovered URLs must not be downloaded either.
    if let Some(videos) = musicbrainz_videos {
        let am_videos: Vec<_> = videos
            .iter()
            .filter(|v| v.platform == "apple_music")
            .collect();
        if mv_companion_enabled && !am_videos.is_empty() && !enrich_shutdown.is_triggered() {
            emit_download_log(
                &enrich_app,
                &enrich_dl_id,
                &format!(
                    "MusicBrainz: downloading {} Apple Music video(s)…",
                    am_videos.len(),
                ),
            );
            for video in &am_videos {
                if enrich_shutdown.is_triggered() {
                    break;
                }
                let label = video.title.as_deref().unwrap_or("unknown");
                // Tier 3 (#559): MusicBrainz
                // fallback inherits the same parent-
                // album context as the MusicKit path.
                download_music_video_by_url(
                    &enrich_app,
                    &enrich_dl_id,
                    &video.url,
                    label,
                    &enrich_settings,
                    &enrich_run_folder,
                    Some(album_dir.as_str()),
                )
                .await;
            }
        }
    }

    // Snapshot the MV file count AFTER Step 6 + 6b
    // and write the diff to the queue item so the
    // completion task's companion-wait deadline can
    // size against the real number of MV downloads
    // instead of the conservative estimate (#776).
    // Skipped when the folder is not known — the
    // heuristic estimate at the completion-task site
    // applies in that case.
    if let (Some(pre), Some(root)) = (mv_pre_count, mv_root.as_deref()) {
        let post = snapshot_video_files(root).len();
        let mv_count = post.saturating_sub(pre);
        let mut q = enrich_queue.lock().await;
        if let Some(item) = q.items.iter_mut().find(|i| i.status.id == enrich_dl_id) {
            item.status.mv_companion_count = Some(mv_count);
        }
        drop(q);
    }
    // [moved: end]
}
