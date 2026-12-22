// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Tidying-up steps that fetch pictures and videos (Steps 3 and 3b), moved
// unchanged out of the task in `mod.rs` (#1209).

use super::*;

/// Step 3: animated artwork.
/// Returns `true` when the task must stop (the app is shutting down).
// Kept as moved from the old task body (move-only change, D-143), so the argument
// list and borrowed types are not reshaped here.
#[allow(clippy::ptr_arg, clippy::too_many_arguments)]
pub(super) async fn animated_artwork(
    enrich_app: &AppHandle,
    enrich_dl_id: &String,
    enrich_urls: &Vec<String>,
    enrich_settings: &AppSettings,
    enrich_shutdown: &ShutdownSignal,
    album_metadata: &Option<super::super::apple_music_api::AlbumMetadata>,
    album_dir: &String,
) -> bool {
    // --- Step 3: Animated artwork download ---
    // Reuse the AlbumMetadata from enrichment to avoid a
    // duplicate API call. Falls back to a fresh API call
    // if enrichment didn't produce metadata.
    if enrich_settings.animated_artwork_enabled {
        emit_download_log(enrich_app, enrich_dl_id, "Downloading animated artwork…");
        let artwork_result = if let Some(ref metadata) = album_metadata {
            super::animated_artwork_service::process_album_artwork_from_metadata(
                enrich_app, metadata, album_dir,
            )
            .await
        } else {
            super::animated_artwork_service::process_album_artwork(
                enrich_app,
                enrich_urls,
                album_dir,
            )
            .await
        };

        match artwork_result {
            Ok(result) => {
                // #529: emit one deterministic line per
                // variant (square + portrait) instead of
                // the pre-#529 ambiguous "(square: yes,
                // portrait: no)" summary. The new
                // per-variant `VariantStatus` enum lets
                // us distinguish "API didn't offer this"
                // from "API offered it but download
                // failed" — the pre-#529 code lied
                // ("not available") on real failures.
                emit_artwork_variant_log(enrich_app, enrich_dl_id, "square", &result.square);
                emit_artwork_variant_log(enrich_app, enrich_dl_id, "portrait", &result.portrait);
                // #538: album-level 16:9 spotlight video.
                emit_artwork_variant_log(
                    enrich_app,
                    enrich_dl_id,
                    "album spotlight",
                    &result.spotlight,
                );

                // Hide artwork files if enabled in
                // settings. Hide-file failures are now
                // surfaced as warnings instead of
                // silently swallowed (#529 gap #4) —
                // the user needs to know their files
                // exist but didn't get the
                // `hide_animated_artwork` treatment
                // they configured.
                if enrich_settings.hide_animated_artwork {
                    let dir = std::path::Path::new(&album_dir);
                    if result.square.is_downloaded() {
                        let target = dir.join("FrontCover.mp4");
                        if let Err(e) = super::animated_artwork_service::hide_file(&target).await {
                            log::warn!("Failed to hide FrontCover.mp4: {e}");
                            emit_download_warn(
                                enrich_app,
                                enrich_dl_id,
                                &format!(
                                    "Animated artwork: failed to hide square cover ({target_disp}) — {e}",
                                    target_disp = target.display(),
                                ),
                            );
                        }
                    }
                    if result.portrait.is_downloaded() {
                        let target = dir.join("FrontCoverPortrait.mp4");
                        if let Err(e) = super::animated_artwork_service::hide_file(&target).await {
                            log::warn!("Failed to hide FrontCoverPortrait.mp4: {e}");
                            emit_download_warn(
                                enrich_app,
                                enrich_dl_id,
                                &format!(
                                    "Animated artwork: failed to hide portrait cover ({target_disp}) — {e}",
                                    target_disp = target.display(),
                                ),
                            );
                        }
                    }
                    // #538: hide the album-spotlight too.
                    if result.spotlight.is_downloaded() {
                        let target = dir.join("AlbumSpotlightCover.mp4");
                        if let Err(e) = super::animated_artwork_service::hide_file(&target).await {
                            log::warn!("Failed to hide AlbumSpotlightCover.mp4: {e}");
                            emit_download_warn(
                                enrich_app,
                                enrich_dl_id,
                                &format!(
                                    "Animated artwork: failed to hide album spotlight ({target_disp}) — {e}",
                                    target_disp = target.display(),
                                ),
                            );
                        }
                    }
                }

                // Frontend event still fires on any
                // actual download (either variant) so
                // the UI can refresh its artwork
                // indicator.
                if result.square.is_downloaded()
                    || result.portrait.is_downloaded()
                    || result.spotlight.is_downloaded()
                {
                    log::info!("Animated artwork downloaded for {enrich_dl_id}");
                    let _ = enrich_app.emit("artwork-downloaded", &enrich_dl_id);
                }
            }
            Err(e) => {
                log::debug!("Animated artwork skipped for {enrich_dl_id}: {e}");
                emit_download_log(
                    enrich_app,
                    enrich_dl_id,
                    &format!("Animated artwork skipped: {e}"),
                );
            }
        }
    } else {
        emit_download_log(
            enrich_app,
            enrich_dl_id,
            "Animated artwork disabled in settings",
        );
    }

    if enrich_shutdown.is_triggered() {
        log::info!("Enrichment stopping early for {enrich_dl_id} (app shutting down)");
        return true;
    }
    false
}

