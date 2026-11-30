// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// metadata_tag_service.rs -- Post-download metadata enrichment service
// ========================================================================
//
// After GAMDL finishes writing its standard Apple Music metadata (title,
// artist, album art, etc.), this service enriches downloaded M4A files with
// additional metadata tags at multiple levels:
//
//   1. **Codec identification** (always-on):
//      - ALAC: `isLossless = Y`
//      - Dolby Atmos: `SpatialType = Dolby Atmos` (both namespaces)
//      - Binaural (AAC/AAC-HE): `isBinaural = Y` (both namespaces)
//      - Downmix (AAC/AAC-HE): `isDownmix = Y` (both namespaces)
//
//   2. **Source & format tags** (always-on, no API needed):
//      - `SourceStore = Apple Music` (both iTunes and MeedyaMeta namespaces)
//      - `EncodeSource = Web`
//      - `iTunesMediaType = Music`
//      - `isMedley = Y` (when title contains "Medley")
//      - `ChannelConfig = 2.0 / 5.1 / 7.1 / etc.` (via ffprobe)
//
//   3. **Apple Music API metadata** (always-on when MusicKit credentials configured):
//      Tags are written in dual namespaces for maximum compatibility:
//      - `com.apple.iTunes` — player-compatible names (Album* prefix for album scope,
//        no prefix for track scope). Industry-standard alternatives where they exist
//        (LABEL, COPYRIGHT, COMPILATION, TOTALTRACKS).
//      - `MeedyaMeta` — MeedyaDL-branded Apple-sourced tags (Apple* prefix).
//
//      Per-track (iTunes): ISRC, iTunesAdvisory, iTunesArtistID, iTunesCatalogID,
//        StoreID/AppleMusic, AppleDigitalMaster, ReleaseDate, Composer, DurationMs,
//        HasLyrics, PlayParamsId, TrackUrl, PreviewUrl, Genre
//      Per-track (MeedyaMeta): AppleAudioTraits, AppleDigitalMaster, AppleReleaseDate,
//        AppleComposerName, AppleDurationMs, AppleHasLyrics, ApplePlayParamsId,
//        AppleTrackUrl, ApplePreviewUrl, AppleGenres
//      Per-album (iTunes): AlbumAdvisory, AlbumArtistID, AlbumArtistSort, AlbumGenre,
//        UPC, Barcode, LABEL, COPYRIGHT, AlbumReleaseDate, COMPILATION, AlbumIsSingle,
//        AlbumIsComplete, AlbumMasteredForItunes, AlbumTrackCount, TOTALTRACKS,
//        AlbumEditorialNote
//      Per-album (MeedyaMeta): AppleAlbumContentRating, AppleUPC, AppleRecordLabel,
//        AppleCopyright, AppleAlbumReleaseDate, AppleIsCompilation, AppleIsSingle,
//        AppleIsComplete, AppleMasteredForItunes, AppleTrackCount, AppleEditorialNote
//      Artwork URLs: MotionArtURL, MotionArtPortraitURL (both namespaces)
//
// All tags are stored as MP4 "freeform" atoms (the `----` box type), which
// is the standard mechanism for custom metadata in the iTunes/M4A ecosystem.
// The `mp4ameta` crate's `set_data()` + `write_to_path()` only modifies the
// MP4 metadata container atoms without re-encoding or touching the audio
// stream data. Existing tags written by GAMDL are fully preserved.
//
// ## Integration
//
// Called from `download_queue.rs` as a background fire-and-forget task after
// each download completes. The enriched function also returns `AlbumMetadata`
// to be reused by the animated artwork service (avoiding duplicate API calls).
//
// @see download_queue.rs -- Calls apply_enriched_metadata_tags() after download
// @see apple_music_api.rs -- Shared MusicKit auth and API client
// @see mp4ameta docs: https://docs.rs/mp4ameta/

use std::path::{Path, PathBuf};
use std::sync::Arc;

use mp4ameta::{Data, FreeformIdent, Tag};
use tauri::AppHandle;
use tokio::process::Command;

use crate::models::codec_registry::codec_suffix_from_registry;
use crate::models::gamdl_options::SongCodec;
use crate::models::tag_registry::{self, TagRegistry, TAG_REGISTRY};
use crate::services::apple_music_api::AlbumMetadata;
use crate::services::{apple_music_api, config_service, dependency_manager, mediainfo_service};

/// Apple iTunes freeform atom namespace. This is the standard "mean" value
/// used by iTunes, Apple Music, and third-party tagging tools for custom
/// metadata in M4A/MP4 files.
const ITUNES_NAMESPACE: &str = "com.apple.iTunes";

/// MeedyaDL-branded freeform atom namespace. Provides a dedicated namespace
/// for MeedyaDL-specific tags, preventing collisions with any current or
/// future Apple-defined atoms.
pub(crate) const MEEDYADL_NAMESPACE: &str = "MeedyaMeta";

/// Applies codec-specific custom metadata tags to all M4A files in the
/// given output directory.
///
/// Walks the directory (non-recursively for single-track downloads,
/// recursively for album downloads) and tags every `.m4a` file found.
///
/// # Arguments
///
/// * `output_path` -- The download output path. May be a file path (single
///   track) or a directory path (album). If it's a file, only that file
///   is tagged. If it's a directory, all `.m4a` files within it (including
///   subdirectories) are tagged.
/// * `codec` -- The audio codec used for the download. Determines which
///   tags are written:
///   - `SongCodec::Alac` → `isLossless = Y`
///   - `SongCodec::Atmos` → `SpatialType = Dolby Atmos` (both namespaces)
///   - `SongCodec::Ac3` → `SpatialType = Dolby Digital` (both namespaces)
///   - `SongCodec::AacBinaural` / `AacHeBinaural` → `isBinaural = Y` (both namespaces)
///   - `SongCodec::AacDownmix` / `AacHeDownmix` → `isDownmix = Y` (both namespaces)
///   - All other codecs → no tags written (returns Ok immediately)
///
/// # Errors
///
/// Returns `Err(String)` if the output path does not exist or cannot be read.
///
/// # Returns
///
/// * `Ok(count)` -- The number of files successfully tagged.
/// * `Err(message)` -- A human-readable error if the operation fails.
///   Individual file failures are logged at debug level but do not stop
///   processing of remaining files.
///
/// `stamps` says which album each file belongs to and so which last-updated
/// date it gets (see [`DownloadStamps::pick`]). The date is written, in the
/// same pass, as `MeedyaMeta:LastModified` to each file whose album can be
/// told (see [`write_source_last_modified`]); `None`, or a file whose album
/// cannot be told, writes nothing.
///
/// Takes no write lock itself. Callers hold the app-wide lock
/// (`utils::file_locks::global()`) for each file they hand it; the
/// extra-format task calls it with one file at a time for that reason.
pub(crate) fn apply_codec_metadata_tags(
    output_path: &str,
    codec: &SongCodec,
    stamps: Option<&DownloadStamps>,
) -> Result<usize, String> {
    // Codec-specific tags: ALAC, Atmos, AC3, Binaural, Downmix.
    // For non-binaural/downmix codecs (AAC Legacy, AAC, etc.), we still need
    // to clear any inherited isBinaural/isDownmix tags that GAMDL's
    // --fetch-extra-tags may have written from the Apple Music API's audioTraits.
    let format_writer: Box<dyn Fn(&mut Tag)> = match codec {
        SongCodec::Alac => Box::new(|tag: &mut Tag| {
            write_lossless_tags(tag);
            clear_binaural_downmix_tags(tag);
        }),
        SongCodec::Atmos => Box::new(|tag: &mut Tag| {
            write_atmos_tags(tag);
            clear_binaural_downmix_tags(tag);
        }),
        SongCodec::Ac3 => Box::new(|tag: &mut Tag| {
            write_dolby_digital_tags(tag);
            clear_binaural_downmix_tags(tag);
        }),
        SongCodec::AacBinaural | SongCodec::AacHeBinaural => Box::new(write_binaural_tags),
        SongCodec::AacDownmix | SongCodec::AacHeDownmix => Box::new(write_downmix_tags),
        _ => Box::new(clear_binaural_downmix_tags),
    };
    // The format tags and (when known) the file's own album's last-updated
    // date go out together, in the one write per file.
    let tag_writer = |tag: &mut Tag| {
        format_writer(tag);
        if let Some(stamps) = stamps {
            let song_id = song_id_of(tag);
            let disc = tag.disc_number().unwrap_or(1);
            if let Some((album, track)) = stamps.pick(song_id.as_deref(), disc, tag.track_number())
            {
                write_album_stamp(tag, album, track, true);
            }
        }
    };

    let path = Path::new(output_path);
    let mut tagged_count = 0;

    if path.is_file() {
        // Single file: tag it directly if it's an M4A
        if is_m4a(path) {
            match tag_single_file(path, &tag_writer) {
                Ok(()) => tagged_count += 1,
                Err(e) => {
                    log::debug!("Failed to tag {}: {}", path.display(), e);
                }
            }
        }
    } else if path.is_dir() {
        // Directory: walk and tag all M4A files recursively
        tagged_count += tag_directory_recursive(path, &tag_writer);
    } else {
        return Err(format!("Output path does not exist: {output_path}"));
    }

    Ok(tagged_count)
}

/// Tags a single M4A file by opening it, applying the tag writer function,
/// and saving the modified metadata back to disk. Takes no write lock: the
/// caller's per-file loop holds the app-wide lock for the file.
fn tag_single_file(path: &Path, tag_writer: &dyn Fn(&mut Tag)) -> Result<(), String> {
    // Open the M4A file and read its existing metadata
    let mut tag = Tag::read_from_path(path)
        .map_err(|e| format!("Failed to read M4A metadata from {}: {}", path.display(), e))?;

    // Apply the codec-specific custom tags
    tag_writer(&mut tag);

    // Write the modified metadata back to the file
    tag.write_to_path(path)
        .map_err(|e| format!("Failed to write M4A metadata to {}: {}", path.display(), e))?;

    log::debug!("Tagged: {}", path.display());
    Ok(())
}

/// Recursively walks a directory tree and tags all M4A files found.
/// Returns the count of successfully tagged files.
///
/// Migrated to [`crate::utils::fs_walk::walk_dir_depth`] in v1.0.8
/// (#716/1) with `max_depth=3` — matches GAMDL's natural
/// Output/Artist/Album/file shape and covers disc-subfolder splits
/// (Album/Disc 1/track.m4a). Visitor returns `Some(())` per
/// successfully-tagged file; `result.len()` is the count. Filesystem
/// sidecars (._*, .DS_Store, Thumbs.db) skipped (#577).
fn tag_directory_recursive(dir: &Path, tag_writer: &dyn Fn(&mut Tag)) -> usize {
    crate::utils::fs_walk::walk_dir_depth(dir, 3, |path| {
        if crate::utils::fs_safe::is_filesystem_sidecar(path) {
            return None;
        }
        if !path.is_file() || !is_m4a(path) {
            return None;
        }
        match tag_single_file(path, tag_writer) {
            Ok(()) => Some(()),
            Err(e) => {
                log::debug!("Skipping {}: {}", path.display(), e);
                None
            }
        }
    })
    .len()
}

/// Writes lossless (ALAC) identification tags to an M4A file's metadata.
///
/// Tags written:
///   - `----:com.apple.iTunes:isLossless` → "Y"
fn write_lossless_tags(tag: &mut Tag) {
    // isLossless = Y under the Apple iTunes namespace
    let ident = FreeformIdent::new_static(ITUNES_NAMESPACE, "isLossless");
    tag.set_data(ident, Data::Utf8("Y".to_owned()));
}

/// Writes Dolby Atmos (spatial audio) identification tags to an M4A file's
/// metadata. Two tags are written in different namespaces for maximum
/// discoverability by different tools.
///
/// Tags written:
///   - `----:com.apple.iTunes:SpatialType` → "Dolby Atmos"
///   - `----:MeedyaMeta:SpatialType`       → "Dolby Atmos"
fn write_atmos_tags(tag: &mut Tag) {
    // SpatialType under the Apple iTunes namespace (standard discovery)
    let itunes_ident = FreeformIdent::new_static(ITUNES_NAMESPACE, "SpatialType");
    tag.set_data(itunes_ident, Data::Utf8("Dolby Atmos".to_owned()));

    // SpatialType under the MeedyaMeta namespace (MeedyaDL-branded)
    let meedya_ident = FreeformIdent::new_static(MEEDYADL_NAMESPACE, "SpatialType");
    tag.set_data(meedya_ident, Data::Utf8("Dolby Atmos".to_owned()));
}

/// Writes Dolby Digital (AC-3) surround audio identification tags to an M4A
/// file's metadata. AC-3 is a legacy surround format that encodes 5.1 channel
/// audio — it is distinct from Dolby Atmos (E-AC-3 JOC) but still a spatial
/// format. Two tags are written in different namespaces.
///
/// Tags written:
///   - `----:com.apple.iTunes:SpatialType` → "Dolby Digital"
///   - `----:MeedyaMeta:SpatialType`       → "Dolby Digital"
fn write_dolby_digital_tags(tag: &mut Tag) {
    let itunes_ident = FreeformIdent::new_static(ITUNES_NAMESPACE, "SpatialType");
    tag.set_data(itunes_ident, Data::Utf8("Dolby Digital".to_owned()));

    let meedya_ident = FreeformIdent::new_static(MEEDYADL_NAMESPACE, "SpatialType");
    tag.set_data(meedya_ident, Data::Utf8("Dolby Digital".to_owned()));
}

/// Writes binaural audio identification tags to an M4A file's metadata.
///
/// Binaural codecs (AAC Binaural, AAC-HE Binaural) are stereo renderings of
/// spatial audio designed for headphone listening. They cannot be distinguished
/// from standard stereo AAC by analysing the audio stream — the codec identity
/// at download time is the only way to know.
///
/// Tags written:
///   - `----:com.apple.iTunes:isBinaural` → "Y"
///   - `----:MeedyaMeta:isBinaural`       → "Y"
fn write_binaural_tags(tag: &mut Tag) {
    tag.set_data(
        FreeformIdent::new_static(ITUNES_NAMESPACE, "isBinaural"),
        Data::Utf8("Y".to_owned()),
    );
    tag.set_data(
        FreeformIdent::new_static(MEEDYADL_NAMESPACE, "isBinaural"),
        Data::Utf8("Y".to_owned()),
    );
}

/// Writes downmix audio identification tags to an M4A file's metadata.
///
/// Downmix codecs (AAC Downmix, AAC-HE Downmix) are stereo downmixes of
/// spatial/surround masters. Like binaural, they cannot be distinguished from
/// standard stereo AAC by audio analysis alone.
///
/// Tags written:
///   - `----:com.apple.iTunes:isDownmix` → "Y"
///   - `----:MeedyaMeta:isDownmix`       → "Y"
fn write_downmix_tags(tag: &mut Tag) {
    tag.set_data(
        FreeformIdent::new_static(ITUNES_NAMESPACE, "isDownmix"),
        Data::Utf8("Y".to_owned()),
    );
    tag.set_data(
        FreeformIdent::new_static(MEEDYADL_NAMESPACE, "isDownmix"),
        Data::Utf8("Y".to_owned()),
    );
}

/// Removes isBinaural and isDownmix tags from an M4A file's metadata.
///
/// Apple Music's servers or GAMDL's `--fetch-extra-tags` may embed these
/// delivery-mode indicators into files regardless of which codec was actually
/// downloaded. This function strips them when the effective codec is not
/// binaural or downmix, preventing incorrect tagging on AAC Legacy, standard
/// AAC, ALAC, or other non-spatial formats.
fn clear_binaural_downmix_tags(tag: &mut Tag) {
    let binaural_itunes = FreeformIdent::new_static(ITUNES_NAMESPACE, "isBinaural");
    let binaural_meedya = FreeformIdent::new_static(MEEDYADL_NAMESPACE, "isBinaural");
    let downmix_itunes = FreeformIdent::new_static(ITUNES_NAMESPACE, "isDownmix");
    let downmix_meedya = FreeformIdent::new_static(MEEDYADL_NAMESPACE, "isDownmix");

    // Only log if we actually removed something (avoid noise)
    let had_binaural = tag.strings_of(&binaural_itunes).next().is_some()
        || tag.strings_of(&binaural_meedya).next().is_some();
    let had_downmix = tag.strings_of(&downmix_itunes).next().is_some()
        || tag.strings_of(&downmix_meedya).next().is_some();

    tag.remove_data_of(&binaural_itunes);
    tag.remove_data_of(&binaural_meedya);
    tag.remove_data_of(&downmix_itunes);
    tag.remove_data_of(&downmix_meedya);

    if had_binaural || had_downmix {
        log::debug!(
            "Cleared inherited binaural/downmix tags (binaural={had_binaural}, downmix={had_downmix})"
        );
    }
}

/// Checks whether a file path has an `.m4a` extension (case-insensitive).
fn is_m4a(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("m4a"))
}

// ============================================================
// Public API: Enriched Metadata Tagging
// ============================================================

/// Applies comprehensive metadata enrichment to all M4A files after download.
///
/// This is the primary entry point for post-download metadata tagging,
/// replacing the codec-only `apply_codec_metadata_tags()` for primary
/// downloads. Handles codec tags, source/format tags, channel detection
/// via ffprobe, and Apple Music API metadata — all in a single pass per file.
///
/// # Arguments
/// * `app` - Tauri `AppHandle` for settings, keychain, and tool paths
/// * `output_path` - Download output path (file or album directory)
/// * `codec` - Audio codec used for this download
/// * `urls` - Apple Music URL(s) from the download request
/// * `albums` - The album details already fetched for this download (the
///   primary album first, then any others its links point at). Each file is
///   tagged from the one album it belongs to ([`pick_album_for_file`]); no
///   album is fetched here.
/// * `date_stamp_files` - The files this download itself wrote (judged before
///   any tag was rewritten). Only these get their album's last-updated date
///   (`MeedyaMeta:LastModified`, #1444). A file already in the
///   folder from an earlier download holds an older version of the album, so
///   it must not be marked as current. An empty set (for example when the
///   start time could not be read) writes the date nowhere. When the
///   download spans several albums, a file also needs its song number to
///   match one album before it gets a date.
///
/// `quiet_album_skips`: when true, a file that matches no album (or more
/// than one) is not announced in the activity log one by one; the caller
/// counts them from the result (`tagged_count` minus `file_albums`).
///
/// # Errors
///
/// Returns `Err(String)` if the output path does not exist or cannot be read.
///
/// # Returns
/// * `Ok((count, Some(metadata)))` - Files tagged; API metadata for reuse
/// * `Ok((count, None))` - Files tagged; no API metadata available
/// * `Err(message)` - Output path doesn't exist
#[allow(clippy::too_many_arguments)]
pub async fn apply_enriched_metadata_tags(
    app: &AppHandle,
    output_path: &str,
    codec: &SongCodec,
    albums: &DownloadAlbums,
    event_context: Option<(&tauri::AppHandle, &str)>,
    uses_native_priority: bool,
    content_advisory_in_filenames: bool,
    deferred_primary_files: Option<&[PathBuf]>,
    in_flight_writes: Option<&std::sync::Arc<tokio::sync::RwLock<()>>>,
    date_stamp_files: &std::collections::HashSet<PathBuf>,
    quiet_album_skips: bool,
) -> Result<EnrichedTagsResult, String> {
    // Collect the M4A files to tag. When the renames are deferred, only the
    // primary download's own files are tagged: by the time this runs the
    // extra-format copies (companions) may have started landing in the
    // same folder, and they are tagged by their own run.
    let m4a_files = match deferred_primary_files {
        Some(files) => files.iter().filter(|p| p.is_file()).cloned().collect(),
        None => collect_m4a_files(output_path),
    };
    if m4a_files.is_empty() {
        return Ok(EnrichedTagsResult {
            tagged_count: 0,
            metadata: albums.primary().cloned(),
            renamed_folder: None,
            file_codecs: Vec::new(),
            album_matched_files: Vec::new(),
            file_albums: Vec::new(),
        });
    }

    // Get ffprobe path (optional — channel detection and codec detection
    // are best-effort; enrichment proceeds without ffprobe)
    let ffprobe_path = match get_ffprobe_path(app) {
        Ok(path) => Some(path),
        Err(e) => {
            // Warn in the activity log (non-verbose) when native priority
            // is active, since codec detection accuracy is degraded
            if uses_native_priority {
                if let Some((app_handle, dl_id)) = event_context {
                    crate::utils::activity_log::emit_download_log(
                        app_handle,
                        dl_id,
                        &format!(
                            "ffprobe unavailable ({e}) — codec tags may be inaccurate with native priority. \
                             Falling back to requested codec."
                        ),
                    );
                }
            }
            log::warn!("ffprobe unavailable: {e}");
            None
        }
    };

    // Get MediaInfo path (optional — more accurate codec detection for Atmos/AC3)
    let mediainfo_path = super::mediainfo_service::get_mediainfo_path(app);
    if mediainfo_path.is_some() {
        log::debug!("MediaInfo available for codec detection");
    }

    // The primary album, for the advisory renames below. The album details
    // are always fetched by the caller (once, for the whole download): this
    // function never asks Apple Music itself. A library link has no catalogue
    // album, so it arrives with none (#871) and AcoustID, ReplayGain, channel
    // detection and the format tags still run below.
    let album_metadata: Option<AlbumMetadata> = albums.primary().cloned();

    // Apply content advisory suffixes ([Explicit] / [Clean]) to filenames
    // and album folder before tag writing. Must happen AFTER metadata fetch
    // (we need content_rating) and BEFORE enrichment (paths must be stable).
    //
    // Skipped entirely when the caller defers the renames: it has already
    // renamed the folder and renames the files itself, after the lyrics
    // steps (`apply_deferred_file_renames`).
    let (_effective_output_path, files_to_enrich, renamed_output) =
        if content_advisory_in_filenames && deferred_primary_files.is_none() {
            if let Some(ref metadata) = album_metadata {
                let (new_path, new_files) = apply_advisory_suffixes(output_path, metadata);
                let changed = if new_path != output_path {
                    Some(new_path.clone())
                } else {
                    None
                };
                (new_path, new_files, changed)
            } else {
                (output_path.to_string(), m4a_files, None)
            }
        } else {
            (output_path.to_string(), m4a_files, None)
        };

    // Process each M4A file with all enrichment layers.
    // Collect the ffprobe-detected codec per file so we can apply the
    // correct suffix based on the ACTUAL codec, not the requested one.
    let mut tagged_count = 0;
    let mut file_codecs: Vec<(PathBuf, SongCodec)> = Vec::new();
    let mut album_matched_files: Vec<PathBuf> = Vec::new();
    let mut file_albums: Vec<(PathBuf, usize)> = Vec::new();
    for file_path in &files_to_enrich {
        match enrich_single_file(
            file_path,
            codec,
            uses_native_priority,
            ffprobe_path.as_ref(),
            mediainfo_path.as_ref(),
            Arc::clone(&albums.albums),
            albums.has_primary,
            albums.single_album_download,
            quiet_album_skips,
            event_context,
            in_flight_writes,
            stamps_last_modified(file_path, date_stamp_files),
        )
        .await
        {
            Ok((detected_codec, album_index)) => {
                tagged_count += 1;
                file_codecs.push((file_path.clone(), detected_codec));
                record_file_album(
                    &mut file_albums,
                    &mut album_matched_files,
                    file_path,
                    album_index,
                    albums.has_primary,
                );
            }
            Err(e) => {
                log::debug!("Failed to enrich {}: {}", file_path.display(), e);
            }
        }
    }

    // --- Post-enrichment: apply codec suffix to filenames ---
    // Renames files like "01 Title.m4a" → "01 Title [Dolby Atmos].m4a"
    // based on the ffprobe-detected codec per file. This ensures the suffix
    // reflects the ACTUAL content (e.g., ALAC when native priority fell back
    // from Atmos), not just what was requested.
    //
    // Deferred callers do this themselves, later, with the list returned.
    if deferred_primary_files.is_none() {
        for (file_path, detected_codec) in &file_codecs {
            if let Some(suffix) = codec_suffix_from_registry(detected_codec) {
                if !suffix.is_empty() {
                    let _ = apply_codec_rename_suffix(file_path, suffix);
                }
            }
        }
    }

    log::info!(
        "Enriched {} of {} M4A file(s) with metadata tags",
        tagged_count,
        files_to_enrich.len()
    );

    Ok(EnrichedTagsResult {
        tagged_count,
        metadata: album_metadata,
        renamed_folder: renamed_output,
        file_codecs,
        album_matched_files,
        file_albums,
    })
}

/// Records which album a tagged file was matched to.
///
/// `file_albums` gets every matched file with its album's index.
/// `album_matched_files` keeps its old meaning: only the files that belong
/// to the PRIMARY album (index 0, and only when the primary album's details
/// were found), so everything that reads it behaves as before.
fn record_file_album(
    file_albums: &mut Vec<(PathBuf, usize)>,
    album_matched_files: &mut Vec<PathBuf>,
    file_path: &Path,
    album_index: Option<usize>,
    has_primary: bool,
) {
    if let Some(index) = album_index {
        file_albums.push((file_path.to_path_buf(), index));
        if has_primary && index == 0 {
            album_matched_files.push(file_path.to_path_buf());
        }
    }
}

/// What [`apply_enriched_metadata_tags`] did.
#[derive(Debug)]
pub struct EnrichedTagsResult {
    /// How many files were tagged.
    pub tagged_count: usize,
    /// The album's Apple Music details, when they were available.
    pub metadata: Option<AlbumMetadata>,
    /// The album folder's new path, when the advisory suffix renamed it
    /// (never set when the renames are deferred).
    pub renamed_folder: Option<String>,
    /// Each tagged file and the format detected in it. Used by a caller
    /// that deferred the renames, to add the format suffix later
    /// ([`apply_deferred_file_renames`]).
    pub file_codecs: Vec<(PathBuf, SongCodec)>,
    /// The tagged files whose album matched the PRIMARY Apple Music album
    /// (so they are this album's tracks, not another album's sharing the
    /// folder). Empty when there were no album details. Files that belong to
    /// one of the download's other albums are not in this list; see
    /// `file_albums`.
    pub album_matched_files: Vec<PathBuf>,
    /// Each tagged file and the album it was tagged from, as an index into
    /// [`DownloadAlbums::albums`]. A file that matched no album is left out.
    pub file_albums: Vec<(PathBuf, usize)>,
}

