// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Step 0 (the iTunes lookup), moved unchanged out of the task in `mod.rs`
// (#1209).

use super::*;

/// What Step 0 found out.
pub(super) struct ItunesOutcome {
    pub(super) itunes_tracks: Option<Vec<super::super::apple_music_api::ItunesTrackResult>>,
    pub(super) itunes_outcome: crate::services::enrichment_record::Outcome,
}

/// Step 0: ask the public iTunes lookup for the details Step 1 writes.
// Kept as moved from the old task body (move-only change, D-143), so the argument
// list and borrowed types are not reshaped here.
#[allow(clippy::ptr_arg, clippy::too_many_arguments, clippy::needless_borrow)]
pub(super) async fn look_up(
    enrich_app: &AppHandle,
    enrich_dl_id: &String,
    enrich_urls: &Vec<String>,
    enrich_lookup: &Option<crate::services::library_check::Lookup>,
    is_library: bool,
) -> ItunesOutcome {
    // The body below uses the id by value, as it did inside the task.
    let enrich_dl_id = enrich_dl_id.clone();
    // [moved: begin]
    // --- Step 0: iTunes Lookup API enrichment (#454) ---
    // Run FIRST (no auth required). Looks up the details
    // (country, disc count, track address) that Step 1
    // writes in the same save as the rest, before the
    // Apple Music details.
    // Skipped for library URLs (#871) — iTunes Lookup keys
    // off the catalog album ID, which library IDs are not.
    let mut itunes_tracks: Option<Vec<super::apple_music_api::ItunesTrackResult>> = None;
    // How Step 0 ended, for the stage record.
    let mut itunes_outcome = crate::services::enrichment_record::Outcome::NothingAvailable;
    if !is_library {
        let link = enrich_urls
            .iter()
            .find_map(|u| super::apple_music_api::parse_apple_music_url(u))
            .map(|p| (p.album_id, p.storefront));

        if let Some((aid, storefront)) = link {
            emit_download_log(
                &enrich_app,
                &enrich_dl_id,
                "iTunes API: fetching supplementary metadata…",
            );
            // Always the link's own country store; the
            // library check's song list is used when it
            // is that same request's answer.
            let (looked_up, used_us_store) = crate::services::library_check::song_list_for_tags(
                enrich_lookup.as_ref(),
                &aid,
                &storefront,
                |store: Option<String>| {
                    let aid = aid.clone();
                    async move {
                        super::apple_music_api::fetch_itunes_lookup(&aid, store.as_deref()).await
                    }
                },
            )
            .await;
            if used_us_store {
                emit_verbose_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!(
                        "iTunes API: the {storefront} store gave no song list; the United States store was asked instead"
                    ),
                );
            }
            match looked_up {
                Ok(Some(tracks)) => {
                    itunes_tracks = Some(tracks);
                    itunes_outcome = crate::services::enrichment_record::Outcome::Done;
                }
                Ok(None) => {
                    emit_download_log(
                        &enrich_app,
                        &enrich_dl_id,
                        "iTunes API: album not found in iTunes catalog",
                    );
                }
                Err(e) => {
                    itunes_outcome = crate::services::enrichment_record::Outcome::Failed;
                    log::debug!("iTunes Lookup failed for {enrich_dl_id}: {e}");
                }
            }
        }
    }
    // [moved: end]
    ItunesOutcome {
        itunes_tracks,
        itunes_outcome,
    }
}
