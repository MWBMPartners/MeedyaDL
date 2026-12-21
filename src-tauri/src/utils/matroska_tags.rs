// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Saving loudness values into Matroska files (MKV and MKA) (#329, D-130, D-135).
// ===============================================================================
//
// The shared tag library cannot write Matroska tags, so a Matroska file is
// rewritten by FFmpeg, copying every track as it is and adding the loudness
// values as file-level tags. FFmpeg does not copy a file made by another
// program without loss (an attached picture can become a video track, a
// language such as `en-GB` is cut to `eng`, chapter details and the time
// scale change), so a file is rewritten ONLY when FFmpeg itself made it
// (its writing program name starts with "Lavf"). Any other file is left as it
// is, with a plain warning (D-135).
//
// This module holds the parts that need no app and no file of the person's:
// reading the writing program's name, the FFmpeg command, running a tool with
// a time limit and a cancel flag, and the two comparisons that decide whether
// the new copy may replace the file. `utils/tag_save.rs` does the saving.

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

/// How long one FFmpeg rewrite may take before it is stopped.
pub const REWRITE_LIMIT: Duration = Duration::from_secs(10 * 60);

/// How many bytes at the start of a file are read to find the writing program.
pub const HEAD_BYTES: usize = 1024 * 1024;

/// Whether `path` names a Matroska file (MKV or MKA), whatever the letter case.
pub fn is_matroska(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mkv") || e.eq_ignore_ascii_case("mka"))
}

/// Why a Matroska file was not rewritten. Each one has a plain sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Made by a program other than FFmpeg (or the program cannot be read).
    NotMadeByFfmpeg,
    /// The sound or picture would not have stayed exactly the same.
    NotIdentical,
    /// The new copy lost a track, chapter or detail.
    LostDetails,
    /// FFmpeg is not installed.
    NoFfmpeg,
    /// FFmpeg did not finish in time.
    TooSlow,
    /// A value to write is not one of the five loudness tags.
    NotLoudness,
    /// The drive ran out of room.
    NoSpace,
    /// Stopped by the app.
    Cancelled,
    /// Anything else, in words already fit for the person.
    Other(String),
}

impl Refused {
    /// The plain reason, to follow "was not saved and was left unchanged: ".
    pub fn reason(&self) -> String {
        match self {
            Self::NotMadeByFfmpeg => "it was made by a program other than FFmpeg, and \
                 rewriting it could lose some of its details"
                .into(),
            Self::NotIdentical => "its sound or picture would not have stayed exactly the \
                 same, so the change was not kept"
                .into(),
            Self::LostDetails => {
                "the new copy did not keep all of its tracks, chapters or details".into()
            }
            Self::NoFfmpeg => "FFmpeg is not installed, so it could not be changed safely".into(),
            Self::TooSlow => "FFmpeg did not finish in time".into(),
            Self::NotLoudness => "only loudness values can be saved into this kind of file".into(),
            Self::NoSpace => "there was not enough room for a full new copy".into(),
            Self::Cancelled => "saving was stopped".into(),
            Self::Other(text) => text.clone(),
        }
    }
}

// ------------------------------------------------------------
// Reading the writing program's name
// ------------------------------------------------------------

const ID_EBML: u32 = 0x1A45_DFA3;
const ID_DOCTYPE: u32 = 0x4282;
const ID_SEGMENT: u32 = 0x1853_8067;
const ID_INFO: u32 = 0x1549_A966;
const ID_MUXING_APP: u32 = 0x4D80;

/// One element header: its id, where its data starts and where it ends
/// (`None` when the size is "unknown", meaning it runs to the end).
struct Header {
    id: u32,
    start: usize,
    end: Option<usize>,
}