/// Renames the primary download's files once every lyrics step has run:
/// first the advisory suffix (`[Explicit]` / `[Clean]`), then the format
/// suffix (`[Lossless]`, `[Dolby Atmos]`, …), each time taking every lyrics
/// and subtitle file with the same name along (`.ttml`, `.lrc`, `.srt`,
/// `.vtt`, `.ass`, `.lyrics`).
///
/// Only the files in `primary_files` (THIS download's own files) are
/// touched. The extra-format copies start only after these renames and get
/// the final advisory pass after they finish
/// ([`apply_advisory_suffixes_to_files`], scoped to this download's files
/// and the copies made after the renames).
///
/// Returns what happened to each file, in the same order (a file that no
/// longer exists is left out); [`renames_complete`] says whether every
/// suffix really landed.
///
/// The advisory label of each file comes from the tracks of the album that
/// file was tagged from (`file_albums`, an index into `albums`). A file with
/// no recorded album gets the first album's tracks only when
/// `others_present` is false (a download of one album, as before); with
/// several albums in the download it gets no advisory label rather than a
/// guessed one.
pub fn apply_deferred_file_renames(
    primary_files: &[PathBuf],
    others_present: bool,
    albums: &[AlbumMetadata],
    file_albums: &[(PathBuf, usize)],
    file_codecs: &[(PathBuf, SongCodec)],
    advisory_on: bool,
) -> Vec<DeferredRename> {
    let mut finals = Vec::with_capacity(primary_files.len());
    for file in primary_files {
        if !file.is_file() {
            continue;
        }
        let advisory = if advisory_on {
            let own_album = file_albums
                .iter()
                .find(|(p, _)| p == file)
                .and_then(|(_, index)| albums.get(*index));
            let album = own_album.or_else(|| if others_present { None } else { albums.first() });
            album.and_then(|meta| advisory_suffix_for_file(file, &meta.tracks))
        } else {
            None
        };
        let detected = file_codecs
            .iter()
            .find(|(p, _)| p == file)
            .map(|(_, c)| c.clone());
        let codec = detected
            .as_ref()
            .and_then(codec_suffix_from_registry)
            .filter(|s| !s.is_empty());
        let final_path = rename_with_suffixes(file, advisory, codec);
        finals.push(DeferredRename {
            original_path: file.clone(),
            final_path,
            wanted: advisory.into_iter().chain(codec).collect(),
            detected,
        });
    }
    finals
}

/// One primary file after [`apply_deferred_file_renames`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeferredRename {
    /// Where the file was before the rename.
    pub original_path: PathBuf,
    /// Where the file is now.
    pub final_path: PathBuf,
    /// The suffixes it was meant to get (advisory, format).
    pub wanted: Vec<&'static str>,
    /// The format detected in it, which named it (`None`: not tagged).
    pub detected: Option<SongCodec>,
}

/// Whether every wanted suffix is really in each file's final name. A
/// rename can fail (the file is locked, the name is taken); the file then
/// keeps its old name, and this says so.
#[must_use]
pub fn renames_complete(results: &[DeferredRename]) -> bool {
    results.iter().all(|r| {
        let name = r
            .final_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        r.wanted
            .iter()
            .all(|w| name.contains(&w.to_ascii_lowercase()))
    })
}

/// The advisory suffix for one track file, from its track and disc
/// numbers and Apple Music's rating for that track.
fn advisory_suffix_for_file(
    file_path: &Path,
    tracks: &[apple_music_api::TrackMetadata],
) -> Option<&'static str> {
    let tag = mp4ameta::Tag::read_from_path(file_path).ok()?;
    let track_meta =
        match_track_to_metadata(tag.track_number(), tag.disc_number().unwrap_or(1), tracks)?;
    advisory_suffix(track_meta.content_rating.as_deref()?)
}

/// Adds the advisory suffix and then the format suffix to one file,
/// moving its lyrics and subtitle files with it. Either suffix may be
/// absent. Returns where the file ended up.
fn rename_with_suffixes(file_path: &Path, advisory: Option<&str>, codec: Option<&str>) -> PathBuf {
    let mut current = file_path.to_path_buf();
    if let Some(suffix) = advisory {
        current = rename_file_with_advisory(&current, suffix);
    }
    if let Some(suffix) = codec {
        current = apply_codec_rename_suffix(&current, suffix);
    }
    current
}

// ============================================================
// Internal: Per-File Enrichment
// ============================================================

/// Apply all enrichment layers to a single M4A file.
///
/// Returns the effective codec detected for the file (may differ from the
/// requested codec when native priority is active and ffprobe detects
/// the actual codec from the file). The caller uses this to apply the
/// correct codec suffix to the filename.
///
/// Runs ffprobe (async) for channel and codec detection, then offloads all
/// `mp4ameta` Tag read/write operations to `spawn_blocking` to prevent
/// starving the tokio async runtime on slow filesystems (FUSE mounts, NFS,
/// cloud storage).
///
/// When `uses_native_priority` is `true`, the actual audio codec is detected
/// from the file via ffprobe (since GAMDL doesn't report which codec it
/// selected from the priority chain). This prevents incorrect codec-specific
/// tags (e.g., tagging AAC files as Dolby Atmos).
/// Suffixes the iTunes Lookup API adds to an album name that Apple Music's
/// own catalogue does not: a single is listed as `"Title - Single"` and a
/// short release as `"Title - EP"`. Compared in lower case, so these are
/// written in lower case too.
const ITUNES_RELEASE_KIND_SUFFIXES: [&str; 2] = [" - single", " - ep"];

/// Do these two album names refer to the same album?
///
/// `file_name` is whatever the download engine wrote into the file's album
/// tag. `api_name` is the name Apple Music's catalogue gave MeedyaDL. The
/// answer decides whether MeedyaDL adds its extra metadata to the file at
/// all, so being wrong in either direction costs something: too strict and a
/// file silently misses out, too loose and metadata from one album can end up
/// on another album's tracks (the fault this guard was written for, #452).
///
/// The comparison ignores case, because the two sources capitalise
/// differently, and ignores a trailing `" - Single"` or `" - EP"`, because
/// iTunes adds those and the catalogue does not. **Nothing else is ignored.**
/// In particular, edition wording is left alone: `"(Deluxe Edition)"` and
/// `"(Deluxe)"` are still treated as different albums, because there is no
/// way to tell a wording difference from a genuinely different release
/// without guessing, and guessing here puts one album's metadata on another's
/// tracks.
///
/// # Why this was needed
///
/// Until GAMDL 3.9 a single, a music video or a library item usually had no
/// album name on the file at all, and the check above fell through to
/// comparing artist names instead. GAMDL 3.9 started filling the album name
/// in from iTunes, which is a different source from the one compared against
/// here — so files that used to pass the check by having nothing to compare
/// suddenly had something to compare, and it did not always match.
pub(crate) fn album_names_match(file_name: &str, api_name: &str) -> bool {
    /// Splits a name into the part before any release-kind wording, and
    /// which wording it was. `None` means the name had none.
    fn split_release_kind(name: &str) -> (String, Option<&'static str>) {
        let lowered = name.trim().to_lowercase();
        for suffix in ITUNES_RELEASE_KIND_SUFFIXES {
            if let Some(stripped) = lowered.strip_suffix(suffix) {
                // Only split when something is left. `"- Single"` on its own
                // is a strange album name, but blanking it would make it
                // match every other blank, which is worse.
                let stripped = stripped.trim();
                if !stripped.is_empty() {
                    return (stripped.to_string(), Some(suffix));
                }
            }
        }
        (lowered, None)
    }

    let (file_base, file_kind) = split_release_kind(file_name);
    let (api_base, api_kind) = split_release_kind(api_name);

    if file_base != api_base {
        return false;
    }

    // The names agree once the release wording is set aside. Whether that is
    // enough depends on what the wording said.
    //
    // An independent review caught the case this guards against: an earlier
    // version simply removed the wording from both sides and compared what
    // was left, so `"Example - Single"` and `"Example - EP"` came out the
    // same. Those are two different releases, and the two sources agree they
    // are — one says single, the other says EP. Treating them as one is
    // exactly the mix-up this whole guard exists to prevent, and it would
    // have been self-inflicted.
    //
    // So: the wording may be missing on one side, because that is the real
    // difference between the two sources (iTunes writes it, the catalogue
    // does not). It may not CONTRADICT the other side.
    match (file_kind, api_kind) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

/// Enriches one downloaded M4A file with MeedyaDL's own tags.
///
/// Steps: (1) work out the real audio format of the file, asking MediaInfo
/// first and ffprobe second; (2) in a blocking thread, write the tags for
/// that format, the source and local tags, the channel layout, and, when
/// `album_metadata` is given and the file's album and artist agree with it,
/// the Apple Music tags from the tag registry.
///
/// `albums` holds every album this download's links point at. The file is
/// tagged from the one it belongs to (see [`apply_album_layer`]); with one
/// album this is exactly the old behaviour. `single_album_download` says
/// every link of the download is in one album.
///
/// The real format is used only when `uses_native_priority` is true (GAMDL
/// chose from a list, so the request does not say what arrived). Otherwise
/// the requested format is trusted. If neither tool can tell, the request
/// is used and a warning is logged.
///
/// Returns `(format used, album index)`. The index (into `albums`) is
/// `None` when the file's album did not match any album, so Apple Music tags
/// were skipped to avoid mixing two releases (#452). `event_context` (the
/// app and download id) is optional and only used for activity-log lines.
/// Errors if the file's tags cannot be read or written.
///
/// See:
/// https://docs.rs/mp4ameta/latest/mp4ameta/struct.Tag.html
#[allow(clippy::too_many_arguments)]
async fn enrich_single_file(
    file_path: &Path,
    requested_codec: &SongCodec,
    uses_native_priority: bool,
    ffprobe_path: Option<&PathBuf>,
    mediainfo_path: Option<&PathBuf>,
    albums: Arc<Vec<AlbumMetadata>>,
    has_primary: bool,
    single_album_download: bool,
    quiet_album_skips: bool,
    event_context: Option<(&tauri::AppHandle, &str)>,
    in_flight_writes: Option<&std::sync::Arc<tokio::sync::RwLock<()>>>,
    stamp_last_modified: bool,
) -> Result<(SongCodec, Option<usize>), String> {
    // Try MediaInfo first (more accurate for Atmos/AC3 detection), then ffprobe as fallback.
    let mediainfo_result = if let Some(mi_path) = mediainfo_path {
        super::mediainfo_service::detect_codec(mi_path, file_path).await
    } else {
        None
    };

    // Run ffprobe as fallback (async I/O — subprocess with .await).
    let audio_info = if mediainfo_result.is_none() {
        match ffprobe_path {
            Some(ffprobe) => detect_audio_info(ffprobe, file_path).await,
            None => None,
        }
    } else {
        None // Skip ffprobe when MediaInfo succeeded
    };

    // Silent-corruption guard (#1021 / upstream gamdl#328): when BOTH probes
    // were available and NEITHER found a decodable audio stream, the
    // "downloaded" file is very likely still-encrypted / truncated / audio-less
    // — GAMDL can exit 0 on such files, so without this the file is silently
    // tagged and reported Complete. Warn loudly instead.
    //
    // We key ONLY on the structured probe RESULT (both `None`), never on
    // ffprobe stderr text — #847 showed demux stderr noise fires on perfectly
    // good files. `ffprobe_path.is_some()` ensures ffprobe actually ran, so a
    // missing-tool `None` can never masquerade as corruption. (When MediaInfo
    // succeeds, `mediainfo_result` is `Some` and this is skipped; when it fails,
    // ffprobe runs and a healthy file yields `Some(audio_info)`.)
    if mediainfo_result.is_none() && audio_info.is_none() && ffprobe_path.is_some() {
        log::warn!(
            "No decodable audio stream in {} — possible silent corruption (gamdl#328)",
            file_path.display()
        );
        if let Some((app_handle, dl_id)) = event_context {
            let filename = file_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("?");
            crate::utils::activity_log::emit_download_log(
                app_handle,
                dl_id,
                &format!(
                    "⚠ Possible corrupt or empty file — no audio stream found in \"{filename}\" \
                     (MediaInfo and ffprobe both detected none). It may be truncated or \
                     still-encrypted; re-download with overwrite off to replace just this file."
                ),
            );
        }
    }

    // Determine the effective codec for tag writing.
    // Priority: MediaInfo > ffprobe > requested codec.
    // When native priority was used, the actual codec is detected from the
    // file. When single-codec mode was used, the requested codec is always
    // correct. Falls back to requested codec if neither tool is available.
    let effective_codec = if uses_native_priority {
        if let Some(ref mi) = mediainfo_result {
            // MediaInfo detection — definitive for Atmos/AC3/ALAC/AAC
            if let Some((app_handle, dl_id)) = event_context {
                let filename = file_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("?");
                crate::utils::activity_log::emit_verbose_download_log(
                    app_handle,
                    dl_id,
                    &format!(
                        "Codec detection (MediaInfo): format={}, features={}, resolved={} [{}]",
                        mi.format,
                        mi.additional_features.as_deref().unwrap_or("none"),
                        mi.codec.to_cli_string(),
                        filename,
                    ),
                );
            }
            mi.codec.clone()
        } else if let Some(ref info) = audio_info {
            let resolved = resolve_codec_from_ffprobe(info, requested_codec);
            // Log codec detection result in verbose mode
            if let Some((app_handle, dl_id)) = event_context {
                let filename = file_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("?");
                crate::utils::activity_log::emit_verbose_download_log(
                    app_handle,
                    dl_id,
                    &format!(
                        "Codec detection: ffprobe={}{}, requested={}, resolved={} [{}]",
                        info.codec_name,
                        info.profile
                            .as_deref()
                            .map_or(String::new(), |p| format!("/{p}")),
                        requested_codec.to_cli_string(),
                        resolved.to_cli_string(),
                        filename,
                    ),
                );
            }
            resolved
        } else {
            // ffprobe unavailable or failed for this file — fall back to requested codec.
            // Log at warn level (non-verbose) since this affects tagging accuracy.
            let filename = file_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("?");
            log::warn!(
                "ffprobe unavailable for {}, using requested codec {:?}",
                filename,
                requested_codec
            );
            if let Some((app_handle, dl_id)) = event_context {
                if ffprobe_path.is_some() {
                    // ffprobe exists but failed on this specific file
                    crate::utils::activity_log::emit_download_log(
                        app_handle,
                        dl_id,
                        &format!(
                            "ffprobe failed for {filename} — codec tags may be inaccurate. Using requested codec."
                        ),
                    );
                }
            }
            requested_codec.clone()
        }
    } else {
        // Single-codec mode: the requested codec is exactly what GAMDL used
        requested_codec.clone()
    };

    // Extract channel config from audio info (separate from codec detection)
    let channel_config = audio_info.as_ref().map(|info| info.channel_config.clone());

    // Clone data needed for the blocking closure (all are Send + 'static).
    // effective_codec is cloned so we can return it after the closure consumes the original.
    let return_codec = effective_codec.clone();
    let tag_path = file_path.to_path_buf();
    // An owned copy of the activity-log context. The borrowed pair cannot
    // cross into the blocking thread, which outlives this function.
    let log_context = event_context.map(|(app, dl_id)| (app.clone(), dl_id.to_string()));

    // Offload all Tag I/O to a blocking thread. Tag::read_from_path and
    // Tag::write_to_path are synchronous file I/O that can block for
    // seconds on slow FUSE mounts (CloudMounter, NFS, etc.).
    // Which album the file belongs to (so the file is that album's
    // track) — returned to the caller.
    // A shared hold on the caller's in-flight tracker, taken BEFORE the job
    // starts and moved into it: aborting the caller cannot stop this closure,
    // and a task that finishes the lyrics afterwards waits for the hold.
    let in_flight_hold = match in_flight_writes {
        Some(tracker) => Some(tracker.clone().read_owned().await),
        None => None,
    };
    let album_index = tokio::task::spawn_blocking(move || {
        let _in_flight_hold = in_flight_hold;
        // The app-wide write lock for this file, around the whole read and
        // write below. Taken here (a blocking thread, where waiting is fine)
        // and not inside any smaller write function.
        let _write_guard = crate::utils::file_locks::global().lock_blocking(&tag_path);
        let mut album_index: Option<usize> = None;
        // Open the M4A file for reading/writing
        let mut tag = Tag::read_from_path(&tag_path).map_err(|e| {
            format!(
                "Failed to read M4A metadata from {}: {}",
                tag_path.display(),
                e
            )
        })?;

        // --- Layer 1: Codec-specific tags (ALAC/Atmos/AC3/Binaural/Downmix) ---
        // Uses the effective codec (ffprobe-detected when native priority,
        // or requested codec when single-codec mode).
        match effective_codec {
            SongCodec::Alac => write_lossless_tags(&mut tag),
            SongCodec::Atmos => write_atmos_tags(&mut tag),
            SongCodec::Ac3 => write_dolby_digital_tags(&mut tag),
            SongCodec::AacBinaural | SongCodec::AacHeBinaural => {
                write_binaural_tags(&mut tag);
            }
            SongCodec::AacDownmix | SongCodec::AacHeDownmix => {
                write_downmix_tags(&mut tag);
            }
            _ => {
                // Explicitly remove binaural/downmix tags that may have been
                // inherited from Apple's servers or GAMDL's --fetch-extra-tags.
                // These are delivery-mode indicators that only apply to specific
                // codec variants, not to AAC Legacy/standard AAC/ALAC etc.
                clear_binaural_downmix_tags(&mut tag);
            }
        }

        // --- Layer 2: Source & format tags (always-on, no API needed) ---
        write_local_tags(&mut tag);

        // --- Layer 3: Channel configuration (via ffprobe) ---
        if let Some(ref config) = channel_config {
            let ident = FreeformIdent::new_static(ITUNES_NAMESPACE, "ChannelConfig");
            tag.set_data(ident, Data::Utf8(config.clone()));
        }

        // --- Layer 4: Apple Music API metadata (if available) ---
        // Uses config-driven tag definitions from tags.toml via the tag registry.
        // The registry defines JSON paths, value types, and atom names — adding
        // new tags requires only editing tags.toml, zero Rust code changes.
        //
        // The file is tagged from the ONE album it belongs to (#1446). The
        // guard (#452) still applies: a file whose embedded album name does
        // not match the album is left without API metadata, to prevent
        // cross-contamination between concurrent downloads.
        if !albums.is_empty() {
            let pick =
                apply_album_layer(&mut tag, &albums, stamp_last_modified, single_album_download);
            match pick {
                AlbumPick::Chosen { index, .. } => album_index = Some(index),
                AlbumPick::NoMatch => {
                    let file_album = tag.album().map(|s| s.to_string());
                    let api_album = if has_primary {
                        albums[0].album_name.as_deref()
                    } else {
                        None
                    };
                    log::warn!(
                        "Skipping API metadata for {} — album mismatch: file='{}', API='{}'",
                        tag_path.display(),
                        file_album.as_deref().unwrap_or("?"),
                        api_album.unwrap_or("?"),
                    );
                    // Also say it where a user can see it. Until GAMDL 3.9 this
                    // was nearly unreachable, because a single or a music video
                    // had no album name at all and the check fell through to
                    // comparing artists. From 3.9 onwards GAMDL fills the album
                    // name in from iTunes, while the name compared against here
                    // comes from Apple Music's catalogue — and the two do not
                    // always agree (iTunes adds " - Single" and " - EP"; edition
                    // wording differs). When they disagree, every piece of extra
                    // metadata MeedyaDL adds is skipped for that file, the
                    // download still succeeds, and nothing on screen says so.
                    // A line in the log file only is not good enough for that.
                    if let Some((app, download_id)) = log_context.as_ref().filter(|_| !quiet_album_skips) {
                        let file_name = tag_path.file_name().map_or_else(
                            || tag_path.display().to_string(),
                            |n| n.to_string_lossy().to_string(),
                        );
                        let message = if let Some(name) = api_album.filter(|_| has_primary && albums.len() == 1) {
                            format!(
                                "Extra metadata skipped for \"{}\" — the album name on the file \
                                 (\"{}\") does not match the one Apple Music gave us (\"{}\"). \
                                 The file itself downloaded normally.",
                                file_name,
                                file_album.as_deref().unwrap_or("none"),
                                name,
                            )
                        } else {
                            format!(
                                "Extra metadata skipped for \"{}\" — the album name on the file \
                                 (\"{}\") does not match any album found for this download. \
                                 The file itself downloaded normally.",
                                file_name,
                                file_album.as_deref().unwrap_or("none"),
                            )
                        };
                        crate::utils::activity_log::emit_download_log(app, download_id, &message);
                    }
                }
                AlbumPick::Ambiguous => {
                    log::warn!(
                        "Skipping API metadata for {} — it matches more than one album in this download",
                        tag_path.display(),
                    );
                    if let Some((app, download_id)) = log_context.as_ref().filter(|_| !quiet_album_skips) {
                        crate::utils::activity_log::emit_download_log(
                            app,
                            download_id,
                            &format!(
                                "Extra metadata skipped for \"{}\" — it matches more than one album in this download.",
                                tag_path.file_name().map_or_else(
                                    || tag_path.display().to_string(),
                                    |n| n.to_string_lossy().to_string()
                                ),
                            ),
                        );
                    }
                }
            }
        }

        // --- Layer 5: ISRC extraction from Vendor tag (fallback) ---
        // GAMDL preserves the Apple Music Vendor string, which contains the
        // ISRC in the format "Label:isrc:ISRCCODE". Extract and write to the
        // standardised ISRC atom if not already set by the API (Layer 4).
        extract_isrc_from_vendor(&mut tag);

        // --- Layer 5b: Spatial ISRC annotation ---
        // When the detected codec is Atmos or AC3 (spatial), tag the file
        // with MeedyaMeta:SpatialAudioCodec so downstream tools know this
        // ISRC is from the spatial version of the track. The Apple Music API
        // returns a single ISRC per track — this marker helps identify
        // spatial variants for future cross-platform ISRC matching.
        let spatial_codecs = [SongCodec::Atmos, SongCodec::Ac3, SongCodec::AacBinaural];
        if spatial_codecs.contains(&effective_codec) {
            let spatial_ident = FreeformIdent::new_static(MEEDYADL_NAMESPACE, "SpatialAudioCodec");
            tag.set_data(
                spatial_ident,
                Data::Utf8(effective_codec.to_cli_string().to_string()),
            );
        }

        // Write all changes back to the file in a single operation
        tag.write_to_path(&tag_path).map_err(|e| {
            format!(
                "Failed to write M4A metadata to {}: {}",
                tag_path.display(),
                e
            )
        })?;

        log::debug!("Enriched: {}", tag_path.display());
        Ok::<Option<usize>, String>(album_index)
    })
    .await
    .map_err(|e| format!("Metadata enrichment task panicked: {e}"))??;

    Ok((return_codec, album_index))
}

// ============================================================
// Internal: Tag Writing Helpers
// ============================================================

/// Whether Step 1 writes the album's last-updated date to this file: only
/// when the file is one this download wrote (`fresh`, judged before any tag
/// was rewritten). See [`apply_enriched_metadata_tags`] (#1444).
pub(crate) fn stamps_last_modified(
    path: &Path,
    fresh: &std::collections::HashSet<PathBuf>,
) -> bool {
    fresh.contains(path)
}

/// Every album a download's links point at, with Apple Music's details for
/// each (#1446). The primary album (the one the first album link names) comes
/// first when its details could be fetched; any other albums follow.
///
/// With one album this is just that album, and everything that reads it
/// behaves as it did before several albums were handled.
#[derive(Debug, Clone, Default)]
pub struct DownloadAlbums {
    /// The albums' details. Shared, not copied, when handed to a file's
    /// tagging job.
    pub albums: Arc<Vec<AlbumMetadata>>,
    /// Whether `albums[0]` is the primary album (false when its details
    /// could not be fetched and `albums` holds only other albums).
    pub has_primary: bool,
    /// Whether every link of the download is in one album
    /// (`links_share_one_album` in the download queue's lyrics pass).
    pub single_album_download: bool,
}

impl DownloadAlbums {
    /// Builds the list from the primary album (when its details were found)
    /// and the other albums' details.
    pub fn new(
        primary: Option<AlbumMetadata>,
        others: Vec<AlbumMetadata>,
        single_album_download: bool,
    ) -> Self {
        let has_primary = primary.is_some();
        let mut albums: Vec<AlbumMetadata> = primary.into_iter().collect();
        albums.extend(others);
        Self {
            albums: Arc::new(albums),
            has_primary,
            single_album_download,
        }
    }

    /// The primary album's details, when they were fetched.
    pub fn primary(&self) -> Option<&AlbumMetadata> {
        if self.has_primary {
            self.albums.first()
        } else {
            None
        }
    }
}

/// Which album a file belongs to, out of a download's albums.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AlbumPick {
    /// The file belongs to `albums[index]`. `by_song_id` says the song
    /// number on the file named it (rather than the album and artist names).
    Chosen { index: usize, by_song_id: bool },
    /// No album fits the file. Its Apple Music tags are skipped.
    NoMatch,
    /// More than one album fits the file and nothing tells them apart.
    /// Its Apple Music tags are skipped rather than guessed.
    Ambiguous,
}

