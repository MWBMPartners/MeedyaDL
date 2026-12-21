// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// The per-download tidying-up task ("enrichment"): tags, lyrics files,
// renames, artwork, fingerprints, loudness, links. Moved out of
// `processing.rs` without any change to what it does (#1209); the steps run
// in the same order as before, pinned by `enrichment_golden/step_outline.txt`.

use super::*;

/// Everything the task needs from the download that started it. Read-only
/// inputs only; the task unpacks them under their old names.
pub(super) struct EnrichCtx {
    pub(super) enrich_app: AppHandle,
    pub(super) enrich_urls: Vec<String>,
    pub(super) enrich_run_urls: Vec<String>,
    pub(super) enrich_lookup: Option<crate::services::library_check::Lookup>,
    pub(super) enrich_keeps_folder_name: bool,
    pub(super) enrich_dl_id: String,
    pub(super) enrich_attempt: Attempt,
    pub(super) enrich_codec_str: Option<String>,
    pub(super) enrich_shutdown: ShutdownSignal,
    pub(super) enrich_native_priority: bool,
    pub(super) enrich_is_apple_music: bool,
    pub(super) enrich_queue: QueueHandle,
    pub(super) enrich_started_at: String,
    pub(super) enrich_mv_override: Option<bool>,
    pub(super) enrich_primary_options: GamdlOptions,
    pub(super) enrich_primary_suffix: Option<&'static str>,
    pub(super) enrich_primary_clean: bool,
    pub(super) enrich_primary_version: Option<String>,
    pub(super) enrich_download_folder: Option<String>,
    pub(super) enrich_run_folder: RunFolder,
    pub(super) enrich_gate: super::lyrics_pass::CompanionGate,
    pub(super) enrich_advisory_scope: Arc<StdMutex<Option<super::lyrics_pass::AdvisoryScope>>>,
    pub(super) enrich_pending_main: Arc<StdMutex<Option<Vec<std::path::PathBuf>>>>,
    pub(super) enrich_in_flight: super::lyrics_steps::InFlightWrites,
    pub(super) enrich_videos_before: Option<std::collections::HashSet<std::path::PathBuf>>,
    pub(super) enrich_music_before: Option<Arc<std::collections::HashSet<std::path::PathBuf>>>,
    pub(super) output_dir: String,
}