fn header_at(bytes: &[u8], at: usize) -> Option<Header> {
    let first = *bytes.get(at)?;
    let id_len = first.leading_zeros() as usize + 1;
    if id_len > 4 {
        return None;
    }
    let mut id: u32 = 0;
    for i in 0..id_len {
        id = (id << 8) | u32::from(*bytes.get(at + i)?);
    }
    let size_at = at + id_len;
    let size_first = *bytes.get(size_at)?;
    let size_len = size_first.leading_zeros() as usize + 1;
    if size_len > 8 {
        return None;
    }
    let mut size: u64 = u64::from(size_first) & ((1u64 << (8 - size_len)) - 1);
    let mut all_ones = size == (1u64 << (8 - size_len)) - 1;
    for i in 1..size_len {
        let b = *bytes.get(size_at + i)?;
        if b != 0xFF {
            all_ones = false;
        }
        size = (size << 8) | u64::from(b);
    }
    let start = size_at + size_len;
    let end = if all_ones {
        None
    } else {
        Some(start.saturating_add(usize::try_from(size).ok()?))
    };
    Some(Header { id, start, end })
}

/// The name of the program that wrote a Matroska file (its `MuxingApp`),
/// read from the first bytes of the file. `None` when the file is not
/// Matroska (a WebM file is refused too) or the name cannot be found.
pub fn muxing_app(bytes: &[u8]) -> Option<String> {
    // The header at the start must be an EBML header saying "matroska".
    let ebml = header_at(bytes, 0)?;
    if ebml.id != ID_EBML {
        return None;
    }
    let ebml_end = ebml.end?.min(bytes.len());
    let mut at = ebml.start;
    let mut doc_type = None;
    while at < ebml_end {
        let h = header_at(bytes, at)?;
        let end = h.end?.min(bytes.len());
        if h.id == ID_DOCTYPE {
            doc_type = bytes.get(h.start..end).map(<[u8]>::to_vec);
        }
        at = end;
    }
    if doc_type.as_deref() != Some(b"matroska") {
        return None;
    }
    // Then the Segment, and in it the Info element.
    let segment = header_at(bytes, ebml_end)?;
    if segment.id != ID_SEGMENT {
        return None;
    }
    let seg_end = segment.end.unwrap_or(bytes.len()).min(bytes.len());
    let mut at = segment.start;
    while at < seg_end {
        let h = header_at(bytes, at)?;
        let end = h.end.unwrap_or(bytes.len()).min(bytes.len());
        if h.id == ID_INFO {
            let mut inner = h.start;
            while inner < end {
                let c = header_at(bytes, inner)?;
                let c_end = c.end.unwrap_or(end).min(end);
                if c.id == ID_MUXING_APP {
                    let raw = bytes.get(c.start..c_end)?;
                    let text = String::from_utf8_lossy(raw);
                    return Some(text.trim_end_matches('\0').to_string());
                }
                inner = c_end;
            }
            return None;
        }
        at = end;
    }
    None
}

/// Whether FFmpeg made the file: its writing program name starts with "Lavf".
pub fn made_by_ffmpeg(bytes: &[u8]) -> bool {
    muxing_app(bytes).is_some_and(|app| app.starts_with("Lavf"))
}

// ------------------------------------------------------------
// The FFmpeg command
// ------------------------------------------------------------

/// The FFmpeg arguments that copy `input` to `output` as it is, adding the
/// given file-level tags. Both paths get a `file:` prefix so a name that
/// looks like an option or a web address is only ever read as a file.
pub fn rewrite_args(input: &Path, output: &Path, tags: &[(String, String)]) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "-v",
        "error",
        "-nostdin",
        "-protocol_whitelist",
        "file",
        "-i",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    args.push(prefixed(input));
    for flag in [
        "-map",
        "0",
        "-map_metadata",
        "0",
        "-map_chapters",
        "0",
        "-c",
        "copy",
    ] {
        args.push(flag.into());
    }
    for (name, value) in tags {
        args.push("-metadata".into());
        args.push(format!("{name}={value}").into());
    }
    for flag in ["-f", "matroska", "-n"] {
        args.push(flag.into());
    }
    args.push(prefixed(output));
    args
}

fn prefixed(path: &Path) -> OsString {
    let mut text = OsString::from("file:");
    text.push(path.as_os_str());
    text
}

/// The arguments that list every packet of `file` with its SHA-256.
pub fn framehash_args(file: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "-v",
        "error",
        "-nostdin",
        "-protocol_whitelist",
        "file",
        "-i",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    args.push(prefixed(file));
    for flag in [
        "-map",
        "0",
        "-c",
        "copy",
        "-f",
        "framehash",
        "-hash",
        "sha256",
        "-",
    ] {
        args.push(flag.into());
    }
    args
}

