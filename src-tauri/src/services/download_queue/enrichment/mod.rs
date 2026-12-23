// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// The per-download tidying-up task ("enrichment"): tags, lyrics files,
// renames, artwork, fingerprints, loudness, links. Moved out of
// `processing.rs` without any change to what it does (#1209); the steps run
// in the same order as before, pinned by `enrichment_golden/step_outline.txt`.
//
// Steps are moved out one group at a time (D-143, D-153, D-154): Step 0
// (`itunes.rs`), Step 1b and the word-lyrics pass (`word_lyrics.rs`), Step 1
// tagging and the other album folders (`tagging.rs`), the cover-art post-steps
// and the verbose dump (`cover_art.rs`), Steps 2 to 2g (`lyrics.rs`), the
// per-file renames (`renames.rs`), Steps 3 and 3b (`media.rs`), Steps 4, 5 and
// the MusicBrainz lookup (`lookups.rs`), Steps 6 and 6b (`music_videos.rs`),
// Steps 6c and 6d (`song_links.rs`) and the manifest write (`finish.rs`).
// Still in `run`: the setup, and the glue between the steps (the stop checks,
// the progress captions and the values the steps hand on).

use super::*;

mod cover_art;
mod finish;
mod itunes;
mod lookups;
mod lyrics;
mod media;
mod music_videos;
mod renames;
mod song_links;
mod tagging;
mod word_lyrics;

/// Everything the task needs from the download that started it. Read-only
/// inputs only; the task unpacks them under their old names.
pub(super) struct EnrichCtx {
    pub(super) enrich_app: AppHandle,
    pub(super) enrich_urls: Vec<String>,
    /// The links were rewritten by duplicate detection (D-156): not a real
    /// single-song download.
    pub(super) enrich_urls_rewritten: bool,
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

/// The values nearly every step reads and none changes while it runs, handed
/// to a moved step as one argument instead of nine. Made fresh where a step is
/// called (so `album_dir`, which one step changes, is always its current
/// value). A moved step unpacks it under the old names, outside its
/// `[moved: begin]` / `[moved: end]` body (D-153).
#[derive(Clone, Copy)]
pub(super) struct Shared<'a> {
    pub(super) app: &'a AppHandle,
    pub(super) dl_id: &'a String,
    pub(super) urls: &'a Vec<String>,
    /// The links as the person gave them, for the download record (a
    /// stand-alone `/song/` link is read as an album link only for the steps).
    pub(super) manifest_urls: &'a Vec<String>,
    pub(super) settings: &'a AppSettings,
    pub(super) shutdown: &'a ShutdownSignal,
    pub(super) queue: &'a QueueHandle,
    pub(super) in_flight: &'a super::lyrics_steps::InFlightWrites,
    pub(super) album_dir: &'a String,
    pub(super) album_metadata: &'a Option<super::apple_music_api::AlbumMetadata>,
}