/// Runs the tidying-up for one download.
#[allow(clippy::too_many_lines)]
pub(super) async fn run(ctx: EnrichCtx) {
    let EnrichCtx {
        enrich_app,
        enrich_urls,
        enrich_run_urls,
        enrich_lookup,
        enrich_keeps_folder_name,
        enrich_dl_id,
        enrich_attempt,
        enrich_codec_str,
        enrich_shutdown,
        enrich_native_priority,
        enrich_is_apple_music,
        enrich_queue,
        enrich_started_at,
        enrich_mv_override,
        enrich_primary_options,
        enrich_primary_suffix,
        enrich_primary_clean,
        enrich_primary_version,
        enrich_download_folder,
        enrich_run_folder,
        enrich_gate,
        enrich_advisory_scope,
        enrich_pending_main,
        enrich_in_flight,
        enrich_videos_before,
        enrich_music_before,
        output_dir,
    } = ctx;
    // Owned by this task from its first line, so any
    // return, panic or abort below drops it and lets
    // the companions start.
    let companion_gate = enrich_gate;
    // A stand-alone `/song/` link names no album, so
    // every album-based step below would do nothing
    // for it (#1210). Ask the public lookup which album
    // the song is on and read it as `album/_/{album}?i=
    // {song}` from here on, like a song picked inside
    // an album. GAMDL was already given the original
    // link; this copy only feeds the steps below.
    let enrich_urls: Vec<String> = {
        let mut out = Vec::with_capacity(enrich_urls.len());
        for u in &enrich_urls {
            let song_only = super::apple_music_api::parse_apple_music_url(u)
                .filter(|p| p.content_type == "song" && p.album_id.is_empty());
            let album = match song_only {
                Some(p) => match p.song_id.as_deref() {
                    Some(id) => super::apple_music_api::fetch_song_album(id, &p.storefront).await,
                    None => None,
                },
                None => None,
            };
            let link = super::apple_music_api::enrichment_link(u, album.as_deref());
            if link != *u {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    "Song link: found the album this song is on, so its album details are used",
                );
            }
            out.push(link);
        }
        out
    };
    // Determine the album directory from the output path.
    // For single tracks, output_path is a file -- use its parent.
    // For albums, output_path is already the directory.
    //
    // **#842 (artist-URL enrichment scope).** Pre-fix,
    // when GAMDL wrote into `~/Music/Artist/Album/`,
    // `output_dir` was `~/Music/` (the user's root)
    // and the `dir.is_dir()` branch set `album_dir`
    // to that same root. Every downstream pass
    // (codec tagger, AcoustID, ReplayGain, lyrics
    // services) then walked the WHOLE library —
    // for the Forrest Frank 3-track artist URL the
    // user reported, that meant tagging 69 files,
    // fingerprinting 69 files, ReplayGain-analysing
    // 73 files, and lyrics-fallback-scanning 73
    // tracks. Now we resolve a specific album dir
    // via the shared `find_album_directory` helper
    // (same one #839 wired into the companion lyrics
    // path). When hints are missing — common for
    // artist URLs whose early metadata fetch returns
    // `None` — the helper falls back to a depth-10
    // most-recently-modified-leaf scan via
    // `find_deepest_audio_dir` (#844 bounded the
    // depth, so this is fast even on big libraries)
    // and picks up the album GAMDL just produced.
    let dir = std::path::Path::new(&output_dir);
    let (early_artist_hint, early_album_hint, enrich_reported_paths) = {
        // Taking the reported paths here frees them
        // once enrichment has read them: nothing
        // else reads them, and `begin_run` starts the
        // next attempt from an empty list anyway.
        let mut q = enrich_queue.lock().await;
        q.items
            .iter_mut()
            .find(|i| i.status.id == enrich_dl_id)
            .map(|i| {
                (
                    i.status.artist_name.clone(),
                    i.status.album_name.clone(),
                    // Every file path the main runs
                    // reported, for the download's other
                    // album folders (#1446).
                    std::mem::take(&mut i.reported_paths),
                )
            })
            .unwrap_or((None, None, Vec::new()))
    };
    let resolved_album_dir = if dir.is_dir() {
        find_album_directory(
            dir,
            early_artist_hint.as_deref().filter(|s| !s.is_empty()),
            early_album_hint.as_deref().filter(|s| !s.is_empty()),
        )
    } else {
        None
    };
    let mut album_dir = match resolved_album_dir {
        Some(found) => found,
        None if dir.is_dir() => output_dir.clone(),
        None => dir
            .parent()
            .map_or_else(|| output_dir.clone(), |p| p.to_string_lossy().to_string()),
    };

    // Helper: update the processing label AND the
    // intra-Processing progress fraction for the queue
    // item, then emit `queue-updated` so the frontend
    // re-fetches. Callers pass both a human-readable
    // label (#574) and a cumulative progress weight
    // (#576) picked from `ENRICHMENT_STAGE_WEIGHTS`
    // below. Weights are cumulative: stage N's weight
    // is the fraction-complete AFTER stage N finishes.
    //
    // Label format appends album context
    // (Artist: Album) so the progress bar surfaces
    // which album the stage is acting on — useful
    // when the user has a busy queue.
    //
    // Emit errors are swallowed: worst case is the UI
    // stays stale until the next stage transition, no
    // worse than pre-#574 behaviour.
    // Phase 3.5d: replaced the closure-local set_label
    // with a single-line wrapper around the new shared
    // `progress_stages::set_stage` / `set_stage_with_label`
    // helpers. The helpers take an `AppHandle` + `QueueHandle`
    // so the **companion task** can also drive the per-item
    // caption (Phase 3.5g) — pre-refactor, only the enrichment
    // closure could update the label, which is why companion
    // lyrics conversion used to leave a stale "ReplayGain…"
    // caption visible for 30+ minutes (#712).
    let label_queue = enrich_queue.clone();
    let label_dl_id = enrich_dl_id.clone();
    let label_app = enrich_app.clone();
    let set_label = move |label: &str, progress: f32| {
        // Reverse-lookup the stage from its weight so we can
        // call set_stage_with_label without disturbing the
        // existing call sites' (label, weight) ergonomics.
        // Stages are identified uniquely by weight thanks to
        // the `weights_strictly_increasing` invariant.
        let stage = ProgressStage::ALL
            .iter()
            .copied()
            .find(|s| (s.weight() - progress).abs() < f32::EPSILON)
            .unwrap_or(ProgressStage::Finalising);
        set_stage_with_label(&label_app, &label_queue, &label_dl_id, stage, label);
    };

    // Helper: get album context for activity log messages.
    let log_context_queue = enrich_queue.clone();
    let log_context_id = enrich_dl_id.clone();
    let album_context = move || -> String {
        if let Ok(q) = log_context_queue.try_lock() {
            if let Some(item) = q.items.iter().find(|i| i.status.id == log_context_id) {
                let artist = item.status.artist_name.as_deref().unwrap_or("");
                let album = item.status.album_name.as_deref().unwrap_or("");
                if !artist.is_empty() && !album.is_empty() {
                    return format!(" — {artist}: {album}");
                } else if !album.is_empty() {
                    return format!(" — {album}");
                }
            }
        }
        String::new()
    };

    // Guard: skip Apple Music-specific enrichment for
    // non-Apple Music services. The entire enrichment
    // pipeline (metadata tags, lyrics, artwork, AcoustID,
    // ReplayGain, music video companions) is currently
    // Apple Music-specific. Other services will get their
    // own enrichment pipelines when implemented.
    if !enrich_is_apple_music {
        log::info!(
            "Skipping enrichment for non-Apple Music download {}",
            enrich_dl_id,
        );
        emit_download_log(
            &enrich_app,
            &enrich_dl_id,
            "Enrichment skipped (not an Apple Music download)",
        );
        return;
    }

    // Guard: skip the ENTIRE enrichment pipeline when the
    // primary download produced zero output files (#567).
    //
    // This happens in three observed scenarios:
    //   - GAMDL rejects the URL outright (e.g. legacy
    //     iTunes URLs, #548 before the #568 rewrite fix).
    //   - GAMDL's webplayback API returns an unexpected
    //     shape and every track errors (#546 library-URL
    //     case).
    //   - Mid-pipeline decryption / network truncation
    //     kills every track before any file lands.
    //
    // Without this guard, every enrichment stage (codec
    // detection, metadata tagging, lyrics conversion,
    // subtitle generation, ReplayGain, AcoustID,
    // MusicBrainz, MV companion lookup, artwork fetch,
    // advisory rename, manifest write — 20+ stages total)
    // iterates zero files and either no-ops silently or
    // emits a misleading "success" message. The most
    // visible offender historically was the lyrics
    // companion pipeline ("Lyrics companion (lrc)
    // downloaded" lines despite zero audio files) —
    // documented in #548 repro and broadened here to
    // cover every post-GAMDL enrichment stage.
    //
    // Uses recursive counting via `count_audio_files_in_directory`
    // so MV direct-URL downloads (which land deeper in
    // `{artist}/Music Videos/{title} ({title_id}).mp4`)
    // are correctly detected as "primary succeeded".
    {
        let dir_path = std::path::Path::new(&album_dir);
        let output_file_count = count_audio_files_in_directory(dir_path);
        if output_file_count == 0 {
            log::info!(
                "Skipping enrichment for {} — primary download produced no output files",
                enrich_dl_id,
            );
            emit_download_log(
                &enrich_app,
                &enrich_dl_id,
                "Enrichment skipped — primary download produced no output files",
            );
            return;
        }
    }

    // Log enrichment settings summary so users can see
    // which steps will run in the Activity Log.
    // The item's own overwrite choice wins over the saved
    // setting for every follow-up GAMDL run below (the
    // lyrics fallback, music-video copies): a Library
    // "fill the gaps" re-download says overwrite off and
    // must never have a follow-up replace a file.
    let enrich_settings = settings_for_follow_up_runs(
        &load_settings_for_queue(&enrich_app),
        enrich_primary_options.overwrite,
    );
    emit_download_log(
    &enrich_app,
    &enrich_dl_id,
    &format!(
        "──── Enrichment starting (lrc: {}, artwork: {}, artist_promo: {}, acoustid: {}, replaygain: {}, video: {}) ────",
        if enrich_settings.enhanced_lrc { "on" } else { "off" },
        if enrich_settings.animated_artwork_enabled { "on" } else { "off" },
        if enrich_settings.artist_promo_video_enabled { "on" } else { "off" },
        if enrich_settings.acoustid_enabled { "on" } else { "off" },
        if enrich_settings.replaygain_enabled { "on" } else { "off" },
        if enrich_settings.music_video_companion { "on" } else { "off" },
    ),
);

    set_label("Enriching metadata tags…", ProgressStage::Metadata.weight());
    emit_download_log(
        &enrich_app,
        &enrich_dl_id,
        &format!("▶ Metadata enrichment started{}", album_context()),
    );
    // --- Step 1: Enriched metadata tagging ---
    // Parse the codec string and run full enrichment (codec tags,
    // source tags, channel detection, API metadata). Returns the
    // fetched AlbumMetadata for reuse by animated artwork.
    let codec = enrich_codec_str.as_deref().and_then(|s| {
        let parsed = SongCodec::from_cli_string(s);
        if parsed.is_none() {
            log::warn!(
                "Unrecognised codec string '{}' for enrichment of {}, skipping codec tags",
                s,
                enrich_dl_id,
            );
        }
        parsed
    });

    emit_verbose_download_log(
        &enrich_app,
        &enrich_dl_id,
        &format!(
            "Starting enrichment: requested_codec={}, native_priority={}, output_dir={}",
            enrich_codec_str.as_deref().unwrap_or("unknown"),
            enrich_native_priority,
            album_dir,
        ),
    );
    // #871: detect Apple Music personal-library URLs
    // (`/library/songs/i.XXX`, `/library/albums/l.XXX`,
    // `/library/music-videos/i.XXX`). Library IDs are
    // NOT valid against the catalog endpoints — calls
    // return 404 and waste round-trips. We short-circuit
    // every catalog-dependent enrichment step (iTunes
    // Lookup, Apple Music Catalog, syllable-lyrics,
    // animated artwork, music-video relations, artist
    // promo video) by gating them on this flag and by
    // forcing `try_fetch_metadata` to return None inside
    // `apply_enriched_metadata_tags`. AcoustID,
    // ReplayGain, codec/channel/source tag writes, and
    // MusicBrainz lookup are local/non-Apple-catalog
    // and still run unaltered.
    let is_library = enrich_urls
        .iter()
        .any(|u| super::apple_music_api::is_library_url(u));
    if is_library {
        emit_download_log(
            &enrich_app,
            &enrich_dl_id,
            "Library item detected — skipping Apple Music catalog enrichment (iTunes Lookup, catalog metadata, syllable lyrics, animated artwork). AcoustID + ReplayGain + local tags still run.",
        );
    }

    // ── The enrichment order (16 Nov 2026, revised) ──
    // 1. A snapshot of the primary download's files.
    // 2. The album's details from Apple Music, once.
    // 3. Step 0 (iTunes details).
    // 4. Step 1b: MeedyaDL's own word-level lyrics
    //    lookup, on every GAMDL version.
    // 5. GAMDL 4.0.2+ only, and only if Step 1b left
    //    tracks it could not check: a GAMDL pass that
    //    asks for the word-by-word lyrics file. Files
    //    and folder are still exactly where GAMDL saved
    //    them, so it finds every track and skips it.
    // 6. Step 1 tagging, with NO renames.
    // 7. Every lyrics conversion (Steps 2-2g).
    // 8. The album FOLDER's advisory suffix, then the
    //    per-file renames (advisory, then format
    //    suffix), each taking its lyrics files along.
    // 9. The companion gate opens: the extra-format
    //    copies start only now, so nothing lands
    //    beside a file whose name may still change.
    //
    // Every audio file in the folder, taken now. Step 1b
    // and the GAMDL pass place tracks among these; Step 1
    // tags them all (its album check is what tells this
    // download's files from the rest); the per-file
    // renames and the companions' format checks use only
    // THIS download's share (`this_download_paths`).
    let primary_files: Vec<std::path::PathBuf> =
        super::metadata_tag_service::collect_m4a_files(&album_dir);
    // Which of them this download wrote, judged now —
    // Step 0 rewrites every file's tags, after which
    // they all look new — and the format suffix in the
    // primary's file template. Step 1b uses both to
    // choose between this download's file and an older
    // copy of the same track in the folder.
    let fresh_files = super::lyrics_pass::fresh_at_snapshot(
        &primary_files,
        crate::utils::time_compat::parse_rfc3339(&enrich_started_at)
            .map(std::time::SystemTime::from),
    );
    // The same judgement for music VIDEOS, which are not
    // in `primary_files` (it holds `.m4a` only): the
    // lyrics steps need them too, and must not mistake an
    // older video in a shared folder for this download's.
    let fresh_videos: Vec<std::path::PathBuf> = super::lyrics_pass::this_downloads_videos(
        &super::lyrics_pass::video_files_in_depth1(std::path::Path::new(&album_dir)),
        enrich_videos_before.as_ref(),
        crate::utils::time_compat::parse_rfc3339(&enrich_started_at)
            .map(std::time::SystemTime::from),
    );
    // As early as this download's files can be known:
    // a provisional list of the lyrics steps' files,
    // so that if enrichment stops before Step 2 (its
    // deadline) the extra-copy task or the completion
    // task still gives them lyrics. Replaced by the
    // exact list below, and cleared before the
    // renames.
    if let Ok(mut pending) = enrich_pending_main.lock() {
        *pending = Some(super::lyrics_steps::provisional_main_targets(
            &primary_files,
            &fresh_files,
            &fresh_videos,
        ));
    }
    let primary_suffix = enrich_primary_suffix;
    // The folder that holds the primary files, for the
    // companions (album and song links only — other
    // links can span several folders).
    let single_album_link = super::lyrics_pass::links_allow_word_lyrics_pass(&enrich_urls);
    if single_album_link {
        companion_gate.set_album_dir(Some(album_dir.clone()));
    }

    // The album's details from Apple Music, fetched once
    // and shared by every step below (library links have
    // none in the catalogue, #871). Before 16 Nov 2026
    // this happened inside Step 1, and only when the
    // download's format was recognised, so an
    // unrecognised format also switched Step 1b off.
    let (album_metadata, album_token) = if is_library {
        (None, super::metadata_tag_service::TokenOutcome::NotTried)
    } else {
        super::metadata_tag_service::try_fetch_metadata_with_token(
            &enrich_app,
            &enrich_urls,
            Some((&enrich_app, &enrich_dl_id)),
        )
        .await
    };
    // Update artist_name from API metadata for progress bar display
    if let Some(ref meta) = album_metadata {
        let mut q = enrich_queue.lock().await;
        if let Some(item) = q.items.iter_mut().find(|i| i.status.id == enrich_dl_id) {
            if item.status.artist_name.is_none() {
                item.status.artist_name = meta.artist_name.clone();
            }
            if item.status.album_name.is_none() {
                item.status.album_name = meta.album_name.clone();
            }
        }
    }

    // A download can span several albums (an artist
    // item or playlist turned into song links). Each
    // file is tagged from the album it belongs to, so
    // the details of every other album the links point
    // at are fetched too, one at a time (#1446). A
    // one-album download looks up nothing more. Every
    // consumer that works on the first album only
    // keeps reading `album_metadata`.
    let single_album_download = super::lyrics_pass::links_share_one_album(&enrich_urls);
    let primary_album_id = enrich_urls
        .iter()
        .find_map(|u| super::apple_music_api::parse_apple_music_url(u))
        .filter(|p| p.content_type == "album")
        .map(|p| p.album_id);
    let (other_album_refs, over_cap) = if is_library {
        (Vec::new(), 0)
    } else {
        super::lyrics_pass::other_albums_to_fetch(&enrich_urls, primary_album_id.as_deref())
    };
    let other_albums = super::metadata_tag_service::try_fetch_other_albums(
        &enrich_app,
        &other_album_refs,
        album_token,
        Some((&enrich_app, &enrich_dl_id)),
        &enrich_shutdown,
    )
    .await;
    if over_cap > 0 {
        emit_download_log(
            &enrich_app,
            &enrich_dl_id,
            &format!(
                "Album details were looked up for {} other albums only; songs from the other {over_cap} albums keep only the tags they were downloaded with.",
                super::lyrics_pass::MAX_OTHER_ALBUM_LOOKUPS
            ),
        );
    }
    let download_albums = super::metadata_tag_service::DownloadAlbums::new(
        album_metadata.clone(),
        other_albums,
        single_album_download,
    );

    // What each stage does is kept in `stage_log` and
    // saved into the manifest at a few points (#759,
    // D-140). The manifest is written NOW, before any
    // stage runs, so an album whose enrichment stops at
    // its deadline still shows up in Library Scan; the
    // records are added to it as the stages finish.
    let stage_log = crate::services::enrichment_record::StageLog::shared();
    let (manifest_primary_id, manifest_companion_tiers) = enrich_codec_str
        .as_deref()
        .and_then(SongCodec::from_cli_string)
        .map_or((None, None), |c| {
            let id = song_codec_to_registry_id(&c).to_string();
            let tiers = build_manifest_companion_tiers(&enrich_settings, c.to_cli_string());
            (Some(id), tiers)
        });
    write_manifest(
        &album_dir,
        &enrich_urls,
        album_metadata.as_ref(),
        &enrich_settings,
        &enrich_started_at,
        None,
        manifest_primary_id.as_deref(),
        manifest_companion_tiers.clone(),
    );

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

    tokio::task::yield_now().await;
    if enrich_shutdown.is_triggered() {
        log::info!("Enrichment stopping early for {enrich_dl_id} (app shutting down)");
        return;
    }

    // --- Step 1b (GAMDL 4.0.2+): fill in what Step 1b could not check ---
    // Only for tracks Step 1b could not ask about or
    // could not save, never for "Apple Music has none",
    // and not at all when nothing needs it. GAMDL skips
    // every track whose file exists and refreshes its
    // `.ttml`, so no music is downloaded again — which
    // is why it must run before any per-file rename.
    let pass_conditions = super::lyrics_pass::WordLyricsPassConditions {
        gamdl_can: gamdl_capabilities::supports(
            gamdl_capabilities::GamdlFeature::GamdlFourWordTimedLyricsFile,
        ),
        enhanced_lrc: enrich_settings.enhanced_lrc,
        lyrics_files_on: enrich_primary_options.no_synced_lyrics != Some(true),
        links_allow: super::lyrics_pass::links_allow_word_lyrics_pass(&enrich_urls),
        is_library,
        primary_clean: enrich_primary_clean,
        stopping: enrich_shutdown.is_triggered()
            || !enrich_queue
                .lock()
                .await
                .should_keep_running(&enrich_attempt),
        needed: super::lyrics_pass::needs_gamdl_fallback(&step_1b),
        same_gamdl_version: enrich_primary_version.is_some()
            && gamdl_capabilities::detected_version() == enrich_primary_version,
        download_folder_known: enrich_download_folder.is_some(),
    };
    if super::lyrics_pass::should_run_word_lyrics_pass(&pass_conditions) {
        // Checked right before the run: GAMDL would
        // download again any track whose file moved.
        if let (true, true) = (
            super::lyrics_pass::primary_files_unmoved(&primary_files),
            enrich_download_folder.is_some(),
        ) {
            set_label(
                "Adding word-level lyrics…",
                ProgressStage::WordLyrics.weight(),
            );
            let pass_options = super::lyrics_pass::plan_word_lyrics_pass(
                &enrich_primary_options,
                &enrich_run_folder,
            );
            super::lyrics_pass::run_word_lyrics_pass(
                &enrich_app,
                &enrich_attempt,
                &enrich_run_urls,
                &pass_options,
                &enrich_run_folder,
                &enrich_queue,
                &enrich_shutdown,
                &album_dir,
                &primary_files,
            )
            .await;
        } else {
            log::info!(
                "Word-level lyrics pass skipped for {enrich_dl_id}: a downloaded file has moved, so GAMDL would download it again"
            );
        }
    }

    tokio::task::yield_now().await;
    if enrich_shutdown.is_triggered() {
        log::info!("Enrichment stopping early for {enrich_dl_id} (app shutting down)");
        return;
    }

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

    // THIS download's own files, out of everything the
    // snapshot found in the folder (earlier downloads,
    // earlier extra-format copies and other albums can
    // share it): written by this run, or named the way it
    // names its files unless their album did not match
    // (`is_this_downloads_file`). Judged now, while every
    // file is still where the snapshot found it. Only
    // these get the per-file renames and decide which
    // formats the main download is in; other files in the
    // folder are left exactly as they are.
    // For a single-song link, the requested song's disc
    // and track: only that song (or a file this run
    // wrote) is this download's, never the album's other
    // tracks already in the folder.
    let requested_song: Option<(u32, u32)> = enrich_urls
        .iter()
        .find_map(|u| super::apple_music_api::parse_apple_music_url(u))
        .and_then(|p| p.song_id)
        .and_then(|id| {
            album_metadata
                .as_ref()?
                .tracks
                .iter()
                .find(|t| t.song_id == id)
                .map(|t| (t.disc_number, t.track_number))
        });
    let is_song_link = enrich_urls.iter().any(|u| {
        super::apple_music_api::parse_apple_music_url(u)
            .is_some_and(|p| p.song_id.is_some() || p.content_type == "song")
    });
    let this_download_paths: Vec<std::path::PathBuf> = primary_files
        .iter()
        .filter(|path| {
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let evidence = super::lyrics_pass::FileEvidence {
                fresh: fresh_files.contains(*path),
                name_matches_primary: super::lyrics_pass::stem_matches_primary_name(
                    stem,
                    primary_suffix,
                ),
                primary_has_suffix: primary_suffix.is_some(),
                album_matched: album_metadata
                    .as_ref()
                    .map(|_| album_matched_files.contains(*path)),
                is_requested_song: is_song_link.then(|| {
                    let n = super::lyrics_pass::read_audio_numbers(path, false, None);
                    requested_song.is_some() && n.disc.zip(n.track) == requested_song
                }),
            };
            super::lyrics_pass::is_this_downloads_file(&evidence)
        })
        .cloned()
        .collect();
    // The files the lyrics steps (2 to 2g) work on:
    // this download's music files, its fresh music
    // videos, and any file Step 1b wrote beside. Older
    // files in the same folder are never in it (#1441).
    let lyrics_targets: Vec<std::path::PathBuf> = super::lyrics_steps::main_lyrics_targets(
        &this_download_paths,
        &fresh_videos,
        &step_1b_wrote,
    );
    // The exact list replaces the provisional one.
    if let Ok(mut pending) = enrich_pending_main.lock() {
        *pending = Some(lyrics_targets.clone());
    }
    let split = super::lyrics_pass::split_this_downloads_formats(
        &this_download_paths,
        &file_codecs,
        |path| {
            let n = super::lyrics_pass::read_audio_numbers(path, false, None);
            n.disc.zip(n.track)
        },
    );
    // The album's tracks (disc, track, song ID), for
    // per-track song links.
    let album_tracks: Vec<(u32, u32, String)> = album_metadata
        .as_ref()
        .map(|m| {
            m.tracks
                .iter()
                .map(|t| (t.disc_number, t.track_number, t.song_id.clone()))
                .collect()
        })
        .unwrap_or_default();

    if album_metadata.is_some() {
        emit_download_log(
            &enrich_app,
            &enrich_dl_id,
            &format!("✓ Metadata enrichment completed{}", album_context()),
        );
    } else {
        emit_download_log(&enrich_app, &enrich_dl_id, &format!("⚠ Metadata enrichment completed without API data — some enrichment steps may be limited{}", album_context()));
    }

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

    // Yield to the async runtime between enrichment steps so UI
    // events (sidebar clicks, activity log updates) can be processed.
    tokio::task::yield_now().await;
    if enrich_shutdown.is_triggered() {
        log::info!("Enrichment stopping early for {enrich_dl_id} (app shutting down)");
        return;
    }

    // `pending_main_lyrics` has held these files since
    // they were known (above); it is cleared after
    // Step 2g, before the renames.
    set_label(
        "Converting lyrics (Enhanced LRC)…",
        ProgressStage::LyricsConversion.weight(),
    );
    emit_download_log(
        &enrich_app,
        &enrich_dl_id,
        &format!("▶ Lyrics processing started{}", album_context()),
    );
    // --- Step 2: Enhanced LRC conversion (opt-in, default on) ---
    // When enabled, converts TTML sidecar files to Enhanced LRC
    // with word-by-word timestamps. Saves a `.lrc` sidecar file
    // and embeds the Enhanced LRC in M4A/M4V metadata.
    // Falls back to standard line-level LRC for songs without
    // word-level timing in their TTML.
    if enrich_settings.enhanced_lrc {
        set_label(
            "Generating Enhanced LRC…",
            ProgressStage::LyricsConversion.weight(),
        );
        emit_download_log(
            &enrich_app,
            &enrich_dl_id,
            "Converting TTML lyrics to Enhanced LRC (word-by-word sync)…",
        );
        // Offload Enhanced LRC processing to a blocking thread.
        // The function is pure sync I/O (std::fs + mp4ameta Tag)
        // that would starve tokio on slow FUSE mounts.
        let lrc_files = lyrics_targets.clone();
        match super::lyrics_steps::run_blocking_held(&enrich_in_flight, move || {
            super::lyrics_steps::enhanced_lrc_for_files(
                &lrc_files,
                enrich_settings.keep_lyrics_sidecar,
            )
        })
        .await
        .unwrap_or_else(|e| Err(format!("LRC task panicked: {e}")))
        {
            Ok(count) if count > 0 => {
                log::info!("Enhanced LRC generated for {count} file(s) for {enrich_dl_id}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Enhanced LRC generated for {count} file(s)"),
                );
            }
            Ok(_) => {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    "No TTML lyrics files found for Enhanced LRC conversion",
                );
            }
            Err(e) => {
                log::debug!("Enhanced LRC conversion skipped for {enrich_dl_id}: {e}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Enhanced LRC conversion skipped: {e}"),
                );
            }
        }
    }

    // --- Step 2b: Lyrics format fallback ---
    // If the primary lyrics format (TTML when Enhanced LRC is
    // active) didn't produce lyrics for all tracks, retry with
    // fallback formats. Audio: TTML → LRC → SRT.
    // Video: TTML → SRT → LRC. The chain stops as soon as
    // lyrics coverage matches the number of media files.
    tokio::task::yield_now().await;
    if enrich_settings.lyrics_fallback_enabled
        && !enrich_settings.no_synced_lyrics
        && !enrich_shutdown.is_triggered()
    {
        run_lyrics_fallback(
            &enrich_app,
            &enrich_dl_id,
            &lyrics_targets,
            &enrich_run_urls,
            &enrich_settings,
            &enrich_primary_options,
            &enrich_run_folder,
        )
        .await;
    }

    // --- Step 2c: WebVTT subtitle generation (opt-in) ---
    // When enabled, converts existing lyrics sidecars (TTML, SRT,
    // or LRC) to WebVTT (.vtt) format for web video player
    // compatibility. Source priority: TTML → SRT → LRC.
    // Runs after lyrics fallback so all available sources are present.
    tokio::task::yield_now().await;
    if enrich_settings.generate_webvtt
        && enrich_settings.keep_lyrics_sidecar
        && !enrich_shutdown.is_triggered()
    {
        set_label(
            "Generating WebVTT subtitles…",
            ProgressStage::LyricsConversion.weight(),
        );
        emit_download_log(&enrich_app, &enrich_dl_id, "Generating WebVTT subtitles…");
        let vtt_files = lyrics_targets.clone();
        match super::lyrics_steps::run_blocking_held(&enrich_in_flight, move || {
            super::lyrics_steps::webvtt_for_files(&vtt_files)
        })
        .await
        .unwrap_or_else(|e| Err(format!("VTT task panicked: {e}")))
        {
            Ok(count) if count > 0 => {
                log::info!("Generated {count} WebVTT file(s) for {enrich_dl_id}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Generated {count} WebVTT subtitle(s)"),
                );
            }
            Ok(_) => {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    "No lyrics files found for WebVTT conversion",
                );
            }
            Err(e) => {
                log::debug!("WebVTT generation skipped for {enrich_dl_id}: {e}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("WebVTT generation skipped: {e}"),
                );
            }
        }
    }

    // --- Step 2d: Rich SRT generation (opt-in, default on) ---
    // When enabled, converts TTML files to format-rich SRT with
    // styling tags (bold, italic, underline, colour). If a plain
    // SRT already exists (from GAMDL or lyrics fallback), the
    // rich SRT replaces it since TTML has richer data.
    tokio::task::yield_now().await;
    if enrich_settings.generate_rich_srt
        && enrich_settings.keep_lyrics_sidecar
        && !enrich_shutdown.is_triggered()
    {
        set_label(
            "Generating Rich SRT…",
            ProgressStage::LyricsConversion.weight(),
        );
        emit_download_log(
            &enrich_app,
            &enrich_dl_id,
            "Generating rich SRT subtitles from TTML…",
        );
        let srt_files = lyrics_targets.clone();
        match super::lyrics_steps::run_blocking_held(&enrich_in_flight, move || {
            super::lyrics_steps::rich_srt_for_files(&srt_files)
        })
        .await
        .unwrap_or_else(|e| Err(format!("Rich SRT task panicked: {e}")))
        {
            Ok(count) if count > 0 => {
                log::info!("Generated {count} rich SRT file(s) for {enrich_dl_id}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Generated {count} rich SRT subtitle(s)"),
                );
            }
            Ok(_) => {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    "No TTML files found for rich SRT generation",
                );
            }
            Err(e) => {
                log::debug!("Rich SRT generation skipped for {enrich_dl_id}: {e}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Rich SRT generation skipped: {e}"),
                );
            }
        }
    }

    // --- Step 2e: Subtitle embedding (opt-in) ---
    // When enabled, embeds SRT and WebVTT sidecar content into
    // MP4/M4A/M4V containers as freeform atoms.
    tokio::task::yield_now().await;
    if enrich_settings.embed_subtitles && !enrich_shutdown.is_triggered() {
        set_label(
            "Embedding subtitle sidecars…",
            ProgressStage::LyricsConversion.weight(),
        );
        emit_download_log(
            &enrich_app,
            &enrich_dl_id,
            "Embedding subtitles in media files…",
        );
        let embed_files = lyrics_targets.clone();
        match super::lyrics_steps::run_blocking_held(&enrich_in_flight, move || {
            super::lyrics_steps::embed_subtitles_for_files(&embed_files)
        })
        .await
        .unwrap_or_else(|e| Err(format!("Subtitle embed task panicked: {e}")))
        {
            Ok(count) if count > 0 => {
                log::info!("Embedded subtitles in {count} file(s) for {enrich_dl_id}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Embedded subtitles in {count} file(s)"),
                );
            }
            Ok(_) => {}
            Err(e) => {
                log::debug!("Subtitle embedding skipped for {enrich_dl_id}: {e}");
            }
        }
    }

    // --- Step 2f: ASS subtitle generation (opt-in) ---
    // When enabled, generates ASS (Advanced SubStation Alpha)
    // subtitle files from TTML or WebVTT with rich styling
    // (colours, bold, italic, positioning, background vocals).
    tokio::task::yield_now().await;
    if enrich_settings.generate_ass
        && enrich_settings.keep_lyrics_sidecar
        && !enrich_shutdown.is_triggered()
    {
        set_label(
            "Generating ASS subtitles…",
            ProgressStage::LyricsConversion.weight(),
        );
        emit_download_log(&enrich_app, &enrich_dl_id, "Generating ASS subtitles…");
        let ass_files = lyrics_targets.clone();
        match super::lyrics_steps::run_blocking_held(&enrich_in_flight, move || {
            super::lyrics_steps::ass_for_files(&ass_files)
        })
        .await
        .unwrap_or_else(|e| Err(format!("ASS task panicked: {e}")))
        {
            Ok(count) if count > 0 => {
                log::info!("Generated {count} ASS file(s) for {enrich_dl_id}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Generated {count} ASS subtitle(s)"),
                );
            }
            Ok(_) => {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    "No source files found for ASS generation",
                );
            }
            Err(e) => {
                log::debug!("ASS generation skipped for {enrich_dl_id}: {e}");
            }
        }
    }

    tokio::task::yield_now().await;
    if enrich_shutdown.is_triggered() {
        log::info!("Enrichment stopping early for {enrich_dl_id} (app shutting down)");
        return;
    }

    // --- Step 2g: Lyricsfile (.lyrics) generation (opt-in, #596) ---
    // When enabled, converts the TTML sidecar GAMDL emitted
    // into a Lyricsfile YAML sidecar via the shared
    // `meedya_lyrics::Lyricsfile::from_ttml` upstream crate
    // (MeedyaSuite-core#34). Preserves Apple Music's
    // word-level timing in a vendor-neutral format that
    // LRCGET + LRCLIB consume directly. Default off — the
    // format is officially experimental per LRCGET 2.0
    // release notes.
    if enrich_settings.generate_lyricsfile
        && enrich_settings.keep_lyrics_sidecar
        && !enrich_shutdown.is_triggered()
    {
        set_label(
            "Generating Lyricsfile (.lyrics) sidecars…",
            ProgressStage::LyricsConversion.weight(),
        );
        emit_download_log(
            &enrich_app,
            &enrich_dl_id,
            "Generating Lyricsfile (.lyrics) sidecars…",
        );
        let lf_files = lyrics_targets.clone();
        let lf_default_title = album_metadata
            .as_ref()
            .and_then(|m| m.tracks.first())
            .map(|t| t.name.clone())
            .unwrap_or_else(|| "Untitled".to_string());
        let lf_default_artist = album_metadata
            .as_ref()
            .and_then(|m| m.artist_name.clone())
            .unwrap_or_else(|| "Unknown Artist".to_string());
        match super::lyrics_steps::run_blocking_held(&enrich_in_flight, move || {
            super::lyrics_steps::lyricsfile_for_files(
                &lf_files,
                &lf_default_title,
                &lf_default_artist,
            )
        })
        .await
        .unwrap_or_else(|e| Err(format!("Lyricsfile task panicked: {e}")))
        {
            Ok(count) if count > 0 => {
                log::info!("Generated {count} Lyricsfile sidecar(s) for {enrich_dl_id}");
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Generated {count} Lyricsfile (.lyrics) sidecar(s)"),
                );
            }
            Ok(_) => {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    "No TTML sources found for Lyricsfile generation",
                );
            }
            Err(e) => {
                log::debug!("Lyricsfile generation skipped for {enrich_dl_id}: {e}");
            }
        }
    }

    // Every lyrics step has run: nothing is left for the
    // extra-copy task to finish. Cleared BEFORE the
    // renames, so the paths it held are never stale.
    if let Ok(mut pending) = enrich_pending_main.lock() {
        *pending = None;
    }

    tokio::task::yield_now().await;
    if enrich_shutdown.is_triggered() {
        log::info!("Enrichment stopping early for {enrich_dl_id} (app shutting down)");
        return;
    }

    // --- Per-file renames, after every lyrics step ---
    // The advisory suffix (`[Explicit]` / `[Clean]`) and
    // then the format suffix (`[Lossless]`, …) on each of
    // the primary download's tracks, each time moving its
    // `.ttml`, `.lrc`, `.srt`, `.vtt`, `.ass` and `.lyrics`
    // along. Extra-format copies that arrived meanwhile
    // are left to the final pass after they finish.
    //
    // First the album FOLDER's advisory suffix
    // (`Album` → `Album [Explicit]`). It used to come
    // first of all, because the companions were already
    // writing into the suffixed folder by then; they are
    // now held until this is done, and are pointed at
    // whichever folder really holds the files.
    let mut file_codecs = file_codecs;
    let mut file_albums = file_albums;
    let mut this_download_paths = this_download_paths;
    // Which files this run wrote (judged at snapshot
    // time), followed through the folder rename below.
    let mut written_now: std::collections::BTreeSet<std::path::PathBuf> =
        fresh_files.iter().cloned().collect();
    if enrich_settings.content_advisory_in_filenames && !enrich_keeps_folder_name {
        if let Some(ref meta) = album_metadata {
            let new_dir =
                super::metadata_tag_service::apply_advisory_folder_suffix(&album_dir, meta);
            if new_dir != album_dir {
                let (old, new) = (
                    std::path::PathBuf::from(&album_dir),
                    std::path::PathBuf::from(&new_dir),
                );
                this_download_paths = super::lyrics_pass::remap_under_renamed_folder(
                    &this_download_paths,
                    &old,
                    &new,
                );
                file_codecs = file_codecs
                    .into_iter()
                    .map(|(p, c)| (super::lyrics_pass::remap_path(&p, &old, &new), c))
                    .collect();
                file_albums = file_albums
                    .into_iter()
                    .map(|(p, i)| (super::lyrics_pass::remap_path(&p, &old, &new), i))
                    .collect();
                written_now = written_now
                    .iter()
                    .map(|p| super::lyrics_pass::remap_path(p, &old, &new))
                    .collect();
                album_dir = new_dir.clone();
                if single_album_link {
                    companion_gate.set_album_dir(Some(new_dir.clone()));
                }
                // Update queue item's output_path so "Open Folder" works
                let mut q = enrich_queue.lock().await;
                if let Some(item) = q.items.iter_mut().find(|i| i.status.id == enrich_dl_id) {
                    if item.run_output.is_some() {
                        item.run_output = Some(new_dir.clone());
                    }
                    item.status.output_path = Some(new_dir);
                }
            }
        }
    }
    // Whether every primary file was tagged with a known
    // format, so the format suffix could be added to
    // each — and (below) whether every rename really
    // landed. If not, the companions add a suffix to all
    // of their files instead, so none can take a
    // primary file's plain name.
    let every_file_has_its_format = codec.is_some()
        && this_download_paths
            .iter()
            .filter(|p| p.is_file())
            .all(|p| file_codecs.iter().any(|(f, _)| f == p));
    // Only THIS download's files are renamed. Older
    // files in the folder keep their names (a later
    // download used to rename every tagged file there).
    let renamed_primary = super::metadata_tag_service::apply_deferred_file_renames(
        &this_download_paths,
        download_albums.albums.len() > usize::from(download_albums.has_primary),
        &download_albums.albums,
        &file_albums,
        &file_codecs,
        enrich_settings.content_advisory_in_filenames,
    );
    log::debug!(
        "Per-file renames done for {enrich_dl_id}: {} file(s)",
        renamed_primary.len()
    );
    // Every name is final: the companions may start.
    // The formats detected in the primary's files (one
    // each), so companions skip a format the main
    // download already has and steer clear of the
    // suffixes enrichment just renamed its files with.
    // The protection list: the format of EVERY file the
    // renames above named by format, so a companion can
    // never be planned in a format whose suffix a
    // primary file now carries (even one the album guard
    // left out of the per-track list).
    let detected_codecs = super::lyrics_pass::protection_codecs(&renamed_primary);
    // What the final advisory pass after the companions
    // may touch: this download's files at their final
    // names, plus whatever appears in the folder from
    // now on (taken BEFORE the companions are let go).
    if let Ok(mut scope) = enrich_advisory_scope.lock() {
        *scope = Some(super::lyrics_pass::AdvisoryScope {
            dir: std::path::PathBuf::from(&album_dir),
            this_download: renamed_primary
                .iter()
                .map(|r| r.final_path.clone())
                .collect(),
            before_companions: super::lyrics_pass::audio_files_in(std::path::Path::new(&album_dir)),
            // Taken at the same moment, so a `.ttml`
            // the extra copies write is told from an
            // older one without using file times.
            ttml_before_companions: super::lyrics_pass::ttml_files_in(std::path::Path::new(
                &album_dir,
            )),
            // When this download started, so the extra-
            // copy step can tell the lyric files this
            // download made from older ones.
            download_started_at: crate::utils::time_compat::parse_rfc3339(&enrich_started_at)
                .map(std::time::SystemTime::from),
            // Only files this run wrote may be upgraded
            // from an extra copy, at their final names.
            written_this_run: Some(
                renamed_primary
                    .iter()
                    .filter(|r| written_now.contains(&r.original_path))
                    .map(|r| r.final_path.clone())
                    .collect(),
            ),
        });
    }
    // Save what the stages so far did (#759), now that
    // every file has its final name. Each lyrics file
    // is looked for beside the file's FINAL name, which
    // the renames above carried it to.
    {
        use crate::services::enrichment_gaps::EnrichmentStage as Stage;
        use crate::services::enrichment_record::Outcome;
        let final_targets: Vec<std::path::PathBuf> = lyrics_targets
            .iter()
            .map(|t| {
                renamed_primary
                    .iter()
                    .find(|r| &r.original_path == t)
                    .map_or_else(|| t.clone(), |r| r.final_path.clone())
            })
            .collect();
        let mut log = stage_log.lock().unwrap_or_else(|e| e.into_inner());
        log.record_whole(
            Stage::AppleMusicApiMetadata,
            if is_library {
                Outcome::NothingAvailable
            } else if album_metadata.is_some() {
                Outcome::Done
            } else {
                Outcome::Failed
            },
        );
        if !is_library {
            log.record_whole(Stage::ItunesLookup, itunes_outcome);
        }
        if let Some(o) = super::lyrics_pass::step_1b_record_outcome(&step_1b) {
            log.record_whole(Stage::SyllableLyrics, o);
        }
        log.record_sidecar(
            Stage::EnhancedLrc,
            enrich_settings.enhanced_lrc,
            &final_targets,
            "lrc",
        );
        log.record_sidecar(
            Stage::RichSrt,
            enrich_settings.generate_rich_srt,
            &final_targets,
            "srt",
        );
        log.record_sidecar(
            Stage::WebVtt,
            enrich_settings.generate_webvtt,
            &final_targets,
            "vtt",
        );
        log.record_sidecar(
            Stage::AssSubtitles,
            enrich_settings.generate_ass,
            &final_targets,
            "ass",
        );
        log.record_sidecar(
            Stage::Lyricsfile,
            enrich_settings.generate_lyricsfile,
            &final_targets,
            "lyrics",
        );
        log.record_whole(
            Stage::ContentAdvisorySuffix,
            if !enrich_settings.content_advisory_in_filenames {
                Outcome::Off
            } else if super::metadata_tag_service::renames_complete(&renamed_primary) {
                Outcome::Done
            } else {
                Outcome::Failed
            },
        );
        record_stages(
            &album_dir,
            &enrich_urls,
            manifest_primary_id.as_deref(),
            &log,
        );
    }
    // The same artist and fallback title the Lyricsfile
    // step above used, for the extra copies' files.
    companion_gate.set_lyricsfile_defaults(
        album_metadata.as_ref().and_then(|m| m.artist_name.clone()),
        album_metadata
            .as_ref()
            .and_then(|m| m.tracks.first())
            .map(|t| t.name.clone()),
    );
    companion_gate.set_other_album_dirs(other_album_dirs);
    companion_gate.release(
        every_file_has_its_format
            && super::metadata_tag_service::renames_complete(&renamed_primary),
        detected_codecs,
        split.tracks,
        album_tracks,
        split.unplaceable,
        super::lyrics_pass::GateAlbumFacts {
            name: album_metadata.as_ref().and_then(|m| m.album_name.clone()),
            // Each extra copy gets its own album's
            // date, matched by song number; with a
            // single album, every copy gets it.
            stamps: super::metadata_tag_service::DownloadStamps::from_albums(&download_albums),
        },
    );

    emit_download_log(
        &enrich_app,
        &enrich_dl_id,
        &format!("✓ Lyrics processing completed{}", album_context()),
    );

    set_label(
        "Downloading animated artwork…",
        ProgressStage::AnimatedArtwork.weight(),
    );
    emit_download_log(
        &enrich_app,
        &enrich_dl_id,
        &format!("▶ Animated artwork started{}", album_context()),
    );
    // --- Step 3: Animated artwork download ---
    // Reuse the AlbumMetadata from enrichment to avoid a
    // duplicate API call. Falls back to a fresh API call
    // if enrichment didn't produce metadata.
    if enrich_settings.animated_artwork_enabled {
        emit_download_log(&enrich_app, &enrich_dl_id, "Downloading animated artwork…");
        let artwork_result = if let Some(ref metadata) = album_metadata {
            super::animated_artwork_service::process_album_artwork_from_metadata(
                &enrich_app,
                metadata,
                &album_dir,
            )
            .await
        } else {
            super::animated_artwork_service::process_album_artwork(
                &enrich_app,
                &enrich_urls,
                &album_dir,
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
                emit_artwork_variant_log(&enrich_app, &enrich_dl_id, "square", &result.square);
                emit_artwork_variant_log(&enrich_app, &enrich_dl_id, "portrait", &result.portrait);
                // #538: album-level 16:9 spotlight video.
                emit_artwork_variant_log(
                    &enrich_app,
                    &enrich_dl_id,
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
                                &enrich_app,
                                &enrich_dl_id,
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
                                &enrich_app,
                                &enrich_dl_id,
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
                                &enrich_app,
                                &enrich_dl_id,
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
                    &enrich_app,
                    &enrich_dl_id,
                    &format!("Animated artwork skipped: {e}"),
                );
            }
        }
    } else {
        emit_download_log(
            &enrich_app,
            &enrich_dl_id,
            "Animated artwork disabled in settings",
        );
    }

    if enrich_shutdown.is_triggered() {
        log::info!("Enrichment stopping early for {enrich_dl_id} (app shutting down)");
        return;
    }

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
                &enrich_app,
                &enrich_dl_id,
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
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    "Downloading artist promo video…",
                );
                match super::animated_artwork_service::download_artist_promo_video(
                    &enrich_app,
                    &aid,
                    &storefront,
                    &album_dir,
                )
                .await
                {
                    Ok(true) => {
                        emit_download_log(
                            &enrich_app,
                            &enrich_dl_id,
                            "Artist promo video downloaded",
                        );
                    }
                    Ok(false) => {
                        emit_download_log(
                            &enrich_app,
                            &enrich_dl_id,
                            "No artist promo video available (or already downloaded)",
                        );
                    }
                    Err(e) => {
                        log::debug!("Artist promo video failed for {enrich_dl_id}: {e}");
                        emit_download_log(
                            &enrich_app,
                            &enrich_dl_id,
                            &format!("Artist promo video skipped: {e}"),
                        );
                    }
                }
            } else {
                emit_download_log(
                    &enrich_app,
                    &enrich_dl_id,
                    "Artist promo video skipped (no artist ID in metadata)",
                );
            }
        }
    }

    if enrich_shutdown.is_triggered() {
        log::info!("Enrichment stopping early for {enrich_dl_id} (app shutting down)");
        return;
    }

    emit_download_log(
        &enrich_app,
        &enrich_dl_id,
        &format!("✓ Animated artwork completed{}", album_context()),
    );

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
    // Moved into the parallel join (#779 Option 2) so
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

    if enrich_shutdown.is_triggered() {
        log::info!("Enrichment stopping early for {enrich_dl_id} (app shutting down)");
        return;
    }

    // Save what Steps 4, 5 and 6b did (#759).
    record_stages(
        &album_dir,
        &enrich_urls,
        manifest_primary_id.as_deref(),
        &stage_log.lock().unwrap_or_else(|e| e.into_inner()),
    );

    emit_download_log(
        &enrich_app,
        &enrich_dl_id,
        &format!(
            "✓ AcoustID + MusicBrainz lookup + ReplayGain completed{}",
            album_context()
        ),
    );

    set_label(
        "Music video discovery…",
        ProgressStage::MusicVideoDiscovery.weight(),
    );

    // Snapshot the MV file count under the user's output
    // root BEFORE Step 6 / 6b run, so we can write the
    // *actual* count of MV companions produced into
    // `item.status.mv_companion_count` for the
    // completion-task companion-wait deadline (#776).
    // Pre-fix the deadline used a `min(track_count, 30)`
    // estimate — fine for the conservative case but
    // generous when the album has only a few MVs and
    // tight when it has more than 30.
    //
    // Nothing set anywhere with GAMDL 3 ⇒ where it
    // saves is not known; skip tracking (the heuristic
    // estimate at the completion-task site stays in
    // effect for those items).
    let mv_root = enrich_run_folder
        .folder_for_installed_gamdl()
        .map(|p| p.to_string_lossy().into_owned());
    let mv_pre_count = mv_root
        .as_deref()
        .map(|root| snapshot_video_files(root).len());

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
    // The MusicBrainz lookup itself ran in parallel with AcoustID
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

    // Enrichment is finished — clear the per-item label
    // so the bar caption reverts to the track context
    // (Path 2 in `formatActiveItemCaption`) until the
    // next stage takes over (companion supervisor's
    // `Companion: downloading…`, the post-companion
    // advisory pass's `Applying [Explicit]/[Clean]
    // suffixes…`, or `set_complete` clearing on the
    // happy path with neither configured).
    //
    // Pre-fix this line called `set_label("Finalising
    // metadata...", …)` AFTER the manifest write — but
    // at that point enrichment is *done*, not
    // finalising, and the label persisted as the
    // visible caption through every subsequent gap
    // (enrichment→companion handoff, companion→
    // advisory handoff, etc.). The screenshot the
    // user reported on 2026-05-11 caught one of those
    // gaps and showed "Finalising metadata…" while
    // the activity log was reporting fresh GAMDL
    // companion track downloads. Clearing here keeps
    // the caption honest.
    {
        let mut q = enrich_queue.lock().await;
        q.clear_processing_label(&enrich_dl_id);
    }

    emit_download_log(
        &enrich_app,
        &enrich_dl_id,
        "✓ All enrichment stages completed",
    );
}

/// Test helper: `processing.rs` with the tidying-up task's text put back
/// where it used to sit, so the source-text tests keep reading one text in
/// the old order (#1209). Nothing is skipped: the task body is the whole
/// text of this file after the unpacking line, indented as it was.
#[cfg(test)]
fn processing_source() -> String {
    const START: &str = "Some(tokio::spawn(super::enrichment::run(";
    const END: &str = "\n                            )))\n";
    let processing = include_str!("../processing.rs");
    let this = include_str!("mod.rs");
    let cut = this.find("} = ctx;\n").expect("the unpacking line") + "} = ctx;\n".len();
    let body_end = this.find("\n/// Test helper").expect("the helper follows");
    let body = this[cut..body_end].trim_end().trim_end_matches('}');
    let indented: String = body
        .lines()
        .map(|l| {
            if l.is_empty() {
                String::new()
            } else {
                format!("{}{l}", " ".repeat(24))
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let from = processing.find(START).expect("the task is started here");
    let to = from + processing[from..].find(END).expect("end of the call") + END.len();
    format!("{}{}\n{}", &processing[..from], indented, &processing[to..])
}

/// `processing_source()`, made once and kept for the tests.
#[cfg(test)]
pub(crate) fn processing_text() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(processing_source)
}
