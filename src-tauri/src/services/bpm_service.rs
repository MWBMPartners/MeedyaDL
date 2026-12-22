// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// BPM (tempo) analysis service.
// ==============================
//
// Analyses audio files to detect BPM using FFmpeg's audio onset detection.
// Results are embedded as metadata tags:
//   - M4A/MP4: `tmpo` atom (integer BPM), saved through `utils::tag_save`
//   - other formats: not written (there is no shared safe save for the tempo
//     outside the MP4 family)
//
// When this is wired into the pipeline (#1160), every tag write here must
// run under the app-wide per-file write lock, `utils::file_locks::global()`,
// taken in the caller's per-file loop (not inside the write functions).
//
// Musical key detection is planned as a follow-up using Python subprocess
// (essentia library) since no production-ready Rust key detection exists.
//
// ## Method (and what is measured about it)
//
// FFmpeg's `silencedetect` counts the quiet gaps (at least 0.1 s, below
// -30 dB, after a 40-300 Hz filter) and treats each gap's end as a beat. That
// counts pauses, not beats: dense music rarely falls 30 dB for 0.1 s, so most
// real tracks are expected to give no answer, which is unmeasured (D-132).
// The `#[ignore]` test `measure_accuracy` below is the measurement; the
// pass band and the decision to connect it come after it has been run on real
// tracks.
//
// ## Integration
//
// NOT connected (#1160): nothing calls this module, so the
// `bpm_analysis_enabled` setting has no effect.

use std::path::Path;

use crate::utils::tag_save::{self, SaveWhat};