/// Runs the tidying-up for one download.
#[allow(clippy::too_many_lines)]
pub(super) async fn run(ctx: EnrichCtx) {
    let EnrichCtx {
        enrich_app,
        enrich_urls,
        enrich_urls_rewritten,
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
    // A staged download is not moved after a fault in here (#1448).
    let _fault = super::staging::writers::note_a_fault(&enrich_attempt);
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
    let manifest_urls: Vec<String> = enrich_urls.clone();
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
    let album_dir = match resolved_album_dir {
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
        &manifest_urls,
        album_metadata.as_ref(),
        &enrich_settings,
        &enrich_started_at,
        None,
        manifest_primary_id.as_deref(),
        manifest_companion_tiers.clone(),
    );

    // [moved: call itunes::look_up]
    let itunes::ItunesOutcome {
        mut itunes_tracks,
        itunes_outcome,
    } = itunes::look_up(
        &enrich_app,
        &enrich_dl_id,
        &enrich_urls,
        &enrich_lookup,
        is_library,
    )
    .await;
    // [moved: call end]

    // [moved: call word_lyrics::step_1b]
    let (step_1b, step_1b_wrote) = word_lyrics::step_1b(
        &Shared {
            app: &enrich_app,
            dl_id: &enrich_dl_id,
            urls: &enrich_urls,
            manifest_urls: &manifest_urls,
            settings: &enrich_settings,
            shutdown: &enrich_shutdown,
            queue: &enrich_queue,
            in_flight: &enrich_in_flight,
            album_dir: &album_dir,
            album_metadata: &album_metadata,
        },
        &primary_files,
        &fresh_files,
        primary_suffix,
        &set_label,
    )
    .await;
    // [moved: call end]

    tokio::task::yield_now().await;
    if enrich_shutdown.is_triggered() {
        log::info!("Enrichment stopping early for {enrich_dl_id} (app shutting down)");
        return;
    }

    // [moved: call word_lyrics::word_pass]
    word_lyrics::word_pass(
        &Shared {
            app: &enrich_app,
            dl_id: &enrich_dl_id,
            urls: &enrich_urls,
            manifest_urls: &manifest_urls,
            settings: &enrich_settings,
            shutdown: &enrich_shutdown,
            queue: &enrich_queue,
            in_flight: &enrich_in_flight,
            album_dir: &album_dir,
            album_metadata: &album_metadata,
        },
        &enrich_primary_options,
        enrich_primary_clean,
        &enrich_primary_version,
        &enrich_download_folder,
        &enrich_run_folder,
        &enrich_run_urls,
        &enrich_attempt,
        &step_1b,
        &primary_files,
        is_library,
        &set_label,
    )
    .await;
    // [moved: call end]

    tokio::task::yield_now().await;
    if enrich_shutdown.is_triggered() {
        log::info!("Enrichment stopping early for {enrich_dl_id} (app shutting down)");
        return;
    }

    // [moved: call tagging::step_1]
    let (file_codecs, album_matched_files, file_albums) = tagging::step_1(
        &Shared {
            app: &enrich_app,
            dl_id: &enrich_dl_id,
            urls: &enrich_urls,
            manifest_urls: &manifest_urls,
            settings: &enrich_settings,
            shutdown: &enrich_shutdown,
            queue: &enrich_queue,
            in_flight: &enrich_in_flight,
            album_dir: &album_dir,
            album_metadata: &album_metadata,
        },
        &set_label,
        &fresh_files,
        &codec,
        &download_albums,
        enrich_native_priority,
        &primary_files,
        &mut itunes_tracks,
    )
    .await;
    // [moved: call end]

    // [moved: call tagging::other_folders]
    let other_album_dirs = tagging::other_folders(
        &Shared {
            app: &enrich_app,
            dl_id: &enrich_dl_id,
            urls: &enrich_urls,
            manifest_urls: &manifest_urls,
            settings: &enrich_settings,
            shutdown: &enrich_shutdown,
            queue: &enrich_queue,
            in_flight: &enrich_in_flight,
            album_dir: &album_dir,
            album_metadata: &album_metadata,
        },
        &codec,
        &download_albums,
        is_library,
        &other_album_refs,
        &enrich_attempt,
        &enrich_download_folder,
        &enrich_started_at,
        &enrich_primary_options,
        &enrich_primary_version,
        &enrich_music_before,
        enrich_reported_paths,
        enrich_native_priority,
    )
    .await;
    // [moved: call end]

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
    let is_song_link = links_are_single_song(&enrich_urls, enrich_urls_rewritten);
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

    // [moved: call cover_art::cover_and_dump]
    cover_art::cover_and_dump(
        &enrich_app,
        &enrich_dl_id,
        &enrich_settings,
        &stage_log,
        &album_metadata,
        &album_dir,
    )
    .await;
    // [moved: call end]

    // Yield to the async runtime between enrichment steps so UI
    // events (sidebar clicks, activity log updates) can be processed.
    tokio::task::yield_now().await;
    if enrich_shutdown.is_triggered() {
        log::info!("Enrichment stopping early for {enrich_dl_id} (app shutting down)");
        return;
    }

    // [moved: call lyrics::steps_2_to_2f]
    lyrics::steps_2_to_2f(
        &enrich_app,
        &enrich_dl_id,
        &enrich_run_urls,
        &enrich_settings,
        &enrich_shutdown,
        &enrich_primary_options,
        &enrich_run_folder,
        &enrich_in_flight,
        &lyrics_targets,
        &set_label,
        &album_context,
    )
    .await;
    // [moved: call end]

    tokio::task::yield_now().await;
    if enrich_shutdown.is_triggered() {
        log::info!("Enrichment stopping early for {enrich_dl_id} (app shutting down)");
        return;
    }

    // [moved: call lyrics::step_2g]
    lyrics::step_2g(
        &enrich_app,
        &enrich_dl_id,
        &enrich_settings,
        &enrich_shutdown,
        &enrich_in_flight,
        &enrich_pending_main,
        &album_metadata,
        &lyrics_targets,
        &set_label,
    )
    .await;
    // [moved: call end]

    tokio::task::yield_now().await;
    if enrich_shutdown.is_triggered() {
        log::info!("Enrichment stopping early for {enrich_dl_id} (app shutting down)");
        return;
    }

    // [moved: call renames::per_file]
    let (this_download_paths, album_dir) = renames::per_file(
        &Shared {
            app: &enrich_app,
            dl_id: &enrich_dl_id,
            urls: &enrich_urls,
            manifest_urls: &manifest_urls,
            settings: &enrich_settings,
            shutdown: &enrich_shutdown,
            queue: &enrich_queue,
            in_flight: &enrich_in_flight,
            album_dir: &album_dir,
            album_metadata: &album_metadata,
        },
        enrich_keeps_folder_name,
        single_album_link,
        companion_gate,
        &codec,
        &download_albums,
        &enrich_advisory_scope,
        &enrich_started_at,
        &fresh_files,
        &lyrics_targets,
        &stage_log,
        is_library,
        itunes_outcome,
        &step_1b,
        &manifest_primary_id,
        split,
        album_tracks,
        other_album_dirs,
        file_codecs,
        file_albums,
        this_download_paths,
    )
    .await;
    // [moved: call end]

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
    if media::animated_artwork(
        &enrich_app,
        &enrich_dl_id,
        &enrich_urls,
        &enrich_settings,
        &enrich_shutdown,
        &album_metadata,
        &album_dir,
    )
    .await
    {
        return;
    }

    if media::artist_promo_video(
        &enrich_app,
        &enrich_dl_id,
        &enrich_urls,
        &enrich_settings,
        &enrich_shutdown,
        &album_metadata,
        &album_dir,
        &set_label,
    )
    .await
    {
        return;
    }

    emit_download_log(
        &enrich_app,
        &enrich_dl_id,
        &format!("✓ Animated artwork completed{}", album_context()),
    );

    // [moved: call lookups::parallel_lookups]
    let (mv_companion_enabled, musicbrainz_videos, enrich_file_locks) = lookups::parallel_lookups(
        &Shared {
            app: &enrich_app,
            dl_id: &enrich_dl_id,
            urls: &enrich_urls,
            manifest_urls: &manifest_urls,
            settings: &enrich_settings,
            shutdown: &enrich_shutdown,
            queue: &enrich_queue,
            in_flight: &enrich_in_flight,
            album_dir: &album_dir,
            album_metadata: &album_metadata,
        },
        enrich_mv_override,
        is_song_link,
        &this_download_paths,
        &stage_log,
        &set_label,
        &album_context,
    )
    .await;
    // [moved: call end]

    if enrich_shutdown.is_triggered() {
        log::info!("Enrichment stopping early for {enrich_dl_id} (app shutting down)");
        return;
    }

    // Save what Steps 4, 5 and 6b did (#759).
    record_stages(
        &album_dir,
        &manifest_urls,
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

    // [moved: call music_videos::companions_and_count]
    music_videos::companions_and_count(
        &Shared {
            app: &enrich_app,
            dl_id: &enrich_dl_id,
            urls: &enrich_urls,
            manifest_urls: &manifest_urls,
            settings: &enrich_settings,
            shutdown: &enrich_shutdown,
            queue: &enrich_queue,
            in_flight: &enrich_in_flight,
            album_dir: &album_dir,
            album_metadata: &album_metadata,
        },
        &enrich_run_folder,
        mv_companion_enabled,
        musicbrainz_videos,
        &mv_root,
        mv_pre_count,
    )
    .await;
    // [moved: call end]

    // [moved: call song_links::look_up_and_write]
    let song_links::SongLinkOutcome {
        cross_platform_urls,
        songlink_failed,
        songlink_links_found,
    } = song_links::look_up_and_write(
        &Shared {
            app: &enrich_app,
            dl_id: &enrich_dl_id,
            urls: &enrich_urls,
            manifest_urls: &manifest_urls,
            settings: &enrich_settings,
            shutdown: &enrich_shutdown,
            queue: &enrich_queue,
            in_flight: &enrich_in_flight,
            album_dir: &album_dir,
            album_metadata: &album_metadata,
        },
        &enrich_file_locks,
        &set_label,
    )
    .await;
    // [moved: call end]

    // [moved: call finish::write_manifest_and_record]
    finish::write_manifest_and_record(
        &Shared {
            app: &enrich_app,
            dl_id: &enrich_dl_id,
            urls: &enrich_urls,
            manifest_urls: &manifest_urls,
            settings: &enrich_settings,
            shutdown: &enrich_shutdown,
            queue: &enrich_queue,
            in_flight: &enrich_in_flight,
            album_dir: &album_dir,
            album_metadata: &album_metadata,
        },
        &set_label,
        &enrich_started_at,
        cross_platform_urls,
        &manifest_primary_id,
        manifest_companion_tiers,
        songlink_failed,
        songlink_links_found,
        &stage_log,
    );
    // [moved: call end]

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
    // A Windows checkout may hold CRLF line endings; the searches below look
    // for "\n", so every text is put in LF form first (kept for the test run).
    fn lf(text: &str) -> &'static str {
        Box::leak(text.replace("\r\n", "\n").into_boxed_str())
    }
    const START: &str = "Some(tokio::spawn(super::enrichment::run(";
    const END: &str = "\n                            )))\n";
    let processing = lf(include_str!("../processing.rs"));
    let this = lf(include_str!("mod.rs"));
    let cut = this.find("} = ctx;\n").expect("the unpacking line") + "} = ctx;\n".len();
    let body_end = this.find("\n/// Test helper").expect("the helper follows");
    let mut body = this[cut..body_end]
        .trim_end()
        .trim_end_matches('}')
        .to_string();
    // Steps that live in their own files go back where they were called.
    for (module, text) in [("media", lf(include_str!("media.rs")))] {
        for piece in text.split("pub(super) async fn ").skip(1) {
            let name = &piece[..piece.find('(').expect("a name")];
            let from =
                piece.find(") -> bool {\n").expect("the signature ends") + ") -> bool {\n".len();
            let to = piece.rfind("\n    false\n}").expect("the body ends");
            let step = piece[from..to].replace("return true;", "return;");
            let call = format!("    if {module}::{name}(");
            let at = body.find(&call).expect("the call is in the task");
            let end = at
                + body[at..]
                    .find("\n    {\n        return;\n    }\n")
                    .expect("call end");
            let end = end + "\n    {\n        return;\n    }\n".len();
            body.replace_range(at..end, &format!("{step}\n"));
        }
    }
    // Steps moved with markers: each call between `[moved: call MODULE::NAME]`
    // and `[moved: call end]` goes back to the text between `[moved: begin]`
    // and `[moved: end]` of the function it names.
    let files = [
        ("cover_art", lf(include_str!("cover_art.rs"))),
        ("finish", lf(include_str!("finish.rs"))),
        ("itunes", lf(include_str!("itunes.rs"))),
        ("lookups", lf(include_str!("lookups.rs"))),
        ("lyrics", lf(include_str!("lyrics.rs"))),
        ("music_videos", lf(include_str!("music_videos.rs"))),
        ("renames", lf(include_str!("renames.rs"))),
        ("song_links", lf(include_str!("song_links.rs"))),
        ("tagging", lf(include_str!("tagging.rs"))),
        ("word_lyrics", lf(include_str!("word_lyrics.rs"))),
    ];
    let open = "    // [moved: call ";
    let end_marker = "    // [moved: call end]\n";
    while let Some(at) = body.find(open) {
        let named = &body[at + open.len()..];
        let named = &named[..named.find(']').expect("a closing bracket")];
        let (module, name) = named.split_once("::").expect("module::name");
        let text = files
            .iter()
            .find(|(m, _)| *m == module)
            .expect("a known file")
            .1;
        let start = text
            .find(&format!("fn {name}("))
            .expect("the named function");
        let text = &text[start..];
        let from = text.find("    // [moved: begin]\n").expect("begin marker")
            + "    // [moved: begin]\n".len();
        let to = text.find("\n    // [moved: end]").expect("end marker");
        let step = text[from..to].to_string();
        let end = at + body[at..].find(end_marker).expect("call end") + end_marker.len();
        body.replace_range(at..end, &format!("{step}\n"));
    }
    let body = body.as_str();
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

/// Whether the person asked for one song (a real `/album/X?i=Y` or `/song/Y`
/// link, D-139). Links that duplicate detection rewrote from album, playlist
/// or artist links are per-song links only inside the app (D-156), so a whole
/// album is never treated as a single song.
pub(super) fn links_are_single_song(urls: &[String], rewritten: bool) -> bool {
    !rewritten
        && urls.iter().any(|u| {
            super::apple_music_api::parse_apple_music_url(u)
                .is_some_and(|p| p.song_id.is_some() || p.content_type == "song")
        })
}

#[cfg(test)]
mod single_song_tests {
    use super::links_are_single_song;

    #[test]
    fn a_real_song_link_is_a_single_song() {
        let u = vec!["https://music.apple.com/us/album/x/123?i=456".to_string()];
        assert!(links_are_single_song(&u, false));
    }

    #[test]
    fn links_rewritten_by_duplicate_detection_are_not() {
        let u = vec![
            "https://music.apple.com/us/album/x/123?i=456".to_string(),
            "https://music.apple.com/us/album/x/123?i=457".to_string(),
        ];
        assert!(!links_are_single_song(&u, true));
    }

    /// The download record keeps the link the person gave, not the album
    /// link a stand-alone song link is read as for the steps.
    #[test]
    fn the_record_is_written_from_the_original_links() {
        let whole = include_str!("mod.rs").replace("\r\n", "\n");
        let code = whole.split("#[cfg(test)]").next().unwrap();
        assert!(code.contains("write_manifest(\n        &album_dir,\n        &manifest_urls,"));
        assert!(include_str!("finish.rs").contains("manifest_urls: enrich_urls"));
        assert!(include_str!("renames.rs").contains("manifest_urls: enrich_urls"));
    }

    #[test]
    fn an_album_link_is_not() {
        let u = vec!["https://music.apple.com/us/album/x/123".to_string()];
        assert!(!links_are_single_song(&u, false));
    }
}