/// The arguments that describe the file's streams, chapters and tags as JSON.
pub fn probe_args(file: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-show_data_hash",
        "SHA256",
        "-show_format",
        "-show_streams",
        "-show_chapters",
        "-of",
        "json",
        "-i",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    args.push(prefixed(file));
    args
}

// ------------------------------------------------------------
// Running a tool
// ------------------------------------------------------------

/// What a finished tool said.
#[derive(Debug)]
pub struct ToolOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `program` with `args`, stopping it when `cancel` is set or `limit`
/// passes.
pub fn run_tool(
    program: &Path,
    args: &[OsString],
    cancel: Option<&AtomicBool>,
    limit: Duration,
) -> Result<ToolOutput, Refused> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // no console window
    }
    let mut child = command.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Refused::NoFfmpeg
        } else {
            Refused::Other(format!("FFmpeg could not be started: {e}"))
        }
    })?;
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(o) = out.as_mut() {
            let _ = std::io::Read::read_to_end(o, &mut text);
        }
        text
    });
    let err_thread = std::thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(e) = err.as_mut() {
            let _ = std::io::Read::read_to_end(e, &mut text);
        }
        text
    });
    let began = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {}
            Err(e) => break Err(Refused::Other(format!("FFmpeg could not be watched: {e}"))),
        }
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            let _ = child.kill();
            let _ = child.wait();
            break Err(Refused::Cancelled);
        }
        if began.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            break Err(Refused::TooSlow);
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    let status = status?;
    Ok(ToolOutput {
        success: status.success(),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
}

/// Whether FFmpeg's error text says the drive is full.
pub fn says_no_space(stderr: &str) -> bool {
    stderr.contains("No space left on device")
}

// ------------------------------------------------------------
// The two comparisons
// ------------------------------------------------------------

/// A packet listing with two things set aside: the line naming the program
/// that made it, and the duration of each stream's LAST packet. A Matroska
/// file does not store that duration; a reader works it out from the length of
/// the whole file, and the new tags change that length by a tick (checked with
/// FFmpeg 9.1). Everything else must be the same: each packet's stream,
/// times, size and SHA-256, and each stream's time base and codec data.
pub fn normalise_listing(listing: &str) -> String {
    let mut lines: Vec<String> = listing
        .lines()
        .map(|l| l.trim_end().to_string())
        .filter(|l| !l.is_empty() && !l.starts_with("#software"))
        .collect();
    let mut last: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for (i, line) in lines.iter().enumerate() {
        if !line.starts_with('#') {
            if let Some((stream, _)) = line.split_once(',') {
                last.insert(stream.trim().to_string(), i);
            }
        }
    }
    for i in last.into_values() {
        let fields: Vec<&str> = lines[i].split(',').collect();
        if fields.len() >= 6 {
            let mut changed: Vec<String> = fields.iter().map(|f| f.trim().to_string()).collect();
            changed[3] = "~".into();
            lines[i] = changed.join(", ");
        }
    }
    lines.join("\n")
}

/// Whether two packet listings are the same apart from the program name.
pub fn listings_match(before: &str, after: &str) -> bool {
    normalise_listing(before) == normalise_listing(after)
}

/// The five loudness tag names, in upper case.
pub const LOUDNESS_NAMES: [&str; 5] = [
    "REPLAYGAIN_TRACK_GAIN",
    "REPLAYGAIN_TRACK_PEAK",
    "REPLAYGAIN_ALBUM_GAIN",
    "REPLAYGAIN_ALBUM_PEAK",
    "REPLAYGAIN_REFERENCE_LOUDNESS",
];

fn kept_tag(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    !(up == "ENCODER" || up.starts_with("DURATION"))
}

fn tags_of(value: &Value, skip_loudness: bool) -> Value {
    let mut map = Map::new();
    if let Some(tags) = value.get("tags").and_then(Value::as_object) {
        for (name, v) in tags {
            let up = name.to_ascii_uppercase();
            if !kept_tag(name) || (skip_loudness && LOUDNESS_NAMES.contains(&up.as_str())) {
                continue;
            }
            map.insert(up, v.clone());
        }
    }
    Value::Object(map)
}

/// The parts of ffprobe's JSON that must not change: per stream, its kind,
/// codec, parameters, flags, codec-data hash and tags (except `DURATION` and
/// `ENCODER`); the chapters with their titles; and the file's tags (except
/// `ENCODER` and the five loudness tags).
pub fn projection(probe: &Value) -> Value {
    const STREAM_KEYS: [&str; 15] = [
        "codec_type",
        "codec_name",
        "profile",
        "width",
        "height",
        "pix_fmt",
        "sample_fmt",
        "sample_rate",
        "channels",
        "channel_layout",
        "bits_per_raw_sample",
        "field_order",
        "disposition",
        "extradata_hash",
        "time_base",
    ];
    let streams: Vec<Value> = probe
        .get("streams")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|s| {
                    let mut m = Map::new();
                    for key in STREAM_KEYS {
                        if let Some(v) = s.get(key) {
                            m.insert(key.into(), v.clone());
                        }
                    }
                    m.insert("tags".into(), tags_of(s, false));
                    Value::Object(m)
                })
                .collect()
        })
        .unwrap_or_default();
    let chapters: Vec<Value> = probe
        .get("chapters")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|c| {
                    let mut m = Map::new();
                    for key in ["start", "end", "time_base"] {
                        if let Some(v) = c.get(key) {
                            m.insert(key.into(), v.clone());
                        }
                    }
                    m.insert("tags".into(), tags_of(c, false));
                    Value::Object(m)
                })
                .collect()
        })
        .unwrap_or_default();
    let format = probe.get("format").cloned().unwrap_or(Value::Null);
    let mut out = Map::new();
    out.insert("streams".into(), Value::Array(streams));
    out.insert("chapters".into(), Value::Array(chapters));
    out.insert("file_tags".into(), tags_of(&format, true));
    Value::Object(out)
}

