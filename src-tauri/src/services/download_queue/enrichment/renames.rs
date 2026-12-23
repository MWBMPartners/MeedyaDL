// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// The per-file renames (after every lyrics step) and the record of the stages so far, moved unchanged out of the task in `mod.rs` (#1209).

use super::*;

/// The album folder's advisory rename, the per-file renames, the stage record, and letting the companions go.
// Kept as moved from the old task body (move-only change, D-143), so the argument
// list and borrowed types are not reshaped here.
#[allow(
    clippy::ptr_arg,
    clippy::too_many_arguments,
    clippy::needless_borrow,
    clippy::too_many_lines
)]
pub(super) async fn per_file(
    shared: &Shared<'_>,
    enrich_keeps_folder_name: bool,
    single_album_link: bool,
    companion_gate: super::super::lyrics_pass::CompanionGate,
    codec: &Option<SongCodec>,
    download_albums: &super::super::metadata_tag_service::DownloadAlbums,
    enrich_advisory_scope: &Arc<StdMutex<Option<super::super::lyrics_pass::AdvisoryScope>>>,
    enrich_started_at: &String,
    fresh_files: &std::collections::HashSet<std::path::PathBuf>,
    lyrics_targets: &Vec<std::path::PathBuf>,
    stage_log: &crate::services::enrichment_record::SharedStageLog,
    is_library: bool,
    itunes_outcome: crate::services::enrichment_record::Outcome,
    step_1b: &super::super::lyrics_pass::Step1b,
    manifest_primary_id: &Option<String>,
    split: super::super::lyrics_pass::ThisDownloadsFormats,
    album_tracks: Vec<(u32, u32, String)>,
    other_album_dirs: Vec<std::path::PathBuf>,
    file_codecs: Vec<(std::path::PathBuf, SongCodec)>,
    file_albums: Vec<(std::path::PathBuf, usize)>,
    this_download_paths: Vec<std::path::PathBuf>,
) -> (Vec<std::path::PathBuf>, String) {
    let Shared {
        app: _,
        dl_id: enrich_dl_id,
        manifest_urls: enrich_urls,
        settings: enrich_settings,
        queue: enrich_queue,
        album_metadata,
        ..
    } = *shared;
    // The folder's own name can change in the body below, so the task's copy is
    // handed back at the end.
    let mut album_dir = shared.album_dir.clone();
    // The body below uses the id by value, as it did inside the task.
    let enrich_dl_id = enrich_dl_id.clone();
    // [moved: begin]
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
                        item.run_output = Some(new_dir);
                    } else {
                        item.status.output_path = Some(new_dir);
                    }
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
    // [moved: end]
    (this_download_paths, album_dir)
}