/// Detect BPM of a single audio file using FFmpeg's audio analysis.
///
/// Runs `ffprobe` to extract any existing BPM tag first; if not found,
/// falls back to `ffmpeg` onset detection. Returns None if detection fails.
pub async fn detect_bpm(file_path: &Path, ffmpeg_path: Option<&str>) -> Option<f64> {
    let ffprobe = ffmpeg_path
        .map(|p| {
            let path = std::path::Path::new(p);
            if let Some(dir) = path.parent() {
                dir.join("ffprobe").to_string_lossy().to_string()
            } else {
                "ffprobe".to_string()
            }
        })
        .unwrap_or_else(|| "ffprobe".to_string());

    // First: check if BPM tag already exists in the file metadata
    let existing = tokio::process::Command::new(&ffprobe)
        .args([
            "-v",
            "quiet",
            "-show_entries",
            "format_tags=BPM,TBPM,tmpo",
            "-of",
            "csv=p=0",
        ])
        .arg(file_path)
        .output()
        .await;

    if let Ok(output) = existing {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let trimmed = stdout.trim();
        if !trimmed.is_empty() {
            if let Ok(bpm) = trimmed.parse::<f64>() {
                if bpm > 0.0 {
                    log::debug!(
                        "BPM from existing tag: {bpm:.0} for {}",
                        file_path.display()
                    );
                    return Some(bpm);
                }
            }
        }
    }

    // No existing BPM tag — analyse using FFmpeg's onset detection (#418).
    // Uses the `ebur128` and peak detection to estimate tempo. FFmpeg must
    // be available (already a required dependency).
    let ffmpeg = ffmpeg_path
        .map(|p| {
            let path = std::path::Path::new(p);
            if let Some(dir) = path.parent() {
                dir.join("ffmpeg").to_string_lossy().to_string()
            } else {
                "ffmpeg".to_string()
            }
        })
        .unwrap_or_else(|| "ffmpeg".to_string());

    // Use FFmpeg's volumedetect + silencedetect to estimate beats (#418).
    // silencedetect finds quiet gaps between beats, giving us onset count.
    // BPM ≈ (onset_count / duration_seconds) * 60
    let analysis = tokio::process::Command::new(&ffmpeg)
        .args([
            "-i",
            &file_path.to_string_lossy(),
            "-af",
            "aresample=22050,lowpass=f=300,highpass=f=40,silencedetect=noise=-30dB:d=0.1",
            "-f",
            "null",
            "-",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .await;

    if let Ok(output) = analysis {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if let Some(bpm) = estimate_bpm_from_report(&stderr) {
            log::info!(
                "BPM estimated via silence gaps: {bpm:.0} for {}",
                file_path.display()
            );
            return Some(bpm);
        }
        log::debug!("BPM estimation inconclusive for {}", file_path.display());
    }

    None
}

/// Turn FFmpeg's `silencedetect` report into a tempo, or `None` when the
/// report gives no usable answer (too short, too few gaps, or an implausible
/// result). A rate outside 60-200 is halved or doubled once, then re-checked.
pub(crate) fn estimate_bpm_from_report(stderr: &str) -> Option<f64> {
    let onset_count = stderr.lines().filter(|l| l.contains("silence_end")).count();
    let dur = parse_ffmpeg_duration(stderr)?;
    if dur <= 10.0 || onset_count <= 10 {
        return None;
    }
    let raw_bpm = (onset_count as f64 / dur) * 60.0;
    let bpm = if raw_bpm > 200.0 {
        raw_bpm / 2.0
    } else if raw_bpm < 60.0 {
        raw_bpm * 2.0
    } else {
        raw_bpm
    };
    (60.0..=200.0).contains(&bpm).then_some(bpm)
}

/// Parse duration from FFmpeg stderr output (e.g., "Duration: 00:03:45.12").
fn parse_ffmpeg_duration(stderr: &str) -> Option<f64> {
    for line in stderr.lines() {
        let trimmed = line.trim();
        if let Some(idx) = trimmed.find("Duration:") {
            let after = &trimmed[idx + 9..];
            let time_str = after.split(',').next()?.trim();
            let parts: Vec<&str> = time_str.split(':').collect();
            if parts.len() == 3 {
                let hours: f64 = parts[0].parse().ok()?;
                let minutes: f64 = parts[1].parse().ok()?;
                let seconds: f64 = parts[2].parse().ok()?;
                return Some(hours * 3600.0 + minutes * 60.0 + seconds);
            }
        }
    }
    None
}

/// Analyse all audio files in a directory and write BPM tags.
///
/// Currently reads existing BPM tags. Full detection via MeedyaSuite-core
/// is planned (see GitHub issue #418 and MeedyaSuite-core issue #16).
///
/// Returns the number of files successfully tagged.
pub async fn process_bpm_for_directory(
    dir: &str,
    ffmpeg_path: Option<&str>,
    emit_progress: Option<(&tauri::AppHandle, &str)>,
) -> Result<u32, String> {
    let dir_path = Path::new(dir);
    if !dir_path.is_dir() {
        return Err(format!("Not a directory: {dir}"));
    }

    let audio_extensions = ["m4a", "mp4", "flac", "mp3", "ogg", "opus"];
    let mut tagged = 0u32;

    let entries: Vec<_> = std::fs::read_dir(dir_path)
        .map_err(|e| format!("Failed to read directory: {e}"))?
        .filter_map(|e| e.ok())
        .filter(|e| {
            // Skip macOS AppleDouble sidecars (`._*`) and other
            // non-audio metadata files that share an extension with
            // real tracks (#577). Without this, `silencedetect`
            // analysis is invoked once per shadow file.
            if crate::utils::fs_safe::is_filesystem_sidecar(&e.path()) {
                return false;
            }
            e.path()
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| audio_extensions.contains(&ext.to_lowercase().as_str()))
                .unwrap_or(false)
        })
        .collect();

    let total = entries.len();

    for (i, entry) in entries.iter().enumerate() {
        let path = entry.path();

        if let Some((app, dl_id)) = emit_progress {
            crate::utils::activity_log::emit_download_log(
                app,
                dl_id,
                &format!(
                    "BPM analysis: {}/{} — {}",
                    i + 1,
                    total,
                    path.file_name().unwrap_or_default().to_string_lossy()
                ),
            );
        }

        if let Some(bpm) = detect_bpm(&path, ffmpeg_path).await {
            let bpm_rounded = bpm.round() as u16;
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_lowercase();

            let write_result = match ext.as_str() {
                "m4a" | "mp4" => write_bpm_m4a(&path, bpm_rounded),
                // Other formats: refused, nothing written. There is no shared
                // safe save for the tempo outside the MP4 family.
                "flac" | "ogg" | "opus" | "mp3" => {
                    Err("BPM is saved only into M4A/MP4 files".to_string())
                }
                _ => Ok(()),
            };

            match write_result {
                Ok(()) => tagged += 1,
                Err(e) => log::warn!("Failed to write BPM for {}: {e}", path.display()),
            }
        }
    }

    Ok(tagged)
}

/// Write BPM to an M4A file's `tmpo` atom.
fn write_bpm_m4a(path: &Path, bpm: u16) -> Result<(), String> {
    tag_save::edit_mp4(path, SaveWhat::Tempo, |tag| tag.set_bpm(bpm))
        .map(|_| ())
        .map_err(|e| format!("Failed to write M4A tags: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(onsets: usize, duration: &str) -> String {
        let mut s = format!("  Duration: {duration}, start: 0.0\n");
        for i in 0..onsets {
            s.push_str(&format!("[silencedetect @ 0x1] silence_end: {i}.5\n"));
        }
        s
    }

    #[test]
    fn report_gives_the_gap_rate() {
        // 60 gaps in 30 s = 120 per minute.
        let bpm = estimate_bpm_from_report(&report(60, "00:00:30.00")).unwrap();
        assert!((bpm - 120.0).abs() < 0.01);
    }

    #[test]
    fn fast_rate_is_halved_and_slow_rate_doubled() {
        // 240 per minute folds to 120; 40 per minute folds to 80.
        let fast = estimate_bpm_from_report(&report(120, "00:00:30.00")).unwrap();
        assert!((fast - 120.0).abs() < 0.01);
        let slow = estimate_bpm_from_report(&report(20, "00:00:30.00")).unwrap();
        assert!((slow - 80.0).abs() < 0.01);
    }

    #[test]
    fn short_or_sparse_reports_give_no_answer() {
        assert!(estimate_bpm_from_report(&report(60, "00:00:08.00")).is_none());
        assert!(estimate_bpm_from_report(&report(5, "00:00:30.00")).is_none());
        assert!(estimate_bpm_from_report("no duration here").is_none());
    }

    #[test]
    fn rates_that_stay_implausible_after_folding_give_no_answer() {
        // 500 per minute folds to 250, still above 200.
        assert!(estimate_bpm_from_report(&report(250, "00:00:30.00")).is_none());
    }

    #[test]
    fn duration_is_read_from_the_header_line() {
        let d = parse_ffmpeg_duration("  Duration: 01:02:03.50, start: 0").unwrap();
        assert!((d - 3723.5).abs() < 0.001);
    }

    /// Makes a click track of `bpm` clicks a minute with FFmpeg and returns
    /// its path. `None` when FFmpeg is not installed (the test then skips).
    fn click_track(dir: &Path, bpm: f64) -> Option<std::path::PathBuf> {
        let out = dir.join(format!("click-{bpm}.wav"));
        let period = 60.0 / bpm;
        let expr = format!("sin(2*PI*100*t)*lt(mod(t,{period}),0.05)");
        let status = std::process::Command::new("ffmpeg")
            .args(["-v", "quiet", "-y", "-f", "lavfi", "-i"])
            .arg(format!("aevalsrc='{expr}':s=22050:d=30"))
            .arg(&out)
            .status()
            .ok()?;
        status.success().then_some(out)
    }

    /// Clicks with silence between them are this method's best case, so this
    /// only proves the plumbing (FFmpeg report, parsing, folding), never
    /// accuracy on real music. `measure_accuracy` is the real measurement.
    #[tokio::test]
    async fn click_tracks_read_back_near_their_tempo() {
        let dir = tempfile::tempdir().unwrap();
        for target in [90.0_f64, 120.0, 150.0] {
            let Some(path) = click_track(dir.path(), target) else {
                eprintln!("ffmpeg not available; click-track test skipped");
                return;
            };
            let got = detect_bpm(&path, None).await;
            let got = got.unwrap_or_else(|| panic!("no answer for {target} BPM click track"));
            assert!(
                (got - target).abs() <= 2.0,
                "click track at {target} read back as {got}"
            );
        }
    }

    /// The accuracy measurement (D-132). Not run in CI: set `MEEDYA_BPM_CSV`
    /// to a file of `path,true_bpm` lines (about twenty tracks you own, 70-180
    /// BPM, with a few near 60 and 200) and run
    /// `cargo test measure_accuracy -- --ignored --nocapture`.
    /// A track passes within 2 BPM or 2 % (whichever is larger); half or double
    /// the true tempo is a fail. No music is committed.
    #[tokio::test]
    #[ignore = "needs real tracks: set MEEDYA_BPM_CSV"]
    async fn measure_accuracy() {
        let csv_path = std::env::var("MEEDYA_BPM_CSV").expect("set MEEDYA_BPM_CSV");
        let csv = std::fs::read_to_string(&csv_path).expect("cannot read the CSV");
        let (mut pass, mut wrong, mut none, mut total) = (0, 0, 0, 0);
        println!(
            "{:<50} {:>8} {:>8} {:>8}  result",
            "track", "true", "guess", "error"
        );
        for line in csv.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let Some((path, truth)) = line.rsplit_once(',') else {
                continue;
            };
            let Ok(truth) = truth.trim().parse::<f64>() else {
                continue;
            };
            total += 1;
            let name = Path::new(path.trim())
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            match detect_bpm(Path::new(path.trim()), None).await {
                None => {
                    none += 1;
                    println!("{name:<50} {truth:>8.1} {:>8} {:>8}  no answer", "-", "-");
                }
                Some(g) => {
                    let ok = (g - truth).abs() <= (2.0_f64).max(truth * 0.02);
                    let octave =
                        ((g * 2.0 - truth).abs() <= 4.0) || ((g / 2.0 - truth).abs() <= 4.0);
                    if ok {
                        pass += 1;
                    } else {
                        wrong += 1;
                    }
                    println!(
                        "{name:<50} {truth:>8.1} {g:>8.1} {:>8.1}  {}",
                        g - truth,
                        if ok {
                            "pass"
                        } else if octave {
                            "WRONG (half/double)"
                        } else {
                            "WRONG"
                        }
                    );
                }
            }
        }
        println!("\n{pass} of {total} pass, {wrong} confidently wrong, {none} no answer");
        println!("Band: connect only if at least 17 of 20 pass and at most 1 is wrong.");
    }
}
