// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// The cover-art steps that follow tagging (post-steps 1, 1b and 1c) and the
// verbose diagnostic dump (Step 1a), moved unchanged out of the task in
// `mod.rs` (#1209).

use super::*;

/// Post-steps 1, 1b, 1c and Step 1a: rename the cover, recover a missing
/// one, swap it for a bigger one if asked, and (verbose only) save the raw
/// album answer.
// Kept as moved from the old task body (move-only change, D-143), so the argument
// list and borrowed types are not reshaped here.
#[allow(clippy::ptr_arg, clippy::too_many_arguments, clippy::needless_borrow)]
pub(super) async fn cover_and_dump(
    enrich_app: &AppHandle,
    enrich_dl_id: &String,
    enrich_settings: &AppSettings,
    stage_log: &crate::services::enrichment_record::SharedStageLog,
    album_metadata: &Option<super::super::apple_music_api::AlbumMetadata>,
    album_dir: &String,
) {
    // The body below uses the id by value, as it did inside the task.
    let enrich_dl_id = enrich_dl_id.clone();
    // [moved: begin]
    // --- Post-step 1: Rename cover art per user setting (#448) ---
    // GAMDL saves static cover art as Cover.<ext>. Rename to the
    // user's configured name (default: FrontCover for consistency
    // with animated artwork FrontCover.mp4/FrontCoverPortrait.mp4).
    rename_cover_art(
        &album_dir,
        enrich_settings.cover_art_name.to_filename_stem(),
    );

    // --- Post-step 1b: Cover-art fallback chain (#756) ---
    // GAMDL's static cover write is fragile, especially for
    // `cover_format = raw` where the upstream `httpx` fetch
    // raises a Python traceback and leaves no cover on disk.
    // The embedded cover atom inside each M4A is unaffected,
    // but the sidecar (Cover.<ext>) is missing — so file-
    // browser previews fail. Walk the API artwork URL down a
    // RAW → PNG → JPEG chain to recover.
    if let Some(ref metadata) = album_metadata {
        let cover_stem = enrich_settings.cover_art_name.to_filename_stem();
        let outcome = crate::services::cover_art_fallback::ensure_cover_present(
            std::path::Path::new(&album_dir),
            metadata,
            &enrich_settings.cover_format,
            cover_stem,
        )
        .await;
        match outcome {
            crate::services::cover_art_fallback::CoverFallbackOutcome::AlreadyPresent {
                ..
            } => {
                // Fast path — GAMDL did its job. Silent.
            }
            crate::services::cover_art_fallback::CoverFallbackOutcome::FetchedFallback {
                format,
                written_path,
            } => {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!(
                        "Cover-art fallback wrote {} ({})",
                        written_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("cover"),
                        format.to_cli_string(),
                    ),
                );
            }
            crate::services::cover_art_fallback::CoverFallbackOutcome::NoTemplate => {
                // Expected for non-album items; no log noise.
            }
            crate::services::cover_art_fallback::CoverFallbackOutcome::AllFallbacksFailed {
                last_error,
            } => {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!(
                        "Cover-art fallback exhausted (PNG + JPEG both failed: {last_error}). Embedded cover in M4A is unaffected."
                    ),
                );
            }
        }
    }

    // --- Post-step 1c: Use the best cover art we can find (#1159) ---
    //
    // Connects the cross-platform picker, which was written,
    // tested and never called by anything. Off unless the user
    // switches it on.
    //
    // Runs after the fallback above, so there is already a cover
    // on disk in the normal case and this only ever swaps it for
    // something bigger. "Bigger" is measured in pixels, not file
    // size: a larger file can easily be the same picture saved
    // less efficiently.
    //
    // Nothing here can fail the download. Better artwork is a
    // nicety on top of something that has already succeeded, so a
    // platform being unreachable or a write going wrong leaves the
    // original cover exactly where it was.
    if enrich_settings.best_cover_art_enabled {
        // Asked and answered: a bigger cover or "nothing
        // bigger" are both finished (stage record).
        if album_metadata.is_some() {
            stage_log
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .record_whole(
                    crate::services::enrichment_gaps::EnrichmentStage::BestCoverUpgrade,
                    crate::services::enrichment_record::Outcome::Done,
                );
        }
        if let Some(ref metadata) = album_metadata {
            let cover_stem = enrich_settings.cover_art_name.to_filename_stem();
            let request = crate::services::best_cover_art_service::BestCoverArtRequest {
                apple_metadata: Some(metadata),
                // The release barcode, when Apple Music supplied
                // one. Lets other platforms be asked about this
                // exact release rather than searched by name.
                upc: metadata.upc.as_deref(),
            };
            if let Some(used) = crate::services::best_cover_art_service::upgrade_cover_if_better(
                std::path::Path::new(&album_dir),
                cover_stem,
                &request,
            )
            .await
            {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!(
                        "Cover art: saved a {}x{} version from {}",
                        used.width,
                        used.height,
                        used.source.kebab_id(),
                    ),
                );
            }
        }
    }

    // --- Step 1a: Dump raw API response JSON (verbose diagnostics) ---
    // When verbose logging is enabled, write the raw Apple Music API
    // response to a JSON file in the album output directory. This lets
    // developers confirm the API integration is returning correct data
    // (e.g., after endpoint changes like amp-api → api.music.apple.com).
    // File is named `<AlbumName>-applemusic-data.json` in the album dir.
    if crate::utils::activity_log::is_verbose_logging() {
        if let Some(ref metadata) = album_metadata {
            let album_name = metadata.album_name.as_deref().unwrap_or("Unknown Album");
            // An album name comes from Apple Music, which means a
            // record label typed it, which means it can contain
            // anything at all. This is the one place in the download
            // path where such a name becomes a FILE NAME directly
            // rather than being appended to one the download engine
            // already wrote, so it is cleaned properly.
            //
            // A review found the previous version listing the
            // characters to remove and stopping there: it missed
            // spaces and dots at either end, which Windows quietly
            // strips or refuses, control characters, and any limit on
            // length. A list of what to remove is always missing
            // something; keeping only what is known to be safe is
            // not.
            //
            // Only ever a diagnostic file written when verbose
            // logging is on, so nothing much rode on it — but it
            // was the one spot that needed the careful version and
            // had the casual one.
            let safe_name: String = album_name
                .chars()
                .map(|c| {
                    if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '(' | ')' | '\'') {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            // Trim what Windows treats specially at either end, and
            // cap the length so a very long title cannot push the
            // whole name past what a filesystem accepts.
            //
            // Capped by BYTES, not by characters, and this matters.
            // It used to take eighty characters — which is eighty
            // bytes of English and two hundred and forty bytes of
            // Chinese or Japanese, because those characters are
            // three bytes each. Filesystems count bytes: Linux
            // allows 255 per name. So an album with a long enough
            // non-Latin title produced a name the filesystem
            // refused, and the diagnostic file was never written.
            // An independent reviewer worked out the exact case.
            //
            // The budget leaves room for everything added after
            // the name: the fixed ending, and the ` .1`-style
            // number used when a file of that name already exists
            // with different contents.
            const NAME_SUFFIX: &str = "-applemusic-data.json";
            // Enough for a two-digit disambiguating number.
            const ROOM_FOR_A_NUMBER: usize = 4;
            let name_budget = 255usize.saturating_sub(NAME_SUFFIX.len() + ROOM_FOR_A_NUMBER);
            let safe_name = safe_name.trim_matches([' ', '.'].as_ref());
            let safe_name = crate::utils::text::truncate_str(safe_name, name_budget);
            let safe_name = safe_name.trim_matches([' ', '.'].as_ref());
            // Never empty: a name of nothing but punctuation would
            // otherwise produce a file called just the suffix.
            let safe_name = if safe_name.is_empty() {
                "Unknown Album"
            } else {
                safe_name
            };
            let json_filename = format!("{safe_name}{NAME_SUFFIX}");
            let album_dir_path = std::path::Path::new(&album_dir);
            match serde_json::to_string_pretty(&metadata.raw_json) {
                Ok(json_str) => {
                    // Content-aware deduped write (#553):
                    // - identical bytes to an existing
                    //   dump → no-op (skips the disk
                    //   sprawl when the API response
                    //   hasn't changed between runs);
                    // - different bytes → disambiguate
                    //   to `...data.1.json` so the old
                    //   dump is preserved rather than
                    //   silently replaced;
                    // - no existing file → normal write.
                    match crate::utils::fs_safe::write_deduped(
                        album_dir_path,
                        &json_filename,
                        json_str.as_bytes(),
                    ) {
                        Ok(json_path) => {
                            emit_verbose_download_log(
                                &enrich_app,
                                &enrich_dl_id,
                                &format!(
                                    "Apple Music API response saved to: {}",
                                    json_path.display()
                                ),
                            );
                        }
                        Err(e) => {
                            log::debug!(
                                "Failed to write API response JSON for {enrich_dl_id}: {e}"
                            );
                        }
                    }
                }
                Err(e) => {
                    log::debug!("Failed to serialize API response for {enrich_dl_id}: {e}");
                }
            }
        }
    }
    // [moved: end]
}