/// The five loudness values a probe shows, by upper-case name.
fn loudness_of(probe: &Value) -> Map<String, Value> {
    let mut map = Map::new();
    if let Some(tags) = probe
        .get("format")
        .and_then(|f| f.get("tags"))
        .and_then(Value::as_object)
    {
        for (name, v) in tags {
            let up = name.to_ascii_uppercase();
            if LOUDNESS_NAMES.contains(&up.as_str()) {
                map.insert(up, v.clone());
            }
        }
    }
    map
}

/// Judges the probe of the original against the probe of the new copy:
/// everything kept as it was, and the copy holding exactly the values asked
/// for.
pub fn compare_probes(
    before: &Value,
    after: &Value,
    expected: &[(String, String)],
) -> Result<(), Refused> {
    if projection(before) != projection(after) {
        return Err(Refused::LostDetails);
    }
    let found = loudness_of(after);
    for (name, value) in expected {
        let up = name.to_ascii_uppercase();
        if found.get(&up).and_then(Value::as_str) != Some(value.as_str()) {
            return Err(Refused::LostDetails);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// An EBML element with a one-byte size (data under 127 bytes).
    fn el(id: &[u8], data: &[u8]) -> Vec<u8> {
        let mut v = id.to_vec();
        v.push(0x80 | data.len() as u8);
        v.extend_from_slice(data);
        v
    }

    fn file(doc_type: &[u8], app: Option<&[u8]>, unknown_segment: bool) -> Vec<u8> {
        let mut out = el(&[0x1A, 0x45, 0xDF, 0xA3], &el(&[0x42, 0x82], doc_type));
        let mut info = el(&[0x2A, 0xD7, 0xB1], &[0x0F, 0x42, 0x40]);
        if let Some(app) = app {
            info.extend(el(&[0x4D, 0x80], app));
        }
        let mut segment_body = el(&[0xEC], &[0, 0, 0]); // a Void first
        segment_body.extend(el(&[0x15, 0x49, 0xA9, 0x66], &info));
        out.extend([0x18, 0x53, 0x80, 0x67]);
        if unknown_segment {
            out.push(0xFF);
        } else {
            out.push(0x40);
            out.push(segment_body.len() as u8);
        }
        out.extend(segment_body);
        out
    }

    #[test]
    fn finds_the_name_of_an_ffmpeg_file() {
        let bytes = file(b"matroska", Some(b"Lavf63.16.100"), false);
        assert_eq!(muxing_app(&bytes).as_deref(), Some("Lavf63.16.100"));
        assert!(made_by_ffmpeg(&bytes));
    }

    #[test]
    fn an_unknown_size_segment_is_read() {
        let bytes = file(b"matroska", Some(b"Lavf62.0.0"), true);
        assert!(made_by_ffmpeg(&bytes));
    }

    #[test]
    fn a_file_from_another_program_is_not_ffmpeg() {
        let bytes = file(
            b"matroska",
            Some(b"libebml v1.4.5 + libmatroska v1.7.1"),
            false,
        );
        assert!(!made_by_ffmpeg(&bytes));
        assert_eq!(
            muxing_app(&bytes).as_deref(),
            Some("libebml v1.4.5 + libmatroska v1.7.1")
        );
    }

    #[test]
    fn webm_truncated_and_nameless_files_are_refused() {
        assert!(!made_by_ffmpeg(&file(
            b"webm",
            Some(b"Lavf63.16.100"),
            false
        )));
        assert!(!made_by_ffmpeg(&file(b"matroska", None, false)));
        let whole = file(b"matroska", Some(b"Lavf63.16.100"), false);
        assert!(!made_by_ffmpeg(&whole[..20]));
        assert!(!made_by_ffmpeg(&[]));
        assert!(!made_by_ffmpeg(b"RIFF....WAVE"));
    }

    #[test]
    fn matroska_names_are_recognised_by_extension() {
        for yes in ["a.mkv", "a.MKA", "a.Mkv"] {
            assert!(is_matroska(Path::new(yes)), "{yes}");
        }
        for no in ["a.webm", "a.ogv", "a.m4a", "a"] {
            assert!(!is_matroska(Path::new(no)), "{no}");
        }
    }

    #[test]
    fn the_rewrite_copies_everything_and_adds_only_the_tags() {
        let args = rewrite_args(
            Path::new("/m/in.mkv"),
            Path::new("/t/out.mkv"),
            &[("REPLAYGAIN_TRACK_GAIN".into(), "-4.20 dB".into())],
        );
        let text: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(text.contains(&"file:/m/in.mkv".to_string()));
        assert!(text.contains(&"file:/t/out.mkv".to_string()));
        assert!(text.windows(2).any(|w| w == ["-map_metadata", "0"]));
        assert!(text.windows(2).any(|w| w == ["-c", "copy"]));
        assert!(text.contains(&"REPLAYGAIN_TRACK_GAIN=-4.20 dB".to_string()));
        assert!(text.contains(&"-n".to_string()));
    }

    #[test]
    fn only_the_software_line_is_ignored_in_a_listing() {
        let a = "#format: frame checksums\n#software: Lavf63\n0, 0, 0, 1, 4, abc\n";
        let b = "#format: frame checksums\n#software: Lavf64\n0, 0, 0, 1, 4, abc\n";
        assert!(listings_match(a, b));
        let c = "#format: frame checksums\n#software: Lavf63\n0, 0, 0, 1, 4, abd\n";
        assert!(!listings_match(a, c));
        let d = "#format: frame checksums\n#software: Lavf63\n#tb 0: 1/1000\n0, 0, 0, 1, 4, abc\n";
        assert!(!listings_match(a, d));
    }

    #[test]
    fn only_the_last_packets_duration_may_differ() {
        let head = "#tb 0: 1/1000\n0, 0, 0, 20, 4, aa\n";
        let a = format!("{head}0, 20, 20, 2, 4, bb\n");
        let b = format!("{head}0, 20, 20, 1, 4, bb\n");
        assert!(listings_match(&a, &b));
        // a middle packet's duration, a size or a hash still counts
        let c = "0, 0, 0, 20, 4, aa\n0, 20, 20, 2, 4, bb\n";
        let d = "0, 0, 0, 19, 4, aa\n0, 20, 20, 2, 4, bb\n";
        let e = "0, 0, 0, 20, 4, aa\n0, 20, 20, 2, 5, bb\n";
        assert!(!listings_match(c, d));
        assert!(!listings_match(c, e));
        // a stream's last packet is judged per stream
        let f = "0, 0, 0, 20, 4, aa\n1, 0, 0, 5, 4, cc\n";
        let g = "0, 0, 0, 20, 4, aa\n1, 0, 0, 6, 4, cc\n";
        assert!(listings_match(f, g));
    }

    fn probe(extra_file_tag: Option<(&str, &str)>, lang: &str, chapters: usize) -> Value {
        let mut tags = json!({"ENCODER": "Lavf63", "title": "T"});
        if let Some((k, v)) = extra_file_tag {
            tags[k] = json!(v);
        }
        json!({
            "streams": [{
                "codec_type": "audio", "codec_name": "flac", "sample_rate": "44100",
                "disposition": {"default": 1}, "extradata_hash": "SHA256:aa",
                "tags": {"language": lang, "DURATION": "00:00:01.0", "ENCODER": "x"}
            }],
            "chapters": (0..chapters).map(|i| json!({"start": i, "end": i + 1,
                "tags": {"title": format!("c{i}")}})).collect::<Vec<_>>(),
            "format": {"tags": tags}
        })
    }

    #[test]
    fn the_projection_allows_exactly_the_listed_differences() {
        let before = probe(None, "en-GB", 2);
        let mut after = probe(Some(("REPLAYGAIN_TRACK_GAIN", "-4.20 dB")), "en-GB", 2);
        after["format"]["tags"]["ENCODER"] = json!("Lavf64");
        after["streams"][0]["tags"]["DURATION"] = json!("00:00:02.0");
        let expected = [("REPLAYGAIN_TRACK_GAIN".to_string(), "-4.20 dB".to_string())];
        assert_eq!(compare_probes(&before, &after, &expected), Ok(()));
    }

    #[test]
    fn a_lost_language_chapter_or_value_is_caught() {
        let expected = [("REPLAYGAIN_TRACK_GAIN".to_string(), "-4.20 dB".to_string())];
        let before = probe(None, "en-GB", 2);
        let good = probe(Some(("REPLAYGAIN_TRACK_GAIN", "-4.20 dB")), "en-GB", 2);
        let lang = probe(Some(("REPLAYGAIN_TRACK_GAIN", "-4.20 dB")), "eng", 2);
        let chap = probe(Some(("REPLAYGAIN_TRACK_GAIN", "-4.20 dB")), "en-GB", 1);
        let wrong = probe(Some(("REPLAYGAIN_TRACK_GAIN", "-9.00 dB")), "en-GB", 2);
        let none = probe(None, "en-GB", 2);
        assert!(compare_probes(&before, &good, &expected).is_ok());
        for bad in [lang, chap, wrong, none] {
            assert_eq!(
                compare_probes(&before, &bad, &expected),
                Err(Refused::LostDetails)
            );
        }
    }

    #[test]
    fn every_refusal_has_a_plain_reason() {
        for r in [
            Refused::NotMadeByFfmpeg,
            Refused::NotIdentical,
            Refused::LostDetails,
            Refused::NoFfmpeg,
            Refused::TooSlow,
            Refused::NotLoudness,
            Refused::NoSpace,
            Refused::Cancelled,
        ] {
            assert!(!r.reason().is_empty());
        }
        assert!(Refused::NotMadeByFfmpeg
            .reason()
            .contains("program other than FFmpeg"));
    }

    #[test]
    fn a_missing_program_is_reported_as_no_ffmpeg() {
        let result = run_tool(
            Path::new("/no/such/ffmpeg-for-test"),
            &[],
            None,
            Duration::from_secs(5),
        );
        assert_eq!(result.unwrap_err(), Refused::NoFfmpeg);
    }

    #[test]
    fn a_full_drive_is_recognised() {
        assert!(says_no_space("av_write_frame(): No space left on device"));
        assert!(!says_no_space("Invalid data"));
    }
}