/// The album-and-artist guard (#452): does a file's own album and artist
/// agree with this album's details? Used before any Apple Music tag is
/// written to the file, so one album's metadata can never land on another
/// album's tracks.
///
/// An exact album-name match (ignoring case) is enough when the names are
/// present. A match that holds only after ignoring iTunes' " - Single" /
/// " - EP" wording must also agree on the artist (see [`album_names_match`]).
/// A file with no album name falls back to comparing artists; a file with
/// neither is let through.
///
/// When the details were fetched in the chosen Metadata Language, the same
/// album's names in the storefront's default language also count (#1252), so
/// a translated name does not cause tagging to be skipped.
pub(crate) fn file_matches_album(
    file_album: Option<&str>,
    file_artist: Option<&str>,
    album: &AlbumMetadata,
) -> bool {
    names_agree(
        file_album,
        file_artist,
        album.album_name.as_deref(),
        album.artist_name.as_deref(),
    ) || album.default_language_names.as_ref().is_some_and(|names| {
        // Only a real name counts: a missing one would let any file in.
        names.album_name.is_some()
            && names_agree(
                file_album,
                file_artist,
                names.album_name.as_deref(),
                names.artist_name.as_deref(),
            )
    })
}

/// The comparison of [`file_matches_album`] against one language's pair of
/// album and artist names.
fn names_agree(
    file_album: Option<&str>,
    file_artist: Option<&str>,
    api_album: Option<&str>,
    api_artist: Option<&str>,
) -> bool {
    match (file_album, api_album) {
        (Some(file_name), Some(api_name)) => {
            // An exact match (bar capitalisation) needs nothing more.
            // A match that only holds after ignoring iTunes' " - Single"
            // / " - EP" suffix is weaker, so it also has to agree on the
            // artist. Without that, a single and a full album of the
            // same name by DIFFERENT artists — "Flowers - Single"
            // against the album "Flowers" — would look like the same
            // release, which is exactly the mix-up this guard exists to
            // stop. Two releases by the SAME artist named that way can
            // still match; nothing on the file can separate those, and
            // refusing them would bring back the silent skip this whole
            // change is here to fix.
            let exact = file_name.trim().to_lowercase() == api_name.trim().to_lowercase();
            // Both artists must be PRESENT and equal, not merely
            // "not known to differ". An independent review caught
            // the earlier version, which treated a missing artist
            // as agreement — so a file with an album name but no
            // artist tag could be given another artist's metadata
            // purely because the two album names matched once the
            // " - Single" wording was set aside. An absent fact is
            // not evidence, and this guard only has two facts to
            // work with.
            let artists_agree = match (file_artist, api_artist) {
                (Some(fa), Some(aa)) => fa.to_lowercase() == aa.to_lowercase(),
                _ => false,
            };
            exact || (album_names_match(file_name, api_name) && artists_agree)
        }
        (None, Some(_)) => {
            // File has no album tag — try artist name as fallback guard.
            // If artist names also differ, this file likely belongs to
            // a different download (#452).
            match (file_artist, api_artist) {
                (Some(fa), Some(aa)) => fa.to_lowercase() == aa.to_lowercase(),
                // If both album AND artist are missing from file, allow
                // enrichment (fresh file with minimal tags)
                _ => true,
            }
        }
        // API has no album name — allow enrichment
        (_, None) => true,
    }
}

/// Reads Apple Music's earlier numbers for an album or song from its raw
/// details (`meta.formerIds`): strings or numbers, trimmed, empty ones
/// dropped. A missing list gives an empty result.
pub(crate) fn former_ids_from_json(v: &serde_json::Value) -> Vec<String> {
    v.get("meta")
        .and_then(|m| m.get("formerIds"))
        .and_then(|f| f.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| match item {
                    serde_json::Value::String(s) => Some(s.trim().to_string()),
                    serde_json::Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .filter(|id| !id.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Whether this track has the given song number as its CURRENT number.
fn track_has_current_song_id(track: &apple_music_api::TrackMetadata, song_id: &str) -> bool {
    track.song_id == song_id
}

/// Whether this track has the given song number as an EARLIER number.
fn track_has_former_song_id(track: &apple_music_api::TrackMetadata, song_id: &str) -> bool {
    former_ids_from_json(&track.raw_json)
        .iter()
        .any(|f| f == song_id)
}

/// Chooses which of a download's albums a file belongs to.
///
/// 1. When the file has a song number: the albums having a track with that
///    number as its CURRENT number; only when no album has it as a current
///    number are the albums having it as an earlier (former) number used.
///    Exactly one is the candidate; it is chosen only if the file's album
///    and artist names also agree ([`file_matches_album`]), otherwise there
///    is no match, and **no other album is tried**. More than one is
///    ambiguous. None falls through to step 2.
/// 2. Otherwise the names decide: the albums that pass
///    [`file_matches_album`]. One is chosen, none is no match, several is
///    ambiguous.
///
/// With a single album the answer is exactly what the old album guard gave.
pub(crate) fn pick_album_for_file(
    albums: &[AlbumMetadata],
    song_id: Option<&str>,
    file_album: Option<&str>,
    file_artist: Option<&str>,
) -> AlbumPick {
    if let Some(id) = song_id {
        // A current number outranks an earlier one: only when no album has
        // the number as a current one are the earlier numbers looked at.
        let albums_where = |has: fn(&apple_music_api::TrackMetadata, &str) -> bool| -> Vec<usize> {
            albums
                .iter()
                .enumerate()
                .filter(|(_, a)| a.tracks.iter().any(|t| has(t, id)))
                .map(|(i, _)| i)
                .collect()
        };
        let mut hits = albums_where(track_has_current_song_id);
        if hits.is_empty() {
            hits = albums_where(track_has_former_song_id);
        }
        match hits.as_slice() {
            [] => {}
            [index] => {
                return if file_matches_album(file_album, file_artist, &albums[*index]) {
                    AlbumPick::Chosen {
                        index: *index,
                        by_song_id: true,
                    }
                } else {
                    AlbumPick::NoMatch
                };
            }
            _ => return AlbumPick::Ambiguous,
        }
    }
    let matching: Vec<usize> = albums
        .iter()
        .enumerate()
        .filter(|(_, a)| file_matches_album(file_album, file_artist, a))
        .map(|(i, _)| i)
        .collect();
    match matching.as_slice() {
        [] => AlbumPick::NoMatch,
        [index] => AlbumPick::Chosen {
            index: *index,
            by_song_id: false,
        },
        _ => AlbumPick::Ambiguous,
    }
}

/// Reads Apple Music's song number from a file's `cnID` atom, when it has
/// one. Read only; takes no lock.
pub(crate) fn song_id_of(tag: &Tag) -> Option<String> {
    tag.data_of(&mp4ameta::Fourcc(*b"cnID"))
        .find_map(|d| match d {
            Data::BeSigned(bytes) | Data::Reserved(bytes)
                if !bytes.is_empty() && bytes.len() <= 8 =>
            {
                let mut value: i64 = 0;
                for b in bytes {
                    value = (value << 8) | i64::from(*b);
                }
                (value > 0).then(|| value.to_string())
            }
            _ => None,
        })
}

/// The song number in a file's tags, or `None` when the file cannot be read
/// or carries none. Read only; takes no lock.
pub(crate) fn song_id_of_path(path: &Path) -> Option<String> {
    Tag::read_from_path(path)
        .ok()
        .and_then(|tag| song_id_of(&tag))
}

/// One song of an album, as far as stamping a file needs to know it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct StampTrack {
    /// Apple Music's song number.
    pub song_id: String,
    /// Earlier numbers Apple Music gave the same song.
    pub former_song_ids: Vec<String>,
    /// Disc number (1-based).
    pub disc: u32,
    /// Track number (1-based).
    pub track: u32,
}

/// What a file is stamped with from its album: the date Apple Music last
/// updated it, and the songs it holds (to tell a file's song).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AlbumStamp {
    /// Apple Music's CURRENT number for the album (from the album answer's
    /// own `id`, which can differ from the number that was asked for).
    pub album_id: String,
    /// Earlier numbers Apple Music gave the same album (`meta.formerIds`).
    pub former_album_ids: Vec<String>,
    /// The date the service last updated the album, as it sent it.
    pub last_modified_date: Option<String>,
    /// The album's songs.
    pub tracks: Vec<StampTrack>,
}

impl AlbumStamp {
    /// Takes the stamp facts from an album's details.
    pub(crate) fn from_metadata(m: &AlbumMetadata) -> Self {
        let album_id = m
            .raw_json
            .get("id")
            .and_then(|v| match v {
                serde_json::Value::String(s) => Some(s.trim().to_string()),
                serde_json::Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| m.album_id.trim().to_string());
        Self {
            album_id,
            former_album_ids: former_ids_from_json(&m.raw_json),
            last_modified_date: m.last_modified_date.clone(),
            tracks: m
                .tracks
                .iter()
                .map(|t| StampTrack {
                    song_id: t.song_id.clone(),
                    former_song_ids: former_ids_from_json(&t.raw_json),
                    disc: t.disc_number,
                    track: t.track_number,
                })
                .collect(),
        }
    }

    /// The song with this number as its CURRENT number, if any.
    fn track_with_current_song_id(&self, id: &str) -> Option<&StampTrack> {
        self.tracks.iter().find(|t| t.song_id == id)
    }

    /// The song with this number as an EARLIER number, if any.
    fn track_with_former_song_id(&self, id: &str) -> Option<&StampTrack> {
        self.tracks
            .iter()
            .find(|t| t.former_song_ids.iter().any(|f| f == id))
    }

    /// The song with this number (now or as an earlier number), if any.
    /// A current number wins over an earlier one within the album.
    fn track_with_song_id(&self, id: &str) -> Option<&StampTrack> {
        self.track_with_current_song_id(id)
            .or_else(|| self.track_with_former_song_id(id))
    }
}

/// The stamps of every album of a download, for files written after
/// enrichment (the extra-format copies), which are matched to an album by
/// their song number.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DownloadStamps {
    /// One stamp per album.
    pub albums: Vec<AlbumStamp>,
    /// Whether every link of the download is in one album.
    pub single_album_download: bool,
}

impl DownloadStamps {
    /// Takes the stamps from a download's albums.
    pub(crate) fn from_albums(a: &DownloadAlbums) -> Self {
        Self {
            albums: a.albums.iter().map(AlbumStamp::from_metadata).collect(),
            single_album_download: a.single_album_download,
        }
    }

    /// Chooses the album (and song) a file is stamped from.
    ///
    /// * With a song number that exactly one album has (now or as an earlier
    ///   number): that album and that song.
    /// * Otherwise, when the whole download is one album: that album, so
    ///   every new copy gets its date. The song is matched by disc and
    ///   track only when the file has no song number.
    /// * Otherwise nothing: with several albums and no song number the
    ///   album is not guessed.
    pub(crate) fn pick(
        &self,
        song_id: Option<&str>,
        disc: u16,
        track: Option<u16>,
    ) -> Option<(&AlbumStamp, Option<&StampTrack>)> {
        if let Some(id) = song_id {
            // A current number outranks an earlier one across all albums.
            let current: Vec<_> = self
                .albums
                .iter()
                .filter_map(|a| a.track_with_current_song_id(id).map(|t| (a, t)))
                .collect();
            let hits = if current.is_empty() {
                self.albums
                    .iter()
                    .filter_map(|a| a.track_with_former_song_id(id).map(|t| (a, t)))
                    .collect()
            } else {
                current
            };
            if let [(album, found)] = hits.as_slice() {
                return Some((album, Some(found)));
            }
        }
        if self.single_album_download && self.albums.len() == 1 {
            let album = &self.albums[0];
            let found = if song_id.is_none() {
                track.and_then(|t| {
                    album
                        .tracks
                        .iter()
                        .find(|s| s.disc == u32::from(disc) && s.track == u32::from(t))
                })
            } else {
                None
            };
            return Some((album, found));
        }
        None
    }
}

/// Joins the earlier numbers a file already holds with the ones Apple Music
/// sends now, never losing one (#1447). Order: the file's earlier numbers,
/// then the file's old current number if it differs from the new current
/// one, then the newly sent earlier numbers. Values are trimmed, empty ones
/// dropped, repeats removed (first kept), and the new current number is
/// never listed as earlier.
pub(crate) fn merge_former_ids(
    old_current: Option<&str>,
    old_former: &[String],
    new_current: &str,
    new_former: &[String],
) -> Vec<String> {
    let new_current = new_current.trim();
    let mut out: Vec<String> = Vec::new();
    let candidates = old_former
        .iter()
        .map(String::as_str)
        .chain(old_current)
        .chain(new_former.iter().map(String::as_str));
    for id in candidates {
        let id = id.trim();
        if id.is_empty() || id == new_current || out.iter().any(|o| o == id) {
            continue;
        }
        out.push(id.to_string());
    }
    out
}

/// Writes one current number and its earlier numbers (one atom holding
/// several values), keeping every earlier number the file already has. Never
/// removes an atom. Writes nothing when `current` is empty.
fn write_id_pair(
    tag: &mut Tag,
    current_name: &'static str,
    former_name: &'static str,
    current: &str,
    new_former: &[String],
) {
    let current = current.trim();
    if current.is_empty() {
        return;
    }
    let current_ident = FreeformIdent::new_static(MEEDYADL_NAMESPACE, current_name);
    let former_ident = FreeformIdent::new_static(MEEDYADL_NAMESPACE, former_name);
    let old_current = tag.strings_of(&current_ident).next().map(str::to_string);
    let old_former: Vec<String> = tag.strings_of(&former_ident).map(str::to_string).collect();
    let merged = merge_former_ids(old_current.as_deref(), &old_former, current, new_former);
    tag.set_data(current_ident, Data::Utf8(current.to_string()));
    if !merged.is_empty() {
        tag.set_all_data(former_ident, merged.into_iter().map(Data::Utf8));
    }
}

/// Writes Apple Music's current and earlier numbers for the album and, when
/// the song is known, for the song (#1447). Takes no lock.
pub(crate) fn write_apple_music_ids(tag: &mut Tag, album: &AlbumStamp, track: Option<&StampTrack>) {
    write_id_pair(
        tag,
        tag_registry::APPLE_MUSIC_ALBUM_ID_TAG,
        tag_registry::APPLE_MUSIC_FORMER_ALBUM_IDS_TAG,
        &album.album_id,
        &album.former_album_ids,
    );
    if let Some(t) = track {
        write_id_pair(
            tag,
            tag_registry::APPLE_MUSIC_SONG_ID_TAG,
            tag_registry::APPLE_MUSIC_FORMER_SONG_IDS_TAG,
            &t.song_id,
            &t.former_song_ids,
        );
    }
}

/// Writes what an album stamps on one of its files, in the file's one
/// write, when `write_date` is true: the date Apple Music last updated the
/// album and Apple Music's current and earlier numbers for the album and (when
/// `track` is known) the song. Takes no lock: the caller holds the file's
/// write lock, and decides which files are stamped at all.
pub(crate) fn write_album_stamp(
    tag: &mut Tag,
    album: &AlbumStamp,
    track: Option<&StampTrack>,
    write_date: bool,
) {
    if write_date {
        write_source_last_modified(tag, album.last_modified_date.as_deref());
        write_apple_music_ids(tag, album, track);
    }
}

/// Tags one file from the one album of a download it belongs to (#1446).
///
/// Reads the file's song number, album and artist, picks the album
/// ([`pick_album_for_file`]), and on a match writes that album's tags from
/// the tag registry, corrects the album artist, and, only when the file is
/// one this download wrote (`fresh`) and the album is certain (the whole
/// download is one album, or the song number named it), the album's
/// last-updated date. Returns the pick, so the caller can log a skipped
/// file. Takes no lock: the caller holds the file's write lock.
pub(crate) fn apply_album_layer(
    tag: &mut Tag,
    albums: &[AlbumMetadata],
    fresh: bool,
    single_album_download: bool,
) -> AlbumPick {
    let song_id = song_id_of(tag);
    let file_album = tag.album().map(str::to_string);
    let file_artist = tag
        .album_artist()
        .or_else(|| tag.artist())
        .map(str::to_string);
    let pick = pick_album_for_file(
        albums,
        song_id.as_deref(),
        file_album.as_deref(),
        file_artist.as_deref(),
    );
    let AlbumPick::Chosen { index, by_song_id } = pick else {
        return pick;
    };
    let album = &albums[index];

    // Match this file to a track of the chosen album by track/disc number
    let track_num = tag.track_number();
    let disc_num = tag.disc_number().unwrap_or(1);
    let matched_track = match_track_to_metadata(track_num, disc_num, &album.tracks);
    write_tags_from_registry(
        tag,
        &TAG_REGISTRY,
        &album.raw_json,
        matched_track.map(|t| &t.raw_json),
    );

    // The date Apple Music last updated the album (#1444), only for files
    // this download wrote, and only when the album is certain.
    if fresh && (single_album_download || by_song_id) {
        let stamp = AlbumStamp::from_metadata(album);
        let song_track = if by_song_id {
            song_id
                .as_deref()
                .and_then(|id| stamp.track_with_song_id(id))
        } else if single_album_download && song_id.is_none() {
            // Disc and track only when the file has no song number, as
            // `DownloadStamps::pick` does: a number no song has is never
            // matched to a different song by position.
            track_num.and_then(|t| {
                stamp
                    .tracks
                    .iter()
                    .find(|s| s.disc == u32::from(disc_num) && s.track == u32::from(t))
            })
        } else {
            None
        };
        write_album_stamp(tag, &stamp, song_track, true);
    }

    // Correct the STANDARD album-artist (`aART`) atom from the
    // catalog's full album-artist string (#326). GAMDL tags `aART`
    // with only the FIRST artist on multi-artist albums ("Drake"
    // instead of "Drake & 21 Savage"); the catalog `artistName`
    // carries the complete display string. This only runs for the
    // chosen album, so a sibling album's artist can never leak in.
    // The registry only writes the freeform `AlbumArtistSort`
    // atom — most players read the standard `aART`, which is what we
    // fix here.
    if let Some(ref api_album_artist) = album.artist_name {
        let current = tag.album_artist().map(str::to_string);
        if current.as_deref() != Some(api_album_artist.as_str()) {
            log::debug!(
                "Correcting album-artist (aART): '{}' -> '{}'",
                current.as_deref().unwrap_or("<none>"),
                api_album_artist,
            );
            tag.set_album_artist(api_album_artist.clone());
        }
    }
    pick
}

/// Turns the date a service sent for "last updated" into the form the file
/// carries: UTC, `YYYY-MM-DDTHH:MM:SSZ` (ISO 8601 / RFC 3339), for example
/// `2026-11-17T04:12:35Z`. A date with an offset is converted to UTC,
/// fractional seconds are dropped, and a date with no time becomes midnight
/// UTC. Anything else returns `None`, so nothing is written (#1444).
pub(crate) fn normalise_last_modified(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let parsed = match crate::utils::time_compat::parse_rfc3339(raw) {
        Some(dt) => dt,
        None => crate::utils::time_compat::parse_date_only_utc(raw)?,
    };
    // A date with no UTC form (past the year 9999) is not written at all,
    // rather than writing a date nobody sent.
    let utc = crate::utils::time_compat::to_utc(parsed)?;
    Some(crate::utils::time_compat::to_tag_utc_seconds(utc))
}

/// Writes the date the service the file came from last updated the release,
/// as `MeedyaMeta:LastModified` and, with the same value,
/// `com.apple.iTunes:AlbumLastModified`, in UTC (see
/// [`normalise_last_modified`], #1444). Writes nothing, and leaves any date the file already has alone,
/// when the service sent no date or one that cannot be read (logged at debug
/// level). Does not read or write the file and takes no lock: the caller
/// holds the file's write lock.
pub(crate) fn write_source_last_modified(tag: &mut Tag, date: Option<&str>) {
    let Some(raw) = date.map(str::trim).filter(|d| !d.is_empty()) else {
        return;
    };
    let Some(value) = normalise_last_modified(raw) else {
        log::debug!("Last-updated date not written: cannot read \"{raw}\" as a date");
        return;
    };
    tag.set_data(
        FreeformIdent::new_static(ITUNES_NAMESPACE, tag_registry::ITUNES_LAST_MODIFIED_TAG),
        Data::Utf8(value.clone()),
    );
    tag.set_data(
        FreeformIdent::new_static(MEEDYADL_NAMESPACE, tag_registry::SOURCE_LAST_MODIFIED_TAG),
        Data::Utf8(value),
    );
}

/// Write always-on local tags that don't require any API calls.
///
/// Tags written:
///   - `SourceStore = Apple Music` (iTunes + `MeedyaMeta` namespaces)
///   - `EncodeSource = Web`
///   - `iTunesMediaType = Music`
///   - `isMedley = Y` (only when title contains "Medley", case-insensitive)
fn write_local_tags(tag: &mut Tag) {
    // Extract isMedley flag before any mutable operations (avoids borrow conflict)
    let is_medley = tag
        .title()
        .is_some_and(|t| t.to_ascii_lowercase().contains("medley"));

    // SourceStore in both namespaces
    tag.set_data(
        FreeformIdent::new_static(ITUNES_NAMESPACE, "SourceStore"),
        Data::Utf8("Apple Music".to_owned()),
    );
    tag.set_data(
        FreeformIdent::new_static(MEEDYADL_NAMESPACE, "SourceStore"),
        Data::Utf8("Apple Music".to_owned()),
    );

    // EncodeSource — all Apple Music downloads come via the web API
    tag.set_data(
        FreeformIdent::new_static(ITUNES_NAMESPACE, "EncodeSource"),
        Data::Utf8("Web".to_owned()),
    );

    // iTunesMediaType — M4A files are always "Music" (music videos are M4V)
    tag.set_data(
        FreeformIdent::new_static(ITUNES_NAMESPACE, "iTunesMediaType"),
        Data::Utf8("Music".to_owned()),
    );

    // isMedley — flag tracks whose title contains "Medley"
    if is_medley {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "isMedley"),
            Data::Utf8("Y".to_owned()),
        );
    }
}

/// Reconcile ISRC between the standardised ISRC atom and the Apple Vendor tag.
///
/// Apple Music M4A files contain a freeform atom under `com.apple.iTunes`
/// with the name `Vendor`, whose value follows the pattern
/// `Label:isrc:ISRCCODE` (e.g., `Warner:isrc:USAT22504136`).
///
/// Three cases:
///   1. ISRC blank, Vendor has ISRC → copy Vendor ISRC to standardised tag
///   2. ISRC set, Vendor has ISRC → if different, append Vendor ISRC as
///      additional value; if identical, do nothing
///   3. ISRC set, no Vendor ISRC → do nothing
fn extract_isrc_from_vendor(tag: &mut Tag) {
    // Try to read the Vendor freeform atom under the iTunes namespace
    let vendor_ident = FreeformIdent::new_static(ITUNES_NAMESPACE, "Vendor");
    let vendor_value = match tag.strings_of(&vendor_ident).next() {
        Some(v) => v.to_owned(),
        None => return, // Case 3 (no Vendor tag at all)
    };

    // Parse the ISRC from the Vendor string.
    // Format: "Label:isrc:ISRCCODE" — find ":isrc:" (case-insensitive)
    let lower = vendor_value.to_ascii_lowercase();
    let vendor_isrc = match lower.find(":isrc:") {
        Some(pos) => {
            let isrc_start = pos + ":isrc:".len();
            let extracted = vendor_value[isrc_start..].trim();
            if extracted.is_empty() {
                return; // Vendor has `:isrc:` but no actual code
            }
            extracted.to_string()
        }
        None => return, // Case 3 (Vendor exists but no ISRC in it)
    };

    let isrc_ident = FreeformIdent::new_static(ITUNES_NAMESPACE, "ISRC");
    let existing_isrc: Option<String> = tag.strings_of(&isrc_ident).next().map(|s| s.to_owned());

    match existing_isrc {
        None => {
            // Case 1: ISRC blank → set from Vendor
            log::debug!("ISRC empty — setting from Vendor tag: {vendor_isrc}");
            tag.set_data(isrc_ident, Data::Utf8(vendor_isrc));
        }
        Some(ref current) if current == &vendor_isrc => {
            // Case 2a: identical — do nothing
            log::debug!("ISRC matches Vendor tag: {vendor_isrc}");
        }
        Some(ref current) => {
            // Case 2b: different — append Vendor ISRC as second value
            // Write both ISRCs separated by " / " (common multi-value convention)
            let combined = format!("{current} / {vendor_isrc}");
            log::debug!(
                "ISRC mismatch — API={current}, Vendor={vendor_isrc} — storing both: {combined}"
            );
            tag.set_data(isrc_ident, Data::Utf8(combined));
        }
    }
}