/// Step 3b: the artist promo video.
/// Returns `true` when the task must stop (the app is shutting down).
// Kept as moved from the old task body (move-only change, D-143), so the argument
// list and borrowed types are not reshaped here.
#[allow(clippy::ptr_arg, clippy::too_many_arguments)]
pub(super) async fn artist_promo_video(
    enrich_app: &AppHandle,
    enrich_dl_id: &String,
    enrich_urls: &Vec<String>,
    enrich_settings: &AppSettings,
    enrich_shutdown: &ShutdownSignal,
    album_metadata: &Option<super::super::apple_music_api::AlbumMetadata>,
    album_dir: &String,
    set_label: &impl Fn(&str, f32),
) -> bool {
    // --- Step 3b: Artist promo video download (opt-in) ---
    // Downloads the artist's animated background video from Apple Music
    // and saves it as ArtistSpotlightCover.mp4 in the artist folder (parent of
    // the album directory). Uses the artist_id from album metadata.
    // Skipped for compilation albums (Various Artists) where there is
    // no single primary artist (#453).
    if enrich_settings.artist_promo_video_enabled {
        // Skip for compilation albums — no meaningful artist to fetch
        let is_compilation = album_metadata
            .as_ref()
            .and_then(|m| m.is_compilation)
            .unwrap_or(false);

        if is_compilation {
            emit_download_log(
                enrich_app,
                enrich_dl_id,
                "Artist promo video skipped (compilation album)",
            );
        } else {
            // Extract artist ID and storefront from album metadata or URL
            let artist_id = album_metadata.as_ref().and_then(|m| m.artist_id.clone());
            let storefront = enrich_urls
                .iter()
                .find_map(|u| super::apple_music_api::parse_apple_music_url(u))
                .map(|p| p.storefront)
                .unwrap_or_else(|| enrich_settings.storefront.clone());

            if let Some(aid) = artist_id {
                set_label(
                    "Downloading artist promo video…",
                    ProgressStage::AnimatedArtwork.weight(),
                );
                emit_download_log(enrich_app, enrich_dl_id, "Downloading artist promo video…");
                match super::animated_artwork_service::download_artist_promo_video(
                    enrich_app,
                    &aid,
                    &storefront,
                    album_dir,
                )
                .await
                {
                    Ok(true) => {
                        emit_download_log(
                            enrich_app,
                            enrich_dl_id,
                            "Artist promo video downloaded",
                        );
                    }
                    Ok(false) => {
                        emit_download_log(
                            enrich_app,
                            enrich_dl_id,
                            "No artist promo video available (or already downloaded)",
                        );
                    }
                    Err(e) => {
                        log::debug!("Artist promo video failed for {enrich_dl_id}: {e}");
                        emit_download_log(
                            enrich_app,
                            enrich_dl_id,
                            &format!("Artist promo video skipped: {e}"),
                        );
                    }
                }
            } else {
                emit_download_log(
                    enrich_app,
                    enrich_dl_id,
                    "Artist promo video skipped (no artist ID in metadata)",
                );
            }
        }
    }

    if enrich_shutdown.is_triggered() {
        log::info!("Enrichment stopping early for {enrich_dl_id} (app shutting down)");
        return true;
    }
    false
}
