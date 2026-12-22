// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Where else the album can be heard, from song.link (Steps 6c and 6d), moved unchanged
// out of the task in `mod.rs` (#1209).

use super::*;

/// What the song.link steps found out.
pub(super) struct SongLinkOutcome {
    pub(super) cross_platform_urls: Option<std::collections::BTreeMap<String, String>>,
    pub(super) songlink_failed: bool,
    pub(super) songlink_links_found: bool,
}

/// Steps 6c and 6d: look the album up on song.link and write the links found
/// into the album's files.
// Kept as moved from the old task body (move-only change, D-143), so the argument
// list and borrowed types are not reshaped here.
#[allow(clippy::ptr_arg, clippy::too_many_arguments, clippy::needless_borrow)]
pub(super) async fn look_up_and_write(
    shared: &Shared<'_>,
    enrich_file_locks: &Arc<crate::utils::file_locks::FileWriteLocks>,
    set_label: &impl Fn(&str, f32),
) -> SongLinkOutcome {
    let Shared {
        app: enrich_app,
        dl_id: enrich_dl_id,
        urls: enrich_urls,
        settings: enrich_settings,
        shutdown: enrich_shutdown,
        in_flight: enrich_in_flight,
        album_dir,
        ..
    } = *shared;
    // [moved: begin]
    // Step 6c (#295): ask song.link where else this
    // album is available. Opt-in via
    // `odesli_lookup_enabled`. `lookup()` answers from
    // the saved answers on disk when it can; otherwise
    // it paces itself (6.5 seconds between requests
    // without a key, 1.1 seconds with one) so a long
    // queue never trips song.link's limit. Nothing here
    // can fail the download: every problem becomes a log
    // line and no links.
    //
    // Two problems go to the activity log because only
    // the user can fix them — song.link turning away
    // requests that carry no key (Odesli closed free
    // public access in 2026), and song.link rejecting
    // the key. Everything else (no matches, network
    // trouble) stays in the debug log.
    // Set when the lookup itself went wrong (not when song.link
    // simply had nothing), for the stage record.
    let mut songlink_failed = false;
    let cross_platform_urls = if enrich_settings.odesli_lookup_enabled
        && !enrich_shutdown.is_triggered()
    {
        let source_url = enrich_urls.first().cloned().unwrap_or_default();
        if source_url.is_empty() {
            None
        } else {
            let odesli_cache_path = crate::utils::platform::get_app_data_dir(&enrich_app)
                .join(crate::services::odesli_service::CACHE_FILENAME);
            set_label(
                "song.link: looking up links on other services…",
                ProgressStage::Finalising.weight(),
            );
            let key = if enrich_settings.odesli_api_key.is_empty() {
                None
            } else {
                Some(enrich_settings.odesli_api_key.as_str())
            };
            match crate::services::odesli_service::lookup(
                &source_url,
                key,
                Some(&odesli_cache_path),
            )
            .await
            {
                Ok(Some(urls)) if !urls.is_empty() => {
                    emit_download_log(
                        &enrich_app,
                        &enrich_dl_id,
                        &format!("song.link: found links on {} other service(s)", urls.len()),
                    );
                    Some(urls)
                }
                Ok(_) => {
                    log::debug!("song.link: no links found for {source_url}");
                    None
                }
                Err(e) => {
                    // Only the user can add a key or
                    // correct a wrong one, so those two
                    // get said out loud in the activity
                    // log. Anything else would just be
                    // noise on a screen they cannot act
                    // on.
                    songlink_failed = true;
                    if e.is_user_actionable() {
                        emit_download_log(&enrich_app, &enrich_dl_id, &format!("song.link: {e}"));
                    } else {
                        log::debug!("song.link lookup failed for {source_url}: {e}");
                    }
                    None
                }
            }
        }
    } else {
        None
    };

    let songlink_links_found = cross_platform_urls.is_some();

    // Step 6d (#295): write the links into the audio
    // files, one `MeedyaMeta:SongLink<Service>Url` tag per
    // service, so tag editors like MusicBrainz Picard
    // and beets can show them. Uses the same per-file
    // locks as the fingerprinting and loudness stages.
    // Both have finished by the time we get here, so
    // there is nothing to collide with today — but
    // taking the lock keeps this correct if a future
    // stage ever runs alongside it, and it costs
    // almost nothing. A file that cannot be written is
    // skipped; the download never fails here.
    //
    // Only for an ALBUM lookup, never a single track.
    // Found in review: `write_url_atoms` writes into
    // every audio file in the folder, which is right
    // when the links describe the whole album. When
    // somebody downloads one song into a folder that
    // already holds others, the links describe that one
    // song — and writing them into all of them would
    // tell every other song it is available on Spotify
    // at an address that is actually a different song,
    // overwriting whatever correct links they already
    // had. Wrong metadata written over right metadata
    // is worse than none, so a track lookup keeps its
    // links in the manifest and writes no tags.
    //
    // A track link is the one carrying a specific song,
    // either as `?i=<id>` on an album address or as a
    // `/song/` address.
    let lookup_was_for_one_track = enrich_urls
        .first()
        .map(|u| u.contains("?i=") || u.contains("&i=") || u.contains("/song/"))
        .unwrap_or(false);
    if lookup_was_for_one_track && cross_platform_urls.is_some() {
        log::debug!(
            "song.link: the lookup was for a single song, so its links are \
             kept in the manifest only — writing them into every file in the \
             folder would label the other songs wrongly"
        );
    }
    if let Some(urls) = cross_platform_urls
        .as_ref()
        .filter(|_| !lookup_was_for_one_track)
    {
        if !enrich_shutdown.is_triggered() {
            set_label(
                "song.link: writing links into files…",
                ProgressStage::Finalising.weight(),
            );
            let written = crate::services::odesli_service::write_url_atoms(
                &album_dir,
                urls,
                Some(&enrich_file_locks),
                Some(&enrich_in_flight),
                || enrich_shutdown.is_triggered(),
            )
            .await;
            if written > 0 {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("song.link: wrote links to other services into {written} file(s)"),
                );
            }
        }
    }
    // [moved: end]
    SongLinkOutcome {
        cross_platform_urls,
        songlink_failed,
        songlink_links_found,
    }
}