/// Write per-album tags from the Apple Music API response.
///
/// Tags are written in up to three layers per field:
///   1. `com.apple.iTunes` — player-compatible names (Album* prefix for disambiguation)
///   2. `com.apple.iTunes` — industry-standard alternative names (LABEL, COPYRIGHT, etc.)
///   3. `MeedyaMeta` — MeedyaDL-branded Apple-sourced tags (Apple* prefix)
///
/// Industry-standard names recognised by MusicBrainz Picard, Mp3tag, foobar2000, beets:
///   LABEL, COPYRIGHT, COMPILATION, TOTALTRACKS
#[allow(dead_code)]
fn write_api_album_tags(tag: &mut Tag, metadata: &AlbumMetadata) {
    // --- Album content rating ---
    if let Some(ref rating) = metadata.content_rating {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "AlbumAdvisory"),
            Data::Utf8(rating.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleAlbumContentRating"),
            Data::Utf8(rating.clone()),
        );
    }

    // --- Album artist ID ---
    if let Some(ref artist_id) = metadata.artist_id {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "AlbumArtistID"),
            Data::Utf8(artist_id.clone()),
        );
    }

    // --- Album artist name ---
    if let Some(ref artist_name) = metadata.artist_name {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "AlbumArtistSort"),
            Data::Utf8(artist_name.clone()),
        );
    }

    // --- Album genre ---
    if let Some(genre) = metadata.genre_names.first() {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "AlbumGenre"),
            Data::Utf8(genre.clone()),
        );
    }

    // --- UPC / Barcode ---
    if let Some(ref upc) = metadata.upc {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "UPC"),
            Data::Utf8(upc.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "Barcode"),
            Data::Utf8(upc.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleUPC"),
            Data::Utf8(upc.clone()),
        );
    }

    // --- Record label ---
    // Industry standard: "LABEL" (recognised by Picard, Mp3tag, foobar2000, beets)
    if let Some(ref label) = metadata.record_label {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "LABEL"),
            Data::Utf8(label.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleRecordLabel"),
            Data::Utf8(label.clone()),
        );
    }

    // --- Copyright ---
    // Industry standard: "COPYRIGHT" (recognised by Mp3tag, foobar2000)
    if let Some(ref copyright) = metadata.copyright {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "COPYRIGHT"),
            Data::Utf8(copyright.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleCopyright"),
            Data::Utf8(copyright.clone()),
        );
    }

    // --- Album release date ---
    if let Some(ref date) = metadata.release_date {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "AlbumReleaseDate"),
            Data::Utf8(date.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleAlbumReleaseDate"),
            Data::Utf8(date.clone()),
        );
    }

    // --- Compilation flag ---
    // Industry standard: "COMPILATION" (recognised by Picard, Mp3tag, beets)
    // Note: native `cpil` atom may already exist from GAMDL — this is supplementary.
    if let Some(val) = metadata.is_compilation {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "COMPILATION"),
            Data::Utf8(val.to_string()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleIsCompilation"),
            Data::Utf8(val.to_string()),
        );
    }

    // --- Single flag ---
    if let Some(val) = metadata.is_single {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "AlbumIsSingle"),
            Data::Utf8(val.to_string()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleIsSingle"),
            Data::Utf8(val.to_string()),
        );
    }

    // --- Complete flag (all tracks available at download time) ---
    if let Some(val) = metadata.is_complete {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "AlbumIsComplete"),
            Data::Utf8(val.to_string()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleIsComplete"),
            Data::Utf8(val.to_string()),
        );
    }

    // --- Mastered for iTunes / Apple Digital Master (album-level) ---
    if let Some(val) = metadata.is_mastered_for_itunes {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "AlbumMasteredForItunes"),
            Data::Utf8(val.to_string()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleMasteredForItunes"),
            Data::Utf8(val.to_string()),
        );
    }

    // --- Track count ---
    // Industry standard: "TOTALTRACKS" (recognised by Picard, foobar2000)
    // Note: native `trkn` atom pair may already contain total — this is supplementary.
    if let Some(count) = metadata.track_count {
        let count_str = count.to_string();
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "AlbumTrackCount"),
            Data::Utf8(count_str.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "TOTALTRACKS"),
            Data::Utf8(count_str.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleTrackCount"),
            Data::Utf8(count_str),
        );
    }

    // --- Editorial notes ---
    if let Some(ref notes) = metadata.editorial_notes {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "AlbumEditorialNote"),
            Data::Utf8(notes.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleEditorialNote"),
            Data::Utf8(notes.clone()),
        );
    }
}

/// Write per-track tags from the matched Apple Music API track metadata.
///
/// Tags are written in up to three layers per field:
///   1. `com.apple.iTunes` — player-compatible names (no prefix = track scope)
///   2. `com.apple.iTunes` — industry-standard alternative names where they exist
///   3. `MeedyaMeta` — MeedyaDL-branded Apple-sourced tags (Apple* prefix)
///
/// Track-level tags use no scope prefix (track is the default/assumed scope
/// since each M4A file IS a track). Album-level uses `Album*` prefix for
/// disambiguation.
#[allow(dead_code)]
fn write_api_track_tags(tag: &mut Tag, track: &apple_music_api::TrackMetadata) {
    // --- ISRC ---
    if let Some(ref isrc) = track.isrc {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "ISRC"),
            Data::Utf8(isrc.clone()),
        );
    }

    // --- Track content rating ---
    if let Some(ref rating) = track.content_rating {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "iTunesAdvisory"),
            Data::Utf8(rating.clone()),
        );
    }

    // --- Track artist ID ---
    if let Some(ref artist_id) = track.artist_id {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "iTunesArtistID"),
            Data::Utf8(artist_id.clone()),
        );
    }

    // --- Song / catalog IDs ---
    tag.set_data(
        FreeformIdent::new_static(ITUNES_NAMESPACE, "iTunesCatalogID"),
        Data::Utf8(track.song_id.clone()),
    );
    tag.set_data(
        FreeformIdent::new_static(ITUNES_NAMESPACE, "StoreID/AppleMusic"),
        Data::Utf8(track.song_id.clone()),
    );

    // --- Audio traits (Apple-specific, MeedyaMeta only) ---
    if !track.audio_traits.is_empty() {
        let traits_str = track.audio_traits.join(", ");
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleAudioTraits"),
            Data::Utf8(traits_str),
        );
    }

    // --- Apple Digital Master certification (track-level) ---
    if let Some(val) = track.is_apple_digital_master {
        let val_str = val.to_string();
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "AppleDigitalMaster"),
            Data::Utf8(val_str.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleDigitalMaster"),
            Data::Utf8(val_str),
        );
    }

    // --- Track release date ---
    // Note: native `©day` atom may already exist from GAMDL — this is supplementary.
    if let Some(ref date) = track.release_date {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "ReleaseDate"),
            Data::Utf8(date.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleReleaseDate"),
            Data::Utf8(date.clone()),
        );
    }

    // --- Composer ---
    // Note: native `©wrt` atom may already exist from GAMDL — this is supplementary
    // with the exact catalog value.
    if let Some(ref composer) = track.composer_name {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "Composer"),
            Data::Utf8(composer.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleComposerName"),
            Data::Utf8(composer.clone()),
        );
    }

    // --- Duration in milliseconds ---
    if let Some(duration) = track.duration_in_millis {
        let dur_str = duration.to_string();
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "DurationMs"),
            Data::Utf8(dur_str.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleDurationMs"),
            Data::Utf8(dur_str),
        );
    }

    // --- Has lyrics flag ---
    if let Some(val) = track.has_lyrics {
        let val_str = val.to_string();
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "HasLyrics"),
            Data::Utf8(val_str.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleHasLyrics"),
            Data::Utf8(val_str),
        );
    }

    // --- Play params ID (Apple-specific catalog identifier) ---
    if let Some(ref id) = track.play_params_id {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "PlayParamsId"),
            Data::Utf8(id.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "ApplePlayParamsId"),
            Data::Utf8(id.clone()),
        );
    }

    // --- Canonical Apple Music URL ---
    if let Some(ref url) = track.url {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "TrackUrl"),
            Data::Utf8(url.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleTrackUrl"),
            Data::Utf8(url.clone()),
        );
    }

    // --- Preview URL ---
    if let Some(ref url) = track.preview_url {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "PreviewUrl"),
            Data::Utf8(url.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "ApplePreviewUrl"),
            Data::Utf8(url.clone()),
        );
    }

    // --- Track genres (deduplicated, merged with existing) ---
    // Merge API genre names with any existing genre from the standard ©gen atom
    // (set by GAMDL). Deduplicate entries case-insensitively (#452).
    if !track.genre_names.is_empty() {
        // Collect existing genres from the standard atom
        let existing_genre = tag.genre().map(|s| s.to_string());
        let mut all_genres: Vec<String> = Vec::new();
        let mut seen_lower: std::collections::HashSet<String> = std::collections::HashSet::new();

        // Add existing genre entries first (from GAMDL's ©gen atom)
        if let Some(ref existing) = existing_genre {
            for g in existing.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let lower = g.to_lowercase();
                if seen_lower.insert(lower) {
                    all_genres.push(g.to_string());
                }
            }
        }

        // Add API genres, skipping duplicates and the generic "Music" entry
        for g in &track.genre_names {
            let trimmed = g.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("Music") {
                continue;
            }
            let lower = trimmed.to_lowercase();
            if seen_lower.insert(lower) {
                all_genres.push(trimmed.to_string());
            }
        }

        if !all_genres.is_empty() {
            let genres_str = all_genres.join(", ");
            // Update standard ©gen atom with deduplicated genre list
            tag.set_genre(&genres_str);
            // Also write to freeform atoms for compatibility
            tag.set_data(
                FreeformIdent::new_static(ITUNES_NAMESPACE, "Genre"),
                Data::Utf8(genres_str.clone()),
            );
            tag.set_data(
                FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleGenres"),
                Data::Utf8(genres_str),
            );
        }
    }
}

/// Write animated artwork HLS M3U8 URLs as metadata tags.
///
/// These allow downstream tools to discover and download the animated
/// cover art without re-querying the Apple Music API.
#[allow(dead_code)]
fn write_artwork_url_tags(tag: &mut Tag, metadata: &AlbumMetadata) {
    if let Some(ref url) = metadata.artwork_square_url {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "MotionArtURL"),
            Data::Utf8(url.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "MotionArtURL"),
            Data::Utf8(url.clone()),
        );
    }

    if let Some(ref url) = metadata.artwork_tall_url {
        tag.set_data(
            FreeformIdent::new_static(ITUNES_NAMESPACE, "MotionArtPortraitURL"),
            Data::Utf8(url.clone()),
        );
        tag.set_data(
            FreeformIdent::new_static(MEEDYADL_NAMESPACE, "MotionArtPortraitURL"),
            Data::Utf8(url.clone()),
        );
    }
}

// ============================================================
// Internal: Config-Driven Tag Writing (tags.toml)
// ============================================================

/// Write API-sourced metadata tags using definitions from the tag registry.
///
/// Iterates all tag definitions in `tags.toml`, extracts values from the raw
/// API JSON using dotted paths, converts them to strings, and writes freeform
/// atoms to the M4A file. This replaces the old hardcoded `write_api_album_tags`,
/// `write_api_track_tags`, and `write_artwork_url_tags` functions.
///
/// Album-scope tags are written from `album_json` (same value on every track).
/// Track-scope tags are written from `track_json` (matched by track/disc number).
fn write_tags_from_registry(
    tag: &mut Tag,
    registry: &TagRegistry,
    album_json: &serde_json::Value,
    track_json: Option<&serde_json::Value>,
) {
    // Skip if raw JSON is null (e.g., pre-fetched metadata from older queue format)
    if album_json.is_null() {
        return;
    }

    // Write album-scope tags (same value written to every track in the album)
    for def in &registry.album_tags {
        if let Some(raw_value) = tag_registry::extract_json_value(album_json, &def.json_path) {
            if let Some(string_value) = tag_registry::value_to_string(&raw_value, &def.value_type) {
                for atom in &def.atoms {
                    tag.set_data(
                        FreeformIdent::new_borrowed(atom.namespace, &atom.name),
                        Data::Utf8(string_value.clone()),
                    );
                }
            }
        }
    }

    // Write track-scope tags (value specific to the matched track)
    if let Some(track_json) = track_json {
        if !track_json.is_null() {
            for def in &registry.track_tags {
                if let Some(raw_value) =
                    tag_registry::extract_json_value(track_json, &def.json_path)
                {
                    if let Some(string_value) =
                        tag_registry::value_to_string(&raw_value, &def.value_type)
                    {
                        for atom in &def.atoms {
                            tag.set_data(
                                FreeformIdent::new_borrowed(atom.namespace, &atom.name),
                                Data::Utf8(string_value.clone()),
                            );
                        }
                    }
                }
            }
        }
    }
}

// ============================================================
// Internal: Content Advisory Filename Suffixes
// ============================================================

/// Returns the advisory suffix string for a content rating value.
///
/// Apple Music normally returns lowercase `"explicit"` / `"clean"`, but we
/// match case-insensitively to be defensive against capitalisation drift
/// across API responses and locale variants.
///
/// Made `pub` in #528 so the companion-spawn site in `download_queue.rs`
/// can predict the suffix the primary's enrichment will apply, and inject
/// it into the companion's GAMDL folder template — preventing the
/// sibling-folder bug where the companion writes to `Album/` while the
/// renamed primary lives at `Album [Explicit]/`.
#[must_use]
pub fn advisory_suffix(content_rating: &str) -> Option<&'static str> {
    match content_rating.trim().to_ascii_lowercase().as_str() {
        "explicit" => Some("[Explicit]"),
        "clean" | "cleaned" | "explicitcleaned" => Some("[Clean]"),
        _ => None,
    }
}

/// Apply content advisory suffixes (`[Explicit]` / `[Clean]`) to track
/// filenames and the album folder name based on Apple Music content ratings.
///
/// Called during enrichment after metadata is fetched. Renames files in-place
/// so all subsequent enrichment steps operate on the correctly named paths.
///
/// Returns the (possibly renamed) output directory path and a list of the
/// new file paths for downstream processing.
pub fn apply_advisory_suffixes(
    output_path: &str,
    album_metadata: &apple_music_api::AlbumMetadata,
) -> (String, Vec<PathBuf>) {
    let m4a_files = collect_m4a_files(output_path);
    let mut renamed_files = Vec::with_capacity(m4a_files.len());

    // --- Step 1: Rename individual track files ---
    for file_path in &m4a_files {
        let new_path = rename_track_with_advisory(file_path, &album_metadata.tracks);
        renamed_files.push(new_path);
    }

    // --- Step 2: Rename album folder ---
    let new_output_path = rename_folder_with_advisory(output_path, album_metadata);

    // Update file paths if the folder was renamed
    if new_output_path != output_path {
        let old_prefix = Path::new(output_path);
        let new_prefix = Path::new(&new_output_path);
        for path in &mut renamed_files {
            if let Ok(relative) = path.strip_prefix(old_prefix) {
                *path = new_prefix.join(relative);
            }
        }
    }

    (new_output_path, renamed_files)
}

/// Renames the album folder to add the album's advisory suffix
/// (`Album` → `Album [Explicit]`), and nothing else. Returns the folder's
/// path afterwards — unchanged when there was nothing to do, or when a
/// folder of the new name already exists (the files are then left where
/// they are rather than merged into it).
///
/// The download pipeline does this at the very start of enrichment,
/// before any lyrics work, because the extra-format copies (companions)
/// already write into the suffixed folder name (#528): renaming later
/// would find it taken and leave two folders.
#[must_use]
pub fn apply_advisory_folder_suffix(
    album_dir: &str,
    album_metadata: &apple_music_api::AlbumMetadata,
) -> String {
    rename_folder_with_advisory(album_dir, album_metadata)
}

/// Apply content advisory suffixes (`[Explicit]` / `[Clean]`) to any M4A
/// files in `output_path` that don't yet carry them, reading the advisory
/// directly from each file's `rtng` atom.
///
/// Used as a post-companion pass so companion downloads (ALAC, AAC, etc.)
/// — which land after the primary enrichment already ran — still pick up
/// the advisory suffix. Idempotent: files already carrying the suffix are
/// left alone. Because `rtng` is written by GAMDL itself (the primary
/// downloader), this works without needing access to the original
/// `AlbumMetadata` struct.
pub fn apply_advisory_suffixes_from_tags(output_path: &str) {
    apply_advisory_suffixes_to_files(&collect_m4a_files(output_path));
}

/// [`apply_advisory_suffixes_from_tags`] for exactly these files and no
/// others. The download pipeline's final pass after the extra-format
/// copies uses this with this download's own files and the copies made
/// after its renames (`lyrics_pass::advisory_pass_files`), so older files
/// in the same folder are never renamed by a later download.
pub fn apply_advisory_suffixes_to_files(m4a_files: &[PathBuf]) {
    for file_path in m4a_files {
        if !is_m4a(file_path) {
            continue;
        }
        let Ok(tag) = mp4ameta::Tag::read_from_path(file_path) else {
            continue;
        };
        let suffix = match tag.advisory_rating() {
            Some(mp4ameta::AdvisoryRating::Explicit) => "[Explicit]",
            Some(mp4ameta::AdvisoryRating::Clean) => "[Clean]",
            // Inoffensive / None → no advisory suffix
            _ => continue,
        };
        drop(tag);

        let stem = file_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        // Case-insensitive idempotency guard — avoids double-suffixing.
        if stem
            .to_ascii_lowercase()
            .contains(&suffix.to_ascii_lowercase())
        {
            continue;
        }

        let ext = file_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("m4a");
        let new_stem = insert_advisory_before_codec_suffix(stem, suffix);
        let new_name = format!("{new_stem}.{ext}");
        let new_path = file_path.with_file_name(&new_name);

        // Never clobber — if an unrelated file already sits at the
        // target path (e.g. a previous session's differently-tagged
        // track), `safe_rename` auto-disambiguates with `.1`, `.2`
        // suffix so nothing is overwritten.
        match crate::utils::fs_safe::safe_rename(file_path, &new_path) {
            Ok(final_path) => log::debug!(
                "Post-companion advisory suffix: {} → {}",
                file_path.display(),
                final_path.display()
            ),
            Err(e) => {
                log::warn!(
                    "Post-companion advisory rename failed for {}: {e}",
                    file_path.display()
                );
                // Audio rename failed → skip the sidecar pass for
                // this file. Without the audio rename the sidecars
                // are already correctly paired with the un-renamed
                // audio stem; renaming them now would create the
                // orphan situation #788 was opened to prevent.
                continue;
            }
        }

        // Sidecar rename in lockstep with the audio (#788). Pre-fix,
        // `apply_advisory_suffixes_from_tags` only renamed audio
        // files, so companion sidecars (`01 Title [Lossless].lrc`)
        // were left orphaned next to the now-renamed audio
        // (`01 Title [Explicit] [Lossless].m4a`) — lyrics
        // conversion + subtitle embedding couldn't pair them.
        // Mirrors the pattern from `apply_codec_rename_suffix` /
        // `rename_matching_sidecars` (#535) but uses the
        // advisory-insertion stem transform instead of plain
        // suffix-append.
        rename_matching_advisory_sidecars(file_path, stem, &new_stem);
    }
}

/// Rename lyrics / subtitle sidecars next to `audio_path` whose stem
/// matches `old_stem` so they keep pace with an audio file that was
/// just renamed by the advisory pass (#788).
///
/// Mirror of `rename_matching_sidecars` (the codec-suffix sibling
/// from #535), but takes the explicit new stem rather than a suffix
/// to append — because the advisory rename uses
/// `insert_advisory_before_codec_suffix` (advisory lands BEFORE
/// any codec suffix, not at the end), the caller already has the
/// new stem from that helper and passes it in.
///
/// Silently skips sidecars that don't exist or whose target is
/// already occupied. Errors are logged but don't propagate — sidecar
/// rename is best-effort; the audio rename already landed.
fn rename_matching_advisory_sidecars(audio_path: &Path, old_stem: &str, new_stem: &str) {
    let parent = match audio_path.parent() {
        Some(p) => p,
        None => return,
    };
    for sidecar_ext in CODEC_RENAME_SIDECAR_EXTENSIONS {
        let sidecar = parent.join(format!("{old_stem}.{sidecar_ext}"));
        if !sidecar.exists() {
            continue;
        }
        let new_sidecar = parent.join(format!("{new_stem}.{sidecar_ext}"));
        // Idempotency: if a prior run already produced the renamed
        // sidecar AND the old-stem sidecar still exists (e.g. a
        // partial run earlier created the suffixed version but
        // didn't remove the source), leave both alone — the user
        // can decide. Same conservative behaviour as the codec
        // sidecar helper.
        if new_sidecar.exists() {
            log::debug!(
                "Advisory sidecar rename: target {} already exists — leaving {} in place",
                new_sidecar.display(),
                sidecar.display()
            );
            continue;
        }
        match crate::utils::fs_safe::safe_rename(&sidecar, &new_sidecar) {
            Ok(final_path) => log::debug!(
                "Advisory sidecar: {} → {}",
                sidecar.display(),
                final_path.display()
            ),
            Err(e) => log::warn!(
                "Advisory sidecar rename failed for {}: {e}",
                sidecar.display()
            ),
        }
    }
}

/// Lyrics / subtitle sidecar extensions that travel with an audio file.
/// When we rename the audio to add a codec suffix, these sidecars must be
/// renamed in lockstep so downstream lyrics conversion and embedding can
/// still pair them by stem (see #535).
///
/// `lyrics` (the Lyricsfile sidecar, #596) is included because the per-file
/// renames now run after every lyrics step, so it always exists by then.
const CODEC_RENAME_SIDECAR_EXTENSIONS: &[&str] = &["ttml", "lrc", "srt", "vtt", "ass", "lyrics"];

/// Rename a single M4A file to include its codec suffix, plus any
/// lyrics/subtitle sidecars that share its stem.
///
/// Appends the suffix (e.g., " [Dolby Atmos]", " [Lossless]") before
/// the file extension. Idempotent: skips files that already contain the
/// suffix in their stem.
///
/// Sidecar handling (#535): when native `--song-codec-priority` is active,
/// GAMDL writes both audio and sidecars with a clean stem because the
/// actual codec is unknown until the download completes. Renaming only the
/// audio here would leave sidecars orphaned — a following companion run
/// with a clean-filename tier would overwrite them, and the (now suffixed)
/// primary audio would end up with no lyrics sidecars and no embedded
/// lyrics. So we also rename any matching `.ttml` / `.lrc` / `.srt` /
/// `.vtt` / `.ass` next to the audio file.
fn apply_codec_rename_suffix(file_path: &Path, suffix: &str) -> PathBuf {
    if suffix.is_empty() {
        return file_path.to_path_buf();
    }

    let stem = file_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");

    // Idempotency: skip if suffix already present
    if stem.contains(suffix) {
        return file_path.to_path_buf();
    }

    let ext = file_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("m4a");
    let new_name = format!("{stem} {suffix}.{ext}");
    let new_path = file_path.with_file_name(&new_name);

    // `safe_rename` auto-disambiguates if `new_path` is already
    // occupied by an unrelated file (e.g. a previous session left the
    // suffixed version on disk with different content).
    let landed = match crate::utils::fs_safe::safe_rename(file_path, &new_path) {
        Ok(final_path) => {
            log::debug!(
                "Codec suffix: {} → {}",
                file_path.display(),
                final_path.display()
            );
            final_path
        }
        Err(e) => {
            log::warn!(
                "Failed to rename {} with codec suffix: {e}",
                file_path.display()
            );
            file_path.to_path_buf()
        }
    };

    rename_matching_sidecars(file_path, stem, suffix);
    landed
}

/// Rename any lyrics/subtitle sidecars next to `audio_path` that share the
/// audio's stem, applying the same codec suffix. Silently skips sidecars
/// that are missing or already suffixed. Errors are logged but don't
/// propagate — sidecar rename is best-effort (audio was already renamed).
fn rename_matching_sidecars(audio_path: &Path, stem: &str, suffix: &str) {
    let parent = match audio_path.parent() {
        Some(p) => p,
        None => return,
    };
    for sidecar_ext in CODEC_RENAME_SIDECAR_EXTENSIONS {
        let sidecar = parent.join(format!("{stem}.{sidecar_ext}"));
        if !sidecar.exists() {
            continue;
        }
        // Idempotency: if a prior run already produced the suffixed
        // sidecar and something else created the clean-stem one in the
        // meantime (e.g. an overlapping companion run), leave both alone.
        let new_sidecar = parent.join(format!("{stem} {suffix}.{sidecar_ext}"));
        if new_sidecar.exists() {
            log::debug!(
                "Codec sidecar rename: target {} already exists — leaving {} in place",
                new_sidecar.display(),
                sidecar.display()
            );
            continue;
        }
        match crate::utils::fs_safe::safe_rename(&sidecar, &new_sidecar) {
            Ok(final_path) => log::debug!(
                "Codec sidecar: {} → {}",
                sidecar.display(),
                final_path.display()
            ),
            Err(e) => log::warn!(
                "Failed to rename sidecar {} with codec suffix: {e}",
                sidecar.display()
            ),
        }
    }
}

/// Rename a single track file to include its content advisory suffix.
/// Returns the new path (or the original if no rename was needed).
fn rename_track_with_advisory(
    file_path: &Path,
    tracks: &[apple_music_api::TrackMetadata],
) -> PathBuf {
    // Read track/disc number from M4A tags to match against API metadata
    let Ok(tag) = mp4ameta::Tag::read_from_path(file_path) else {
        return file_path.to_path_buf();
    };
    let track_num = tag.track_number();
    let disc_num = tag.disc_number().unwrap_or(1);
    let matched = match_track_to_metadata(track_num, disc_num, tracks);

    let Some(track_meta) = matched else {
        return file_path.to_path_buf();
    };

    let Some(ref rating) = track_meta.content_rating else {
        return file_path.to_path_buf();
    };

    let Some(suffix) = advisory_suffix(rating) else {
        return file_path.to_path_buf();
    };

    rename_file_with_advisory(file_path, suffix)
}

/// Adds `suffix` (`[Explicit]` / `[Clean]`) to one file's name, before any
/// format suffix, and moves its lyrics and subtitle files with it.
/// Returns where the file ended up (the original path when nothing was
/// renamed).
fn rename_file_with_advisory(file_path: &Path, suffix: &str) -> PathBuf {
    // Check if the file stem already contains this suffix (idempotency).
    // Matches case-insensitively so re-runs don't double-suffix a file
    // that was renamed during a previous attempt with different casing.
    let stem = file_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if stem
        .to_ascii_lowercase()
        .contains(&suffix.to_ascii_lowercase())
    {
        return file_path.to_path_buf();
    }

    // Build new filename: insert advisory suffix BEFORE any codec suffix
    // like [Lossless] or [Dolby Atmos]. If no codec suffix, append at end.
    let ext = file_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("m4a");
    let new_stem = insert_advisory_before_codec_suffix(stem, suffix);
    let new_name = format!("{new_stem}.{ext}");
    let new_path = file_path.with_file_name(&new_name);

    // `safe_rename` returns the actual landing path — important here
    // because collision disambiguation changes it, and subsequent
    // enrichment steps must operate on the real path, not the ideal
    // one we asked for.
    match crate::utils::fs_safe::safe_rename(file_path, &new_path) {
        Ok(final_path) => {
            log::debug!(
                "Advisory suffix: {} → {}",
                file_path.display(),
                final_path.display()
            );
            // The lyrics and subtitle files follow the audio. (Before this,
            // only the final pass after the extra-format copies moved them,
            // so a primary track's `.ttml` kept the old name.)
            let final_stem = final_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&new_stem)
                .to_string();
            rename_matching_advisory_sidecars(&final_path, stem, &final_stem);
            final_path
        }
        Err(e) => {
            log::warn!(
                "Failed to rename {} with advisory suffix: {e}",
                file_path.display()
            );
            file_path.to_path_buf()
        }
    }
}

/// Collect every non-empty codec suffix defined in the codec registry.
///
/// Used to reorder filenames so the advisory suffix (`[Explicit]` /
/// `[Clean]`) always precedes the codec suffix, regardless of which codec
/// suffix happens to be in use. Without this, suffixes outside a small
/// hardcoded list (`[Binaural]`, `[Downmix]`, `[AAC Legacy]`, `[HE-AAC]`,
/// etc.) would end up after the advisory instead of before it.
pub(crate) fn registry_codec_suffixes() -> Vec<&'static str> {
    use crate::models::codec_registry::CODEC_REGISTRY;
    CODEC_REGISTRY
        .audio
        .iter()
        .filter_map(|c| c.suffix.as_deref())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Insert the advisory suffix before any existing codec suffix (e.g.
/// `[Lossless]`, `[Dolby Atmos]`, `[Dolby Digital]`, `[Binaural]`,
/// `[Downmix]`, `[AAC Legacy]`, `[HE-AAC]`).
/// If no codec suffix is found, appends at the end.
fn insert_advisory_before_codec_suffix(stem: &str, advisory: &str) -> String {
    // Pull the full codec-suffix set from the registry so every codec
    // recognised by MeedyaDL ends up with the correct `[Explicit]/[Clean]`
    // ordering — not just the three originally hardcoded here.
    for cs in registry_codec_suffixes() {
        if let Some(pos) = stem.find(cs) {
            // Insert advisory before the codec suffix
            let before = stem[..pos].trim_end();
            let after = &stem[pos..];
            return format!("{before} {advisory} {after}");
        }
    }

    // No codec suffix found — append advisory at end
    format!("{stem} {advisory}")
}

/// Rename the album folder to include the album-level content advisory suffix.
/// Returns the new path (or the original if no rename was needed).
fn rename_folder_with_advisory(
    output_path: &str,
    album_metadata: &apple_music_api::AlbumMetadata,
) -> String {
    let path = Path::new(output_path);

    // Only rename directories, not single files
    if !path.is_dir() {
        return output_path.to_string();
    }

    let Some(ref rating) = album_metadata.content_rating else {
        return output_path.to_string();
    };

    let Some(suffix) = advisory_suffix(rating) else {
        return output_path.to_string();
    };

    // Check if folder name already contains the suffix (idempotency,
    // case-insensitive to tolerate mixed-case renames from previous runs).
    let folder_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if folder_name
        .to_ascii_lowercase()
        .contains(&suffix.to_ascii_lowercase())
    {
        return output_path.to_string();
    }

    let new_folder_name = format!("{folder_name} {suffix}");
    let new_path = path.with_file_name(&new_folder_name);

    // Use `rename_if_dest_free` rather than `safe_rename` — merging
    // two logically-distinct album folders under a numerically
    // disambiguated name (`Album [Explicit].1`) would be worse than
    // leaving the folder un-suffixed. If the suffixed name is taken,
    // skip the rename, log a warning, and let the caller keep using
    // the original path.
    match crate::utils::fs_safe::rename_if_dest_free(path, &new_path) {
        Ok(true) => {
            log::info!(
                "Advisory suffix: folder {} → {}",
                folder_name,
                new_folder_name
            );
            new_path.to_string_lossy().to_string()
        }
        Ok(false) => {
            log::warn!(
                "Advisory folder rename skipped — {} already exists \
                 (keeping files in {})",
                new_path.display(),
                folder_name
            );
            output_path.to_string()
        }
        Err(e) => {
            log::warn!(
                "Failed to rename folder {} with advisory suffix: {e}",
                folder_name
            );
            output_path.to_string()
        }
    }
}

// ============================================================
// Internal: File Collection
// ============================================================

// ============================================================
// iTunes API Supplementary Tags (#454)
// ============================================================

/// Apply supplementary metadata from the iTunes Lookup API.
///
/// Writes iTunes-exclusive fields (price, currency, country, disc count)
/// to M4A files as freeform atoms. Only writes fields not already present
/// from the Apple Music API enrichment. Matches tracks by track number
/// and disc number.
///
/// Returns the number of files enriched.
///
/// Takes the app-wide write lock for each file, so it must be called from a
/// blocking thread (`spawn_blocking`) or a plain thread, never directly on
/// an async thread.
pub fn apply_itunes_supplementary_tags(
    output_path: &str,
    itunes_tracks: &[apple_music_api::ItunesTrackResult],
) -> usize {
    let files = collect_m4a_files(output_path);
    let mut count = 0;

    for file_path in &files {
        // The app-wide write lock for this file, around its read and write
        // (taken here in the per-file loop). Must be called from a blocking
        // thread (`spawn_blocking`), never straight from async code.
        let _write_guard = crate::utils::file_locks::global().lock_blocking(file_path);
        let tag = match mp4ameta::Tag::read_from_path(file_path) {
            Ok(t) => t,
            Err(_) => continue,
        };

        let track_num = tag.track_number();
        let disc_num = tag.disc_number().unwrap_or(1);
        drop(tag);

        // Match to iTunes track by track/disc number
        let matched = itunes_tracks.iter().find(|t| {
            t.track_number.map(|n| n as u16) == track_num
                && t.disc_number.unwrap_or(1) as u16 == disc_num
        });

        let Some(itunes) = matched else {
            continue;
        };

        // Re-open for writing
        let mut tag = match mp4ameta::Tag::read_from_path(file_path) {
            Ok(t) => t,
            Err(_) => continue,
        };

        let mut wrote_any = false;

        // Write iTunes-exclusive fields as supplementary atoms
        // Note: Currency excluded (locale-dependent, changes with storefront)
        if let Some(ref country) = itunes.country {
            tag.set_data(
                mp4ameta::FreeformIdent::new_static(ITUNES_NAMESPACE, "Country"),
                mp4ameta::Data::Utf8(country.clone()),
            );
            wrote_any = true;
        }
        // Note: TrackPrice/CollectionPrice/Currency excluded from file metadata
        // because they are locale-dependent and change over time. Available in
        // the ItunesTrackResult struct for future use if needed.
        if let Some(disc_count) = itunes.disc_count {
            tag.set_data(
                mp4ameta::FreeformIdent::new_static(ITUNES_NAMESPACE, "DiscCount"),
                mp4ameta::Data::Utf8(disc_count.to_string()),
            );
            wrote_any = true;
        }
        if let Some(ref view_url) = itunes.track_view_url {
            tag.set_data(
                mp4ameta::FreeformIdent::new_static(ITUNES_NAMESPACE, "iTunesTrackURL"),
                mp4ameta::Data::Utf8(view_url.clone()),
            );
            wrote_any = true;
        }

        if wrote_any {
            if let Err(e) = tag.write_to_path(file_path) {
                log::debug!(
                    "Failed to write iTunes tags to {}: {e}",
                    file_path.display()
                );
            } else {
                count += 1;
            }
        }
    }

    count
}

/// Handles both single-file (single-track download) and directory
/// (album download) cases. For directories, walks recursively to
/// find M4A files in disc subfolders.
///
/// Also used by `odesli_service::write_url_atoms`, so the links to
/// other music services land in exactly the same files this module's
/// own tag writing touches — no more, no less.
pub(crate) fn collect_m4a_files(output_path: &str) -> Vec<PathBuf> {
    let path = Path::new(output_path);
    let mut files = Vec::new();

    if path.is_file() {
        if is_m4a(path) {
            files.push(path.to_path_buf());
        }
    } else if path.is_dir() {
        // Collect M4A files from the album directory with limited depth.
        // Depth 0 = album dir itself, depth 1 = disc subdirectories.
        // Do NOT recurse deeper to prevent cross-contamination when
        // the directory is an artist dir instead of album dir (#452).
        // Migrated to the shared `utils::fs_walk::walk_dir_depth` helper
        // (#716 finding #1, v1.0.3 prep). Depth limit and sidecar-skip
        // semantics preserved exactly.
        files.extend(crate::utils::fs_walk::walk_dir_depth(path, 1, |p| {
            if crate::utils::fs_safe::is_filesystem_sidecar(p) {
                return None;
            }
            if is_m4a(p) {
                Some(p.to_path_buf())
            } else {
                None
            }
        }));
    }

    files
}

// ============================================================
// Internal: Channel Detection (via ffprobe)
// ============================================================

/// Resolve the ffprobe binary path (sibling to the managed `FFmpeg` binary).
///
/// ffprobe ships alongside `FFmpeg` in the same download archive. Its path
/// is derived by replacing the `FFmpeg` binary name with "ffprobe".
pub fn get_ffprobe_path(app: &AppHandle) -> Result<PathBuf, String> {
    let ffmpeg_bin = dependency_manager::get_tool_binary_path(app, "ffmpeg");
    let ffprobe_name = if cfg!(target_os = "windows") {
        "ffprobe.exe"
    } else {
        "ffprobe"
    };
    let ffprobe_bin = ffmpeg_bin
        .parent()
        .map(|p| p.join(ffprobe_name))
        .ok_or_else(|| "Cannot determine ffprobe directory".to_string())?;

    if !ffprobe_bin.exists() {
        return Err("ffprobe not found alongside FFmpeg".to_string());
    }
    Ok(ffprobe_bin)
}

/// Audio stream information detected by ffprobe.
///
/// Contains the channel configuration, codec name, and profile extracted
/// from the main audio stream of a file. Used for both channel
/// tagging and codec detection (to determine actual codec when GAMDL
/// uses native priority and doesn't report which codec was selected).
pub struct FfprobeAudioInfo {
    /// Channel configuration string (e.g., "2.0", "5.1", "7.1").
    channel_config: String,
    /// FFmpeg codec name (e.g., "alac", "aac", "eac3", "ac3").
    codec_name: String,
    /// FFmpeg profile string (e.g., "LC", "HE-AAC", "HE-AACv2").
    /// Not all codecs report a profile — ALAC and AC3 typically don't.
    profile: Option<String>,
    /// Duration of the audio stream in seconds, when ffprobe reports one
    /// (#1021). `None` when the field is absent or unparsable. Used by
    /// `verify_output_integrity()` to flag suspiciously short/empty output
    /// files (gamdl#328 -- a truncated write that still exits 0).
    duration_secs: Option<f64>,
}

/// Detect audio stream information from an M4A file using ffprobe.
///
/// Runs ffprobe to inspect the audio streams, picks the main one
/// ([`main_stream_of`]) and extracts from it:
/// - Channel count → mapped to configuration string ("2.0", "5.1", etc.)
/// - Codec name (e.g., "alac", "aac", "eac3") for actual codec detection
/// - Codec profile (e.g., "LC", "HE-AAC") for AAC variant identification
///
/// Returns `None` if ffprobe fails or the file has no audio stream.
pub async fn detect_audio_info(ffprobe_path: &Path, file_path: &Path) -> Option<FfprobeAudioInfo> {
    let output = Command::new(ffprobe_path)
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_streams",
            "-select_streams",
            "a",
        ])
        .arg(file_path)
        .output()
        .await
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let json: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let stream = main_stream_of(&json)?;

    let channels = stream.get("channels")?.as_u64()?;
    let codec_name = stream.get("codec_name")?.as_str()?.to_string();
    let profile = stream
        .get("profile")
        .and_then(|v| v.as_str())
        .map(std::string::ToString::to_string);
    // ffprobe serialises the stream `duration` field as a JSON STRING (not
    // a number), e.g. `"duration": "212.345667"` -- parse accordingly.
    let duration_secs = stream
        .get("duration")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok());

    Some(FfprobeAudioInfo {
        channel_config: channels_to_config(channels),
        codec_name,
        profile,
        duration_secs,
    })
}

/// The main audio stream in ffprobe's `-show_streams` answer for a file's
/// audio streams. With several, the stream's flags and language decide
/// (`utils::language::main_audio_stream`), not its position (#1254).
fn main_stream_of(json: &serde_json::Value) -> Option<&serde_json::Value> {
    use super::music_video_subtitle_service::disposition_flag;
    let streams = json.get("streams")?.as_array()?;
    let facts: Vec<crate::utils::language::AudioStreamFacts> = streams
        .iter()
        .map(|stream| crate::utils::language::AudioStreamFacts {
            raw_language: stream
                .get("tags")
                .and_then(|t| t.get("language"))
                .and_then(|l| l.as_str())
                .map(str::to_string),
            default: disposition_flag(stream, "default"),
            original: disposition_flag(stream, "original"),
            comment: disposition_flag(stream, "comment"),
            audio_description: disposition_flag(stream, "visual_impaired"),
            // "descriptions" means text descriptions in the policy's table,
            // so on an audio stream it is only "not the programme".
            other: disposition_flag(stream, "descriptions")
                || disposition_flag(stream, "clean_effects")
                || disposition_flag(stream, "karaoke"),
        })
        .collect();
    streams.get(crate::utils::language::main_audio_stream(&facts)?)
}

// ============================================================
// Post-download output integrity guard (#1021)
// ============================================================

/// Result of a post-download output integrity scan.
///
/// `checked` is the number of files actually probed (bounded by the `cap`
/// passed to [`verify_output_integrity`]); `suspect_files` names every
/// probed file whose duration ffprobe (or, as a rescue, MediaInfo) could
/// not confirm as non-trivial.
#[derive(Debug, Clone, Default)]
pub struct OutputIntegrityReport {
    /// Number of files actually probed (bounded by the `cap` argument).
    pub checked: usize,
    /// File names (not full paths) of every probed file flagged suspect.
    pub suspect_files: Vec<String>,
}

/// Selects up to `cap` evenly-spaced indices (always including the first
/// and last) out of a collection of length `len`, for sampling a bounded
/// number of files out of a potentially large album.
///
/// Pure and side-effect-free so it's directly unit-testable.
///
/// - `len == 0 || cap == 0` → empty
/// - `len <= cap` → every index, `0..len`
/// - otherwise → `cap` indices evenly spaced across `0..len` (inclusive of
///   both endpoints), deduplicated (integer rounding can otherwise produce
///   adjacent duplicates for small `len`/`cap` ratios)
fn sample_indices(len: usize, cap: usize) -> Vec<usize> {
    if len == 0 || cap == 0 {
        return Vec::new();
    }
    if len <= cap {
        return (0..len).collect();
    }
    if cap == 1 {
        return vec![0];
    }

    let mut indices: Vec<usize> = (0..cap).map(|i| i * (len - 1) / (cap - 1)).collect();
    indices.dedup();
    indices
}

/// Probes a sample of the M4A files under `output_path` for suspiciously
/// short/empty audio streams -- the signature of a truncated write that
/// still exits GAMDL with status 0 (gamdl#328).
///
/// Cost-bounded: probes at most `cap` files (evenly spaced, including the
/// first and last file on disk) rather than every track in a large album.
///
/// A file is "suspect" when ffprobe reports a duration of 0.1 seconds or
/// less. When ffprobe itself fails to analyse a file (corrupt/truncated
/// enough that ffprobe can't even open it), MediaInfo is tried as a rescue
/// -- a file ffprobe rejects outright is only counted suspect if MediaInfo
/// is unavailable or also fails to detect it, since MediaInfo can
/// sometimes read files ffprobe's stricter demuxer rejects.
///
/// Returns `None` (cannot verify -- not a finding) when:
/// - ffprobe is not installed,
/// - `output_path` contains no M4A files, or
/// - `output_path` is empty.
///
/// Deliberately keyed only on structured probe results (durations, and
/// MediaInfo's own structured codec detection) -- never on ffprobe's
/// stderr text (#847), which is not a stable, parseable success/failure
/// signal.
pub async fn verify_output_integrity(
    app: &AppHandle,
    output_path: &str,
    cap: usize,
) -> Option<OutputIntegrityReport> {
    if output_path.is_empty() {
        return None;
    }

    let ffprobe_path = get_ffprobe_path(app).ok()?;
    // MediaInfo is an optional rescue tier -- its absence doesn't prevent
    // the ffprobe-based check from running.
    let mediainfo_path = mediainfo_service::get_mediainfo_path(app);

    let mut files = collect_m4a_files(output_path);
    if files.is_empty() {
        return None;
    }
    files.sort();

    let indices = sample_indices(files.len(), cap);
    let mut suspect_files = Vec::new();

    for &idx in &indices {
        let file = &files[idx];
        let file_name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| file.display().to_string());

        match detect_audio_info(&ffprobe_path, file).await {
            Some(info) => {
                if matches!(info.duration_secs, Some(d) if d <= 0.1) {
                    suspect_files.push(file_name);
                }
            }
            None => {
                // ffprobe couldn't analyse the file at all. Give MediaInfo
                // a chance to rescue it before flagging as suspect.
                let rescued = if let Some(ref mi_path) = mediainfo_path {
                    mediainfo_service::detect_codec(mi_path, file)
                        .await
                        .is_some()
                } else {
                    false
                };
                if !rescued {
                    suspect_files.push(file_name);
                }
            }
        }
    }

    Some(OutputIntegrityReport {
        checked: indices.len(),
        suspect_files,
    })
}

/// Determine the actual `SongCodec` from ffprobe analysis of a downloaded file.
///
/// For unambiguous codecs (ALAC, E-AC3/Atmos, AC3), ffprobe is definitive.
/// For AAC variants, ffprobe cannot distinguish binaural/downmix from standard
/// AAC — these are semantically different delivery modes of the same codec.
/// In those cases, the requested codec is trusted IF the ffprobe codec family
/// matches (i.e., ffprobe says "aac" and the requested codec is an AAC variant).
///
/// # Arguments
/// * `info` - Audio stream information from ffprobe
/// * `requested_codec` - The codec the user requested at download time
///
/// # Returns
/// The most accurate `SongCodec` determination, combining ffprobe analysis
/// with the requested codec as a hint for ambiguous cases.
pub fn resolve_codec_from_ffprobe(
    info: &FfprobeAudioInfo,
    requested_codec: &SongCodec,
) -> SongCodec {
    match info.codec_name.as_str() {
        // Unambiguous: ALAC is always lossless
        "alac" => SongCodec::Alac,
        // Unambiguous: E-AC3 (Enhanced AC-3) with JOC = Dolby Atmos
        "eac3" => SongCodec::Atmos,
        // Unambiguous: AC-3 = Dolby Digital
        "ac3" => SongCodec::Ac3,
        // Ambiguous: AAC family — binaural/downmix are indistinguishable
        // from standard AAC by audio analysis alone. Trust the requested
        // codec if it's an AAC variant; otherwise default to standard AAC.
        "aac" => match requested_codec {
            SongCodec::AacBinaural
            | SongCodec::AacHeBinaural
            | SongCodec::AacDownmix
            | SongCodec::AacHeDownmix
            | SongCodec::Aac
            | SongCodec::AacLegacy
            | SongCodec::AacHe
            | SongCodec::AacHeLegacy => requested_codec.clone(),
            // Requested non-AAC (e.g., Atmos) but got AAC — GAMDL fell back
            _ => SongCodec::Aac,
        },
        // Unknown codec — trust the request as a fallback
        _ => requested_codec.clone(),
    }
}

/// Map an audio channel count to a standard configuration string.
///
/// Common mappings: 1→"1.0" (mono), 2→"2.0" (stereo), 6→"5.1", 8→"7.1".
/// Unusual counts use a fallback format (e.g., 4→"4.0").
fn channels_to_config(channels: u64) -> String {
    match channels {
        1 => "1.0".to_string(),
        2 => "2.0".to_string(),
        3 => "2.1".to_string(),
        6 => "5.1".to_string(),
        8 => "7.1".to_string(),
        n => format!("{n}.0"),
    }
}

// ============================================================
// Internal: Track-to-File Matching
// ============================================================

/// Match a file to its corresponding Apple Music API track metadata.
///
/// Uses the track number and disc number stored in the M4A file's standard
/// `trkn` and `disk` atoms to find the matching track in the API response.
/// Returns `None` if no track number is available or no match is found.
fn match_track_to_metadata(
    track_num: Option<u16>,
    disc_num: u16,
    tracks: &[apple_music_api::TrackMetadata],
) -> Option<&apple_music_api::TrackMetadata> {
    let track_num = u32::from(track_num?);
    let disc_num = u32::from(disc_num);
    tracks
        .iter()
        .find(|t| t.track_number == track_num && t.disc_number == disc_num)
}

// ============================================================
// Internal: API Metadata Fetching
// ============================================================

/// Try to fetch album metadata from the Apple Music API.
///
/// This is a best-effort fetch: returns `None` if `MusicKit` credentials are
/// not configured, the URL isn't an album URL, or the API call fails.
/// Failures are logged at warn level but do not propagate as errors.
///
/// Also called by `download_queue.rs` for early metadata fetch at download
/// start, so artist_name and album_name are available in the progress bar
/// and activity log from the very first track.
pub async fn try_fetch_metadata(
    app: &AppHandle,
    urls: &[String],
    event_context: Option<(&tauri::AppHandle, &str)>,
) -> Option<AlbumMetadata> {
    try_fetch_metadata_with_token(app, urls, event_context)
        .await
        .0
}

/// What happened to the developer token during a primary album fetch.
pub(crate) enum TokenOutcome {
    /// The fetch stopped before a token was asked for (the link is not an
    /// album).
    NotTried,
    /// A token was found and can be used again.
    Resolved(String),
    /// A token was asked for and none could be had.
    Unavailable,
}

/// Same as [`try_fetch_metadata`] (same log lines, same order), but also
/// hands back what happened to the developer token, so a download that
/// needs more album lookups does not resolve it a second time.
pub(crate) async fn try_fetch_metadata_with_token(
    app: &AppHandle,
    urls: &[String],
    event_context: Option<(&tauri::AppHandle, &str)>,
) -> (Option<AlbumMetadata>, TokenOutcome) {
    // Helper to emit to Activity Log if context is available.
    // Uses the shared emit_download_log helper from utils::activity_log.
    let log_event = |msg: &str| {
        if let Some((app_handle, dl_id)) = event_context {
            crate::utils::activity_log::emit_download_log(app_handle, dl_id, msg);
        }
    };

    log_event("Apple Music API: resolving MusicKit developer token...");

    // Parse URL to find an album URL (API enrichment only works for albums)
    let parsed = match urls
        .iter()
        .find_map(|url| apple_music_api::parse_apple_music_url(url))
        .filter(|p| p.content_type == "album")
    {
        Some(p) => p,
        None => {
            log_event("Apple Music API: URL is not an album, skipping API metadata");
            return (None, TokenOutcome::NotTried);
        }
    };

    let Some(jwt) = resolve_enrichment_jwt(app, event_context).await else {
        return (None, TokenOutcome::Unavailable);
    };
    let language = metadata_language(app);
    let album = match fetch_one_album(
        &jwt,
        &parsed.storefront,
        &parsed.album_id,
        &language,
        event_context,
    )
    .await
    {
        AlbumFetch::Found(metadata) => Some(*metadata),
        AlbumFetch::NotFound | AlbumFetch::Failed => None,
    };
    (album, TokenOutcome::Resolved(jwt))
}

/// The chosen Metadata Language, as saved.
fn metadata_language(app: &AppHandle) -> String {
    config_service::load_settings(app)
        .unwrap_or_default()
        .language
}

/// Adds the album's default-language names, taken from a second answer
/// fetched without a language, for [`file_matches_album`] (#1252). An answer
/// about any other album is ignored, so one album's names can never make
/// another album's file match (#452).
fn keep_default_language_names(album: &mut AlbumMetadata, default: AlbumMetadata) {
    if default.album_id == album.album_id {
        album.default_language_names = Some(apple_music_api::AlbumNames {
            album_name: default.album_name,
            artist_name: default.artist_name,
        });
    }
}

/// Finds the Apple Music developer token enrichment uses for catalogue
/// lookups, logging what it did. `None` when none can be had (nothing is
/// configured, or resolving it failed).
///
/// Uses the 3-tier premium-feature resolver (user MusicKit JWT -> embedded
/// build token -> saved web-player token) rather than the
/// 2-tier basic-catalog resolver. Without this, a user who authenticated only
/// via the Apple Music web player (no MusicKit developer credentials and no
/// embedded build token) received `None` album metadata during enrichment,
/// which silently disabled the Step 1b syllable / word-by-word lyrics fetch
/// (and the richer Apple Music API tags) -- even though Step 1b itself
/// already resolves the web-player token. Tier 1 (user JWT) still wins
/// whenever present, so the MusicKit-credentials path is unchanged.
pub(crate) async fn resolve_enrichment_jwt(
    app: &AppHandle,
    event_context: Option<(&tauri::AppHandle, &str)>,
) -> Option<String> {
    let log_event = |msg: &str| {
        if let Some((app_handle, dl_id)) = event_context {
            crate::utils::activity_log::emit_download_log(app_handle, dl_id, msg);
        }
    };

    // Load settings for MusicKit credentials
    let settings = config_service::load_settings(app).unwrap_or_default();

    let team_id = settings.musickit_team_id.as_deref();
    let key_id = settings.musickit_key_id.as_deref();

    // The private key is a saved key (see `services::key_store`).
    // A missing key may still be okay when a build-time
    // embedded token is available.
    let private_key = match apple_music_api::get_private_key_from_keychain() {
        Ok(Some(key)) => Some(key),
        Ok(None) => None,
        Err(e) => {
            log::warn!("Failed to read MusicKit private key: {e}");
            None
        }
    };

    match apple_music_api::resolve_premium_feature_token(team_id, key_id, private_key.as_deref()) {
        Ok(pair) => {
            let Some((jwt, token_source)) = pair else {
                log_event(
                    "Apple Music API: no MusicKit credentials, embedded token, or web-player token available, skipping API metadata",
                );
                return None;
            };
            log_event("Apple Music API: token ready, fetching album metadata...");
            // Verbose: show the resolved token source (user credentials /
            // embedded build token / web player) for debugging auth issues.
            if let Some((app_handle, dl_id)) = event_context {
                crate::utils::activity_log::emit_verbose_download_log(
                    app_handle,
                    dl_id,
                    &format!("MusicKit token source: {token_source}"),
                );
            }
            Some(jwt)
        }
        Err(e) => {
            log::warn!("Failed to resolve MusicKit token for enrichment: {e}");
            log_event(&format!("Apple Music API: token resolution failed: {e}"));
            None
        }
    }
}

/// The result of asking Apple Music for one album.
pub(crate) enum AlbumFetch {
    /// The album's details.
    Found(Box<AlbumMetadata>),
    /// Apple Music has no such album (in any storefront tried).
    NotFound,
    /// The request failed (an error, not "not found").
    Failed,
}

/// Fetches one album's details (trying other storefronts when the first
/// has none), logging the outcome the way the enrichment always has.
pub(crate) async fn fetch_one_album(
    jwt: &str,
    storefront: &str,
    album_id: &str,
    language: &str,
    event_context: Option<(&tauri::AppHandle, &str)>,
) -> AlbumFetch {
    let log_event = |msg: &str| {
        if let Some((app_handle, dl_id)) = event_context {
            crate::utils::activity_log::emit_download_log(app_handle, dl_id, msg);
        }
    };
    match apple_music_api::fetch_album_metadata_with_fallback(
        jwt,
        storefront,
        album_id,
        Some(language),
    )
    .await
    {
        Ok(Some(mut metadata)) => {
            // When a language was sent, also learn what the album is called
            // in the default language of the storefront that answered
            // (#1252). Failing to is not an error: only these extra names
            // are then missing.
            if crate::utils::language::localisation_tag(language).is_some() {
                let served = metadata
                    .fallback_storefront
                    .as_deref()
                    .unwrap_or(storefront);
                match apple_music_api::fetch_album_metadata(jwt, served, album_id, None).await {
                    Ok(Some(default)) => keep_default_language_names(&mut metadata, default),
                    Ok(None) => {}
                    Err(e) => {
                        log::debug!("Default-language names for album {album_id} not fetched: {e}")
                    }
                }
            }
            log_event(&format!(
                "Apple Music API: fetched metadata ({} track(s), artist: {}, UPC: {})",
                metadata.tracks.len(),
                metadata.artist_name.as_deref().unwrap_or("unknown"),
                metadata.upc.as_deref().unwrap_or("N/A"),
            ));
            // Geo-lock warning (#961): when a fallback storefront (not the
            // requested one) served this metadata, any animated-artwork
            // HLS URLs it carries were minted for that region and may 403
            // when fetched from a different one. Warn once, here, rather
            // than let a later artwork download fail with an opaque
            // network error that doesn't explain the storefront mismatch.
            if let Some(ref sf) = metadata.fallback_storefront {
                if let Some((app_handle, dl_id)) = event_context {
                    crate::utils::activity_log::emit_download_warn(
                        app_handle,
                        dl_id,
                        &format!(
                            "⚠ Metadata was served by fallback storefront '{sf}' — animated artwork HLS URLs may be geo-locked to that region and fail to download."
                        ),
                    );
                }
            }
            AlbumFetch::Found(Box::new(metadata))
        }
        Ok(None) => {
            log_event("Apple Music API: album not found in catalog");
            AlbumFetch::NotFound
        }
        Err(e) => {
            log::warn!("Failed to fetch album metadata for enrichment: {e}");
            log_event(&format!("Apple Music API: fetch failed: {e}"));
            AlbumFetch::Failed
        }
    }
}

/// Fetches the details of a download's other albums (`refs`: storefront and
/// album number each; see
/// [`crate::services::download_queue::lyrics_pass::other_albums_to_fetch`]),
/// one at a time, so each file can be tagged from its own album (#1446).
///
/// Reuses the developer token the first album's fetch already found
/// (`token`); only when that fetch never asked for one is it resolved here,
/// and when it asked and found none, nothing is looked up. An album Apple Music does not have is
/// skipped and the rest carry on; the first failed request ends the loop
/// (an authentication or network problem would repeat for every album), as
/// does the app shutting down. Returns the details that were found, in the
/// order asked. An empty `refs` returns at once, without logging anything.
pub(crate) async fn try_fetch_other_albums(
    app: &AppHandle,
    refs: &[(String, String)],
    token: TokenOutcome,
    event_context: Option<(&tauri::AppHandle, &str)>,
    shutdown: &crate::services::download_queue::ShutdownSignal,
) -> Vec<AlbumMetadata> {
    if refs.is_empty() {
        return Vec::new();
    }
    let jwt = match token {
        TokenOutcome::Resolved(jwt) => jwt,
        TokenOutcome::Unavailable => return Vec::new(),
        TokenOutcome::NotTried => {
            let Some(jwt) = resolve_enrichment_jwt(app, event_context).await else {
                return Vec::new();
            };
            jwt
        }
    };
    let language = metadata_language(app);
    let mut found = Vec::new();
    for (storefront, album_id) in refs {
        if shutdown.is_triggered() {
            break;
        }
        match fetch_one_album(&jwt, storefront, album_id, &language, event_context).await {
            AlbumFetch::Found(metadata) => found.push(*metadata),
            AlbumFetch::NotFound => {}
            AlbumFetch::Failed => break,
        }
    }
    found
}

// ============================================================
// Unit Tests
// ============================================================

/// Test helpers shared with other modules' tests.
#[cfg(test)]
pub(crate) mod test_support {
    use std::path::Path;

    /// The smallest MP4 file `mp4ameta` will read and write tags in: an
    /// `ftyp` box, a `moov` box holding only an `mvhd`, and an empty `mdat`.
    pub(crate) fn minimal_m4a(path: &Path, track: u16, disc: u16, explicit: bool) {
        fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut out = u32::try_from(8 + body.len())
                .unwrap()
                .to_be_bytes()
                .to_vec();
            out.extend_from_slice(kind);
            out.extend_from_slice(body);
            out
        }
        let mut ftyp = b"M4A ".to_vec();
        ftyp.extend_from_slice(&0u32.to_be_bytes());
        ftyp.extend_from_slice(b"M4A isommp42");
        // mvhd version 0: flags, times, timescale, duration, rate, volume,
        // reserved, matrix, pre-defined, next track id.
        let mut mvhd = vec![0u8; 4 + 4 + 4];
        mvhd.extend_from_slice(&1000u32.to_be_bytes());
        mvhd.extend_from_slice(&0u32.to_be_bytes());
        mvhd.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        mvhd.extend_from_slice(&0x0100u16.to_be_bytes());
        mvhd.extend_from_slice(&[0u8; 10]);
        for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
            mvhd.extend_from_slice(&v.to_be_bytes());
        }
        mvhd.extend_from_slice(&[0u8; 24]);
        mvhd.extend_from_slice(&2u32.to_be_bytes());
        let mut bytes = mp4_box(b"ftyp", &ftyp);
        bytes.extend(mp4_box(b"moov", &mp4_box(b"mvhd", &mvhd)));
        bytes.extend(mp4_box(b"mdat", &[]));
        std::fs::write(path, bytes).unwrap();

        let mut tag = mp4ameta::Tag::default();
        tag.set_track_number(track);
        tag.set_disc_number(disc);
        if explicit {
            tag.set_advisory_rating(mp4ameta::AdvisoryRating::Explicit);
        }
        tag.write_to_path(path).unwrap();
    }
}

#[cfg(test)]
mod tests {
    /// With several audio streams the main programme is used, not the first
    /// (#1254): commentary and audio description are passed over, and the
    /// original wins over the default.
    #[test]
    fn the_main_audio_stream_is_chosen_by_its_flags() {
        let chosen = |json: serde_json::Value| {
            super::main_stream_of(&json).map(|s| s["codec_name"].as_str().unwrap().to_string())
        };
        assert_eq!(
            chosen(serde_json::json!({"streams": [
                {"codec_name": "ac3", "disposition": {"comment": 1, "default": 1}},
                {"codec_name": "eac3", "disposition": {"visual_impaired": 1}},
                {"codec_name": "aac", "disposition": {}},
            ]})),
            Some("aac".to_string())
        );
        assert_eq!(
            chosen(serde_json::json!({"streams": [
                {"codec_name": "aac", "tags": {"language": "ger"}, "disposition": {"default": 1}},
                {"codec_name": "alac", "tags": {"language": "jpn"}, "disposition": {"original": 1}},
            ]})),
            Some("alac".to_string())
        );
        assert_eq!(
            chosen(serde_json::json!({"streams": [
                {"codec_name": "aac", "disposition": {}},
                {"codec_name": "alac", "disposition": {"default": 1}},
            ]})),
            Some("alac".to_string())
        );
        // Nothing to go on, and a single stream.
        assert_eq!(
            chosen(serde_json::json!({"streams": [
                {"codec_name": "aac"}, {"codec_name": "alac"},
            ]})),
            Some("aac".to_string())
        );
        assert_eq!(
            chosen(serde_json::json!({"streams": [
                {"codec_name": "ac3", "disposition": {"comment": 1}},
            ]})),
            Some("ac3".to_string())
        );
        assert_eq!(chosen(serde_json::json!({"streams": []})), None);
    }

    // ---- Apple Music's last-updated date (#1444) ----

    /// The date in `MeedyaMeta:LastModified`, after checking that
    /// `com.apple.iTunes:AlbumLastModified` holds exactly the same values
    /// (at most one each), or both are absent.
    fn last_modified_of(tag: &Tag) -> Option<String> {
        let values = |ns: &'static str, name: &'static str| -> Vec<String> {
            tag.strings_of(&FreeformIdent::new_static(ns, name))
                .map(str::to_string)
                .collect()
        };
        let meedya = values(MEEDYADL_NAMESPACE, tag_registry::SOURCE_LAST_MODIFIED_TAG);
        let itunes = values(ITUNES_NAMESPACE, tag_registry::ITUNES_LAST_MODIFIED_TAG);
        assert_eq!(meedya, itunes, "the two last-updated tags must match");
        assert!(meedya.len() <= 1, "one date at most: {meedya:?}");
        meedya.into_iter().next()
    }

    #[test]
    fn last_modified_date_is_written_in_utc() {
        let mut tag = Tag::default();
        write_source_last_modified(&mut tag, Some(" 2024-03-15T09:12:45+02:00 "));
        assert_eq!(
            last_modified_of(&tag).as_deref(),
            Some("2024-03-15T07:12:45Z")
        );
    }

    #[test]
    fn last_modified_is_normalised_to_utc() {
        let n = normalise_last_modified;
        assert_eq!(
            n("2026-11-17T04:12:35Z").as_deref(),
            Some("2026-11-17T04:12:35Z")
        );
        assert_eq!(
            n("2026-11-17T05:12:35+01:00").as_deref(),
            Some("2026-11-17T04:12:35Z")
        );
        assert_eq!(
            n("2026-11-16T23:30:00-05:00").as_deref(),
            Some("2026-11-17T04:30:00Z")
        );
        assert_eq!(
            n("2026-11-17T04:12:35.987Z").as_deref(),
            Some("2026-11-17T04:12:35Z")
        );
        assert_eq!(n("2026-11-17").as_deref(), Some("2026-11-17T00:00:00Z"));
        assert_eq!(n(" 2026-11-17 ").as_deref(), Some("2026-11-17T00:00:00Z"));
        assert_eq!(n("garbage"), None);
        assert_eq!(n("2026-13-45"), None);
        // No UTC form (past the year 9999): nothing is written.
        assert_eq!(n("9999-12-31T23:30:00-01:00"), None);
        assert_eq!(n(""), None);
    }

    #[test]
    fn no_last_modified_date_writes_nothing() {
        for date in [None, Some(""), Some("   "), Some("not a date")] {
            let mut tag = Tag::default();
            write_source_last_modified(&mut tag, date);
            assert_eq!(last_modified_of(&tag), None);
        }
    }

    #[test]
    fn registry_walk_does_not_write_former_ids() {
        let mut tag = Tag::default();
        let album = serde_json::json!({
            "attributes": {"name": "X", "lastModifiedDate": "2024-03-15T07:12:45Z"},
            "meta": {"formerIds": ["123"]}
        });
        write_tags_from_registry(&mut tag, &TAG_REGISTRY, &album, None);
        let wrong = FreeformIdent::new_static(MEEDYADL_NAMESPACE, "AppleLastModified");
        assert!(tag.strings_of(&wrong).next().is_none());
        assert_eq!(last_modified_of(&tag), None);
    }

    #[test]
    fn codec_tagging_writes_the_date_with_the_format_tag_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let with = dir.path().join("a.m4a");
        let without = dir.path().join("b.m4a");
        test_support::minimal_m4a(&with, 1, 1, false);
        test_support::minimal_m4a(&without, 1, 1, false);
        let spatial = FreeformIdent::new_static(MEEDYADL_NAMESPACE, "SpatialType");

        let stamps = DownloadStamps {
            albums: vec![AlbumStamp {
                last_modified_date: Some("2024-03-15T07:12:45Z".to_string()),
                tracks: Vec::new(),
                ..Default::default()
            }],
            single_album_download: true,
        };
        let n =
            apply_codec_metadata_tags(&with.to_string_lossy(), &SongCodec::Atmos, Some(&stamps))
                .unwrap();
        assert_eq!(n, 1);
        let tag = Tag::read_from_path(&with).unwrap();
        assert_eq!(
            last_modified_of(&tag).as_deref(),
            Some("2024-03-15T07:12:45Z")
        );
        assert!(tag.strings_of(&spatial).next().is_some());

        apply_codec_metadata_tags(&without.to_string_lossy(), &SongCodec::Atmos, None).unwrap();
        let tag = Tag::read_from_path(&without).unwrap();
        assert_eq!(last_modified_of(&tag), None);
        assert!(tag.strings_of(&spatial).next().is_some());
    }
    use super::*;

    // ----------------------------------------------------------
    // Channel configuration mapping tests
    // ----------------------------------------------------------

    #[test]
    fn channels_to_config_mono() {
        assert_eq!(channels_to_config(1), "1.0");
    }

    #[test]
    fn channels_to_config_stereo() {
        assert_eq!(channels_to_config(2), "2.0");
    }

    #[test]
    fn channels_to_config_surround_51() {
        assert_eq!(channels_to_config(6), "5.1");
    }

    #[test]
    fn channels_to_config_surround_71() {
        assert_eq!(channels_to_config(8), "7.1");
    }

    #[test]
    fn channels_to_config_21() {
        assert_eq!(channels_to_config(3), "2.1");
    }

    #[test]
    fn channels_to_config_fallback_for_unusual_counts() {
        assert_eq!(channels_to_config(4), "4.0");
        assert_eq!(channels_to_config(10), "10.0");
        assert_eq!(channels_to_config(16), "16.0");
    }

    // ----------------------------------------------------------
    // Track-to-file matching tests
    // ----------------------------------------------------------

    fn sample_tracks() -> Vec<apple_music_api::TrackMetadata> {
        vec![
            apple_music_api::TrackMetadata {
                song_id: "100".to_string(),
                isrc: Some("USUG12300001".to_string()),
                content_rating: Some("explicit".to_string()),
                artist_id: Some("159260351".to_string()),
                artist_name: Some("Artist One".to_string()),
                name: "Track One".to_string(),
                track_number: 1,
                disc_number: 1,
                audio_traits: vec!["lossy-stereo".to_string(), "lossless".to_string()],
                is_apple_digital_master: Some(true),
                release_date: Some("2023-01-01".to_string()),
                composer_name: Some("Composer One".to_string()),
                duration_in_millis: Some(240_000),
                has_lyrics: Some(true),
                play_params_id: Some("100".to_string()),
                url: Some("https://music.apple.com/us/album/track-one/1?i=100".to_string()),
                preview_url: Some("https://audio-ssl.itunes.apple.com/100.m4a".to_string()),
                genre_names: vec!["Pop".to_string(), "Music".to_string()],
                raw_json: serde_json::Value::Null,
            },
            apple_music_api::TrackMetadata {
                song_id: "200".to_string(),
                isrc: Some("USUG12300002".to_string()),
                content_rating: None,
                artist_id: None,
                artist_name: Some("Artist Two".to_string()),
                name: "Track Two".to_string(),
                track_number: 2,
                disc_number: 1,
                audio_traits: vec!["lossy-stereo".to_string(), "dolby-atmos".to_string()],
                is_apple_digital_master: None,
                release_date: None,
                composer_name: None,
                duration_in_millis: Some(180_000),
                has_lyrics: Some(false),
                play_params_id: Some("200".to_string()),
                url: None,
                preview_url: None,
                genre_names: vec![],
                raw_json: serde_json::Value::Null,
            },
            apple_music_api::TrackMetadata {
                song_id: "300".to_string(),
                isrc: Some("USUG12300003".to_string()),
                content_rating: None,
                artist_id: None,
                artist_name: None,
                name: "Disc Two Track One".to_string(),
                track_number: 1,
                disc_number: 2,
                audio_traits: vec![],
                is_apple_digital_master: None,
                release_date: None,
                composer_name: None,
                duration_in_millis: None,
                has_lyrics: None,
                play_params_id: None,
                url: None,
                preview_url: None,
                genre_names: vec![],
                raw_json: serde_json::Value::Null,
            },
        ]
    }

    #[test]
    fn match_track_by_number_and_disc() {
        let tracks = sample_tracks();
        let matched = match_track_to_metadata(Some(1), 1, &tracks);
        assert!(matched.is_some());
        assert_eq!(matched.unwrap().song_id, "100");
    }

    #[test]
    fn match_track_second_track() {
        let tracks = sample_tracks();
        let matched = match_track_to_metadata(Some(2), 1, &tracks);
        assert!(matched.is_some());
        assert_eq!(matched.unwrap().song_id, "200");
    }

    #[test]
    fn match_track_multi_disc() {
        let tracks = sample_tracks();
        let matched = match_track_to_metadata(Some(1), 2, &tracks);
        assert!(matched.is_some());
        assert_eq!(matched.unwrap().song_id, "300");
    }

    #[test]
    fn match_track_returns_none_for_missing_track_number() {
        let tracks = sample_tracks();
        assert!(match_track_to_metadata(None, 1, &tracks).is_none());
    }

    #[test]
    fn match_track_returns_none_for_nonexistent_track() {
        let tracks = sample_tracks();
        assert!(match_track_to_metadata(Some(99), 1, &tracks).is_none());
    }

    #[test]
    fn match_track_returns_none_for_wrong_disc() {
        let tracks = sample_tracks();
        assert!(match_track_to_metadata(Some(2), 2, &tracks).is_none());
    }

    #[test]
    fn match_track_empty_list_returns_none() {
        assert!(match_track_to_metadata(Some(1), 1, &[]).is_none());
    }

    // ----------------------------------------------------------
    // File extension detection tests
    // ----------------------------------------------------------

    #[test]
    fn is_m4a_detects_lowercase() {
        assert!(is_m4a(Path::new("/tmp/song.m4a")));
    }

    #[test]
    fn is_m4a_detects_uppercase() {
        assert!(is_m4a(Path::new("/tmp/song.M4A")));
    }

    #[test]
    fn is_m4a_rejects_other_extensions() {
        assert!(!is_m4a(Path::new("/tmp/song.mp3")));
        assert!(!is_m4a(Path::new("/tmp/song.m4v")));
        assert!(!is_m4a(Path::new("/tmp/song.flac")));
    }

    #[test]
    fn is_m4a_rejects_no_extension() {
        assert!(!is_m4a(Path::new("/tmp/song")));
    }

    // ----------------------------------------------------------
    // sample_indices tests (#1021)
    // ----------------------------------------------------------

    #[test]
    fn sample_indices_empty_len_is_empty() {
        assert_eq!(sample_indices(0, 12), Vec::<usize>::new());
    }

    #[test]
    fn sample_indices_zero_cap_is_empty() {
        assert_eq!(sample_indices(5, 0), Vec::<usize>::new());
    }

    #[test]
    fn sample_indices_len_under_cap_returns_all() {
        assert_eq!(sample_indices(5, 12), vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn sample_indices_large_len_returns_cap_unique_indices_spanning_range() {
        let indices = sample_indices(100, 12);
        assert_eq!(indices.len(), 12);
        // Every element unique (dedup'd)
        let mut sorted = indices.clone();
        sorted.dedup();
        assert_eq!(sorted.len(), indices.len());
        assert_eq!(*indices.first().unwrap(), 0);
        assert_eq!(*indices.last().unwrap(), 99);
    }

    #[test]
    fn sample_indices_cap_one_returns_first_index_only() {
        assert_eq!(sample_indices(50, 1), vec![0]);
    }

    // ----------------------------------------------------------
    // Codec detection from ffprobe tests
    // ----------------------------------------------------------

    fn make_audio_info(codec_name: &str, profile: Option<&str>) -> FfprobeAudioInfo {
        FfprobeAudioInfo {
            channel_config: "2.0".to_string(),
            codec_name: codec_name.to_string(),
            profile: profile.map(std::string::ToString::to_string),
            duration_secs: None,
        }
    }

    #[test]
    fn resolve_alac_is_definitive() {
        // ffprobe says ALAC — always ALAC regardless of requested codec
        let info = make_audio_info("alac", None);
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::Atmos),
            SongCodec::Alac
        ));
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::Aac),
            SongCodec::Alac
        ));
    }

    #[test]
    fn resolve_eac3_is_atmos() {
        // ffprobe says E-AC3 (Enhanced AC-3 with JOC = Dolby Atmos)
        let info = make_audio_info("eac3", None);
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::Atmos),
            SongCodec::Atmos
        ));
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::Aac),
            SongCodec::Atmos
        ));
    }

    #[test]
    fn resolve_ac3_is_dolby_digital() {
        // ffprobe says AC-3 = Dolby Digital
        let info = make_audio_info("ac3", None);
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::Atmos),
            SongCodec::Ac3
        ));
    }

    #[test]
    fn resolve_aac_trusts_binaural_request() {
        // ffprobe says AAC, requested binaural — trust the request
        let info = make_audio_info("aac", Some("LC"));
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::AacBinaural),
            SongCodec::AacBinaural
        ));
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::AacHeBinaural),
            SongCodec::AacHeBinaural
        ));
    }

    #[test]
    fn resolve_aac_trusts_downmix_request() {
        // ffprobe says AAC, requested downmix — trust the request
        let info = make_audio_info("aac", Some("LC"));
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::AacDownmix),
            SongCodec::AacDownmix
        ));
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::AacHeDownmix),
            SongCodec::AacHeDownmix
        ));
    }

    #[test]
    fn resolve_aac_trusts_standard_aac_variants() {
        // ffprobe says AAC, requested standard AAC — trust the request
        let info = make_audio_info("aac", Some("LC"));
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::Aac),
            SongCodec::Aac
        ));
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::AacLegacy),
            SongCodec::AacLegacy
        ));
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::AacHe),
            SongCodec::AacHe
        ));
    }

    #[test]
    fn resolve_aac_overrides_non_aac_request() {
        // ffprobe says AAC but user requested Atmos — GAMDL fell back to AAC
        let info = make_audio_info("aac", Some("LC"));
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::Atmos),
            SongCodec::Aac
        ));
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::Alac),
            SongCodec::Aac
        ));
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::Ac3),
            SongCodec::Aac
        ));
    }

    #[test]
    fn resolve_unknown_codec_trusts_request() {
        // Unknown codec from ffprobe — fall back to requested
        let info = make_audio_info("opus", None);
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::Atmos),
            SongCodec::Atmos
        ));
        assert!(matches!(
            resolve_codec_from_ffprobe(&info, &SongCodec::Alac),
            SongCodec::Alac
        ));
    }

    // ----------------------------------------------------------
    // Content advisory suffix tests
    // ----------------------------------------------------------

    #[test]
    fn advisory_suffix_explicit() {
        assert_eq!(advisory_suffix("explicit"), Some("[Explicit]"));
    }

    #[test]
    fn advisory_suffix_clean() {
        assert_eq!(advisory_suffix("clean"), Some("[Clean]"));
    }

    #[test]
    fn advisory_suffix_none_for_unknown() {
        assert_eq!(advisory_suffix("notRated"), None);
        assert_eq!(advisory_suffix(""), None);
    }

    #[test]
    fn advisory_suffix_case_insensitive() {
        assert_eq!(advisory_suffix("Explicit"), Some("[Explicit]"));
        assert_eq!(advisory_suffix("EXPLICIT"), Some("[Explicit]"));
        assert_eq!(advisory_suffix("CLEAN"), Some("[Clean]"));
        assert_eq!(advisory_suffix("  explicit  "), Some("[Explicit]"));
    }

    #[test]
    fn insert_advisory_before_binaural_suffix() {
        // Regression for #482 — registry-driven suffix list covers every
        // codec, not just the three originally hardcoded ones.
        assert_eq!(
            insert_advisory_before_codec_suffix("01 Title [Binaural]", "[Explicit]"),
            "01 Title [Explicit] [Binaural]"
        );
    }

    #[test]
    fn insert_advisory_before_aac_legacy_suffix() {
        assert_eq!(
            insert_advisory_before_codec_suffix("01 Title [AAC Legacy]", "[Clean]"),
            "01 Title [Clean] [AAC Legacy]"
        );
    }

    #[test]
    fn insert_advisory_before_he_aac_suffix() {
        assert_eq!(
            insert_advisory_before_codec_suffix("01 Title [HE-AAC]", "[Explicit]"),
            "01 Title [Explicit] [HE-AAC]"
        );
    }

    #[test]
    fn insert_advisory_before_downmix_suffix() {
        assert_eq!(
            insert_advisory_before_codec_suffix("01 Title [Downmix]", "[Explicit]"),
            "01 Title [Explicit] [Downmix]"
        );
    }

    #[test]
    fn insert_advisory_no_codec_suffix() {
        // No codec suffix → advisory appended at end
        assert_eq!(
            insert_advisory_before_codec_suffix("01 Title", "[Explicit]"),
            "01 Title [Explicit]"
        );
    }

    #[test]
    fn insert_advisory_before_lossless_suffix() {
        // Advisory should come before [Lossless]
        assert_eq!(
            insert_advisory_before_codec_suffix("01 Title [Lossless]", "[Explicit]"),
            "01 Title [Explicit] [Lossless]"
        );
    }

    #[test]
    fn insert_advisory_before_dolby_atmos_suffix() {
        assert_eq!(
            insert_advisory_before_codec_suffix("01 Title [Dolby Atmos]", "[Clean]"),
            "01 Title [Clean] [Dolby Atmos]"
        );
    }

    #[test]
    fn insert_advisory_before_dolby_digital_suffix() {
        assert_eq!(
            insert_advisory_before_codec_suffix("01 Title [Dolby Digital]", "[Explicit]"),
            "01 Title [Explicit] [Dolby Digital]"
        );
    }

    #[test]
    fn insert_advisory_idempotent_check() {
        // The stem already contains the advisory — this tests the caller's
        // idempotency check (rename_track_with_advisory does `stem.contains(suffix)`)
        // but insert_advisory_before_codec_suffix itself doesn't guard against this
        let stem = "01 Title [Explicit]";
        // Caller should NOT call this if stem already contains the suffix
        assert!(stem.contains("[Explicit]"));
    }

    // ----------------------------------------------------------
    // Codec sidecar rename tests (#535)
    // ----------------------------------------------------------

    #[test]
    fn rename_matching_sidecars_renames_all_formats() {
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("01 Track [Dolby Atmos].m4a");
        std::fs::write(&audio, b"audio").unwrap();
        for ext in ["ttml", "lrc", "srt", "vtt", "ass"] {
            std::fs::write(dir.path().join(format!("01 Track.{ext}")), b"sidecar").unwrap();
        }

        // Audio is already suffix-renamed; sidecars still on clean stem.
        rename_matching_sidecars(&audio, "01 Track", "[Dolby Atmos]");

        for ext in ["ttml", "lrc", "srt", "vtt", "ass"] {
            let renamed = dir.path().join(format!("01 Track [Dolby Atmos].{ext}"));
            assert!(
                renamed.exists(),
                "expected sidecar {renamed:?} to be renamed with codec suffix"
            );
            let orig = dir.path().join(format!("01 Track.{ext}"));
            assert!(
                !orig.exists(),
                "expected original sidecar {orig:?} to be gone after rename"
            );
        }
    }

    #[test]
    fn rename_matching_sidecars_skips_missing() {
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("01 Track [Lossless].m4a");
        std::fs::write(&audio, b"audio").unwrap();
        // Only .ttml present — others missing.
        std::fs::write(dir.path().join("01 Track.ttml"), b"tt").unwrap();

        rename_matching_sidecars(&audio, "01 Track", "[Lossless]");

        assert!(dir.path().join("01 Track [Lossless].ttml").exists());
        assert!(!dir.path().join("01 Track.ttml").exists());
        // Missing sidecars don't fail the call.
        assert!(!dir.path().join("01 Track [Lossless].lrc").exists());
    }

    #[test]
    fn rename_matching_sidecars_preserves_existing_suffixed_target() {
        // If a suffixed sidecar already exists (e.g. from an overlapping
        // companion run that wrote it with the suffix baked in) and a
        // stale clean-stem sidecar is also present, neither should be
        // touched — we don't want safe_rename's auto-disambiguation
        // creating "01 Track [Dolby Atmos] (1).ttml" noise files.
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("01 Track [Dolby Atmos].m4a");
        std::fs::write(&audio, b"audio").unwrap();
        std::fs::write(dir.path().join("01 Track.ttml"), b"old").unwrap();
        std::fs::write(dir.path().join("01 Track [Dolby Atmos].ttml"), b"new").unwrap();

        rename_matching_sidecars(&audio, "01 Track", "[Dolby Atmos]");

        // Both files still exist untouched.
        assert!(dir.path().join("01 Track.ttml").exists());
        let suffixed = dir.path().join("01 Track [Dolby Atmos].ttml");
        assert!(suffixed.exists());
        assert_eq!(std::fs::read(&suffixed).unwrap(), b"new");
    }

    #[test]
    fn apply_codec_rename_suffix_renames_audio_and_sidecars() {
        // Integration-style test for the full public behaviour: the audio
        // M4A and every matching sidecar should all land on the same
        // suffixed stem.
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("05 Song.m4a");
        std::fs::write(&audio, b"audio").unwrap();
        for ext in ["ttml", "lrc", "srt", "vtt", "ass"] {
            std::fs::write(dir.path().join(format!("05 Song.{ext}")), b"sidecar").unwrap();
        }

        apply_codec_rename_suffix(&audio, "[Lossless]");

        assert!(dir.path().join("05 Song [Lossless].m4a").exists());
        assert!(!dir.path().join("05 Song.m4a").exists());
        for ext in ["ttml", "lrc", "srt", "vtt", "ass"] {
            let renamed = dir.path().join(format!("05 Song [Lossless].{ext}"));
            assert!(
                renamed.exists(),
                "sidecar .{ext} should follow audio rename"
            );
        }
    }

    #[test]
    fn apply_codec_rename_suffix_idempotent_on_already_suffixed_stem() {
        // Companion tier that wrote suffix-in-template already has the
        // suffix baked in — re-running rename should be a no-op and
        // must not touch adjacent sidecars either.
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("05 Song [Lossless].m4a");
        std::fs::write(&audio, b"audio").unwrap();
        std::fs::write(dir.path().join("05 Song [Lossless].ttml"), b"side").unwrap();

        apply_codec_rename_suffix(&audio, "[Lossless]");

        assert!(dir.path().join("05 Song [Lossless].m4a").exists());
        assert!(dir.path().join("05 Song [Lossless].ttml").exists());
        // No double-suffixed variants produced.
        assert!(!dir
            .path()
            .join("05 Song [Lossless] [Lossless].m4a")
            .exists());
        assert!(!dir
            .path()
            .join("05 Song [Lossless] [Lossless].ttml")
            .exists());
    }

    // ----------------------------------------------------------
    // Deferred per-file renames (16 Nov 2026)
    // ----------------------------------------------------------

    /// Every lyrics and subtitle sidecar the pipeline writes.
    const ALL_SIDECARS: [&str; 6] = ["ttml", "lrc", "srt", "vtt", "ass", "lyrics"];

    use super::test_support::minimal_m4a;

    /// Album details with one track: disc 1, track 1, rated explicit
    /// (`sample_tracks()`'s first).
    fn album_with_explicit_track() -> AlbumMetadata {
        let mut meta: AlbumMetadata = serde_json::from_value(serde_json::json!({
            "album_id": "1",
            "album_name": "Album",
            "genre_names": [],
            "tracks": [],
        }))
        .unwrap();
        meta.tracks = vec![sample_tracks().remove(0)];
        meta
    }

    #[test]
    fn the_scoped_advisory_pass_never_renames_an_older_file() {
        let dir = tempfile::tempdir().unwrap();
        let older = dir.path().join("05 Old.m4a");
        let mine = dir.path().join("01 T [Lossless].m4a");
        minimal_m4a(&older, 5, 1, true);
        minimal_m4a(&mine, 1, 1, true);
        apply_advisory_suffixes_to_files(std::slice::from_ref(&mine));
        assert!(dir.path().join("01 T [Explicit] [Lossless].m4a").is_file());
        // Rated explicit too, but not one of the files given: unchanged.
        assert!(older.is_file());
        assert!(!dir.path().join("05 Old [Explicit].m4a").exists());
    }

    #[test]
    fn the_final_advisory_pass_moves_the_lyrics_file_too() {
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("01 T [Lossless].m4a");
        minimal_m4a(&audio, 1, 1, true);
        for ext in ALL_SIDECARS {
            std::fs::write(dir.path().join(format!("01 T [Lossless].{ext}")), ext).unwrap();
        }
        apply_advisory_suffixes_from_tags(dir.path().to_str().unwrap());
        assert!(dir.path().join("01 T [Explicit] [Lossless].m4a").is_file());
        for ext in ALL_SIDECARS {
            assert!(
                dir.path()
                    .join(format!("01 T [Explicit] [Lossless].{ext}"))
                    .exists(),
                ".{ext} should follow"
            );
        }
    }

    #[test]
    fn the_lyrics_file_travels_with_its_track() {
        assert!(CODEC_RENAME_SIDECAR_EXTENSIONS.contains(&"lyrics"));
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("05 Song.m4a");
        std::fs::write(&audio, b"audio").unwrap();
        std::fs::write(dir.path().join("05 Song.lyrics"), b"y").unwrap();
        let _ = apply_codec_rename_suffix(&audio, "[Lossless]");
        assert!(dir.path().join("05 Song [Lossless].lyrics").exists());
    }

    #[test]
    fn deferred_renames_add_advisory_then_format_and_move_every_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("01 T.m4a");
        minimal_m4a(&audio, 1, 1, true);
        for ext in ALL_SIDECARS {
            std::fs::write(dir.path().join(format!("01 T.{ext}")), ext).unwrap();
        }
        // A companion copy that arrived meanwhile: not in the list, untouched.
        let companion = dir.path().join("01 T [Dolby Atmos].m4a");
        std::fs::write(&companion, b"c").unwrap();
        std::fs::write(dir.path().join("01 T [Dolby Atmos].ttml"), b"c").unwrap();

        let meta = album_with_explicit_track();
        let finals = apply_deferred_file_renames(
            std::slice::from_ref(&audio),
            false,
            std::slice::from_ref(&meta),
            &[(audio.clone(), 0)],
            &[(audio.clone(), SongCodec::Alac)],
            true,
        );

        let expected = dir.path().join("01 T [Explicit] [Lossless].m4a");
        assert_eq!(finals[0].final_path, expected);
        assert_eq!(finals[0].wanted, vec!["[Explicit]", "[Lossless]"]);
        assert_eq!(finals[0].detected, Some(SongCodec::Alac));
        assert!(renames_complete(&finals));
        assert!(expected.is_file());
        for ext in ALL_SIDECARS {
            let moved = dir.path().join(format!("01 T [Explicit] [Lossless].{ext}"));
            assert!(moved.exists(), ".{ext} should follow its track");
            assert!(!dir.path().join(format!("01 T.{ext}")).exists());
        }
        assert!(companion.exists());
        assert!(dir.path().join("01 T [Dolby Atmos].ttml").exists());
    }

    #[test]
    fn a_failed_rename_is_reported_as_incomplete() {
        // The rename failed: the file kept its old name although a format
        // suffix was wanted.
        let failed = DeferredRename {
            original_path: PathBuf::from("/a/orig.m4a"),
            final_path: PathBuf::from("/a/01 T.m4a"),
            wanted: vec!["[Lossless]"],
            detected: Some(SongCodec::Alac),
        };
        assert!(!renames_complete(&[failed]));
        // Only the advisory part landed.
        let half = DeferredRename {
            original_path: PathBuf::from("/a/orig.m4a"),
            final_path: PathBuf::from("/a/01 T [Explicit].m4a"),
            wanted: vec!["[Explicit]", "[Lossless]"],
            detected: Some(SongCodec::Alac),
        };
        assert!(!renames_complete(&[half]));
        let done = DeferredRename {
            original_path: PathBuf::from("/a/orig.m4a"),
            final_path: PathBuf::from("/a/01 T [Explicit] [Lossless].m4a"),
            wanted: vec!["[Explicit]", "[Lossless]"],
            detected: Some(SongCodec::Alac),
        };
        assert!(renames_complete(&[done]));
    }

    #[test]
    fn deferred_renames_without_advisory_add_only_the_format_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("02 U.m4a");
        std::fs::write(&audio, b"a").unwrap();
        std::fs::write(dir.path().join("02 U.ttml"), b"t").unwrap();
        let finals = apply_deferred_file_renames(
            std::slice::from_ref(&audio),
            false,
            &[],
            &[],
            &[(audio.clone(), SongCodec::Alac)],
            true,
        );
        assert_eq!(finals.len(), 1);
        assert_eq!(finals[0].final_path, dir.path().join("02 U [Lossless].m4a"));
        assert!(dir.path().join("02 U [Lossless].ttml").exists());

        // A plain AAC file keeps its name (empty suffix); a missing file is skipped.
        let aac = dir.path().join("03 V.m4a");
        std::fs::write(&aac, b"a").unwrap();
        let gone = dir.path().join("04 Gone.m4a");
        let finals = apply_deferred_file_renames(
            &[aac.clone(), gone],
            false,
            &[],
            &[],
            &[(aac.clone(), SongCodec::Aac)],
            false,
        );
        assert_eq!(finals.len(), 1);
        assert_eq!(finals[0].final_path, aac);
        // Nothing was wanted for a plain AAC file, so nothing is missing.
        assert!(finals[0].wanted.is_empty());
        assert!(renames_complete(&finals));
    }

    #[test]
    fn the_advisory_file_rename_now_moves_the_sidecars_too() {
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("01 T [Lossless].m4a");
        std::fs::write(&audio, b"a").unwrap();
        for ext in ALL_SIDECARS {
            std::fs::write(dir.path().join(format!("01 T [Lossless].{ext}")), ext).unwrap();
        }
        let landed = rename_file_with_advisory(&audio, "[Clean]");
        assert_eq!(landed, dir.path().join("01 T [Clean] [Lossless].m4a"));
        for ext in ALL_SIDECARS {
            assert!(dir
                .path()
                .join(format!("01 T [Clean] [Lossless].{ext}"))
                .exists());
        }
    }

    #[test]
    fn the_folder_rename_is_skipped_when_the_suffixed_folder_exists() {
        let root = tempfile::tempdir().unwrap();
        let album = root.path().join("Album");
        std::fs::create_dir(&album).unwrap();
        let mut meta = album_with_explicit_track();
        meta.content_rating = Some("explicit".into());

        // A companion already made the suffixed folder: no merge, no rename.
        std::fs::create_dir(root.path().join("Album [Explicit]")).unwrap();
        let kept = apply_advisory_folder_suffix(album.to_str().unwrap(), &meta);
        assert_eq!(kept, album.to_str().unwrap());
        assert!(album.is_dir());

        std::fs::remove_dir(root.path().join("Album [Explicit]")).unwrap();
        let renamed = apply_advisory_folder_suffix(album.to_str().unwrap(), &meta);
        assert_eq!(
            renamed,
            root.path().join("Album [Explicit]").to_str().unwrap()
        );
    }

    // ----------------------------------------------------------
    // Advisory sidecar rename tests (#788)
    // ----------------------------------------------------------

    /// All five sidecar formats follow the audio when the post-companion
    /// advisory pass renames `01 Track [Lossless].m4a` →
    /// `01 Track [Explicit] [Lossless].m4a`.
    #[test]
    fn rename_matching_advisory_sidecars_renames_all_formats() {
        let dir = tempfile::tempdir().unwrap();
        let new_audio = dir.path().join("01 Track [Explicit] [Lossless].m4a");
        // Audio already renamed in place by the caller; sidecars
        // still on the old (pre-advisory) stem.
        std::fs::write(&new_audio, b"audio").unwrap();
        for ext in ["ttml", "lrc", "srt", "vtt", "ass"] {
            std::fs::write(
                dir.path().join(format!("01 Track [Lossless].{ext}")),
                b"sidecar",
            )
            .unwrap();
        }

        rename_matching_advisory_sidecars(
            &new_audio,
            "01 Track [Lossless]",
            "01 Track [Explicit] [Lossless]",
        );

        for ext in ["ttml", "lrc", "srt", "vtt", "ass"] {
            let renamed = dir
                .path()
                .join(format!("01 Track [Explicit] [Lossless].{ext}"));
            assert!(
                renamed.exists(),
                "expected sidecar .{ext} to be renamed with advisory suffix"
            );
            let orig = dir.path().join(format!("01 Track [Lossless].{ext}"));
            assert!(
                !orig.exists(),
                "expected original sidecar .{ext} to be gone after rename"
            );
        }
    }

    /// Missing sidecars don't cause errors — the helper is best-effort.
    #[test]
    fn rename_matching_advisory_sidecars_skips_missing() {
        let dir = tempfile::tempdir().unwrap();
        let new_audio = dir.path().join("01 Track [Explicit] [Lossless].m4a");
        std::fs::write(&new_audio, b"audio").unwrap();
        // Only .lrc present — others missing.
        std::fs::write(dir.path().join("01 Track [Lossless].lrc"), b"side").unwrap();

        rename_matching_advisory_sidecars(
            &new_audio,
            "01 Track [Lossless]",
            "01 Track [Explicit] [Lossless]",
        );

        assert!(dir
            .path()
            .join("01 Track [Explicit] [Lossless].lrc")
            .exists());
        assert!(!dir.path().join("01 Track [Lossless].lrc").exists());
        // Missing .ttml/.srt/etc. don't get spurious targets.
        assert!(!dir
            .path()
            .join("01 Track [Explicit] [Lossless].ttml")
            .exists());
    }

    /// Idempotency: if a prior partial run created the advisory-renamed
    /// sidecar AND the old-stem sidecar still exists (e.g. a crash
    /// between audio and sidecar rename), don't blindly overwrite — leave
    /// both files alone for the user to reconcile.
    #[test]
    fn rename_matching_advisory_sidecars_preserves_existing_target() {
        let dir = tempfile::tempdir().unwrap();
        let new_audio = dir.path().join("01 Track [Explicit] [Lossless].m4a");
        std::fs::write(&new_audio, b"audio").unwrap();
        std::fs::write(dir.path().join("01 Track [Lossless].ttml"), b"old").unwrap();
        std::fs::write(
            dir.path().join("01 Track [Explicit] [Lossless].ttml"),
            b"new",
        )
        .unwrap();

        rename_matching_advisory_sidecars(
            &new_audio,
            "01 Track [Lossless]",
            "01 Track [Explicit] [Lossless]",
        );

        // Both files still exist, untouched.
        assert!(dir.path().join("01 Track [Lossless].ttml").exists());
        let suffixed = dir.path().join("01 Track [Explicit] [Lossless].ttml");
        assert!(suffixed.exists());
        assert_eq!(std::fs::read(&suffixed).unwrap(), b"new");
        assert_eq!(
            std::fs::read(dir.path().join("01 Track [Lossless].ttml")).unwrap(),
            b"old"
        );
    }

    /// Track with no codec suffix at all (single-codec mode where the
    /// primary doesn't need a suffix) → sidecars rename from `01 Track.lrc`
    /// to `01 Track [Explicit].lrc`. Confirms the helper handles the
    /// suffix-less case.
    #[test]
    fn rename_matching_advisory_sidecars_handles_no_codec_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let new_audio = dir.path().join("01 Track [Explicit].m4a");
        std::fs::write(&new_audio, b"audio").unwrap();
        std::fs::write(dir.path().join("01 Track.lrc"), b"side").unwrap();

        rename_matching_advisory_sidecars(&new_audio, "01 Track", "01 Track [Explicit]");

        assert!(dir.path().join("01 Track [Explicit].lrc").exists());
        assert!(!dir.path().join("01 Track.lrc").exists());
    }

    // ----------------------------------------------------------------
    // album_names_match — the guard that decides whether MeedyaDL's extra
    // metadata is written to a file at all (#452, revisited for GAMDL 3.9)
    // ----------------------------------------------------------------

    #[test]
    fn album_names_match_ignores_case() {
        assert!(album_names_match("Abbey Road", "ABBEY ROAD"));
    }

    #[test]
    fn album_names_match_ignores_the_itunes_single_and_ep_suffixes() {
        // This is the case GAMDL 3.9 introduced: the engine now fills the
        // album name in from iTunes, which writes "X - Single", while the
        // name we compare against comes from Apple Music's catalogue, which
        // writes just "X". Before this, both of these were treated as
        // different albums and the file silently lost all its extra
        // metadata.
        assert!(album_names_match("Flowers - Single", "Flowers"));
        assert!(album_names_match("Flowers", "Flowers - Single"));
        assert!(album_names_match("The Bends - EP", "The Bends"));
        assert!(album_names_match("Both - Single", "Both - Single"));
    }

    #[test]
    fn album_names_match_still_separates_genuinely_different_albums() {
        assert!(!album_names_match("Abbey Road", "Let It Be"));
        // Edition wording is deliberately NOT normalised — telling a wording
        // difference from a different release needs a guess, and guessing
        // here writes one album's metadata onto another album's tracks.
        assert!(!album_names_match(
            "Nevermind (Deluxe Edition)",
            "Nevermind (Deluxe)"
        ));
        assert!(!album_names_match(
            "Nevermind",
            "Nevermind (Deluxe Edition)"
        ));
    }

    #[test]
    fn album_names_match_does_not_blank_a_name_that_is_only_a_suffix() {
        // "- Single" on its own is a strange name, but if stripping left it
        // empty then every oddly-named file would match every other one.
        assert!(!album_names_match("- Single", "Abbey Road"));
        assert!(!album_names_match("- EP", ""));
    }

    #[test]
    fn album_names_match_ignores_surrounding_spaces() {
        assert!(album_names_match("  Abbey Road  ", "Abbey Road"));
        assert!(album_names_match("Flowers - Single ", " Flowers"));
    }

    #[test]
    fn album_names_match_refuses_two_different_release_types() {
        // Found by an independent review. An earlier version removed the
        // release wording from both sides and compared what was left, so a
        // single and an EP of the same name came out identical — two
        // different releases, which the two sources had actually AGREED
        // were different, merged by our own normalisation.
        assert!(!album_names_match("Example - Single", "Example - EP"));
        assert!(!album_names_match("Example - EP", "Example - Single"));

        // The wording being absent on one side is the real difference
        // between the two sources, and must still be forgiven.
        assert!(album_names_match("Example - Single", "Example"));
        assert!(album_names_match("Example - EP", "Example"));
        // The same wording on both sides is agreement, not a conflict.
        assert!(album_names_match("Example - Single", "example - single"));
    }

    #[test]
    fn album_names_match_is_only_half_the_guard() {
        // Worth stating in a test because the function on its own looks
        // more permissive than the behaviour is. `album_names_match`
        // answers "could these be the same release"; the call site adds
        // "and do the artists agree" whenever the answer relied on
        // ignoring a suffix. The pair is what stops a single by one
        // artist being enriched with a same-named album by another.
        assert!(album_names_match("Flowers - Single", "Flowers"));
        // ...which is why the caller does not stop there. See
        // `file_matches_album`.
    }
    // ---- One download, several albums (#1446) ----

    /// Album details for a test: names, a last-updated date, a record label
    /// (written from the registry, so it shows which album a file got) and
    /// songs given as `(song ID, disc, track)`.
    fn fixture_album(
        id: &str,
        name: &str,
        artist: &str,
        date: Option<&str>,
        label: &str,
        songs: &[(&str, u32, u32)],
    ) -> AlbumMetadata {
        let mut meta: AlbumMetadata = serde_json::from_value(serde_json::json!({
            "album_id": id,
            "album_name": name,
            "genre_names": [],
            "tracks": [],
        }))
        .unwrap();
        meta.artist_name = Some(artist.to_string());
        meta.last_modified_date = date.map(str::to_string);
        meta.raw_json = serde_json::json!({"attributes": {"recordLabel": label}});
        meta.tracks = songs
            .iter()
            .map(|(song_id, disc, track)| {
                let mut t = sample_tracks().remove(1);
                t.song_id = (*song_id).to_string();
                t.disc_number = *disc;
                t.track_number = *track;
                t
            })
            .collect();
        meta
    }

    /// A file named in the default language still matches an album whose
    /// details came back translated (#1252), and the added names never let
    /// a different album's file in.
    #[test]
    fn default_language_names_count_but_never_cross_albums() {
        let translated = |id: &str, name: &str| fixture_album(id, name, "歌手", None, "L", &[]);
        let mut album = translated("1", "專輯");
        assert!(!file_matches_album(Some("Album"), Some("Singer"), &album));
        // An answer about another album is ignored.
        keep_default_language_names(&mut album, translated("2", "Album"));
        assert!(!file_matches_album(Some("Album"), Some("Singer"), &album));
        keep_default_language_names(
            &mut album,
            fixture_album("1", "Album", "Singer", None, "L", &[]),
        );
        assert!(file_matches_album(Some("Album"), Some("Singer"), &album));
        assert!(file_matches_album(Some("專輯"), Some("歌手"), &album));
        assert!(file_matches_album(None, Some("Singer"), &album));
        assert!(!file_matches_album(Some("Other"), Some("Singer"), &album));
        assert!(!file_matches_album(None, Some("Someone else"), &album));
        // Names are compared as pairs: a " - Single" match needs the artist
        // from the same language.
        assert!(!file_matches_album(
            Some("Album - Single"),
            Some("歌手"),
            &album
        ));
        // A second answer with no album name lets nothing extra in.
        let mut bare = translated("3", "專輯");
        let mut nameless = translated("3", "x");
        nameless.album_name = None;
        keep_default_language_names(&mut bare, nameless);
        assert!(!file_matches_album(Some("Album"), Some("Singer"), &bare));
    }

    /// The enrichment fetch asks for the extra names.
    #[test]
    fn the_enrichment_fetch_keeps_the_default_language_names() {
        let src = include_str!("metadata_tag_service.rs");
        assert!(src.contains("keep_default_language_names(&mut metadata, default)"));
    }

    /// A tag as GAMDL leaves it: album, album artist, disc and track, and
    /// (when given) Apple Music's song number in the `cnID` atom.
    fn fixture_tag(song_id: Option<u32>, album: &str, artist: &str, disc: u16, track: u16) -> Tag {
        let mut tag = Tag::default();
        tag.set_album(album);
        tag.set_album_artist(artist);
        tag.set_disc_number(disc);
        tag.set_track_number(track);
        if let Some(id) = song_id {
            tag.set_data(
                mp4ameta::Fourcc(*b"cnID"),
                Data::BeSigned(id.to_be_bytes().to_vec()),
            );
        }
        tag
    }

    // ---- Apple Music's current and earlier numbers (#1447) ----

    fn ids_of(tag: &Tag, name: &'static str) -> Vec<String> {
        tag.strings_of(&FreeformIdent::new_static(MEEDYADL_NAMESPACE, name))
            .map(str::to_string)
            .collect()
    }

    fn id_stamp(current: &str, former: &[&str], song: Option<(&str, &[&str])>) -> AlbumStamp {
        AlbumStamp {
            album_id: current.to_string(),
            former_album_ids: former.iter().map(|s| s.to_string()).collect(),
            last_modified_date: Some("2024-03-15T07:12:45Z".to_string()),
            tracks: song
                .map(|(id, f)| StampTrack {
                    song_id: id.to_string(),
                    former_song_ids: f.iter().map(|s| s.to_string()).collect(),
                    disc: 1,
                    track: 1,
                })
                .into_iter()
                .collect(),
        }
    }

    #[test]
    fn merge_former_ids_rules() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Order: old earlier, old current, new earlier.
        assert_eq!(
            merge_former_ids(Some("9"), &v(&["1"]), "2", &v(&["8"])),
            v(&["1", "9", "8"])
        );
        // Same current: not listed; repeats dropped (first kept); blanks and
        // spaces trimmed away; the new current is never listed as earlier.
        assert_eq!(
            merge_former_ids(Some("2"), &v(&[" 1 ", "", "2"]), "2", &v(&["1", "3", " "])),
            v(&["1", "3"])
        );
        assert!(merge_former_ids(None, &[], "2", &[]).is_empty());
        assert_eq!(
            merge_former_ids(Some(" "), &[], "2", &[]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn apple_music_ids_survive_two_writes_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.m4a");
        test_support::minimal_m4a(&path, 1, 1, false);
        let write = |stamp: &AlbumStamp| {
            let mut tag = Tag::read_from_path(&path).unwrap();
            write_album_stamp(&mut tag, stamp, stamp.tracks.first(), true);
            tag.write_to_path(&path).unwrap();
        };
        write(&id_stamp("9", &["1"], Some(("500", &["400"]))));
        // Apple Music moves on: new current number 2 with earlier number 8.
        write(&id_stamp("2", &["8"], Some(("501", &[]))));
        let tag = Tag::read_from_path(&path).unwrap();
        assert_eq!(ids_of(&tag, tag_registry::APPLE_MUSIC_ALBUM_ID_TAG), ["2"]);
        assert_eq!(
            ids_of(&tag, tag_registry::APPLE_MUSIC_FORMER_ALBUM_IDS_TAG),
            ["1", "9", "8"]
        );
        assert_eq!(ids_of(&tag, tag_registry::APPLE_MUSIC_SONG_ID_TAG), ["501"]);
        assert_eq!(
            ids_of(&tag, tag_registry::APPLE_MUSIC_FORMER_SONG_IDS_TAG),
            ["400", "500"]
        );
    }

    #[test]
    fn stamp_reads_ids_from_json() {
        let mut album = fixture_album("OLD", "X", "Y", None, "L", &[("100", 1, 1)]);
        album.raw_json = serde_json::json!({
            "id": 777,
            "meta": {"formerIds": ["55", 66, " ", ""]}
        });
        album.tracks[0].raw_json = serde_json::json!({"meta": {"formerIds": ["99"]}});
        let stamp = AlbumStamp::from_metadata(&album);
        assert_eq!(stamp.album_id, "777", "the answer's own id wins");
        assert_eq!(stamp.former_album_ids, ["55", "66"]);
        assert_eq!(stamp.tracks[0].former_song_ids, ["99"]);
        // No id in the answer: fall back to the requested one; no meta: none.
        album.raw_json = serde_json::json!({"attributes": {}});
        let stamp = AlbumStamp::from_metadata(&album);
        assert_eq!(stamp.album_id, "OLD");
        assert!(stamp.former_album_ids.is_empty());
    }

    #[test]
    fn song_ids_only_with_a_known_track() {
        let mut tag = Tag::default();
        write_apple_music_ids(&mut tag, &id_stamp("2", &[], Some(("5", &[]))), None);
        assert_eq!(ids_of(&tag, tag_registry::APPLE_MUSIC_ALBUM_ID_TAG), ["2"]);
        assert!(ids_of(&tag, tag_registry::APPLE_MUSIC_SONG_ID_TAG).is_empty());
        assert!(ids_of(&tag, tag_registry::APPLE_MUSIC_FORMER_ALBUM_IDS_TAG).is_empty());
    }

    #[test]
    fn older_files_get_no_ids() {
        let albums = vec![fixture_album(
            "1",
            "A",
            "X",
            Some("2024-03-15T07:12:45Z"),
            "L",
            &[("100", 1, 1)],
        )];
        let mut tag = fixture_tag(Some(100), "A", "X", 1, 1);
        apply_album_layer(&mut tag, &albums, false, true);
        assert!(ids_of(&tag, tag_registry::APPLE_MUSIC_ALBUM_ID_TAG).is_empty());
        assert!(ids_of(&tag, tag_registry::APPLE_MUSIC_SONG_ID_TAG).is_empty());
        let mut fresh = fixture_tag(Some(100), "A", "X", 1, 1);
        apply_album_layer(&mut fresh, &albums, true, true);
        assert_eq!(
            ids_of(&fresh, tag_registry::APPLE_MUSIC_ALBUM_ID_TAG),
            ["1"]
        );
        assert_eq!(
            ids_of(&fresh, tag_registry::APPLE_MUSIC_SONG_ID_TAG),
            ["100"]
        );
    }

    #[test]
    fn unknown_song_number_gets_no_song_ids() {
        let albums = vec![fixture_album(
            "1",
            "A",
            "X",
            Some("2024-03-15T07:12:45Z"),
            "L",
            &[("100", 1, 1)],
        )];
        // cnID 999 is in no track of the album; disc 1 track 1 would match song 100.
        let mut tag = fixture_tag(Some(999), "A", "X", 1, 1);
        apply_album_layer(&mut tag, &albums, true, true);
        assert_eq!(ids_of(&tag, tag_registry::APPLE_MUSIC_ALBUM_ID_TAG), ["1"]);
        assert!(ids_of(&tag, tag_registry::APPLE_MUSIC_SONG_ID_TAG).is_empty());
        assert!(ids_of(&tag, tag_registry::APPLE_MUSIC_FORMER_SONG_IDS_TAG).is_empty());
        assert_eq!(
            last_modified_of(&tag).as_deref(),
            Some("2024-03-15T07:12:45Z")
        );
    }

    #[test]
    fn codec_tagging_writes_ids_on_copies() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.m4a");
        test_support::minimal_m4a(&path, 1, 1, false);
        let mut tag = Tag::read_from_path(&path).unwrap();
        tag.set_data(
            mp4ameta::Fourcc(*b"cnID"),
            Data::BeSigned(500u32.to_be_bytes().to_vec()),
        );
        tag.write_to_path(&path).unwrap();
        let stamps = DownloadStamps {
            albums: vec![id_stamp("2", &["1"], Some(("500", &["400"])))],
            single_album_download: true,
        };
        apply_codec_metadata_tags(&path.to_string_lossy(), &SongCodec::Alac, Some(&stamps))
            .unwrap();
        let tag = Tag::read_from_path(&path).unwrap();
        assert_eq!(ids_of(&tag, tag_registry::APPLE_MUSIC_ALBUM_ID_TAG), ["2"]);
        assert_eq!(
            ids_of(&tag, tag_registry::APPLE_MUSIC_FORMER_ALBUM_IDS_TAG),
            ["1"]
        );
        assert_eq!(ids_of(&tag, tag_registry::APPLE_MUSIC_SONG_ID_TAG), ["500"]);
        assert_eq!(
            ids_of(&tag, tag_registry::APPLE_MUSIC_FORMER_SONG_IDS_TAG),
            ["400"]
        );
    }

    fn label_of(tag: &Tag) -> Option<String> {
        tag.strings_of(&FreeformIdent::new_static(
            MEEDYADL_NAMESPACE,
            "RecordLabel",
        ))
        .next()
        .map(str::to_string)
    }

    /// Two albums that look the same from the names (same title, same
    /// artist), each with a song at disc 1 track 1, told apart only by
    /// their song numbers.
    fn twin_albums() -> Vec<AlbumMetadata> {
        vec![
            fixture_album(
                "1",
                "Same",
                "Art",
                Some("2024-01-01T00:00:00Z"),
                "LabelA",
                &[("100", 1, 1)],
            ),
            fixture_album(
                "2",
                "Same",
                "Art",
                Some("2025-02-02T00:00:00Z"),
                "LabelB",
                &[("200", 1, 1)],
            ),
        ]
    }

    #[test]
    fn pick_album_prefers_song_id_over_disc_track() {
        let albums = twin_albums();
        assert_eq!(
            pick_album_for_file(&albums, Some("200"), Some("Same"), Some("Art")),
            AlbumPick::Chosen {
                index: 1,
                by_song_id: true
            }
        );
        assert_eq!(
            pick_album_for_file(&albums, Some("100"), Some("Same"), Some("Art")),
            AlbumPick::Chosen {
                index: 0,
                by_song_id: true
            }
        );
        // An earlier number of a song counts as that song.
        let mut with_former = twin_albums();
        with_former[1].tracks[0].raw_json = serde_json::json!({"meta": {"formerIds": [777]}});
        assert_eq!(
            pick_album_for_file(&with_former, Some("777"), Some("Same"), Some("Art")),
            AlbumPick::Chosen {
                index: 1,
                by_song_id: true
            }
        );
    }

    #[test]
    fn pick_album_song_id_match_still_needs_name_check() {
        let albums = vec![
            fixture_album("1", "Alpha", "Art", None, "A", &[("100", 1, 1)]),
            fixture_album("2", "Beta", "Art", None, "B", &[("200", 1, 1)]),
        ];
        // The song number says Alpha, the file's album says Beta: no match,
        // and Beta is NOT tried instead.
        assert_eq!(
            pick_album_for_file(&albums, Some("100"), Some("Beta"), Some("Art")),
            AlbumPick::NoMatch
        );
        // The song number says Alpha and the names agree.
        assert_eq!(
            pick_album_for_file(&albums, Some("100"), Some("Alpha"), Some("Art")),
            AlbumPick::Chosen {
                index: 0,
                by_song_id: true
            }
        );
        // A song number no album has falls back to the names.
        assert_eq!(
            pick_album_for_file(&albums, Some("999"), Some("Beta"), Some("Art")),
            AlbumPick::Chosen {
                index: 1,
                by_song_id: false
            }
        );
    }

    #[test]
    fn pick_album_without_song_id_uses_names_and_refuses_ties() {
        let albums = vec![
            fixture_album("1", "Alpha", "Art", None, "A", &[("100", 1, 1)]),
            fixture_album("2", "Beta", "Art", None, "B", &[("200", 1, 1)]),
        ];
        assert_eq!(
            pick_album_for_file(&albums, None, Some("beta"), Some("Art")),
            AlbumPick::Chosen {
                index: 1,
                by_song_id: false
            }
        );
        assert_eq!(
            pick_album_for_file(&albums, None, Some("Gamma"), Some("Art")),
            AlbumPick::NoMatch
        );
        // Two albums with the same name and artist and no song number: not
        // guessed.
        assert_eq!(
            pick_album_for_file(&twin_albums(), None, Some("Same"), Some("Art")),
            AlbumPick::Ambiguous
        );
        // A song number both albums have is ambiguous too.
        let mut shared = twin_albums();
        shared[1].tracks[0].song_id = "100".to_string();
        assert_eq!(
            pick_album_for_file(&shared, Some("100"), Some("Same"), Some("Art")),
            AlbumPick::Ambiguous
        );
    }

    #[test]
    fn pick_album_with_one_album_equals_old_guard() {
        // (file album, file artist, album name, album artist, old answer).
        // The answers are what the single-album guard gave before several
        // albums were handled.
        let table = [
            (Some("Album"), Some("Art"), Some("Album"), Some("Art"), true),
            (
                Some(" album "),
                Some("ART"),
                Some("Album"),
                Some("Art"),
                true,
            ),
            (Some("Album"), None, Some("Album"), Some("Art"), true),
            (
                Some("Album - Single"),
                Some("Art"),
                Some("Album"),
                Some("Art"),
                true,
            ),
            (
                Some("Album - Single"),
                None,
                Some("Album"),
                Some("Art"),
                false,
            ),
            (
                Some("Album - Single"),
                Some("Other"),
                Some("Album"),
                Some("Art"),
                false,
            ),
            (
                Some("Album - EP"),
                Some("Art"),
                Some("Album - Single"),
                Some("Art"),
                false,
            ),
            (
                Some("Other"),
                Some("Art"),
                Some("Album"),
                Some("Art"),
                false,
            ),
            (None, Some("Art"), Some("Album"), Some("Art"), true),
            (None, Some("Other"), Some("Album"), Some("Art"), false),
            (None, None, Some("Album"), Some("Art"), true),
            (Some("Anything"), Some("Anyone"), None, None, true),
            (None, None, None, None, true),
        ];
        for (file_album, file_artist, name, artist, expected) in table {
            let mut album = fixture_album("1", "x", "x", None, "x", &[("100", 1, 1)]);
            album.album_name = name.map(str::to_string);
            album.artist_name = artist.map(str::to_string);
            let albums = [album];
            // With and without a song number the album does not have.
            for song_id in [None, Some("555")] {
                let pick = pick_album_for_file(&albums, song_id, file_album, file_artist);
                let want = if expected {
                    AlbumPick::Chosen {
                        index: 0,
                        by_song_id: false,
                    }
                } else {
                    AlbumPick::NoMatch
                };
                assert_eq!(
                    pick, want,
                    "{file_album:?} / {file_artist:?} vs {name:?} / {artist:?}"
                );
            }
        }
    }

    #[test]
    fn album_layer_tags_each_file_from_its_own_album() {
        let albums = twin_albums();
        let mut tag = fixture_tag(Some(200), "Same", "Art", 1, 1);
        let pick = apply_album_layer(&mut tag, &albums, true, false);
        assert_eq!(
            pick,
            AlbumPick::Chosen {
                index: 1,
                by_song_id: true
            }
        );
        // The second album's tags and date, not the first album's.
        assert_eq!(label_of(&tag).as_deref(), Some("LabelB"));
        assert_eq!(
            last_modified_of(&tag).as_deref(),
            Some("2025-02-02T00:00:00Z")
        );

        let mut first = fixture_tag(Some(100), "Same", "Art", 1, 1);
        apply_album_layer(&mut first, &albums, true, false);
        assert_eq!(label_of(&first).as_deref(), Some("LabelA"));
        assert_eq!(
            last_modified_of(&first).as_deref(),
            Some("2024-01-01T00:00:00Z")
        );

        // A file that fits no album (or two) gets nothing from either.
        let mut stray = fixture_tag(None, "Same", "Art", 1, 1);
        assert_eq!(
            apply_album_layer(&mut stray, &albums, true, false),
            AlbumPick::Ambiguous
        );
        assert_eq!(label_of(&stray), None);
        assert_eq!(last_modified_of(&stray), None);
    }

    #[test]
    fn multi_album_date_needs_song_id() {
        let albums = vec![
            fixture_album(
                "1",
                "Alpha",
                "Art",
                Some("2024-01-01T00:00:00Z"),
                "A",
                &[("100", 1, 1)],
            ),
            fixture_album(
                "2",
                "Beta",
                "Art",
                Some("2025-02-02T00:00:00Z"),
                "B",
                &[("200", 1, 1)],
            ),
        ];
        // Matched by name only, in a download of several albums: tagged, but
        // no date (the album is not certain).
        let mut by_name = fixture_tag(None, "Beta", "Art", 1, 1);
        apply_album_layer(&mut by_name, &albums, true, false);
        assert_eq!(label_of(&by_name).as_deref(), Some("B"));
        assert_eq!(last_modified_of(&by_name), None);
        // With its song number it gets its album's date.
        let mut by_id = fixture_tag(Some(200), "Beta", "Art", 1, 1);
        apply_album_layer(&mut by_id, &albums, true, false);
        assert_eq!(
            last_modified_of(&by_id).as_deref(),
            Some("2025-02-02T00:00:00Z")
        );
        // A download that is one album stamps by name too.
        let one = vec![albums[1].clone()];
        let mut single = fixture_tag(None, "Beta", "Art", 1, 1);
        apply_album_layer(&mut single, &one, true, true);
        assert_eq!(
            last_modified_of(&single).as_deref(),
            Some("2025-02-02T00:00:00Z")
        );
    }

    #[test]
    fn album_layer_not_fresh_writes_no_date() {
        let albums = twin_albums();
        let mut tag = fixture_tag(Some(200), "Same", "Art", 1, 1);
        let pick = apply_album_layer(&mut tag, &albums, false, true);
        assert!(matches!(pick, AlbumPick::Chosen { index: 1, .. }));
        // The album's tags are written, the date is not: an older file
        // holds an older version of the album.
        assert_eq!(label_of(&tag).as_deref(), Some("LabelB"));
        assert_eq!(last_modified_of(&tag), None);
    }

    #[test]
    fn download_stamps_pick_rules() {
        let stamps_of = |albums: Vec<AlbumMetadata>, single: bool| {
            DownloadStamps::from_albums(&DownloadAlbums::new(None, albums, single))
        };
        // One album, no song number: the album, whatever the file is.
        let one = stamps_of(
            vec![fixture_album(
                "1",
                "A",
                "Art",
                Some("2024-01-01T00:00:00Z"),
                "x",
                &[("100", 1, 1), ("101", 1, 2)],
            )],
            true,
        );
        let (album, track) = one.pick(None, 1, Some(2)).unwrap();
        assert_eq!(
            album.last_modified_date.as_deref(),
            Some("2024-01-01T00:00:00Z")
        );
        assert_eq!(track.map(|t| t.song_id.as_str()), Some("101"));
        // Not in the album's list: still the album, no song.
        let (_, track) = one.pick(None, 1, Some(9)).unwrap();
        assert!(track.is_none());
        // A song number is used instead of disc and track.
        let (_, track) = one.pick(Some("100"), 1, Some(2)).unwrap();
        assert_eq!(track.map(|t| t.song_id.as_str()), Some("100"));

        // Several albums.
        let many = stamps_of(twin_albums(), false);
        assert!(many.pick(None, 1, Some(1)).is_none());
        let (album, _) = many.pick(Some("200"), 1, Some(1)).unwrap();
        assert_eq!(
            album.last_modified_date.as_deref(),
            Some("2025-02-02T00:00:00Z")
        );
        // An unknown song number is not guessed.
        assert!(many.pick(Some("999"), 1, Some(1)).is_none());
        // A song both albums have is not guessed either.
        let mut shared = twin_albums();
        shared[1].tracks[0].song_id = "100".to_string();
        assert!(stamps_of(shared, false)
            .pick(Some("100"), 1, Some(1))
            .is_none());
        // An earlier song number finds its album.
        let mut former = twin_albums();
        former[0].tracks[0].raw_json = serde_json::json!({"meta": {"formerIds": ["55"]}});
        let former_stamps = stamps_of(former, false);
        let (album, _) = former_stamps.pick(Some("55"), 1, Some(1)).unwrap();
        assert_eq!(
            album.last_modified_date.as_deref(),
            Some("2024-01-01T00:00:00Z")
        );
        // Nothing to stamp from.
        assert!(DownloadStamps::default()
            .pick(Some("1"), 1, Some(1))
            .is_none());
    }

    #[test]
    fn codec_tagging_writes_each_copys_own_album_date() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.m4a");
        let b = dir.path().join("b.m4a");
        let stray = dir.path().join("c.m4a");
        for p in [&a, &b, &stray] {
            test_support::minimal_m4a(p, 1, 1, false);
        }
        for (p, id) in [(&a, Some(100u32)), (&b, Some(200)), (&stray, None)] {
            let mut tag = Tag::read_from_path(p).unwrap();
            if let Some(id) = id {
                tag.set_data(
                    mp4ameta::Fourcc(*b"cnID"),
                    Data::BeSigned(id.to_be_bytes().to_vec()),
                );
            }
            tag.write_to_path(p).unwrap();
        }
        let stamps = DownloadStamps::from_albums(&DownloadAlbums::new(None, twin_albums(), false));
        for p in [&a, &b, &stray] {
            apply_codec_metadata_tags(&p.to_string_lossy(), &SongCodec::Alac, Some(&stamps))
                .unwrap();
        }
        assert_eq!(
            last_modified_of(&Tag::read_from_path(&a).unwrap()).as_deref(),
            Some("2024-01-01T00:00:00Z")
        );
        assert_eq!(
            last_modified_of(&Tag::read_from_path(&b).unwrap()).as_deref(),
            Some("2025-02-02T00:00:00Z")
        );
        // A copy with no song number in a several-album download is not
        // given a guessed date.
        assert_eq!(
            last_modified_of(&Tag::read_from_path(&stray).unwrap()),
            None
        );
    }

    #[test]
    fn a_current_song_number_outranks_an_earlier_one() {
        // Album 1 has song 100 now; album 2's song 200 used to be 100.
        let mut albums = twin_albums();
        albums[1].tracks[0].raw_json = serde_json::json!({"meta": {"formerIds": [100]}});
        // Not ambiguous: the current number wins, and the file keeps album
        // 1's tags.
        assert_eq!(
            pick_album_for_file(&albums, Some("100"), Some("Same"), Some("Art")),
            AlbumPick::Chosen {
                index: 0,
                by_song_id: true
            }
        );
        let mut tag = fixture_tag(Some(100), "Same", "Art", 1, 1);
        apply_album_layer(&mut tag, &albums, true, false);
        assert_eq!(label_of(&tag).as_deref(), Some("LabelA"));
        // The same rule for the copies' stamps.
        let stamps = DownloadStamps::from_albums(&DownloadAlbums::new(None, albums, false));
        let (album, track) = stamps.pick(Some("100"), 1, Some(1)).expect("one album");
        assert_eq!(
            album.last_modified_date.as_deref(),
            Some("2024-01-01T00:00:00Z")
        );
        assert_eq!(track.map(|t| t.song_id.as_str()), Some("100"));
        // Two albums that both only have it as an earlier number stay
        // ambiguous.
        let mut both = twin_albums();
        both[0].tracks[0].song_id = "300".to_string();
        both[0].tracks[0].raw_json = serde_json::json!({"meta": {"formerIds": [5]}});
        both[1].tracks[0].raw_json = serde_json::json!({"meta": {"formerIds": [5]}});
        assert_eq!(
            pick_album_for_file(&both, Some("5"), Some("Same"), Some("Art")),
            AlbumPick::Ambiguous
        );
    }

    #[test]
    fn only_primary_album_files_are_album_matched_files() {
        let mut file_albums = Vec::new();
        let mut matched = Vec::new();
        let a = Path::new("a.m4a");
        let b = Path::new("b.m4a");
        let c = Path::new("c.m4a");
        record_file_album(&mut file_albums, &mut matched, a, Some(0), true);
        record_file_album(&mut file_albums, &mut matched, b, Some(1), true);
        record_file_album(&mut file_albums, &mut matched, c, None, true);
        assert_eq!(file_albums.len(), 2);
        assert_eq!(matched, vec![a.to_path_buf()]);
        // With no primary album, index 0 is another album and counts for
        // nothing here.
        let mut file_albums = Vec::new();
        let mut matched = Vec::new();
        record_file_album(&mut file_albums, &mut matched, a, Some(0), false);
        assert_eq!(file_albums.len(), 1);
        assert!(matched.is_empty());
    }

    #[tokio::test]
    async fn step_one_tags_each_file_from_its_own_album_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.m4a");
        let b = dir.path().join("b.m4a");
        for (p, id) in [(&a, 100u32), (&b, 200)] {
            test_support::minimal_m4a(p, 1, 1, false);
            let mut tag = Tag::read_from_path(p).unwrap();
            tag.set_album("Same");
            tag.set_album_artist("Art");
            tag.set_data(
                mp4ameta::Fourcc(*b"cnID"),
                Data::BeSigned(id.to_be_bytes().to_vec()),
            );
            tag.write_to_path(p).unwrap();
        }
        let albums = Arc::new(twin_albums());
        let mut indexes = Vec::new();
        for p in [&a, &b] {
            let (_, index) = enrich_single_file(
                p,
                &SongCodec::Alac,
                false,
                None,
                None,
                Arc::clone(&albums),
                true,
                false,
                false,
                None,
                None,
                true,
            )
            .await
            .unwrap();
            indexes.push(index);
        }
        assert_eq!(indexes, vec![Some(0), Some(1)]);
        let tag_a = Tag::read_from_path(&a).unwrap();
        let tag_b = Tag::read_from_path(&b).unwrap();
        assert_eq!(label_of(&tag_a).as_deref(), Some("LabelA"));
        assert_eq!(label_of(&tag_b).as_deref(), Some("LabelB"));
        assert_eq!(
            last_modified_of(&tag_a).as_deref(),
            Some("2024-01-01T00:00:00Z")
        );
        assert_eq!(
            last_modified_of(&tag_b).as_deref(),
            Some("2025-02-02T00:00:00Z")
        );
    }

    #[test]
    fn deferred_renames_use_each_files_own_album() {
        let dir = tempfile::tempdir().unwrap();
        // Two albums share a folder; both have a disc 1 track 1 song, but
        // only the first album's is rated explicit.
        let mut explicit_album = album_with_explicit_track();
        explicit_album.album_name = Some("One".to_string());
        let mut plain_album = album_with_explicit_track();
        plain_album.album_name = Some("Two".to_string());
        plain_album.tracks[0].content_rating = None;
        let albums = vec![explicit_album, plain_album];

        let one = dir.path().join("01 One.m4a");
        let two = dir.path().join("01 Two.m4a");
        let stray = dir.path().join("01 Stray.m4a");
        for p in [&one, &two, &stray] {
            minimal_m4a(p, 1, 1, false);
        }
        let files = [one.clone(), two.clone(), stray.clone()];
        let file_albums = [(one.clone(), 0usize), (two.clone(), 1usize)];
        let finals = apply_deferred_file_renames(&files, true, &albums, &file_albums, &[], true);
        assert_eq!(finals.len(), 3);
        // The first album's file gets the label from the first album...
        assert!(dir.path().join("01 One [Explicit].m4a").is_file());
        // ...the second album's file does not borrow it...
        assert!(two.is_file(), "the second album's file must keep its name");
        // ...and a file with no recorded album gets no guessed label.
        assert!(stray.is_file(), "a file with no album must keep its name");
    }
}
