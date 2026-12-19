// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// GAMDL CLI option models.
// This module defines typed Rust representations of every command-line
// option supported by GAMDL. These types ensure type safety when
// constructing CLI commands and are shared with the frontend via
// serialization for the settings and download option UIs.
//
// ## Architecture
//
// The types in this module serve three roles:
// 1. **Settings persistence** -- serialized to/from JSON via serde for
//    the `AppSettings` struct in `settings.rs`.
// 2. **Frontend communication** -- exposed over the Tauri IPC bridge so
//    the React UI can present dropdowns/options with correct values.
// 3. **CLI argument generation** -- the `to_cli_args()` method on
//    `GamdlOptions` converts typed Rust values into the exact strings
//    that the `gamdl` Python CLI expects on the command line.
//
// ## References
//
// - GAMDL CLI source and docs: <https://github.com/glomatico/gamdl>
// - serde derive macros: <https://docs.rs/serde/latest/serde/>
// - serde rename_all attribute: <https://serde.rs/container-attrs.html#rename_all>

use serde::{Deserialize, Serialize};

use super::settings::DrmBackend;

/// All audio codec options supported by GAMDL's `--song-codec` flag.
///
/// These codecs correspond to the stream types available on Apple Music.
/// Listed in the order recommended for the default fallback chain (highest
/// quality first). The fallback chain is configured in `AppSettings::music_fallback_chain`
/// (see `settings.rs`) and controls automatic retry with a lower-quality codec
/// when the preferred one is unavailable for a given track.
///
/// ## Codec categories
///
/// | Category      | Variants                                             | Typical use case                |
/// |---------------|------------------------------------------------------|---------------------------------|
/// | Lossless      | `Alac`                                               | Audiophiles, archival           |
/// | Spatial/Atmos | `Atmos`, `Ac3`                                       | Surround sound systems          |
/// | AAC (standard)| `Aac`, `AacLegacy`, `AacBinaural`                    | General listening                |
/// | AAC-HE        | `AacHe`, `AacHeLegacy`, `AacHeBinaural`, etc.        | Low bandwidth / experimental    |
///
/// ## Serialization
///
/// `#[serde(rename_all = "kebab-case")]` means `AacBinaural` serializes to
/// `"aac-binaural"` in JSON -- matching both the GAMDL CLI flag values and
/// the frontend's expectation. See <https://serde.rs/container-attrs.html#rename_all>.
///
/// ## Reference
///
/// - GAMDL `--song-codec` flag: <https://github.com/glomatico/gamdl#usage>
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SongCodec {
    /// Apple Lossless Audio Codec (ALAC) -- the highest-quality option.
    /// Delivers up to 24-bit/192 kHz lossless audio. Files are larger but
    /// bit-perfect. Requires Apple Music lossless tier. This is the default
    /// codec in `AppSettings` because the project brief prioritises quality.
    Alac,

    /// Dolby Atmos spatial audio stream. Produces immersive multi-channel
    /// audio encoded with Dolby's object-based format. Note: reliable access
    /// typically requires the wrapper authentication pathway
    /// (`GamdlOptions::use_wrapper`).
    Atmos,

    /// Dolby Digital (AC-3) codec. A legacy surround-sound format that is
    /// widely supported by home theatre receivers. Lower quality than Atmos
    /// but broader hardware compatibility.
    Ac3,

    /// AAC at 256 kbps with Apple's binaural spatial processing applied.
    /// Simulates surround sound over standard stereo headphones using
    /// head-related transfer functions (HRTF).
    AacBinaural,

    /// Standard AAC (Advanced Audio Coding) at 256 kbps, sampled at up to
    /// 48 kHz. This is the default lossy codec Apple Music uses for streaming
    /// and is a good balance of quality and file size.
    Aac,

    /// Legacy AAC at 256 kbps, capped at 44.1 kHz sample rate. Provided
    /// for maximum compatibility with older devices and players that do
    /// not support 48 kHz AAC.
    AacLegacy,

    /// AAC High Efficiency (HE-AAC) legacy variant at 64 kbps / 44.1 kHz.
    /// Uses Spectral Band Replication (SBR) to achieve acceptable quality
    /// at very low bitrates. Primarily useful for bandwidth-constrained use.
    AacHeLegacy,

    /// AAC-HE (High Efficiency) -- experimental variant. Not widely tested;
    /// may not be available for all tracks. Use with caution.
    AacHe,

    /// AAC downmix variant (experimental). Folds surround channels down
    /// to stereo. Useful when the source is multi-channel but the listener
    /// only has stereo playback.
    AacDownmix,

    /// AAC-HE with binaural spatial processing (experimental). Combines
    /// the low-bitrate HE-AAC codec with Apple's HRTF binaural rendering.
    AacHeBinaural,

    /// AAC-HE downmix variant (experimental). Combines HE-AAC encoding
    /// with a stereo downmix of multi-channel sources.
    AacHeDownmix,
}

impl SongCodec {
    /// Converts the enum variant to the exact CLI string that the GAMDL
    /// Python CLI expects as the argument to `--song-codec`.
    ///
    /// These strings are defined in GAMDL's source at
    /// <https://github.com/glomatico/gamdl> and must be kept in sync
    /// whenever GAMDL adds or renames codec identifiers.
    ///
    /// Note: although serde's `rename_all = "kebab-case"` produces
    /// identical strings for JSON serialization, we maintain an explicit
    /// mapping here so that CLI generation is decoupled from serde config.
    #[must_use]
    pub const fn to_cli_string(&self) -> &str {
        match self {
            Self::Alac => "alac",
            Self::Atmos => "atmos",
            Self::Ac3 => "ac3",
            Self::AacBinaural => "aac-binaural",
            Self::Aac => "aac",
            Self::AacLegacy => "aac-legacy",
            Self::AacHeLegacy => "aac-he-legacy",
            Self::AacHe => "aac-he",
            Self::AacDownmix => "aac-downmix",
            Self::AacHeBinaural => "aac-he-binaural",
            Self::AacHeDownmix => "aac-he-downmix",
        }
    }

    /// Parse a CLI string (e.g., `"atmos"`, `"aac-binaural"`) back into a
    /// `SongCodec` variant. Returns `None` for unrecognized strings.
    /// Inverse of `to_cli_string()`.
    ///
    /// **GAMDL v3.6 (#853):** accepts both the pre-3.6 strings
    /// (`aac-legacy`, `aac-he-legacy`) AND the v3.6+ renames
    /// (`aac-web`, `aac-he-web`) — they describe the same underlying
    /// codec on different upstream releases. This lets us round-trip
    /// settings files saved by either version.
    #[must_use]
    pub fn from_cli_string(s: &str) -> Option<Self> {
        match s {
            "alac" => Some(Self::Alac),
            "atmos" => Some(Self::Atmos),
            "ac3" => Some(Self::Ac3),
            "aac-binaural" => Some(Self::AacBinaural),
            "aac" => Some(Self::Aac),
            // GAMDL <3.6 names + >=3.6 renames map to the same Rust variant.
            "aac-legacy" | "aac-web" => Some(Self::AacLegacy),
            "aac-he-legacy" | "aac-he-web" => Some(Self::AacHeLegacy),
            "aac-he" => Some(Self::AacHe),
            "aac-downmix" => Some(Self::AacDownmix),
            "aac-he-binaural" => Some(Self::AacHeBinaural),
            "aac-he-downmix" => Some(Self::AacHeDownmix),
            _ => None,
        }
    }

    /// Capability-aware CLI string (#853).
    ///
    /// Identical to [`Self::to_cli_string`] for every codec **except**
    /// `AacLegacy` / `AacHeLegacy`, which GAMDL v3.6 renamed to
    /// `aac-web` / `aac-he-web`. On runtimes ≥ v3.6 this returns the
    /// new name; on older runtimes (and when the version cache hasn't
    /// been populated yet — `gamdl_capabilities::supports` returns
    /// `false` in that case) it returns the historical name.
    ///
    /// Use this at every CLI / INI emission site that hands a codec
    /// identifier to GAMDL. `to_cli_string()` stays `const fn` for
    /// display, history, tag-writing, and other non-runtime
    /// consumers.
    #[must_use]
    pub fn to_runtime_cli_string(&self) -> &'static str {
        use crate::services::gamdl_capabilities::{supports, GamdlFeature};
        // List each variant explicitly so we return `&'static str` (all
        // arms are string literals). Borrowing the result of
        // `to_cli_string(&self)` would only give us `&'a str` tied to
        // `self`'s lifetime, which doesn't satisfy callers that need
        // `&'static`.
        match self {
            Self::Alac => "alac",
            Self::Atmos => "atmos",
            Self::Ac3 => "ac3",
            Self::AacBinaural => "aac-binaural",
            Self::Aac => "aac",
            Self::AacLegacy if supports(GamdlFeature::AacWebCodecRename) => "aac-web",
            Self::AacLegacy => "aac-legacy",
            Self::AacHeLegacy if supports(GamdlFeature::AacWebCodecRename) => "aac-he-web",
            Self::AacHeLegacy => "aac-he-legacy",
            Self::AacHe => "aac-he",
            Self::AacDownmix => "aac-downmix",
            Self::AacHeBinaural => "aac-he-binaural",
            Self::AacHeDownmix => "aac-he-downmix",
        }
    }

    /// Returns `true` if this codec requires wrapper authentication for
    /// reliable per-track availability queries on GAMDL older than 3.8 (and
    /// on an unknown version). Before 3.8, GAMDL treats lossless (ALAC),
    /// Atmos (E-AC-3 JOC) and Dolby Digital (AC-3) alike: all three use
    /// endpoints that don't properly fall back per-track without wrapper
    /// auth (GAMDL 3.0 to 3.5.2 document them as wrapper-required, 3.7.4 as
    /// wrapper-recommended). When these codecs lead a native priority chain
    /// (`--song-codec-priority`) and wrapper is not enabled, GAMDL may skip
    /// tracks instead of trying later codecs. From 3.8 only ALAC still
    /// needs it; see [`Self::is_wrapper_dependent_runtime`].
    ///
    /// Used by the gap-fill mechanism in `download_queue.rs` to build a
    /// fallback chain that excludes these codecs for skipped tracks.
    #[must_use]
    pub const fn is_wrapper_dependent(&self) -> bool {
        matches!(self, Self::Alac | Self::Atmos | Self::Ac3)
    }

    /// Runtime (GAMDL-version-aware) counterpart to [`Self::is_wrapper_dependent`]
    /// (#963, #1002).
    ///
    /// GAMDL v3.8's new `/v1/play/assets` endpoint (upstream `a7d141b7`)
    /// made every non-web codec **except ALAC** downloadable without
    /// wrapper authentication. On a detected `>= 3.8` install
    /// (`GamdlFeature::AssetsApiUnlocksLossyCodecs`) only [`Self::Alac`]
    /// is still wrapper-dependent; on every other detected version
    /// (including an unprobed / unknown one) this falls back to the
    /// conservative, version-agnostic [`Self::is_wrapper_dependent`]
    /// predicate — `Alac`, `Atmos` and `Ac3`.
    ///
    /// Used by `download_queue::build_gapfill_priority_chain()` so a
    /// wrapper-less gap-fill retry doesn't pre-emptively strip Atmos/AC3
    /// out of the chain on 3.8+, where they now succeed.
    ///
    /// On GAMDL 5 (`GamdlFeature::AppleAccountSignIn`) there is no wrapper,
    /// so no codec depends on one.
    ///
    /// Deliberately does **not** change [`Self::display_name`] — the
    /// `(Experimental)` labels stay unconditional across every GAMDL
    /// version (maintainer decision, #965). Version-aware prose belongs
    /// in the frontend via the `useGamdlCapabilities` hook, not here.
    #[must_use]
    pub fn is_wrapper_dependent_runtime(&self) -> bool {
        use crate::services::gamdl_capabilities::{supports, GamdlFeature};
        if supports(GamdlFeature::AppleAccountSignIn) {
            false
        } else if supports(GamdlFeature::AssetsApiUnlocksLossyCodecs) {
            matches!(self, Self::Alac)
        } else {
            self.is_wrapper_dependent()
        }
    }

    /// Returns the Apple Music `audioTraits` value that must be present
    /// on a track for this codec to be downloadable. Used by the
    /// companion planner (#504) to skip tiers whose codec the API has
    /// already told us isn't offered for the track, instead of letting
    /// GAMDL crash with `NoneType.audio_track`.
    ///
    /// Returns `None` for codecs that are derived from another stream
    /// (binaural / downmix / HE variants) — those are computed on top
    /// of whatever the track *does* have, so they can't be filtered
    /// purely from `audioTraits` and we still hand them to GAMDL.
    ///
    /// Mapping derived from Apple Music API field values observed on
    /// catalog responses for tracks across the codec matrix.
    #[must_use]
    pub const fn required_audio_trait(&self) -> Option<&'static str> {
        match self {
            Self::Alac => Some("lossless"),
            Self::Atmos => Some("atmos"),
            Self::Ac3 => Some("dolby-digital"),
            Self::Aac | Self::AacLegacy => Some("lossy-stereo"),
            // Derived / rendered codecs — gated by their source stream
            // (binaural and downmix are computed from the spatial mix;
            // HE variants share the lossy stereo source). Returning
            // None means "don't pre-skip on traits".
            Self::AacBinaural
            | Self::AacHe
            | Self::AacHeLegacy
            | Self::AacDownmix
            | Self::AacHeBinaural
            | Self::AacHeDownmix => None,
        }
    }

    /// Human-readable display name for the UI dropdown/selector.
    ///
    /// These labels are shown in the React frontend's codec selection
    /// dropdown (see `src/components/settings/tabs/QualityTab.tsx`).
    /// They include the bitrate and sample-rate characteristics so the
    /// user can make an informed choice without needing to look up the
    /// codec specifications.
    #[must_use]
    pub const fn display_name(&self) -> &str {
        match self {
            Self::Alac => "Lossless (ALAC) (Experimental)",
            Self::Atmos => "Dolby Atmos (Experimental)",
            Self::Ac3 => "Dolby Digital (AC3) (Experimental)",
            Self::AacBinaural => "AAC (256kbps) Binaural (Experimental)",
            Self::Aac => "AAC (256kbps at up to 48kHz) (Experimental)",
            Self::AacLegacy => "AAC Legacy (256kbps at up to 44.1kHz)",
            Self::AacHeLegacy => "AAC-HE Legacy (64kbps)",
            Self::AacHe => "AAC-HE (Experimental)",
            Self::AacDownmix => "AAC Downmix (Experimental)",
            Self::AacHeBinaural => "AAC-HE Binaural (Experimental)",
            Self::AacHeDownmix => "AAC-HE Downmix (Experimental)",
        }
    }
}

/// Video resolution options for GAMDL's `--music-video-resolution` flag.
///
/// This is a **ceiling**, not a request. GAMDL looks at every quality the
/// video actually comes in and picks the one closest to this value without
/// going over it. If the video was never offered at this resolution or
/// below, GAMDL falls back to the lowest quality that IS above the
/// ceiling. Either way, GAMDL always finds *something* — the resolution
/// setting on its own can never make a video unavailable. Only the codec
/// list (see [`VideoCodec`]) can do that, because a codec a video simply
/// isn't offered in has nothing for GAMDL to pick.
///
/// Listed from highest to lowest quality. Resolutions above 1080p require
/// the H.265 (HEVC) codec; lower resolutions are available with H.264 (AVC).
/// The video codec priority is controlled separately via
/// [`VideoCodec`] / `GamdlOptions::music_video_codec_priority`.
///
/// ## Serialization
///
/// Each variant uses `#[serde(rename = "...")]` to produce the exact string
/// GAMDL expects (e.g., `"2160p"`) because serde's `rename_all = "lowercase"`
/// would yield `"p2160"` instead.
///
/// ## Reference
///
/// - GAMDL `--music-video-resolution` flag: <https://github.com/glomatico/gamdl#usage>
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoResolution {
    /// 4K Ultra HD (2160p / 3840x2160). Requires H.265 codec. Produces the
    /// highest quality video output but also the largest file sizes.
    #[serde(rename = "2160p")]
    P2160,

    /// Quad HD (1440p / 2560x1440). Requires H.265 codec. A middle ground
    /// between 4K and Full HD.
    #[serde(rename = "1440p")]
    P1440,

    /// Full HD (1080p / 1920x1080). Available with both H.264 and H.265.
    /// This is the highest resolution that H.264 supports on Apple Music.
    #[serde(rename = "1080p")]
    P1080,

    /// HD (720p / 1280x720). H.264 only. Standard HD quality suitable for
    /// most screens.
    #[serde(rename = "720p")]
    P720,

    /// qHD (540p / 960x540). H.264 only. A step below standard HD.
    #[serde(rename = "540p")]
    P540,

    /// Standard definition (480p / 854x480). H.264 only. DVD-equivalent
    /// quality.
    #[serde(rename = "480p")]
    P480,

    /// Low definition (360p / 640x360). H.264 only. Suitable for very
    /// small screens or bandwidth-constrained situations.
    #[serde(rename = "360p")]
    P360,

    /// Lowest quality (240p / 426x240). H.264 only. Minimal bandwidth
    /// usage; only useful for previewing content.
    #[serde(rename = "240p")]
    P240,
}

impl VideoResolution {
    /// Converts to the CLI string GAMDL expects for `--music-video-resolution`.
    ///
    /// The returned value (e.g., `"1080p"`) is passed directly as the argument
    /// to the GAMDL subprocess. These strings are identical to the serde
    /// rename values but maintained explicitly for the same decoupling reason
    /// as `SongCodec::to_cli_string()`.
    #[must_use]
    pub const fn to_cli_string(&self) -> &str {
        match self {
            Self::P2160 => "2160p",
            Self::P1440 => "1440p",
            Self::P1080 => "1080p",
            Self::P720 => "720p",
            Self::P540 => "540p",
            Self::P480 => "480p",
            Self::P360 => "360p",
            Self::P240 => "240p",
        }
    }
}

/// Video codec options for GAMDL's `--music-video-codec-priority` flag.
///
/// GAMDL walks a list of these, in order, and downloads the video using
/// the first codec it is actually offered in. That means a music video
/// genuinely steps down through codecs in one single run — the tool does
/// this itself, unlike the audio codec chain where MeedyaDL has to restart
/// GAMDL once per codec as a safety net. See
/// `AppSettings::video_codec_fallback_chain` for how a person's chosen
/// order becomes the comma-separated string GAMDL is given.
///
/// Anything above 1080p (1440p, 2160p — see [`VideoResolution`]) is only
/// ever offered in H.265. So a chain that leaves H.265 out caps every
/// video at 1080p, even if a higher resolution was asked for. The codec
/// list and the resolution ceiling work together this way, but only the
/// codec list can make a video unavailable outright — the resolution can
/// never do that on its own (see the note on [`VideoResolution`]).
///
/// GAMDL's own codec list has a third value, `ask`, which opens an
/// interactive prompt in the terminal so a person can pick by hand.
/// MeedyaDL always runs GAMDL with its output captured and no terminal
/// attached, so there is nowhere for that prompt to go — it would either
/// fail immediately or sit waiting forever for a keypress that can never
/// arrive. For that reason `ask` is deliberately **not** a variant here.
/// It must never be offered in the settings UI, and never forwarded to
/// GAMDL.
///
/// ## Serialization
///
/// `#[serde(rename_all = "lowercase")]` matches the exact strings GAMDL's
/// CLI expects (`"h265"`, `"h264"`).
///
/// ## Reference
///
/// - GAMDL `--music-video-codec-priority` flag and its `ask` picker:
///   <https://github.com/glomatico/gamdl#usage>
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    /// H.265 (HEVC). Better picture quality for the same file size than
    /// H.264, and the only codec that unlocks resolutions above 1080p.
    /// Not every music video is offered in H.265.
    H265,

    /// H.264 (AVC). Plays on essentially every device and app. On Apple
    /// Music this tops out at 1080p — see [`VideoResolution`].
    H264,
}

impl VideoCodec {
    /// Every codec MeedyaDL knows about, best quality first. Used to
    /// build the default fallback chain, and as the safety-net order
    /// when a stored chain turns out to be empty (see
    /// `AppSettings::video_codec_fallback_chain`).
    pub const ALL: [Self; 2] = [Self::H265, Self::H264];

    /// Converts to the exact CLI string GAMDL expects as one entry in
    /// `--music-video-codec-priority` (the caller joins entries with
    /// commas).
    #[must_use]
    pub const fn to_cli_string(&self) -> &str {
        match self {
            Self::H265 => "h265",
            Self::H264 => "h264",
        }
    }

    /// Human-readable label for the settings UI.
    #[must_use]
    pub const fn display_name(&self) -> &str {
        match self {
            Self::H265 => "H.265 (HEVC)",
            Self::H264 => "H.264 (AVC)",
        }
    }

    /// Parses a CLI-style codec name back into a `VideoCodec`. Trims
    /// surrounding whitespace and ignores case, so a hand-edited
    /// settings file (`" H265 "`, `"H264"`) still reads correctly.
    ///
    /// Returns `None` for anything not recognised — **including
    /// `"ask"`**, which GAMDL accepts but this app never offers and
    /// never forwards (see the enum's doc comment for why).
    #[must_use]
    pub fn from_cli_str(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "h265" => Some(Self::H265),
            "h264" => Some(Self::H264),
            _ => None,
        }
    }
}

/// Synced lyrics format options for GAMDL's `--synced-lyrics-format` flag.
///
/// GAMDL can download time-synced lyrics alongside audio. The format
/// controls how those lyrics are stored on disk. The default in
/// `AppSettings` is `Lrc` for songs and `Ttml` for music videos
/// (the video download path overrides this at download time).
///
/// ## Reference
///
/// - GAMDL lyrics options: <https://github.com/glomatico/gamdl#usage>
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LyricsFormat {
    /// LRC format -- the most common timestamped lyrics format, widely
    /// supported by music players (foobar2000, `MusicBee`, etc.). Each line
    /// has a `[mm:ss.xx]` timestamp prefix. Default for song downloads.
    Lrc,

    /// SRT (`SubRip`) subtitle format. Numbered entries with
    /// `HH:MM:SS,mmm --> HH:MM:SS,mmm` timestamps. More common in
    /// video contexts; included here for users who prefer SRT tooling.
    Srt,

    /// TTML (Timed Text Markup Language) -- an XML-based subtitle format
    /// standardised by the W3C. Apple Music natively provides lyrics in
    /// TTML, so this option downloads the raw format without conversion.
    /// Default for music video downloads.
    Ttml,
}

impl LyricsFormat {
    /// Converts to the CLI string GAMDL expects for `--synced-lyrics-format`.
    #[must_use]
    pub const fn to_cli_string(&self) -> &str {
        match self {
            Self::Lrc => "lrc",
            Self::Srt => "srt",
            Self::Ttml => "ttml",
        }
    }
}

/// Cover art image format options for GAMDL's `--cover-format` flag.
///
/// Controls the format of the album artwork saved alongside downloads.
/// The default in `AppSettings` is `Raw` (original quality), matching
/// the project brief's preference for maximum fidelity.
///
/// ## Reference
///
/// - GAMDL `--cover-format` flag: <https://github.com/glomatico/gamdl#usage>
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CoverFormat {
    /// JPEG format -- lossy compression, smaller file size (~100-300 KB
    /// for a 1200x1200 image). Good default for space-conscious users.
    Jpg,

    /// PNG format -- lossless compression, larger file size (~1-3 MB).
    /// Preserves every pixel but requires more storage.
    Png,

    /// Raw format -- downloads the artwork in whatever format Apple Music
    /// serves (typically JPEG at very high quality). No conversion is
    /// applied. This is the project default because it preserves the
    /// original artwork fidelity.
    Raw,
}

impl CoverFormat {
    /// Converts to the CLI string GAMDL expects for `--cover-format`.
    #[must_use]
    pub const fn to_cli_string(&self) -> &str {
        match self {
            Self::Jpg => "jpg",
            Self::Png => "png",
            Self::Raw => "raw",
        }
    }
}

/// Download mode options for GAMDL's `--download-mode` flag.
///
/// Controls which external tool GAMDL uses to fetch HLS/DASH streams
/// from Apple Music's CDN. The choice affects download speed, reliability,
/// and which optional dependencies are required.
///
/// ## Reference
///
/// - yt-dlp: <https://github.com/yt-dlp/yt-dlp>
/// - N_m3u8DL-RE: <https://github.com/nilaoda/N_m3u8DL-RE>
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadMode {
    /// Use yt-dlp for downloading. This is the default and most compatible
    /// option. yt-dlp is a Python-based tool that handles HLS stream
    /// downloading and is installed automatically as a GAMDL dependency.
    /// See `DependencyInfo` in `dependency.rs` for installation tracking.
    Ytdlp,

    /// Use N_m3u8DL-RE for downloading. A compiled binary alternative that
    /// can be faster than yt-dlp for HLS streams. Requires separate
    /// installation (tracked as an optional dependency in `dependency.rs`).
    Nm3u8dlre,
}

/// Remux mode options for GAMDL's `--music-video-remux-mode` flag.
///
/// After downloading encrypted stream segments, GAMDL decrypts and remuxes
/// them into the final container format. This enum controls which tool
/// performs that remuxing step.
///
/// ## Reference
///
/// - `FFmpeg`: <https://ffmpeg.org/>
/// - `MP4Box` (GPAC): <https://github.com/gpac/gpac/wiki/MP4Box>
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemuxMode {
    /// Use `FFmpeg` for remuxing (default). `FFmpeg` is a required dependency
    /// (see `dependency.rs`) and handles both audio and video remuxing
    /// reliably. It is also used for format conversion when needed.
    Ffmpeg,

    /// Use `MP4Box` (from GPAC) for remuxing. An alternative to `FFmpeg` that
    /// some users prefer for MP4 container manipulation. `MP4Box` is tracked
    /// as an optional dependency in `dependency.rs`.
    Mp4box,
}

/// Log level options for GAMDL's `--log-level` flag.
///
/// Controls the verbosity of GAMDL's stdout/stderr output, which the
/// download manager in `commands/download.rs` parses for progress events.
/// Higher verbosity levels produce more output and can slow down parsing.
///
/// ## Serialization
///
/// `#[serde(rename_all = "UPPERCASE")]` ensures these serialize to
/// `"DEBUG"`, `"INFO"`, etc. -- matching Python's standard logging levels
/// that GAMDL uses internally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum LogLevel {
    /// Most verbose. Logs every HTTP request, decryption step, and internal
    /// state change. Useful for troubleshooting download failures.
    Debug,

    /// Standard operational messages. Logs track names, progress, and
    /// completion. This is the recommended level for normal use.
    Info,

    /// Only logs warnings and errors. Suppresses normal progress output.
    Warning,

    /// Only logs fatal errors. Minimal output.
    Error,
}

/// Artist content auto-selection mode for GAMDL's `--artist-auto-select` flag.
///
/// Controls what content is automatically downloaded when the user provides
/// an artist URL instead of a specific album/song URL. New in GAMDL 2.9.1.
///
/// Without this flag, GAMDL prompts interactively when given an artist URL,
/// which doesn't work in a subprocess context. This enum allows the user to
/// pre-select the content type in settings.
///
/// ## Serialization
///
/// `#[serde(rename_all = "kebab-case")]` maps `MainAlbums` to `"main-albums"`, etc.
///
/// ## Reference
///
/// - GAMDL `--artist-auto-select` flag: <https://github.com/glomatico/gamdl#usage>
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ArtistAutoSelect {
    /// Download main studio albums only.
    MainAlbums,
    /// Download compilation albums only.
    CompilationAlbums,
    /// Download live albums only.
    LiveAlbums,
    /// Download singles and EPs only.
    SinglesEps,
    /// Download all album types (main, compilation, live, singles).
    AllAlbums,
    /// Download the artist's top songs.
    TopSongs,
    /// Download the artist's music videos.
    MusicVideos,
}

impl ArtistAutoSelect {
    /// Converts the enum variant to the exact CLI string for GAMDL's
    /// `--artist-auto-select` flag.
    #[must_use]
    pub const fn to_cli_string(&self) -> &str {
        match self {
            Self::MainAlbums => "main-albums",
            Self::CompilationAlbums => "compilation-albums",
            Self::LiveAlbums => "live-albums",
            Self::SinglesEps => "singles-eps",
            Self::AllAlbums => "all-albums",
            Self::TopSongs => "top-songs",
            Self::MusicVideos => "music-videos",
        }
    }

    /// Human-readable display name for the UI dropdown/selector.
    #[must_use]
    pub const fn display_name(&self) -> &str {
        match self {
            Self::MainAlbums => "Main Albums",
            Self::CompilationAlbums => "Compilation Albums",
            Self::LiveAlbums => "Live Albums",
            Self::SinglesEps => "Singles & EPs",
            Self::AllAlbums => "All Albums",
            Self::TopSongs => "Top Songs",
            Self::MusicVideos => "Music Videos",
        }
    }
}

/// Complete set of GAMDL CLI options.
///
/// This struct is the central data structure for constructing GAMDL CLI
/// invocations. It maps 1:1 to the flags and arguments that the `gamdl`
/// Python CLI accepts on the command line.
///
/// ## Why all fields are `Option<T>`
///
/// Every field is `Option` to support a two-layer configuration model:
///
/// 1. **Global settings** (`AppSettings` in `settings.rs`) -- the user's
///    default preferences. When converting `AppSettings` into a
///    `GamdlOptions`, all configured fields become `Some(...)`.
/// 2. **Per-download overrides** (`DownloadRequest::options` in `download.rs`)
///    -- the user can tweak individual options for a specific download. Only
///    the overridden fields are `Some(...)`; the rest are `None`, meaning
///    "inherit from global settings".
///
/// Before spawning the GAMDL subprocess, the download manager merges the
/// per-download overrides on top of the global options (per-download wins),
/// then calls `to_cli_args()` on the merged result.
///
/// ## Serialization
///
/// The struct derives both `Serialize` and `Deserialize` via serde
/// (<https://docs.rs/serde/latest/serde/>) so it can be:
/// - Persisted as part of `AppSettings` JSON.
/// - Passed over the Tauri IPC bridge to/from the React frontend.
/// - Included in `DownloadRequest` payloads.
///
/// `#[derive(Default)]` initializes all fields to `None`, which is the
/// correct starting state for a blank per-download override.
///
/// ## Reference
///
/// - GAMDL CLI usage and all flags: <https://github.com/glomatico/gamdl#usage>
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GamdlOptions {
    // --- Audio Quality ---
    /// Audio codec for music downloads (used with GAMDL < 2.9.1's `--song-codec`)
    pub song_codec: Option<SongCodec>,

    /// Comma-separated codec priority list for GAMDL >= 2.9.1's
    /// `--song-codec-priority` flag. When set, GAMDL tries each codec
    /// in order within a single process, using the first that returns
    /// valid stream info. Built from the fallback chain at download time.
    /// Example: `"alac,atmos,ac3,aac-binaural,aac,aac-legacy"`
    pub song_codec_priority: Option<String>,

    // --- Video Quality ---
    /// Comma-separated codec priority for music videos (e.g., "h265,h264")
    pub music_video_codec_priority: Option<String>,
    /// Maximum video resolution
    pub music_video_resolution: Option<VideoResolution>,
    /// Video container format ("mp4" or "m4v")
    pub music_video_remux_format: Option<String>,
    /// Uploaded/post video quality ("best" or "ask").
    ///
    /// **State of the uploaded-video pipeline (#549):** this field is a
    /// pass-through CLI flag only. GAMDL ships `downloader_uploaded_video.py`
    /// and `interface_uploaded_video.py` for Apple Music's label/artist-uploaded
    /// videos (behind-the-scenes clips, live sessions, interviews — distinct
    /// from catalog music videos), but MeedyaDL does not:
    /// - detect uploaded-video URLs in `parse_apple_music_url` / the
    ///   frontend `detectContentType`,
    /// - route them through `download_music_video_by_url()` (so the
    ///   MV-safe `MV_NO_ALBUM_FOLDER_TEMPLATE` / `MV_NO_ALBUM_FILE_TEMPLATE`
    ///   in `download_queue.rs:2916, 2943` are NOT applied),
    /// - expose any UI surface for uploaded-video discovery.
    ///
    /// If an uploaded-video URL is somehow submitted (deep link,
    /// drag-drop, or direct IPC call) its tag shape — per the upstream
    /// `interface_uploaded_video.py` — is `{artist, date, title,
    /// title_id, storefront}` with no `album`, `disc`, `track`, or
    /// `album_artist`. That routes straight through GAMDL's `no_album_*`
    /// templates. Post-v3 migration the default is safe
    /// (`{artist}/Unknown Album/{title}`) but loses the `{title_id}`
    /// uniqueness guarantee — two same-artist uploaded videos sharing a
    /// title ("Live Session") collide. See #549 for the pipeline plan.
    pub uploaded_video_quality: Option<String>,
    /// Whether to skip music videos in album/playlist downloads
    pub disable_music_video_skip: Option<bool>,

    // --- Lyrics ---
    /// Format for synced lyrics download
    pub synced_lyrics_format: Option<LyricsFormat>,
    /// Skip downloading synced lyrics entirely
    pub no_synced_lyrics: Option<bool>,
    /// Download only lyrics (no audio/video)
    pub synced_lyrics_only: Option<bool>,

    // --- Cover Art ---
    /// Save cover art as a separate image file
    pub save_cover: Option<bool>,
    /// Image format for saved cover art
    pub cover_format: Option<CoverFormat>,
    /// Cover art dimensions in pixels (e.g., 1200)
    pub cover_size: Option<u32>,

    // --- Output ---
    /// Download output directory
    pub output_path: Option<String>,
    /// Temporary file directory
    pub temp_path: Option<String>,
    /// Overwrite existing files
    pub overwrite: Option<bool>,
    /// Maximum filename length
    pub truncate: Option<u32>,

    // --- Authentication ---
    /// Path to Netscape-format cookies file
    pub cookies_path: Option<String>,
    /// Whether to use the wrapper authentication system
    pub use_wrapper: Option<bool>,
    /// Wrapper server URL
    pub wrapper_account_url: Option<String>,
    /// Decryption server address (`host:port`), emitted on wrapper-v1
    /// releases as the combined `--wrapper-decrypt-ip` flag. On
    /// wrapper-v2 GAMDL 3.8.2 to 4.0.x (`GamdlFeature::WrapperDecryptHostPort`;
    /// GAMDL 4.1 removed these options) this same value is reused and split at the last `:` into the
    /// separate `--wrapper-decrypt-host` / `--wrapper-decrypt-port`
    /// flags — no dedicated settings field needed.
    pub wrapper_decrypt_ip: Option<String>,
    /// m3u8 server address (host:port) used by GAMDL v3.1+ to fetch the HLS
    /// master playlist URL from the wrapper instead of Apple's API. Only
    /// emitted when the detected GAMDL release supports it (see
    /// `GamdlFeature::WrapperM3u8Ip`). Default on upstream: `127.0.0.1:20020`.
    ///
    /// GAMDL v3.6 (#853) removed this CLI option — emission is gated.
    pub wrapper_m3u8_ip: Option<String>,
    /// Wrapper-v2 HTTP base URL (#853). Emitted as `--wrapper-url <url>`
    /// only when the detected GAMDL release supports it
    /// (`GamdlFeature::WrapperUrl`, ≥3.6) — replaces the three v1 socket
    /// addresses above on that path. Default on upstream:
    /// `http://127.0.0.1` (port 80 implied).
    pub wrapper_url: Option<String>,

    // --- Metadata ---
    /// Language for metadata, as a BCP 47 language tag (e.g. "en-US",
    /// "zh-Hant-TW"). Passed to GAMDL as `--language`. (This used to say
    /// "ISO 639-1 code", which was wrong: ISO 639-1 is only the two-letter
    /// language part, such as "en"; "en-US" is a BCP 47 tag.) The value is
    /// the `language` setting, put into standard form when it is saved or
    /// imported — see `commands::settings::settle_metadata_language_on_save`
    /// and docs/standards/media-language-bcp47-policy.md.
    pub language: Option<String>,
    /// Comma-separated list of tags to exclude from embedding
    pub exclude_tags: Option<String>,
    /// Use album release date for all tracks
    pub use_album_date: Option<bool>,
    /// Date format for metadata tags
    pub date_tag_template: Option<String>,

    // --- Templates ---
    /// Folder template for album downloads
    pub album_folder_template: Option<String>,
    /// Folder template for compilation albums
    pub compilation_folder_template: Option<String>,
    /// Folder template for non-album tracks
    pub no_album_folder_template: Option<String>,
    /// Folder template for playlists (GAMDL v3.0+). Emission is gated by
    /// [`crate::services::gamdl_capabilities::GamdlFeature::PlaylistFolderTemplate`]
    /// — `--playlist-folder-template` does not exist on v2.9.x and would
    /// crash the subprocess with "no such option". See #618.
    pub playlist_folder_template: Option<String>,
    /// File template for single-disc albums
    pub single_disc_file_template: Option<String>,
    /// File template for multi-disc albums
    pub multi_disc_file_template: Option<String>,
    /// File template for non-album tracks
    pub no_album_file_template: Option<String>,
    /// Folder/file template for playlists
    pub playlist_file_template: Option<String>,

    // --- Tool Paths ---
    /// Path to `FFmpeg` binary
    pub ffmpeg_path: Option<String>,
    /// Path to mp4decrypt binary
    pub mp4decrypt_path: Option<String>,
    /// Path to `MP4Box` binary
    pub mp4box_path: Option<String>,
    /// Path to N_m3u8DL-RE binary
    pub nm3u8dlre_path: Option<String>,
    /// Path to .wvd (Widevine Device) file
    pub wvd_path: Option<String>,
    /// Which way of unlocking copy-protected tracks GAMDL should use.
    ///
    /// `None` means "say nothing", which leaves GAMDL on its own default
    /// (its built-in Widevine unlocking) and keeps the command line
    /// identical to what it was before this option existed. It is set to
    /// `Some(PlayReady)` only when the user chose PlayReady, supplied a
    /// device file that is actually there, AND the installed GAMDL is new
    /// enough to understand the option — see `merge_options`.
    pub drm_backend: Option<DrmBackend>,
    /// Path to the user's own `.prd` device file. Only ever set alongside
    /// `drm_backend: Some(PlayReady)`; GAMDL refuses to start without it
    /// in that case.
    pub prd_path: Option<String>,

    // --- Modes ---
    /// Download mode selection (yt-dlp or N_m3u8DL-RE)
    pub download_mode: Option<DownloadMode>,
    /// Remux mode selection (`FFmpeg` or `MP4Box`)
    pub remux_mode: Option<RemuxMode>,

    // --- Artist ---
    /// Auto-selection mode for artist URL downloads (GAMDL >= 2.9.1).
    /// Controls which content type is automatically downloaded when the
    /// user provides an artist URL.
    pub artist_auto_select: Option<ArtistAutoSelect>,

    // --- Other ---
    /// Log verbosity level
    pub log_level: Option<LogLevel>,
    /// Suppress exception printing
    pub no_exceptions: Option<bool>,
    /// Generate M3U8 playlist file
    pub save_playlist: Option<bool>,
    /// Read URLs from text files instead of command line
    pub read_urls_as_txt: Option<bool>,
    /// Skip using GAMDL's own config file
    pub no_config_file: Option<bool>,

    /// Ask GAMDL 4.0.2 or later for the word-by-word (`enhanced-ttml`)
    /// lyrics file instead of the line-by-line one. Set only by the
    /// enrichment pipeline's word-timed lyrics pass
    /// (`download_queue::lyrics_pass`), never by a setting, so it is not
    /// saved, sent to the page or read from it.
    ///
    /// Never used for an ordinary download: a track Apple has no word
    /// timing for gets NO `.ttml` at all with `enhanced-ttml` (GAMDL does
    /// not fall back to the line version), and every lyrics file MeedyaDL
    /// builds comes from that `.ttml`.
    #[serde(skip)]
    pub word_timed_lyrics_file: Option<bool>,
}

impl GamdlOptions {
    /// The wrapper decryption address to send, worked out NOW, where the
    /// newer-or-older wrapper branch is actually chosen (#1433). The options
    /// hold only what the person typed (`wrapper_decrypt_ip`, empty =
    /// automatic); deriving it earlier, while the GAMDL version was still
    /// unknown (queue restore, early enqueue), picked the wrong wrapper
    /// address. `None` when the wrapper decryption setting is absent (for
    /// example a retry without the wrapper).
    fn effective_decrypt_address(&self, newer_wrapper: bool) -> Option<String> {
        let typed = self.wrapper_decrypt_ip.as_deref()?;
        // Work from the address actually in use (an empty setting means
        // "automatic"), not the raw stored text.
        let url_in_use = self.effective_wrapper_url().unwrap_or_default();
        Some(crate::utils::wrapper_address::effective_decrypt_address(
            typed,
            &url_in_use,
            self.wrapper_account_url.as_deref().unwrap_or(""),
            newer_wrapper,
        ))
    }

    /// The wrapper web address to send, with an empty setting turned into
    /// the standard address for the installed GAMDL (port 8080 on GAMDL 4.1
    /// and newer, port 80 before). `None` when no address is set at all.
    /// A typed address is always sent exactly as typed (trimmed).
    fn effective_wrapper_url(&self) -> Option<String> {
        let stored = self.wrapper_url.as_deref()?;
        Some(crate::utils::wrapper_address::effective_wrapper_url_now(
            stored,
        ))
    }

    /// Converts the options struct into a vector of CLI argument strings.
    ///
    /// Only fields that are `Some(...)` generate CLI flags. `None` fields
    /// are silently skipped, allowing GAMDL to use its own built-in defaults
    /// for those options. This design supports the two-layer merge strategy
    /// described in the struct-level documentation above.
    ///
    /// ## Mapping rules
    ///
    /// | Rust type                | CLI pattern                        | Example                                 |
    /// |--------------------------|------------------------------------|------------------------------------------|
    /// | `Option<SomeEnum>`       | `--flag <enum.to_cli_string()>`    | `--song-codec alac`                      |
    /// | `Option<String>`         | `--flag <value>`                   | `--language en-US`                       |
    /// | `Option<u32>`            | `--flag <value.to_string()>`       | `--truncate 200`                         |
    /// | `Option<bool>` = `true`  | `--flag` (presence = enabled)      | `--overwrite`                            |
    /// | `Option<bool>` = `false` | *(omitted entirely)*               | *(GAMDL's default is used)*              |
    ///
    /// The returned `Vec<String>` is passed directly to
    /// `std::process::Command::args()` when spawning the GAMDL subprocess.
    ///
    /// Delegates to four helper methods (`audio_cli_args`, `video_cli_args`,
    /// `path_cli_args`, `flag_cli_args`) to keep each section under the
    /// clippy `too_many_lines` threshold.
    ///
    /// ## Reference
    ///
    /// - `std::process::Command::args`: <https://doc.rust-lang.org/std/process/struct.Command.html#method.args>
    #[must_use]
    pub fn to_cli_args(&self) -> Vec<String> {
        // Pre-allocate with a reasonable capacity to avoid frequent reallocation.
        // Most invocations produce 10-30 arguments.
        let mut args = Vec::new();

        // Collect arguments from each logical group of CLI options.
        // The ordering matches GAMDL's own help output for readability.
        args.extend(self.audio_cli_args());
        args.extend(self.video_cli_args());
        args.extend(self.path_cli_args());
        args.extend(self.flag_cli_args());

        args
    }

    /// Builds CLI arguments for audio quality, lyrics, and cover art options.
    ///
    /// Covers: `--song-codec-priority`, `--synced-lyrics-format`,
    /// `--no-synced-lyrics`, `--synced-lyrics-only`, `--save-cover`,
    /// `--cover-format`, `--cover-size`.
    fn audio_cli_args(&self) -> Vec<String> {
        let mut args = Vec::new();

        // --- Audio Quality ---
        // `--song-codec-priority` has been the only codec-selection flag in
        // GAMDL since v2.9.1 (the floor of our support window) — the legacy
        // `--song-codec` single-codec flag was removed in the 2.9.1 CLI
        // restructure and crashes Click with "No such option" on every
        // subsequent release (v2.9.1 → v3.2). See #614 for the full
        // cross-version verification.
        //
        // `song_codec_priority` wins when set; otherwise we promote the
        // scalar `song_codec` field into a one-element CSV (valid per
        // GAMDL's `Csv(SongCodec)` typing). This keeps `GamdlOptions`
        // backwards-compatible with callers that still set `song_codec`
        // while emitting a command line every supported GAMDL release
        // understands.
        let priority = self.song_codec_priority.clone().or_else(|| {
            self.song_codec
                .as_ref()
                .map(|c| c.to_runtime_cli_string().to_string())
        });
        if let Some(priority) = priority {
            args.push("--song-codec-priority".to_string());
            args.push(priority);
        }

        // --- Lyrics ---
        if let Some(ref format) = self.synced_lyrics_format {
            args.push("--synced-lyrics-format".to_string());
            args.push(format.to_cli_string().to_string());
        }
        if self.no_synced_lyrics == Some(true) {
            args.push("--no-synced-lyrics".to_string());
        }
        if self.synced_lyrics_only == Some(true) {
            args.push("--synced-lyrics-only".to_string());
        }

        // --- Cover Art ---
        if self.save_cover == Some(true) {
            args.push("--save-cover".to_string());
        }
        if let Some(ref format) = self.cover_format {
            args.push("--cover-format".to_string());
            args.push(format.to_cli_string().to_string());
        }
        // GAMDL expects --cover-size as a single integer (pixels).
        // Cover art is always square, so one dimension suffices.
        if let Some(size) = self.cover_size {
            args.push("--cover-size".to_string());
            args.push(size.to_string());
        }

        args
    }

    /// Builds CLI arguments for video quality and music video flags.
    ///
    /// Covers: `--music-video-codec-priority`, `--music-video-resolution`,
    /// `--music-video-remux-format`, `--uploaded-video-quality`,
    /// `--disable-music-video-skip`.
    fn video_cli_args(&self) -> Vec<String> {
        let mut args = Vec::new();

        if let Some(ref priority) = self.music_video_codec_priority {
            args.push("--music-video-codec-priority".to_string());
            args.push(priority.clone());
        }
        if let Some(ref resolution) = self.music_video_resolution {
            args.push("--music-video-resolution".to_string());
            args.push(resolution.to_cli_string().to_string());
        }
        if let Some(ref format) = self.music_video_remux_format {
            args.push("--music-video-remux-format".to_string());
            args.push(format.clone());
        }
        if let Some(ref quality) = self.uploaded_video_quality {
            args.push("--uploaded-video-quality".to_string());
            args.push(quality.clone());
        }
        // NOTE: `disable_music_video_skip` is kept as a field for potential
        // future use, but GAMDL does not expose a `--disable-music-video-skip`
        // CLI flag (as of v2.9.1). Passing it would cause an "unrecognized
        // option" error, so we intentionally do not emit it.

        args
    }

    /// Builds CLI arguments for output paths, authentication, templates,
    /// and external tool paths.
    ///
    /// Covers: `--output-path`, `--temp-path`, `--cookies-path`,
    /// `--wrapper-account-url`, `--wrapper-decrypt-ip`, folder/file templates,
    /// and binary paths (`--ffmpeg-path`, `--mp4decrypt-path`, etc.).
    fn path_cli_args(&self) -> Vec<String> {
        use crate::services::gamdl_capabilities::{supports, GamdlFeature};
        let mut args = Vec::new();

        // --- Output ---
        if let Some(ref path) = self.output_path {
            args.push("--output-path".to_string());
            args.push(path.clone());
        }
        if let Some(ref path) = self.temp_path {
            args.push("--temp-path".to_string());
            args.push(path.clone());
        }
        if let Some(truncate) = self.truncate {
            args.push("--truncate".to_string());
            args.push(truncate.to_string());
        }

        // --- Authentication ---
        if let Some(ref path) = self.cookies_path {
            args.push("--cookies-path".to_string());
            args.push(path.clone());
        }
        // Wrapper authentication — capability-gated per #853.
        //
        // GAMDL 2.9.x – 3.5.x: three separate v1 socket addresses
        //   --wrapper-account-url <url>      (HTTP)
        //   --wrapper-decrypt-ip <host:port> (TCP)
        //   --wrapper-m3u8-ip <host:port>    (TCP, GAMDL 3.1+ only)
        //
        // GAMDL ≥ 3.6: a single HTTP base URL pointing at the wrapper-v2
        // daemon's REST API (replaces all three above)
        //   --wrapper-url <url>
        //
        // We emit EXACTLY ONE family per CLI invocation. Mixing would
        // either silently no-op (`cleanup_unknown_params()` on v3.0+
        // INI parsing) or crash Click with "no such option" on the
        // CLI parser. (Imports hoisted to fn top.)
        if supports(GamdlFeature::WrapperUrl) {
            // GAMDL ≥ 3.6 — wrapper-v2 single endpoint.
            if let Some(url) = self.effective_wrapper_url() {
                args.push("--wrapper-url".to_string());
                args.push(url);
            }
            // GAMDL ≥ 3.8.2 — wrapper-v2 decryption moved off the HTTP
            // `--wrapper-url` endpoint (`POST /decrypt`) onto its own
            // native TCP host/port pair. Not nested inside the
            // `wrapper_url` check above — the decrypt address is
            // independent of whether `wrapper_url` itself is set.
            // Reuse the existing combined `wrapper_decrypt_ip`
            // ("host:port") setting and split it at the LAST `:`
            // (IPv6-safe). A malformed value with no colon is skipped
            // entirely rather than emitting a partial/broken flag.
            if supports(GamdlFeature::WrapperDecryptHostPort) {
                if let Some(addr) = self.effective_decrypt_address(true) {
                    if let Some((host, port)) =
                        crate::utils::wrapper_address::split_decrypt_address(&addr)
                    {
                        args.push("--wrapper-decrypt-host".to_string());
                        args.push(host);
                        args.push("--wrapper-decrypt-port".to_string());
                        args.push(port);
                    }
                }
            }
        } else {
            // GAMDL ≤ 3.5.x — wrapper-v1 triple.
            if let Some(ref url) = self.wrapper_account_url {
                args.push("--wrapper-account-url".to_string());
                args.push(url.clone());
            }
            if let Some(ip) = self.effective_decrypt_address(false) {
                // Unverified: whether GAMDL 3.0 to 3.5 accepts a bracketed
                // IPv6 host here (`[::1]:10020`); it is sent as stored/derived.
                args.push("--wrapper-decrypt-ip".to_string());
                args.push(ip);
            }
            // --wrapper-m3u8-ip is itself GAMDL v3.1+ only.
            if let Some(ref ip) = self.wrapper_m3u8_ip {
                if supports(GamdlFeature::WrapperM3u8Ip) {
                    args.push("--wrapper-m3u8-ip".to_string());
                    args.push(ip.clone());
                }
            }
        }

        // (Historical duplicate emission of `--wrapper-m3u8-ip`
        // unguarded was removed here — the gated emission inside the
        // wrapper-v1 branch above is the only one. The duplicate
        // caused tests to see the flag twice and would have caused
        // `Click` to reject the invocation on v3.6+ where the flag
        // is no longer recognised. See `wrapper_m3u8_ip_option` test.)

        // --- Metadata (string-valued) ---
        if let Some(ref lang) = self.language {
            args.push("--language".to_string());
            args.push(lang.clone());
        }
        if let Some(ref tags) = self.exclude_tags {
            args.push("--exclude-tags".to_string());
            args.push(tags.clone());
        }
        if let Some(ref template) = self.date_tag_template {
            args.push("--date-tag-template".to_string());
            args.push(template.clone());
        }

        // --- Templates ---
        if let Some(ref t) = self.album_folder_template {
            args.push("--album-folder-template".to_string());
            args.push(t.clone());
        }
        if let Some(ref t) = self.compilation_folder_template {
            args.push("--compilation-folder-template".to_string());
            args.push(t.clone());
        }
        if let Some(ref t) = self.no_album_folder_template {
            args.push("--no-album-folder-template".to_string());
            args.push(t.clone());
        }
        // `--playlist-folder-template` is GAMDL v3.0+ only (#618). On
        // v2.9.x the flag does not exist and emission would crash the
        // subprocess with "no such option", so we gate it the same way
        // `wrapper_m3u8_ip` is gated in `path_cli_args` above.
        if let Some(ref t) = self.playlist_folder_template {
            if crate::services::gamdl_capabilities::supports(
                crate::services::gamdl_capabilities::GamdlFeature::PlaylistFolderTemplate,
            ) {
                args.push("--playlist-folder-template".to_string());
                args.push(t.clone());
            }
        }
        if let Some(ref t) = self.single_disc_file_template {
            args.push("--single-disc-file-template".to_string());
            args.push(t.clone());
        }
        if let Some(ref t) = self.multi_disc_file_template {
            args.push("--multi-disc-file-template".to_string());
            args.push(t.clone());
        }
        if let Some(ref t) = self.no_album_file_template {
            args.push("--no-album-file-template".to_string());
            args.push(t.clone());
        }
        if let Some(ref t) = self.playlist_file_template {
            args.push("--playlist-file-template".to_string());
            args.push(t.clone());
        }

        // --- Tool Paths ---
        //
        // GAMDL v3.6 (#853) dropped FFmpeg/MP4Box/mp4decrypt for native
        // muxing + decryption. v3.7 (#867) REINSTATED --ffmpeg-path
        // because N_m3u8DL-RE depends on FFmpeg for HLS streaming.
        // The other two tool-path options stay removed on v3.6+ — they
        // were only relied on by GAMDL's music-video pipeline, which now
        // muxes/decrypts natively.
        //
        // Three-version emission table:
        //   ≤ 3.5.x   → all three emitted
        //   3.6.x     → none emitted (Click would crash on "no such option")
        //   ≥ 3.7     → only --ffmpeg-path emitted
        //
        // MeedyaDL still ships all three binaries for its own pipeline
        // (FFmpeg → ReplayGain / BPM analysis; MP4Box + mp4decrypt are
        // legacy GAMDL dependencies retained for <3.6 users).
        // "Does this release do its own muxing?" is a question where
        // the cautious answer is NOT false. False here means "an older
        // release, so send the two arguments it used to accept" — and a
        // newer release refuses an argument it does not know, stopping
        // the download before it starts.
        //
        // So the version must be KNOWN, and known to accept them. This
        // is the same inversion already fixed in `inject_tool_paths`,
        // found here by a later review round: tightening what counts as
        // a readable version made `supports` answer false for a version
        // string we cannot parse, which this line would have read as
        // permission to send the old arguments.
        let tool_paths_accepted = crate::services::gamdl_capabilities::tool_path_flags_accepted();
        let ffmpeg_path_supported = supports(GamdlFeature::FFmpegPath);
        // --ffmpeg-path: emit when the gate says it's accepted (true on
        // <3.6 OR >=3.7; false only on the 3.6.x line).
        if ffmpeg_path_supported {
            if let Some(ref path) = self.ffmpeg_path {
                args.push("--ffmpeg-path".to_string());
                args.push(path.clone());
            }
        }
        // --mp4decrypt-path and --mp4box-path: still controlled by the
        // original NativeMuxing gate — these options stayed removed on
        // v3.6+ and were NOT reinstated by v3.7.
        if tool_paths_accepted {
            if let Some(ref path) = self.mp4decrypt_path {
                args.push("--mp4decrypt-path".to_string());
                args.push(path.clone());
            }
            if let Some(ref path) = self.mp4box_path {
                args.push("--mp4box-path".to_string());
                args.push(path.clone());
            }
        }
        if let Some(ref path) = self.nm3u8dlre_path {
            args.push("--nm3u8dlre-path".to_string());
            args.push(path.clone());
        }
        if let Some(ref path) = self.wvd_path {
            args.push("--wvd-path".to_string());
            args.push(path.clone());
        }
        // The two PlayReady options (GAMDL 3.9+). Both are set together or
        // not at all: GAMDL logs a fatal error and stops without
        // downloading anything if it is told to use PlayReady with no
        // device file, and from MeedyaDL's side that looks like a download
        // that ended with no output and no explanation. `merge_options`
        // is where that "both or neither" decision is made and explained.
        if let Some(backend) = self.drm_backend {
            args.push("--drm-backend".to_string());
            args.push(backend.as_gamdl_value().to_string());
        }
        if let Some(ref path) = self.prd_path {
            args.push("--prd-path".to_string());
            args.push(path.clone());
        }

        args
    }

    /// Builds CLI arguments for boolean flags, mode enums, and log level.
    ///
    /// Covers: `--overwrite`, `--use-wrapper`, `--use-album-date`,
    /// `--download-mode`, `--remux-mode`, `--log-level`,
    /// `--no-exceptions`, `--save-playlist`, `--no-config-file`.
    fn flag_cli_args(&self) -> Vec<String> {
        use crate::services::gamdl_capabilities::{supports, GamdlFeature};
        let mut args = Vec::new();

        // --- Boolean flags ---
        if self.overwrite == Some(true) {
            args.push("--overwrite".to_string());
        }
        if self.use_wrapper == Some(true) {
            args.push("--use-wrapper".to_string());
        }
        if self.use_album_date == Some(true) {
            args.push("--use-album-date".to_string());
        }

        // --- Modes ---
        // Inline match: for enums with only two variants and trivial string
        // mappings, we use an inline match instead of calling a to_cli_string()
        // method. This keeps the CLI string right next to the flag name for
        // easy verification against GAMDL's docs.
        if let Some(ref mode) = self.download_mode {
            args.push("--download-mode".to_string());
            args.push(
                match mode {
                    DownloadMode::Ytdlp => "ytdlp",
                    DownloadMode::Nm3u8dlre => "nm3u8dlre",
                }
                .to_string(),
            );
        }
        if let Some(ref mode) = self.remux_mode {
            // GAMDL ≥ v3.6 (#853) removed --music-video-remux-mode
            // alongside native muxing — there's only one remux
            // strategy on that release. Gate emission.
            if supports(GamdlFeature::MusicVideoRemuxMode) {
                args.push("--music-video-remux-mode".to_string());
                args.push(
                    match mode {
                        RemuxMode::Ffmpeg => "ffmpeg",
                        RemuxMode::Mp4box => "mp4box",
                    }
                    .to_string(),
                );
            }
        }

        // --- Other ---
        // Log level uses Python's standard level names in UPPERCASE.
        if let Some(ref level) = self.log_level {
            args.push("--log-level".to_string());
            args.push(
                match level {
                    LogLevel::Debug => "DEBUG",
                    LogLevel::Info => "INFO",
                    LogLevel::Warning => "WARNING",
                    LogLevel::Error => "ERROR",
                }
                .to_string(),
            );
        }
        if self.no_exceptions == Some(true) {
            args.push("--no-exceptions".to_string());
        }
        if self.save_playlist == Some(true) {
            args.push("--save-playlist".to_string());
        }
        // When set, GAMDL ignores its own ~/.gamdl/config.json. We typically
        // enable this so that the GUI's settings are the sole source of truth
        // and do not conflict with a user's pre-existing GAMDL config.
        if self.no_config_file == Some(true) {
            args.push("--no-config-file".to_string());
        }

        // --- Artist auto-select (GAMDL >= 2.9.1) ---
        if let Some(ref mode) = self.artist_auto_select {
            args.push("--artist-auto-select".to_string());
            args.push(mode.to_cli_string().to_string());
        }

        args
    }
}

// ============================================================
// Unit Tests
// ============================================================

// ============================================================
// GAMDL 4.0 command line (prepared ahead of release)
// ============================================================
//
// First written against the upstream `4.0` branch (2 Nov 2026), then
// corrected for the released GAMDL 4.0.0 (12 Nov 2026, `gamdl/cli/options.py`
// at tag `v4.0.0`), whose option parser was given this builder's output and
// read it as intended. Not yet finished support: it is used only when the
// installed GAMDL reports a major version of 4 or more, and the install path
// refuses 4.x until `HIGHEST_DRIVABLE_MAJOR` is raised. Every 3.x download
// keeps using `to_cli_args` above, unchanged.
//
// Full option-by-option comparison: `.github/audits/gamdl-v4.0-preview-audit.md`.

/// The metadata fields GAMDL 4.0 accepts in `--exclude-tags`: the fields
/// of its `Tags` record (`gamdl/download/tags.py`) plus `cover`.
///
/// 4.0 refuses the whole run if any name is not on this list, so names
/// are translated (see [`v4_exclude_tag_name`]) and anything it would not
/// recognise is left out rather than passed on.
pub const GAMDL_V4_TAG_NAMES: &[&str] = &[
    "title",
    "artist",
    "album",
    "album_artist",
    "title_id",
    "artist_id",
    "album_id",
    "track_number",
    "track_total",
    "disc_number",
    "disc_total",
    "release_date",
    "genre",
    "genre_id",
    "isrc",
    "xid",
    "title_sort",
    "artist_sort",
    "album_sort",
    "composer",
    "composer_id",
    "composer_sort",
    "copyright",
    "comment",
    "compilation",
    "gapless",
    "explicit",
    "storefront",
    "media_type",
    "rating",
    "lyrics",
    "cover",
];

/// The song codec names GAMDL 4.0 accepts in `--song-codec-priority`
/// (`gamdl/media/song/enums.py`). Same names as 3.6 and later; the
/// interactive `ask` choice is no longer a codec.
const GAMDL_V4_SONG_CODECS: &[&str] = &[
    "aac-web",
    "aac-he-web",
    "aac",
    "aac-he",
    "aac-binaural",
    "aac-downmix",
    "aac-he-binaural",
    "aac-he-downmix",
    "atmos",
    "ac3",
    "alac",
    // Released 4.0.0 splits ALAC into two named tiers as well.
    "alac-lossless",
    "alac-hires",
];

/// Translates a 3.x `--exclude-tags` name to its 4.0 name, or `None` when
/// 4.0 has no such field.
///
/// Three fields were renamed in 4.0: `track` → `track_number`, `disc` →
/// `disc_number`, `date` → `release_date`. Everything else either kept its
/// name or is on neither list.
#[must_use]
pub fn v4_exclude_tag_name(name: &str) -> Option<&'static str> {
    let translated = match name.trim() {
        "track" => "track_number",
        "disc" => "disc_number",
        "date" => "release_date",
        other => other,
    };
    GAMDL_V4_TAG_NAMES
        .iter()
        .copied()
        .find(|known| *known == translated)
}

/// Adds a GAMDL 4/5 flag and its value as two separate arguments, in that
/// order.
fn push_rip_arg(args: &mut Vec<String>, flag: &str, value: String) {
    args.push(flag.to_string());
    args.push(value);
}

/// Rewrites a comma-separated codec list into names 4.0 accepts: the 3.x
/// spellings `aac-legacy` / `aac-he-legacy` become `aac-web` /
/// `aac-he-web` (the rename 3.6 made), and anything 4.0 does not know —
/// including `ask` — is dropped. Order is kept and repeats removed.
fn v4_song_codec_priority(list: &str) -> Option<String> {
    let mut out: Vec<&'static str> = Vec::new();
    for raw in list.split(',') {
        let name = match raw.trim() {
            "aac-legacy" => "aac-web",
            "aac-he-legacy" => "aac-he-web",
            other => other,
        };
        if let Some(known) = GAMDL_V4_SONG_CODECS.iter().copied().find(|c| *c == name) {
            if !out.contains(&known) {
                out.push(known);
            }
        }
    }
    (!out.is_empty()).then(|| out.join(","))
}

/// Keeps only `h264` / `h265` from a comma-separated video codec list.
fn v4_music_video_codec_priority(list: &str) -> Option<String> {
    let mut out: Vec<&'static str> = Vec::new();
    for raw in list.split(',') {
        let known = match raw.trim() {
            "h264" => "h264",
            "h265" => "h265",
            _ => continue,
        };
        if !out.contains(&known) {
            out.push(known);
        }
    }
    (!out.is_empty()).then(|| out.join(","))
}

impl VideoResolution {
    /// The picture height in lines, which is how GAMDL 4.0 takes the
    /// resolution ceiling (`--max-height`).
    #[must_use]
    pub fn height(&self) -> u32 {
        match self {
            Self::P2160 => 2160,
            Self::P1440 => 1440,
            Self::P1080 => 1080,
            Self::P720 => 720,
            Self::P540 => 540,
            Self::P480 => 480,
            Self::P360 => 360,
            Self::P240 => 240,
        }
    }
}

impl GamdlOptions {
    /// The options for GAMDL 4.0's `rip` command, built from the same
    /// settings as [`Self::to_cli_args`].
    ///
    /// Returns only the options. The launcher, the group-level
    /// `--no-config`, the `rip` command name and the links are added by
    /// `gamdl_service::build_gamdl_command`, which is the only caller.
    ///
    /// What changes, in brief (the audit has the full table):
    ///
    /// - renamed: `--output-path` → `--output-dir`; `--music-video-resolution`
    ///   → `--max-height` (a number); `--music-video-remux-format` →
    ///   `--music-video-container`; `--wvd-path` / `--prd-path` →
    ///   `--device-path`; `--no-synced-lyrics` → `--no-lyrics-file`;
    ///   `--synced-lyrics-format` → `--lyrics-file-format`;
    ///   `--use-wrapper` → `--auth-mode wrapper`; `--overwrite` stays
    ///   `--overwrite`, a plain switch with NO value after it in the
    ///   released 4.0.0 (a value would be read as an extra link);
    /// - always sent: `--auth-mode` (with none, 4.0 opens an interactive
    ///   sign-in wizard, which has nobody to answer it here),
    ///   `--no-progress` (its progress display is for a terminal),
    ///   `--no-database` (its own download database would skip MeedyaDL's
    ///   deliberate re-runs) and `--no-tracebacks` (its traceback section
    ///   has message-less error lines); the caller also always sends
    ///   `--output-dir`;
    /// - `--cover-size` becomes `--embedded-cover-size`, from 4.0.1 only
    ///   (4.0.0 has no size option), always as a number, never `max`;
    ///   `--use-album-date` and
    ///   `--date-tag-template` are also sent from 4.0.1 only;
    /// - not sent, because 4.x has no such option: the four helper
    ///   program paths (it starts no outside program),
    ///   `--synced-lyrics-only` (no lyrics-only mode), `--download-mode`,
    ///   `--log-level`,
    ///   `--no-exceptions`, `--wrapper-m3u8-ip`, `--wrapper-account-url`,
    ///   `--read-urls-as-txt`, `--no-config-file` (replaced by the group's
    ///   `--no-config`, which the caller always adds);
    /// - `--save-cover` (and its size, `--file-cover-size`) are sent from
    ///   4.0.2 only, and only when "Save Cover Art" is on. GAMDL 4.0.0
    ///   and 4.0.1 save one picture per TRACK, named after the track,
    ///   instead of one `Cover.jpg` per album, so asking for it would
    ///   scatter a copy beside every song; 4.0.2 shares one `Cover` file
    ///   per album folder again, as GAMDL 3 did (music videos keep a
    ///   picture named after the video). On 4.0.0 and 4.0.1 MeedyaDL's own
    ///   cover step writes the album picture instead — but only when it
    ///   has the album's details from Apple Music, which needs MusicKit
    ///   credentials and does not happen for library links; without them
    ///   there is no saved cover file there (the picture inside each
    ///   track is unaffected);
    /// - not sent: PlayReady (see below) — 4.x downloads use Widevine;
    /// - `all` in the tags to leave out becomes `--no-tag`.
    ///
    /// Any option 4.0 does not know ends the run before anything
    /// downloads, so nothing here is passed on unchecked: codec names and
    /// tag names are translated and filtered, not forwarded.
    #[must_use]
    pub fn to_cli_args_v4(&self) -> Vec<String> {
        let mut args = self.sign_in_args_v4();
        args.extend(self.rip_shared_args());
        args
    }

    /// The `rip` options for GAMDL 5: its own sign-in options, then
    /// everything it shares with 4.x. `apple_auth_path` is the file GAMDL
    /// keeps the Apple Account sign-in in.
    ///
    /// Nothing in the app reaches this while GAMDL 5 is refused (D-114).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn to_cli_args_v5(&self, apple_auth_path: &str) -> Vec<String> {
        let mut args = self.sign_in_args_v5(apple_auth_path);
        args.extend(self.rip_shared_args());
        // 5.0 can fetch the lyrics file alone. The caller
        // (`gamdl_rip_args`) refuses the request below 5.0, so the flag is
        // only ever reached on a release that has it.
        if self.synced_lyrics_only == Some(true) {
            args.push("--lyrics-only".to_string());
        }
        args
    }

    /// GAMDL 4.x's sign-in and unlocking options.
    fn sign_in_args_v4(&self) -> Vec<String> {
        use crate::services::gamdl_capabilities::{supports, GamdlFeature};
        let mut args: Vec<String> = Vec::new();

        // --- Sign-in ---
        // Always say which method, so 4.0 never opens its wizard.
        if self.use_wrapper == Some(true) {
            push_rip_arg(&mut args, "--auth-mode", "wrapper".to_string());
            if let Some(url) = self.effective_wrapper_url() {
                push_rip_arg(&mut args, "--wrapper-url", url);
            }
            // GAMDL 4.1 and newer (Wrapper v2 1.0.0) has no separate
            // decryption address: its options were removed, and sending
            // them stops the whole run with "No such option". They are
            // sent only on 3.8.2 to 4.0.x.
            let decrypt_address = if supports(GamdlFeature::WrapperDecryptHostPort) {
                self.effective_decrypt_address(true)
            } else {
                None
            };
            if let Some(addr) = decrypt_address {
                if let Some((host, port)) =
                    crate::utils::wrapper_address::split_decrypt_address(&addr)
                {
                    // 4.0 checks the port is a number from 1 to 65535 and
                    // refuses the run otherwise; leave its default in
                    // place rather than send one it would refuse.
                    if port.parse::<u16>().is_ok_and(|p| p > 0) && !host.is_empty() {
                        push_rip_arg(&mut args, "--wrapper-decrypt-host", host);
                        push_rip_arg(&mut args, "--wrapper-decrypt-port", port);
                    }
                }
            }
        } else {
            push_rip_arg(&mut args, "--auth-mode", "cookies".to_string());
        }
        if let Some(ref path) = self.cookies_path {
            push_rip_arg(&mut args, "--cookies-path", path.clone());
        }
        if let Some(ref lang) = self.language {
            push_rip_arg(&mut args, "--language", lang.clone());
        }

        // --- Unlocking protected tracks ---
        // One device-file option now serves both methods.
        //
        // PlayReady is NOT passed on, even when chosen. 4.0 needs its
        // optional `playready` extra for it, and `pip_target_spec` installs
        // only the Widevine one (the PlayReady extra pulls in a
        // `cryptography` range with no Windows ARM64 build). Without the
        // extra, 4.0 stops the whole run before downloading anything
        // ("Required DRM backend or default device is not available"), so
        // passing it would turn every download into a failure. Widevine is
        // what 3.x users had before PlayReady existed. Revisit together
        // with the install extra — follow-up 2 in the 4.0 audit.
        if let Some(ref path) = self.wvd_path {
            push_rip_arg(&mut args, "--device-path", path.clone());
        }

        args
    }

    /// GAMDL 5's sign-in and unlocking options. It has one way of signing
    /// in, so no `--auth-mode`, cookies or wrapper option is ever sent (5.x
    /// stops on them). `--drm-fallback` and `--disable-kotone` are left at
    /// GAMDL's own defaults.
    #[cfg_attr(not(test), allow(dead_code))]
    fn sign_in_args_v5(&self, apple_auth_path: &str) -> Vec<String> {
        let mut args: Vec<String> = Vec::new();
        push_rip_arg(&mut args, "--apple-auth-path", apple_auth_path.to_string());
        if let Some(ref lang) = self.language {
            push_rip_arg(&mut args, "--language", lang.clone());
        }
        if let Some(ref path) = self.wvd_path {
            push_rip_arg(&mut args, "--widevine-device-path", path.clone());
        }
        args
    }

    /// The `rip` options GAMDL 4.x and 5.x spell the same way.
    fn rip_shared_args(&self) -> Vec<String> {
        let mut args: Vec<String> = Vec::new();

        // --- Audio and video ---
        let song_priority = self.song_codec_priority.clone().or_else(|| {
            self.song_codec
                .as_ref()
                .map(|c| c.to_cli_string().to_string())
        });
        if let Some(list) = song_priority.as_deref().and_then(v4_song_codec_priority) {
            push_rip_arg(&mut args, "--song-codec-priority", list);
        }
        if let Some(list) = self
            .music_video_codec_priority
            .as_deref()
            .and_then(v4_music_video_codec_priority)
        {
            push_rip_arg(&mut args, "--music-video-codec-priority", list);
        }
        if let Some(ref resolution) = self.music_video_resolution {
            push_rip_arg(&mut args, "--max-height", resolution.height().to_string());
        }
        if let Some(container) = self
            .music_video_remux_format
            .as_deref()
            .map(str::trim)
            .filter(|c| *c == "m4v" || *c == "mp4")
        {
            push_rip_arg(&mut args, "--music-video-container", container.to_string());
        }
        // The 3.x values `best` and `ask` do not exist in 4.0 (it names
        // Apple's own quality variants instead, best first by default), so
        // there is nothing to translate them into: leaving the option out
        // gets the best available, which is what `best` meant.

        // --- Artwork, lyrics, tags ---
        // `raw` (the original file) is not offered by 4.x; leaving the
        // format out gets its default, JPEG.
        match self.cover_format {
            Some(CoverFormat::Jpg) => push_rip_arg(&mut args, "--cover-format", "jpg".to_string()),
            Some(CoverFormat::Png) => push_rip_arg(&mut args, "--cover-format", "png".to_string()),
            Some(CoverFormat::Raw) | None => {}
        }
        // Size of the picture inside each file (4.0.1 and later; 4.0.0 has
        // no such option and would stop on it). Sent as the number for
        // every format, `raw` included. 4.x's other choice, `max`, is
        // deliberately not used: for an artwork address without a size
        // placeholder it raises an error and the song fails, where a number
        // just leaves the address as it is (read in 4.0.1's
        // `media/cover.py`, `get_formatted_url`). MeedyaDL's default size,
        // 10000, already asks for the largest picture Apple has. A size of
        // 0 is not something 4.x accepts, so it is left to 4.x's default
        // (1200) rather than sent.
        let restored_in_4_0_1 = crate::services::gamdl_capabilities::supports(
            crate::services::gamdl_capabilities::GamdlFeature::GamdlFourRestoredOptions,
        );
        if restored_in_4_0_1 {
            if let Some(size) = self.cover_size.filter(|s| *s > 0) {
                push_rip_arg(&mut args, "--embedded-cover-size", size.to_string());
            }
            // The album's release date instead of the song's, and the form
            // the date is written in (both 4.0.1 and later, same as 3.x).
            // An empty template is refused by 4.x, so it is not sent.
            if self.use_album_date == Some(true) {
                args.push("--use-album-date".to_string());
            }
            if let Some(template) = self
                .date_tag_template
                .as_deref()
                .filter(|t| !t.trim().is_empty())
            {
                push_rip_arg(&mut args, "--date-tag-template", template.to_string());
            }
        }
        // Saved cover picture (4.0.2 and later, where it is one shared
        // `Cover` file per album folder again). Earlier 4.x saves one per
        // track, so nothing is sent there. The size is a number, never
        // `max`, for the same reason as the embedded size above, and
        // `--file-cover-size` is also new in 4.0.1, so it needs both gates.
        if crate::services::gamdl_capabilities::supports(
            crate::services::gamdl_capabilities::GamdlFeature::GamdlFourSharedAlbumCover,
        ) && self.save_cover == Some(true)
        {
            args.push("--save-cover".to_string());
            if restored_in_4_0_1 {
                if let Some(size) = self.cover_size.filter(|s| *s > 0) {
                    push_rip_arg(&mut args, "--file-cover-size", size.to_string());
                }
            }
        }
        // `all` meant "write no tags at all" in 3.x; 4.0 says that with
        // `--no-tag` and has no `all` tag name, so it is translated rather
        // than quietly dropped (which would have written every tag).
        let exclude_all = self
            .exclude_tags
            .as_deref()
            .is_some_and(|tags| tags.split(',').any(|t| t.trim() == "all"));
        if exclude_all {
            args.push("--no-tag".to_string());
        } else if let Some(ref tags) = self.exclude_tags {
            let mut names: Vec<&'static str> = Vec::new();
            for name in tags.split(',').filter_map(v4_exclude_tag_name) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            if !names.is_empty() {
                push_rip_arg(&mut args, "--exclude-tags", names.join(","));
            }
        }
        // Lyrics files (released 4.0.0): `--no-lyrics-file` turns the
        // separate file off; otherwise `--lyrics-file-format` picks it. The
        // release added `ttml` back, which is what all of MeedyaDL's own
        // lyrics formats are built from (Enhanced LRC, WebVTT, styled SRT,
        // ASS, Lyricsfile). Lyrics inside the music file stay 4.0's default
        // (plain text); MeedyaDL writes its own there later.
        //
        // The word-by-word file (`enhanced-ttml`) is asked for only by the
        // lyrics pass that fills in tracks MeedyaDL's own lookup could not
        // check, and only from 4.0.2 (the first release checked to handle
        // it; earlier 4.x gets the plain `.ttml`).
        let word_timed = self.word_timed_lyrics_file == Some(true)
            && crate::services::gamdl_capabilities::supports(
                crate::services::gamdl_capabilities::GamdlFeature::GamdlFourWordTimedLyricsFile,
            );
        if self.no_synced_lyrics == Some(true) {
            args.push("--no-lyrics-file".to_string());
        } else if word_timed {
            push_rip_arg(
                &mut args,
                "--lyrics-file-format",
                "enhanced-ttml".to_string(),
            );
        } else if let Some(ref format) = self.synced_lyrics_format {
            push_rip_arg(
                &mut args,
                "--lyrics-file-format",
                format.to_cli_string().to_string(),
            );
        }

        // --- Where files go ---
        if let Some(ref path) = self.output_path {
            push_rip_arg(&mut args, "--output-dir", path.clone());
        }
        if let Some(ref path) = self.temp_path {
            push_rip_arg(&mut args, "--temp-path", path.clone());
        }
        // An on/off switch in the released 4.0.0 (the branch had
        // `--overwrite skip|replace|error`).
        if self.overwrite == Some(true) {
            args.push("--overwrite".to_string());
        }
        if let Some(truncate) = self.truncate.filter(|t| *t > 0) {
            push_rip_arg(&mut args, "--truncate", truncate.to_string());
        }
        for (flag, value) in [
            ("--album-folder-template", &self.album_folder_template),
            (
                "--compilation-folder-template",
                &self.compilation_folder_template,
            ),
            ("--no-album-folder-template", &self.no_album_folder_template),
            ("--playlist-folder-template", &self.playlist_folder_template),
            (
                "--single-disc-file-template",
                &self.single_disc_file_template,
            ),
            ("--multi-disc-file-template", &self.multi_disc_file_template),
            ("--no-album-file-template", &self.no_album_file_template),
            ("--playlist-file-template", &self.playlist_file_template),
        ] {
            if let Some(template) = value {
                push_rip_arg(&mut args, flag, template.clone());
            }
        }
        if self.save_playlist == Some(true) {
            args.push("--save-playlist".to_string());
        }

        // --- Which items an artist link means ---
        // Without this, 4.0 needs a person to pick from a menu and stops.
        if let Some(ref mode) = self.artist_auto_select {
            push_rip_arg(
                &mut args,
                "--artist-auto-select",
                mode.to_cli_string().to_string(),
            );
        }

        // Its progress display is drawn for a terminal; the per-item
        // result lines are what MeedyaDL reads.
        args.push("--no-progress".to_string());
        // Released 4.0.0 keeps its own download database, ON by default,
        // and skips anything it has recorded as already downloaded.
        // MeedyaDL keeps its own history and deliberately runs GAMDL again
        // over albums it has already fetched (filling gaps, the
        // extra-format copies, re-downloads), so GAMDL's database would
        // quietly turn those runs into "skipped".
        args.push("--no-database".to_string());
        // An unexpected failure would otherwise add an "Exception
        // tracebacks" section whose `✗ <title>` lines have no message,
        // which MeedyaDL cannot tell apart from a real error line. The
        // error list still names the error's type in brackets.
        args.push("--no-tracebacks".to_string());

        args
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ----------------------------------------------------------
    // SongCodec::to_cli_string
    // ----------------------------------------------------------

    #[test]
    fn song_codec_cli_strings() {
        assert_eq!(SongCodec::Alac.to_cli_string(), "alac");
        assert_eq!(SongCodec::Atmos.to_cli_string(), "atmos");
        assert_eq!(SongCodec::Ac3.to_cli_string(), "ac3");
        assert_eq!(SongCodec::AacBinaural.to_cli_string(), "aac-binaural");
        assert_eq!(SongCodec::Aac.to_cli_string(), "aac");
        assert_eq!(SongCodec::AacLegacy.to_cli_string(), "aac-legacy");
        assert_eq!(SongCodec::AacHeLegacy.to_cli_string(), "aac-he-legacy");
        assert_eq!(SongCodec::AacHe.to_cli_string(), "aac-he");
        assert_eq!(SongCodec::AacDownmix.to_cli_string(), "aac-downmix");
        assert_eq!(SongCodec::AacHeBinaural.to_cli_string(), "aac-he-binaural");
        assert_eq!(SongCodec::AacHeDownmix.to_cli_string(), "aac-he-downmix");
    }

    // ----------------------------------------------------------
    // SongCodec::display_name
    // ----------------------------------------------------------

    #[test]
    fn song_codec_display_names() {
        // Non-experimental (reliable with cookie auth)
        assert_eq!(
            SongCodec::AacLegacy.display_name(),
            "AAC Legacy (256kbps at up to 44.1kHz)"
        );
        assert_eq!(
            SongCodec::AacHeLegacy.display_name(),
            "AAC-HE Legacy (64kbps)"
        );

        // Experimental (may fail without Wrapper service)
        assert_eq!(
            SongCodec::Alac.display_name(),
            "Lossless (ALAC) (Experimental)"
        );
        assert_eq!(
            SongCodec::Atmos.display_name(),
            "Dolby Atmos (Experimental)"
        );
        assert_eq!(
            SongCodec::Ac3.display_name(),
            "Dolby Digital (AC3) (Experimental)"
        );
        assert_eq!(
            SongCodec::AacBinaural.display_name(),
            "AAC (256kbps) Binaural (Experimental)"
        );
        assert_eq!(
            SongCodec::Aac.display_name(),
            "AAC (256kbps at up to 48kHz) (Experimental)"
        );
        assert_eq!(SongCodec::AacHe.display_name(), "AAC-HE (Experimental)");
        assert_eq!(
            SongCodec::AacDownmix.display_name(),
            "AAC Downmix (Experimental)"
        );
        assert_eq!(
            SongCodec::AacHeBinaural.display_name(),
            "AAC-HE Binaural (Experimental)"
        );
        assert_eq!(
            SongCodec::AacHeDownmix.display_name(),
            "AAC-HE Downmix (Experimental)"
        );
    }

    // ----------------------------------------------------------
    // VideoResolution::to_cli_string
    // ----------------------------------------------------------

    #[test]
    fn video_resolution_cli_strings() {
        assert_eq!(VideoResolution::P2160.to_cli_string(), "2160p");
        assert_eq!(VideoResolution::P1440.to_cli_string(), "1440p");
        assert_eq!(VideoResolution::P1080.to_cli_string(), "1080p");
        assert_eq!(VideoResolution::P720.to_cli_string(), "720p");
        assert_eq!(VideoResolution::P540.to_cli_string(), "540p");
        assert_eq!(VideoResolution::P480.to_cli_string(), "480p");
        assert_eq!(VideoResolution::P360.to_cli_string(), "360p");
        assert_eq!(VideoResolution::P240.to_cli_string(), "240p");
    }

    // ----------------------------------------------------------
    // VideoCodec
    // ----------------------------------------------------------

    #[test]
    fn video_codec_cli_strings_match_gamdl() {
        assert_eq!(VideoCodec::H265.to_cli_string(), "h265");
        assert_eq!(VideoCodec::H264.to_cli_string(), "h264");
    }

    #[test]
    fn video_codec_from_cli_str_accepts_whitespace_and_case() {
        assert_eq!(VideoCodec::from_cli_str(" H265 "), Some(VideoCodec::H265));
        assert_eq!(VideoCodec::from_cli_str("h264"), Some(VideoCodec::H264));
    }

    #[test]
    fn video_codec_from_cli_str_rejects_ask_and_junk() {
        // "ask" is a real GAMDL value, but it opens an interactive terminal
        // prompt MeedyaDL has no terminal to answer, so it must never parse.
        assert_eq!(VideoCodec::from_cli_str("ask"), None);
        assert_eq!(VideoCodec::from_cli_str("vp9"), None);
        assert_eq!(VideoCodec::from_cli_str(""), None);
    }

    // ----------------------------------------------------------
    // LyricsFormat::to_cli_string
    // ----------------------------------------------------------

    #[test]
    fn lyrics_format_cli_strings() {
        assert_eq!(LyricsFormat::Lrc.to_cli_string(), "lrc");
        assert_eq!(LyricsFormat::Srt.to_cli_string(), "srt");
        assert_eq!(LyricsFormat::Ttml.to_cli_string(), "ttml");
    }

    // ----------------------------------------------------------
    // CoverFormat::to_cli_string
    // ----------------------------------------------------------

    #[test]
    fn cover_format_cli_strings() {
        assert_eq!(CoverFormat::Jpg.to_cli_string(), "jpg");
        assert_eq!(CoverFormat::Png.to_cli_string(), "png");
        assert_eq!(CoverFormat::Raw.to_cli_string(), "raw");
    }

    // ----------------------------------------------------------
    // GamdlOptions::to_cli_args -- empty (all None)
    // ----------------------------------------------------------

    #[test]
    fn empty_options_produce_no_args() {
        let options = GamdlOptions::default();
        assert!(options.to_cli_args().is_empty());
    }

    // ----------------------------------------------------------
    // GamdlOptions::to_cli_args -- enum-valued options
    // ----------------------------------------------------------

    /// `song_codec` alone still yields a working CLI — but via
    /// `--song-codec-priority <single-codec>`, not the removed-in-v2.9.1
    /// `--song-codec` flag. This exercises the `or_else` promotion branch
    /// in `audio_cli_args` (the fix for #614).
    #[test]
    fn song_codec_promotes_to_priority_csv() {
        let options = GamdlOptions {
            song_codec: Some(SongCodec::Alac),
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert_eq!(args, vec!["--song-codec-priority", "alac"]);
        assert!(!args.iter().any(|a| a == "--song-codec"));
    }

    /// Native priority chain takes precedence over the scalar `song_codec`.
    #[test]
    fn song_codec_priority_wins_over_scalar() {
        let options = GamdlOptions {
            song_codec: Some(SongCodec::Alac),
            song_codec_priority: Some("atmos,alac,aac".to_string()),
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert_eq!(args, vec!["--song-codec-priority", "atmos,alac,aac"]);
    }

    /// Both-`None` emits no codec arg at all (existing invariant preserved).
    #[test]
    fn song_codec_both_none_emits_nothing() {
        let options = GamdlOptions::default();
        let args = options.to_cli_args();
        assert!(!args.iter().any(|a| a == "--song-codec"));
        assert!(!args.iter().any(|a| a == "--song-codec-priority"));
    }

    #[test]
    fn video_resolution_option() {
        let options = GamdlOptions {
            music_video_resolution: Some(VideoResolution::P1080),
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert_eq!(args, vec!["--music-video-resolution", "1080p"]);
    }

    #[test]
    fn lyrics_format_option() {
        let options = GamdlOptions {
            synced_lyrics_format: Some(LyricsFormat::Ttml),
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert_eq!(args, vec!["--synced-lyrics-format", "ttml"]);
    }

    // ----------------------------------------------------------
    // GamdlOptions::to_cli_args -- boolean flags
    // ----------------------------------------------------------

    #[test]
    fn boolean_true_emits_flag() {
        let options = GamdlOptions {
            overwrite: Some(true),
            ..Default::default()
        };
        assert!(options.to_cli_args().contains(&"--overwrite".to_string()));
    }

    #[test]
    fn boolean_false_omits_flag() {
        let options = GamdlOptions {
            overwrite: Some(false),
            ..Default::default()
        };
        assert!(!options.to_cli_args().contains(&"--overwrite".to_string()));
    }

    #[test]
    fn boolean_none_omits_flag() {
        let options = GamdlOptions {
            overwrite: None,
            ..Default::default()
        };
        assert!(!options.to_cli_args().contains(&"--overwrite".to_string()));
    }

    // ----------------------------------------------------------
    // GamdlOptions::to_cli_args -- cover size formatting
    // ----------------------------------------------------------

    #[test]
    fn cover_size_formatted_as_integer() {
        let options = GamdlOptions {
            cover_size: Some(1200),
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert!(args.contains(&"--cover-size".to_string()));
        assert!(args.contains(&"1200".to_string()));
    }

    // ----------------------------------------------------------
    // GamdlOptions::to_cli_args -- string-valued options
    // ----------------------------------------------------------

    #[test]
    fn output_path_option() {
        let options = GamdlOptions {
            output_path: Some("/tmp/music".to_string()),
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert_eq!(args, vec!["--output-path", "/tmp/music"]);
    }

    #[test]
    fn language_option() {
        let options = GamdlOptions {
            language: Some("ja-JP".to_string()),
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert_eq!(args, vec!["--language", "ja-JP"]);
    }

    #[test]
    fn wrapper_m3u8_ip_option() {
        // The --wrapper-m3u8-ip CLI flag is GAMDL v3.1 — v3.5.x only.
        // Pre-3.1 didn't recognise the flag at all; v3.6 removed it
        // alongside the wrapper-v2 single-endpoint redesign (#853).
        // Set the version cache to a supporting release so the gate
        // emits the flag. Holds the cross-module capability lock to
        // serialise against other tests that mutate the cache.
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        set_detected_version(Some("3.5.2".to_string()));
        let options = GamdlOptions {
            wrapper_m3u8_ip: Some("127.0.0.1:20020".to_string()),
            ..Default::default()
        };
        let args = options.to_cli_args();
        set_detected_version(None);
        assert_eq!(args, vec!["--wrapper-m3u8-ip", "127.0.0.1:20020"]);
    }

    #[test]
    fn wrapper_v2_decrypt_host_port_split_on_v382() {
        // GAMDL 3.8.2 splits wrapper-v2 decryption off the HTTP
        // `--wrapper-url` endpoint onto its own native TCP host/port
        // pair. MeedyaDL reuses the existing combined
        // `wrapper_decrypt_ip` setting and splits it at the last `:`.
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        set_detected_version(Some("3.8.2".to_string()));
        let options = GamdlOptions {
            wrapper_url: Some("http://192.168.1.50".to_string()),
            wrapper_decrypt_ip: Some("192.168.1.50:10020".to_string()),
            ..Default::default()
        };
        let args = options.to_cli_args();
        set_detected_version(None);

        assert!(args.contains(&"--wrapper-url".to_string()));
        assert!(args.contains(&"--wrapper-decrypt-host".to_string()));
        assert!(args.contains(&"192.168.1.50".to_string()));
        assert!(args.contains(&"--wrapper-decrypt-port".to_string()));
        assert!(args.contains(&"10020".to_string()));
        assert!(!args.contains(&"--wrapper-decrypt-ip".to_string()));
    }

    #[test]
    fn blank_decrypt_address_follows_the_wrapper_url_when_the_command_is_built() {
        // Options merged while the GAMDL version was still unknown (queue
        // restore) hold only the typed value, so a remote wrapper's host is
        // still found once the version is known (#1433).
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        set_detected_version(None);
        let options = GamdlOptions {
            use_wrapper: Some(true),
            wrapper_url: Some("http://192.168.1.20:80".to_string()),
            wrapper_account_url: Some("http://127.0.0.1:30020".to_string()),
            wrapper_decrypt_ip: Some(String::new()),
            ..Default::default()
        };
        set_detected_version(Some("3.8.2".to_string()));
        let args = options.to_cli_args();
        set_detected_version(None);
        let at = args
            .iter()
            .position(|a| a == "--wrapper-decrypt-host")
            .unwrap();
        assert_eq!(args[at + 1], "192.168.1.20");
        assert_eq!(args[at + 3], "10020");
    }

    #[test]
    fn merge_keeps_a_blank_decrypt_address_and_the_m3u8_address_while_the_version_is_unknown() {
        // Items restored at startup are merged before the GAMDL version is
        // known. Nothing derived may be stored then (#1433).
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        set_detected_version(None);
        let settings = crate::models::settings::AppSettings {
            use_wrapper: true,
            wrapper_url: "http://192.168.1.20:80".to_string(),
            wrapper_account_url: "http://192.168.1.20:30020".to_string(),
            wrapper_m3u8_ip: "192.168.1.20:20020".to_string(),
            wrapper_decrypt_ip: String::new(),
            ..Default::default()
        };
        let merged = crate::services::download_queue::merge_options(None, &settings, None);
        assert_eq!(merged.wrapper_decrypt_ip.as_deref(), Some(""));
        assert_eq!(
            merged.wrapper_m3u8_ip.as_deref(),
            Some("192.168.1.20:20020")
        );

        set_detected_version(Some("3.8.2".to_string()));
        let args = merged.to_cli_args();
        assert!(!args.contains(&"--wrapper-m3u8-ip".to_string()));
        set_detected_version(Some("3.1".to_string()));
        let args = merged.to_cli_args();
        set_detected_version(None);
        let at = args.iter().position(|a| a == "--wrapper-m3u8-ip").unwrap();
        assert_eq!(args[at + 1], "192.168.1.20:20020");
        let at = args
            .iter()
            .position(|a| a == "--wrapper-decrypt-ip")
            .unwrap();
        assert_eq!(args[at + 1], "192.168.1.20:10020");
    }

    #[test]
    fn merge_then_build_on_3_8_2_names_the_wrapper_url_host() {
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        set_detected_version(None);
        let settings = crate::models::settings::AppSettings {
            use_wrapper: true,
            wrapper_url: "http://192.168.1.20:80".to_string(),
            wrapper_decrypt_ip: String::new(),
            ..Default::default()
        };
        let merged = crate::services::download_queue::merge_options(None, &settings, None);
        assert_eq!(merged.wrapper_decrypt_ip.as_deref(), Some(""));
        set_detected_version(Some("3.8.2".to_string()));
        let args = merged.to_cli_args();
        set_detected_version(None);
        let at = args
            .iter()
            .position(|a| a == "--wrapper-decrypt-host")
            .unwrap();
        assert_eq!(args[at + 1], "192.168.1.20");
    }

    #[test]
    fn v4_blank_decrypt_address_names_the_wrapper_url_host() {
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        set_detected_version(Some("4.0.2".to_string()));
        let options = GamdlOptions {
            use_wrapper: Some(true),
            wrapper_url: Some("http://192.168.1.20:80".to_string()),
            wrapper_decrypt_ip: Some(String::new()),
            ..Default::default()
        };
        let args = options.to_cli_args_v4();
        set_detected_version(None);
        let at = args
            .iter()
            .position(|a| a == "--wrapper-decrypt-host")
            .unwrap();
        assert_eq!(args[at + 1], "192.168.1.20");
        assert_eq!(args[at + 3], "10020");
    }

    fn v4_wrapper_options(url: &str, decrypt: &str) -> GamdlOptions {
        GamdlOptions {
            use_wrapper: Some(true),
            wrapper_url: Some(url.to_string()),
            wrapper_decrypt_ip: Some(decrypt.to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn v4_1_never_sends_decrypt_options() {
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        for v in ["4.1.0", "4.1.1", "4.1.2"] {
            set_detected_version(Some(v.to_string()));
            let args =
                v4_wrapper_options("http://192.168.1.20:8080", "10.0.0.9:10020").to_cli_args_v4();
            set_detected_version(None);
            assert!(!args.contains(&"--wrapper-decrypt-host".to_string()), "{v}");
            assert!(!args.contains(&"--wrapper-decrypt-port".to_string()), "{v}");
            let at = args.iter().position(|a| a == "--wrapper-url").unwrap();
            assert_eq!(args[at + 1], "http://192.168.1.20:8080");
        }
    }

    #[test]
    fn v4_0_2_still_sends_decrypt_options() {
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        set_detected_version(Some("4.0.2".to_string()));
        let args = v4_wrapper_options("http://192.168.1.20", "10.0.0.9:10020").to_cli_args_v4();
        set_detected_version(None);
        let at = args
            .iter()
            .position(|a| a == "--wrapper-decrypt-host")
            .unwrap();
        assert_eq!(args[at + 1], "10.0.0.9");
        assert_eq!(args[at + 3], "10020");
    }

    #[test]
    fn v4_1_wrapper_url_blank_becomes_8080() {
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        set_detected_version(Some("4.1.1".to_string()));
        let args = v4_wrapper_options("", "").to_cli_args_v4();
        set_detected_version(None);
        let at = args.iter().position(|a| a == "--wrapper-url").unwrap();
        assert_eq!(args[at + 1], "http://127.0.0.1:8080");
    }

    #[test]
    fn v4_0_wrapper_url_blank_becomes_port_80() {
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        set_detected_version(Some("4.0.2".to_string()));
        let args = v4_wrapper_options("", "").to_cli_args_v4();
        set_detected_version(None);
        let at = args.iter().position(|a| a == "--wrapper-url").unwrap();
        assert_eq!(args[at + 1], "http://127.0.0.1");
        // The blank decryption address follows the address in use.
        let at = args
            .iter()
            .position(|a| a == "--wrapper-decrypt-host")
            .unwrap();
        assert_eq!(args[at + 1], "127.0.0.1");
    }

    #[test]
    fn blank_decrypt_address_follows_a_typed_wrapper_url_host() {
        // A typed, non-default host must reach the automatic decryption
        // address; the default host cannot tell this apart from the
        // fallback, this one can.
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        for v in ["3.9.1", "4.0.2"] {
            set_detected_version(Some(v.to_string()));
            let args = v4_wrapper_options("http://192.168.7.9:8080", "").to_cli_args_v4();
            set_detected_version(None);
            let at = args
                .iter()
                .position(|a| a == "--wrapper-decrypt-host")
                .unwrap_or_else(|| panic!("{v}: no decrypt host"));
            assert_eq!(args[at + 1], "192.168.7.9", "{v}");
        }
    }

    #[test]
    fn typed_wrapper_url_is_sent_as_typed_on_every_version() {
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        for v in ["3.9.1", "4.0.2", "4.1.1"] {
            set_detected_version(Some(v.to_string()));
            let args = v4_wrapper_options("http://127.0.0.1", "").to_cli_args_v4();
            set_detected_version(None);
            let at = args.iter().position(|a| a == "--wrapper-url").unwrap();
            assert_eq!(args[at + 1], "http://127.0.0.1", "{v}");
        }
    }

    #[test]
    fn blank_decrypt_address_on_the_older_wrapper_follows_the_account_url() {
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        set_detected_version(Some("3.5".to_string()));
        let options = GamdlOptions {
            use_wrapper: Some(true),
            wrapper_url: Some("http://127.0.0.1".to_string()),
            wrapper_account_url: Some("http://10.0.0.7:30020".to_string()),
            wrapper_decrypt_ip: Some(String::new()),
            ..Default::default()
        };
        let args = options.to_cli_args();
        set_detected_version(None);
        let at = args
            .iter()
            .position(|a| a == "--wrapper-decrypt-ip")
            .unwrap();
        assert_eq!(args[at + 1], "10.0.0.7:10020");
    }

    #[test]
    fn wrapper_v2_decrypt_host_port_strips_ipv6_brackets() {
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        set_detected_version(Some("3.8.2".to_string()));
        let options = GamdlOptions {
            wrapper_url: Some("http://[::1]".to_string()),
            wrapper_decrypt_ip: Some("[::1]:10020".to_string()),
            ..Default::default()
        };
        let args = options.to_cli_args();
        set_detected_version(None);
        let at = args
            .iter()
            .position(|a| a == "--wrapper-decrypt-host")
            .unwrap();
        assert_eq!(args[at + 1], "::1");
        assert_eq!(args[at + 3], "10020");
    }

    #[test]
    fn wrapper_v2_decrypt_host_port_absent_before_v382() {
        // Wrapper-v2 releases older than 3.8.2 (3.6 .. 3.8.1) don't
        // recognise the split flags at all — emitting them would crash
        // Click with "no such option". The split flags must be absent;
        // `--wrapper-url` (unrelated to the decrypt address) still
        // emits normally.
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        for v in ["3.6", "3.7.4", "3.8", "3.8.1"] {
            set_detected_version(Some(v.to_string()));
            let options = GamdlOptions {
                wrapper_url: Some("http://192.168.1.50".to_string()),
                wrapper_decrypt_ip: Some("192.168.1.50:10020".to_string()),
                ..Default::default()
            };
            let args = options.to_cli_args();
            assert!(
                !args.contains(&"--wrapper-decrypt-host".to_string()),
                "{v}: --wrapper-decrypt-host must be absent (added in 3.8.2)"
            );
            assert!(
                !args.contains(&"--wrapper-decrypt-port".to_string()),
                "{v}: --wrapper-decrypt-port must be absent (added in 3.8.2)"
            );
        }
        set_detected_version(None);
    }

    #[test]
    fn wrapper_v2_decrypt_host_port_malformed_value_skipped() {
        // A malformed `wrapper_decrypt_ip` (no `:` separator) must not
        // panic and must not emit a partial/broken flag pair.
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        set_detected_version(Some("3.8.2".to_string()));
        let options = GamdlOptions {
            wrapper_url: Some("http://192.168.1.50".to_string()),
            wrapper_decrypt_ip: Some("noport".to_string()),
            ..Default::default()
        };
        let args = options.to_cli_args();
        set_detected_version(None);

        assert!(!args.contains(&"--wrapper-decrypt-host".to_string()));
        assert!(!args.contains(&"--wrapper-decrypt-port".to_string()));
    }

    // ----------------------------------------------------------
    // GamdlOptions::to_cli_args -- mode enums
    // ----------------------------------------------------------

    #[test]
    fn download_mode_ytdlp() {
        let options = GamdlOptions {
            download_mode: Some(DownloadMode::Ytdlp),
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert_eq!(args, vec!["--download-mode", "ytdlp"]);
    }

    #[test]
    fn download_mode_nm3u8dlre() {
        let options = GamdlOptions {
            download_mode: Some(DownloadMode::Nm3u8dlre),
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert_eq!(args, vec!["--download-mode", "nm3u8dlre"]);
    }

    #[test]
    fn log_level_debug() {
        let options = GamdlOptions {
            log_level: Some(LogLevel::Debug),
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert_eq!(args, vec!["--log-level", "DEBUG"]);
    }

    // ----------------------------------------------------------
    // GamdlOptions::to_cli_args -- multiple options combined
    // ----------------------------------------------------------

    #[test]
    fn multiple_options_combined() {
        let options = GamdlOptions {
            song_codec: Some(SongCodec::Aac),
            save_cover: Some(true),
            cover_format: Some(CoverFormat::Jpg),
            overwrite: Some(true),
            language: Some("en-US".to_string()),
            ..Default::default()
        };
        let args = options.to_cli_args();

        // Verify all expected flags are present.
        // Post-#614, the scalar `song_codec` is promoted to a one-element
        // `--song-codec-priority` CSV on every supported GAMDL release.
        assert!(args.contains(&"--song-codec-priority".to_string()));
        assert!(args.contains(&"aac".to_string()));
        assert!(!args.iter().any(|a| a == "--song-codec"));
        assert!(args.contains(&"--save-cover".to_string()));
        assert!(args.contains(&"--cover-format".to_string()));
        assert!(args.contains(&"jpg".to_string()));
        assert!(args.contains(&"--overwrite".to_string()));
        assert!(args.contains(&"--language".to_string()));
        assert!(args.contains(&"en-US".to_string()));
    }

    // ----------------------------------------------------------
    // Serde roundtrip for SongCodec
    // ----------------------------------------------------------

    #[test]
    fn song_codec_serde_roundtrip() {
        let codec = SongCodec::AacBinaural;
        let json = serde_json::to_string(&codec).unwrap();
        assert_eq!(json, "\"aac-binaural\"");

        let deserialized: SongCodec = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, codec);
    }

    #[test]
    fn video_resolution_serde_roundtrip() {
        let res = VideoResolution::P1080;
        let json = serde_json::to_string(&res).unwrap();
        assert_eq!(json, "\"1080p\"");

        let deserialized: VideoResolution = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, res);
    }

    #[test]
    fn video_codec_serde_roundtrip() {
        let codec = VideoCodec::H265;
        let json = serde_json::to_string(&codec).unwrap();
        assert_eq!(json, "\"h265\"");

        let deserialized: VideoCodec = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, codec);
    }

    // ----------------------------------------------------------
    // song_codec_priority takes precedence over song_codec
    // ----------------------------------------------------------

    #[test]
    fn song_codec_priority_takes_precedence() {
        let options = GamdlOptions {
            song_codec: Some(SongCodec::Alac),
            song_codec_priority: Some("alac,aac,aac-legacy".to_string()),
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert!(args.contains(&"--song-codec-priority".to_string()));
        assert!(args.contains(&"alac,aac,aac-legacy".to_string()));
        assert!(!args.contains(&"--song-codec".to_string()));
    }

    /// When `song_codec_priority` is `None` the scalar `song_codec` value
    /// is promoted to a one-element `--song-codec-priority` CSV. The
    /// removed-in-v2.9.1 `--song-codec` flag must NEVER be emitted (#614).
    #[test]
    fn song_codec_promotes_when_priority_unset() {
        let options = GamdlOptions {
            song_codec: Some(SongCodec::Aac),
            song_codec_priority: None,
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert!(args.contains(&"--song-codec-priority".to_string()));
        assert!(args.contains(&"aac".to_string()));
        assert!(!args.iter().any(|a| a == "--song-codec"));
    }

    #[test]
    fn neither_codec_field_produces_no_codec_args() {
        let options = GamdlOptions {
            song_codec: None,
            song_codec_priority: None,
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert!(!args.contains(&"--song-codec".to_string()));
        assert!(!args.contains(&"--song-codec-priority".to_string()));
    }

    // ----------------------------------------------------------
    // playlist_folder_template capability gate (#618)
    //
    // These tests mutate the process-global capability cache so they
    // share a `Mutex` to avoid interfering with each other (same
    // pattern as the `gamdl_capabilities` module's own tests).
    // ----------------------------------------------------------

    // Note: tests below now use the cross-module
    // `capability_cache_test_lock` from `gamdl_capabilities`
    // so they serialise against EVERY other test that mutates
    // the version cache, not just the playlist-template ones.

    #[test]
    fn playlist_folder_template_emitted_on_v30_plus() {
        let _guard = crate::services::gamdl_capabilities::capability_cache_test_lock();
        crate::services::gamdl_capabilities::set_detected_version(Some("3.0".to_string()));
        let options = GamdlOptions {
            playlist_folder_template: Some("MyPlaylists/{playlist_artist}".to_string()),
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert!(args.contains(&"--playlist-folder-template".to_string()));
        assert!(args.contains(&"MyPlaylists/{playlist_artist}".to_string()));
        crate::services::gamdl_capabilities::set_detected_version(None);
    }

    #[test]
    fn playlist_folder_template_suppressed_on_v29x() {
        let _guard = crate::services::gamdl_capabilities::capability_cache_test_lock();
        crate::services::gamdl_capabilities::set_detected_version(Some("2.9.3".to_string()));
        let options = GamdlOptions {
            playlist_folder_template: Some("MyPlaylists/{playlist_artist}".to_string()),
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert!(
            !args.contains(&"--playlist-folder-template".to_string()),
            "v2.9.x must not receive --playlist-folder-template (no such option)"
        );
        crate::services::gamdl_capabilities::set_detected_version(None);
    }

    #[test]
    fn playlist_folder_template_suppressed_when_version_unknown() {
        let _guard = crate::services::gamdl_capabilities::capability_cache_test_lock();
        crate::services::gamdl_capabilities::set_detected_version(None);
        let options = GamdlOptions {
            playlist_folder_template: Some("MyPlaylists/{playlist_artist}".to_string()),
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert!(
            !args.contains(&"--playlist-folder-template".to_string()),
            "unknown-version default is 'no capability' per the module contract"
        );
    }

    // ----------------------------------------------------------
    // ArtistAutoSelect
    // ----------------------------------------------------------

    #[test]
    fn artist_auto_select_cli_strings() {
        assert_eq!(ArtistAutoSelect::MainAlbums.to_cli_string(), "main-albums");
        assert_eq!(
            ArtistAutoSelect::CompilationAlbums.to_cli_string(),
            "compilation-albums"
        );
        assert_eq!(ArtistAutoSelect::LiveAlbums.to_cli_string(), "live-albums");
        assert_eq!(ArtistAutoSelect::SinglesEps.to_cli_string(), "singles-eps");
        assert_eq!(ArtistAutoSelect::AllAlbums.to_cli_string(), "all-albums");
        assert_eq!(ArtistAutoSelect::TopSongs.to_cli_string(), "top-songs");
        assert_eq!(
            ArtistAutoSelect::MusicVideos.to_cli_string(),
            "music-videos"
        );
    }

    #[test]
    fn artist_auto_select_serde_roundtrip() {
        let mode = ArtistAutoSelect::TopSongs;
        let json = serde_json::to_string(&mode).unwrap();
        assert_eq!(json, "\"top-songs\"");

        let deserialized: ArtistAutoSelect = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, mode);
    }

    #[test]
    fn artist_auto_select_cli_arg() {
        let options = GamdlOptions {
            artist_auto_select: Some(ArtistAutoSelect::AllAlbums),
            ..Default::default()
        };
        let args = options.to_cli_args();
        assert!(args.contains(&"--artist-auto-select".to_string()));
        assert!(args.contains(&"all-albums".to_string()));
    }

    // ----------------------------------------------------------
    // SongCodec::from_cli_string
    // ----------------------------------------------------------

    #[test]
    fn from_cli_string_roundtrip() {
        // Every codec should round-trip through to_cli_string → from_cli_string
        let codecs = [
            SongCodec::Alac,
            SongCodec::Atmos,
            SongCodec::Ac3,
            SongCodec::AacBinaural,
            SongCodec::Aac,
            SongCodec::AacLegacy,
            SongCodec::AacHeLegacy,
            SongCodec::AacHe,
            SongCodec::AacDownmix,
            SongCodec::AacHeBinaural,
            SongCodec::AacHeDownmix,
        ];
        for codec in codecs {
            let cli = codec.to_cli_string().to_string();
            let parsed = SongCodec::from_cli_string(&cli);
            assert_eq!(parsed, Some(codec), "round-trip failed for {cli}");
        }
    }

    #[test]
    fn from_cli_string_unknown_returns_none() {
        assert_eq!(SongCodec::from_cli_string("flac"), None);
        assert_eq!(SongCodec::from_cli_string(""), None);
        assert_eq!(SongCodec::from_cli_string("mp3"), None);
    }

    // ----------------------------------------------------------
    // SongCodec::is_wrapper_dependent
    // ----------------------------------------------------------

    #[test]
    fn is_wrapper_dependent_alac_atmos_ac3() {
        // Before GAMDL 3.8, lossless is treated exactly like Atmos and AC-3.
        assert!(SongCodec::Alac.is_wrapper_dependent());
        assert!(SongCodec::Atmos.is_wrapper_dependent());
        assert!(SongCodec::Ac3.is_wrapper_dependent());
    }

    #[test]
    fn is_wrapper_dependent_non_experimental() {
        assert!(!SongCodec::Aac.is_wrapper_dependent());
        assert!(!SongCodec::AacLegacy.is_wrapper_dependent());
        assert!(!SongCodec::AacBinaural.is_wrapper_dependent());
        assert!(!SongCodec::AacDownmix.is_wrapper_dependent());
        assert!(!SongCodec::AacHe.is_wrapper_dependent());
        assert!(!SongCodec::AacHeLegacy.is_wrapper_dependent());
        assert!(!SongCodec::AacHeBinaural.is_wrapper_dependent());
        assert!(!SongCodec::AacHeDownmix.is_wrapper_dependent());
    }

    // ----------------------------------------------------------
    // SongCodec::is_wrapper_dependent_runtime (#963, #1002)
    // ----------------------------------------------------------

    #[test]
    fn is_wrapper_dependent_runtime_matches_legacy_below_v38() {
        // Below 3.8 the runtime predicate must match the conservative
        // `is_wrapper_dependent()` exactly.
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        crate::services::gamdl_capabilities::set_detected_version(Some("3.7.4".to_string()));
        assert!(SongCodec::Atmos.is_wrapper_dependent_runtime());
        assert!(SongCodec::Ac3.is_wrapper_dependent_runtime());
        assert!(SongCodec::Alac.is_wrapper_dependent_runtime());
        assert!(!SongCodec::Aac.is_wrapper_dependent_runtime());
        assert!(!SongCodec::AacLegacy.is_wrapper_dependent_runtime());
        crate::services::gamdl_capabilities::set_detected_version(None);
    }

    #[test]
    fn is_wrapper_dependent_runtime_only_alac_on_v38_plus() {
        // On 3.8+, /v1/play/assets unlocks every non-web codec except
        // ALAC for wrapper-less downloads.
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        crate::services::gamdl_capabilities::set_detected_version(Some("3.8".to_string()));
        assert!(SongCodec::Alac.is_wrapper_dependent_runtime());
        assert!(!SongCodec::Atmos.is_wrapper_dependent_runtime());
        assert!(!SongCodec::Ac3.is_wrapper_dependent_runtime());
        assert!(!SongCodec::Aac.is_wrapper_dependent_runtime());
        assert!(!SongCodec::AacHeDownmix.is_wrapper_dependent_runtime());
        crate::services::gamdl_capabilities::set_detected_version(Some("3.8.5".to_string()));
        assert!(SongCodec::Alac.is_wrapper_dependent_runtime());
        assert!(!SongCodec::Ac3.is_wrapper_dependent_runtime());
        crate::services::gamdl_capabilities::set_detected_version(None);
    }

    #[test]
    fn is_wrapper_dependent_runtime_unknown_version_falls_back_to_legacy() {
        // Unprobed / unknown version — safest default is the
        // conservative pre-3.8 predicate, same as `is_wrapper_dependent()`.
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        crate::services::gamdl_capabilities::set_detected_version(None);
        assert!(SongCodec::Atmos.is_wrapper_dependent_runtime());
        assert!(SongCodec::Ac3.is_wrapper_dependent_runtime());
        assert!(SongCodec::Alac.is_wrapper_dependent_runtime());
    }

    #[test]
    fn required_audio_trait_maps_known_codecs() {
        assert_eq!(SongCodec::Alac.required_audio_trait(), Some("lossless"));
        assert_eq!(SongCodec::Atmos.required_audio_trait(), Some("atmos"));
        assert_eq!(SongCodec::Ac3.required_audio_trait(), Some("dolby-digital"));
        assert_eq!(SongCodec::Aac.required_audio_trait(), Some("lossy-stereo"));
        assert_eq!(
            SongCodec::AacLegacy.required_audio_trait(),
            Some("lossy-stereo")
        );
    }

    #[test]
    fn required_audio_trait_none_for_derived_codecs() {
        // Binaural / downmix / HE variants are computed from another
        // stream — we don't pre-skip them on traits.
        assert_eq!(SongCodec::AacBinaural.required_audio_trait(), None);
        assert_eq!(SongCodec::AacHe.required_audio_trait(), None);
        assert_eq!(SongCodec::AacDownmix.required_audio_trait(), None);
        assert_eq!(SongCodec::AacHeLegacy.required_audio_trait(), None);
        assert_eq!(SongCodec::AacHeBinaural.required_audio_trait(), None);
        assert_eq!(SongCodec::AacHeDownmix.required_audio_trait(), None);
    }
}

#[cfg(test)]
mod gamdl_v4_args_tests {
    use super::*;

    /// Every option name `rip` accepts in the released GAMDL 4.0.0
    /// (`gamdl/cli/options.py`, `RipOptions`, tag `v4.0.0`). Anything the builder
    /// sends that is not on this list would end the run before anything
    /// downloads, so every test below checks against it.
    const V4_RIP_OPTIONS: &[&str] = &[
        "--select",
        "--artist-auto-select",
        "--output-dir",
        "--temp-path",
        "--overwrite",
        "--no-overwrite",
        "--segment-concurrency",
        "--concurrent-downloads",
        "--song-codec",
        "--song-codec-priority",
        "--music-video-codec",
        "--music-video-codec-priority",
        "--music-video-container",
        "--max-height",
        "--uploaded-video-quality",
        "--ask-song-codec",
        "--ask-music-video-streams",
        "--ask-uploaded-video-quality",
        "--save-cover",
        "--no-save-cover",
        "--cover-format",
        "--no-tag",
        "--tag",
        "--exclude-tags",
        "--no-lyrics-file",
        "--lyrics-file-format",
        "--embedded-lyrics-format",
        "--save-playlist",
        "--no-save-playlist",
        "--fail-fast",
        "--database",
        "--no-database",
        "--database-path",
        "--save-metadata",
        "--no-save-metadata",
        "--no-progress",
        "--max-visible-tracks",
        "--no-tracebacks",
        "--auth-mode",
        "--cookies-path",
        "--wrapper-url",
        "--media-user-token",
        "--wrapper-decrypt-host",
        "--wrapper-decrypt-port",
        "--storefront",
        "--language",
        "--drm-backend",
        "--device-path",
        "--album-folder-template",
        "--compilation-folder-template",
        "--no-album-folder-template",
        "--playlist-folder-template",
        "--single-disc-file-template",
        "--multi-disc-file-template",
        "--no-album-file-template",
        "--playlist-file-template",
        "--truncate",
    ];

    fn assert_only_known_options(args: &[String]) {
        for a in args.iter().filter(|a| a.starts_with("--")) {
            assert!(
                V4_RIP_OPTIONS.contains(&a.as_str()),
                "4.0 has no option {a}"
            );
        }
    }

    fn value_of<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .map(String::as_str)
    }

    /// Everything MeedyaDL can set, at once — the realistic worst case.
    fn everything() -> GamdlOptions {
        GamdlOptions {
            song_codec: Some(SongCodec::Alac),
            song_codec_priority: Some("alac,atmos,aac-legacy,aac-he-legacy,ask,alac".into()),
            music_video_codec_priority: Some("h265,ask,h264".into()),
            music_video_resolution: Some(VideoResolution::P2160),
            music_video_remux_format: Some("mp4".into()),
            uploaded_video_quality: Some("best".into()),
            disable_music_video_skip: Some(true),
            synced_lyrics_format: Some(LyricsFormat::Ttml),
            no_synced_lyrics: Some(false),
            synced_lyrics_only: Some(true),
            save_cover: Some(true),
            cover_format: Some(CoverFormat::Png),
            cover_size: Some(3000),
            output_path: Some("/Music".into()),
            temp_path: Some("/tmp/MeedyaDL".into()),
            overwrite: Some(true),
            truncate: Some(120),
            cookies_path: Some("/c/cookies.txt".into()),
            use_wrapper: Some(true),
            wrapper_account_url: Some("http://127.0.0.1:30020".into()),
            wrapper_decrypt_ip: Some("192.168.1.5:10020".into()),
            wrapper_m3u8_ip: Some("127.0.0.1:20020".into()),
            wrapper_url: Some("http://192.168.1.5".into()),
            language: Some("en-GB".into()),
            exclude_tags: Some("track,disc,date,lyrics,not_a_tag,track".into()),
            use_album_date: Some(true),
            date_tag_template: Some("%Y".into()),
            album_folder_template: Some("{album_artist}/{album}".into()),
            compilation_folder_template: Some("Compilations/{album}".into()),
            no_album_folder_template: Some("{artist}/Unknown Album".into()),
            playlist_folder_template: Some("Playlists/{playlist_artist}".into()),
            single_disc_file_template: Some("{track:02d} {title}".into()),
            multi_disc_file_template: Some("{disc}-{track:02d} {title}".into()),
            no_album_file_template: Some("{title}".into()),
            playlist_file_template: Some("{playlist_title}".into()),
            ffmpeg_path: Some("/bin/ffmpeg".into()),
            mp4decrypt_path: Some("/bin/mp4decrypt".into()),
            mp4box_path: Some("/bin/MP4Box".into()),
            nm3u8dlre_path: Some("/bin/N_m3u8DL-RE".into()),
            wvd_path: Some("/d/device.wvd".into()),
            drm_backend: None,
            prd_path: None,
            download_mode: Some(DownloadMode::Nm3u8dlre),
            remux_mode: Some(RemuxMode::Mp4box),
            artist_auto_select: Some(ArtistAutoSelect::MainAlbums),
            log_level: Some(LogLevel::Debug),
            no_exceptions: Some(true),
            save_playlist: Some(true),
            read_urls_as_txt: Some(true),
            no_config_file: Some(true),
            word_timed_lyrics_file: None,
        }
    }

    /// Options GAMDL 4.0.1 added to the 4.0.0 list above (read from the
    /// released 4.0.1's own option list, 15 Nov 2026).
    const V4_0_1_ADDED_OPTIONS: &[&str] = &[
        "--embedded-cover-size",
        "--file-cover-size",
        "--use-album-date",
        "--date-tag-template",
    ];

    #[test]
    fn the_options_4_0_1_restored_are_sent_only_from_4_0_1() {
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;

        // 4.0.0 stops on an option it does not know: none of them.
        set_detected_version(Some("4.0.0".to_string()));
        let args = everything().to_cli_args_v4();
        assert_only_known_options(&args);
        for added in V4_0_1_ADDED_OPTIONS {
            assert!(!args.iter().any(|a| a == added), "{added} sent to 4.0.0");
        }

        // 4.0.1: the size, the album date and the date form go through.
        set_detected_version(Some("4.0.1".to_string()));
        let args = everything().to_cli_args_v4();
        for a in args.iter().filter(|a| a.starts_with("--")) {
            assert!(
                V4_RIP_OPTIONS.contains(&a.as_str()) || V4_0_1_ADDED_OPTIONS.contains(&a.as_str()),
                "4.0.1 has no option {a}"
            );
        }
        assert_eq!(value_of(&args, "--embedded-cover-size"), Some("3000"));
        assert!(args.iter().any(|a| a == "--use-album-date"));
        assert_eq!(value_of(&args, "--date-tag-template"), Some("%Y"));

        // The original-file format sends the size number too, never `max`
        // (which fails a song whose artwork address has no size in it).
        let raw = GamdlOptions {
            cover_format: Some(CoverFormat::Raw),
            ..everything()
        };
        assert_eq!(
            value_of(&raw.to_cli_args_v4(), "--embedded-cover-size"),
            Some("3000")
        );

        // A size of 0 and an empty date form are left to GAMDL 4's defaults.
        let blank = GamdlOptions {
            cover_size: Some(0),
            date_tag_template: Some("  ".into()),
            ..everything()
        };
        let args = blank.to_cli_args_v4();
        assert!(!args.iter().any(|a| a == "--embedded-cover-size"));
        assert!(!args.iter().any(|a| a == "--date-tag-template"));

        set_detected_version(None);
    }

    #[test]
    fn the_saved_cover_is_sent_only_from_4_0_2() {
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;

        for old in ["4.0.0", "4.0.1"] {
            set_detected_version(Some(old.to_string()));
            let args = everything().to_cli_args_v4();
            assert!(!args.iter().any(|a| a == "--save-cover"), "sent to {old}");
            assert!(!args.iter().any(|a| a == "--file-cover-size"));
        }

        set_detected_version(Some("4.0.2".to_string()));
        let args = everything().to_cli_args_v4();
        for a in args.iter().filter(|a| a.starts_with("--")) {
            assert!(
                V4_RIP_OPTIONS.contains(&a.as_str()) || V4_0_1_ADDED_OPTIONS.contains(&a.as_str()),
                "4.0.2 has no option {a}"
            );
        }
        assert!(args.iter().any(|a| a == "--save-cover"));
        assert_eq!(value_of(&args, "--file-cover-size"), Some("3000"));
        assert_eq!(value_of(&args, "--embedded-cover-size"), Some("3000"));

        // Off or unset: neither is sent.
        for save in [Some(false), None] {
            let args = GamdlOptions {
                save_cover: save,
                ..everything()
            }
            .to_cli_args_v4();
            assert!(!args.iter().any(|a| a == "--save-cover"));
            assert!(!args.iter().any(|a| a == "--file-cover-size"));
        }
        // A size of 0 is left to GAMDL's default.
        let args = GamdlOptions {
            cover_size: Some(0),
            ..everything()
        }
        .to_cli_args_v4();
        assert!(args.iter().any(|a| a == "--save-cover"));
        assert!(!args.iter().any(|a| a == "--file-cover-size"));

        set_detected_version(None);
    }

    #[test]
    fn the_word_timed_lyrics_file_is_asked_for_only_from_4_0_2_and_only_when_set() {
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        use crate::services::gamdl_capabilities::set_detected_version;
        let word_timed = GamdlOptions {
            word_timed_lyrics_file: Some(true),
            synced_lyrics_only: None,
            ..everything()
        };

        // 4.0.1 and earlier: the plain `.ttml`, as before.
        for old in ["4.0.0", "4.0.1"] {
            set_detected_version(Some(old.to_string()));
            let args = word_timed.to_cli_args_v4();
            assert_eq!(
                value_of(&args, "--lyrics-file-format"),
                Some("ttml"),
                "{old}"
            );
        }

        set_detected_version(Some("4.0.2".to_string()));
        let args = word_timed.to_cli_args_v4();
        assert_eq!(
            value_of(&args, "--lyrics-file-format"),
            Some("enhanced-ttml")
        );
        // An ordinary download never asks for it.
        let args = everything().to_cli_args_v4();
        assert_eq!(value_of(&args, "--lyrics-file-format"), Some("ttml"));
        // Lyrics files switched off still wins.
        let args = GamdlOptions {
            no_synced_lyrics: Some(true),
            ..word_timed.clone()
        }
        .to_cli_args_v4();
        assert!(args.iter().any(|a| a == "--no-lyrics-file"));
        assert!(!args.iter().any(|a| a == "--lyrics-file-format"));

        set_detected_version(None);
    }

    #[test]
    fn the_word_timed_lyrics_request_is_never_saved_or_read() {
        let options = GamdlOptions {
            word_timed_lyrics_file: Some(true),
            ..GamdlOptions::default()
        };
        let json = serde_json::to_string(&options).unwrap();
        assert!(!json.contains("word_timed"));
        let back: GamdlOptions =
            serde_json::from_str(r#"{"word_timed_lyrics_file": true}"#).unwrap();
        assert_eq!(back.word_timed_lyrics_file, None);
    }

    #[test]
    fn nothing_four_point_zero_would_reject() {
        // Holds the lock and says 4.0.0 is installed: another test setting
        // 4.0.1 meanwhile would otherwise add 4.0.1's options here.
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        crate::services::gamdl_capabilities::set_detected_version(Some("4.0.0".to_string()));
        assert_only_known_options(&everything().to_cli_args_v4());
        assert_only_known_options(&GamdlOptions::default().to_cli_args_v4());
        crate::services::gamdl_capabilities::set_detected_version(None);
    }

    #[test]
    fn renamed_options_carry_their_values() {
        // The decryption options are sent only on 4.0.x, so say so.
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        crate::services::gamdl_capabilities::set_detected_version(Some("4.0.2".to_string()));
        let args = everything().to_cli_args_v4();
        crate::services::gamdl_capabilities::set_detected_version(None);
        assert_eq!(value_of(&args, "--output-dir"), Some("/Music"));
        assert_eq!(value_of(&args, "--max-height"), Some("2160"));
        assert_eq!(value_of(&args, "--music-video-container"), Some("mp4"));
        // A plain switch in the released 4.0.0, with no value after it.
        let i = args
            .iter()
            .position(|a| a == "--overwrite")
            .expect("--overwrite sent");
        assert!(args.get(i + 1).is_none_or(|next| next.starts_with("--")));
        assert_eq!(value_of(&args, "--lyrics-file-format"), Some("ttml"));
        assert_eq!(value_of(&args, "--device-path"), Some("/d/device.wvd"));
        assert_eq!(value_of(&args, "--auth-mode"), Some("wrapper"));
        assert_eq!(value_of(&args, "--wrapper-url"), Some("http://192.168.1.5"));
        assert_eq!(
            value_of(&args, "--wrapper-decrypt-host"),
            Some("192.168.1.5")
        );
        assert_eq!(value_of(&args, "--wrapper-decrypt-port"), Some("10020"));
        assert_eq!(value_of(&args, "--artist-auto-select"), Some("main-albums"));
        assert_eq!(value_of(&args, "--cover-format"), Some("png"));
        assert_eq!(value_of(&args, "--truncate"), Some("120"));
    }

    #[test]
    fn codec_lists_use_four_point_zero_names_only() {
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        crate::services::gamdl_capabilities::set_detected_version(Some("4.0.2".to_string()));
        let args = everything().to_cli_args_v4();
        crate::services::gamdl_capabilities::set_detected_version(None);
        assert_eq!(
            value_of(&args, "--song-codec-priority"),
            Some("alac,atmos,aac-web,aac-he-web")
        );
        assert_eq!(
            value_of(&args, "--music-video-codec-priority"),
            Some("h265,h264")
        );
    }

    #[test]
    fn tag_names_are_translated_and_unknown_ones_dropped() {
        let args = everything().to_cli_args_v4();
        assert_eq!(
            value_of(&args, "--exclude-tags"),
            Some("track_number,disc_number,release_date,lyrics")
        );
    }

    #[test]
    fn always_says_how_to_sign_in_and_never_draws_progress_bars() {
        let args = GamdlOptions::default().to_cli_args_v4();
        assert_eq!(value_of(&args, "--auth-mode"), Some("cookies"));
        assert!(args.iter().any(|a| a == "--no-progress"));
        // GAMDL's own download database would turn MeedyaDL's deliberate
        // re-runs into "skipped"; tracebacks would add error-shaped lines
        // with no message.
        assert!(args.iter().any(|a| a == "--no-database"));
        assert!(args.iter().any(|a| a == "--no-tracebacks"));
    }

    #[test]
    fn no_lyrics_file_wins_over_a_format() {
        let opts = GamdlOptions {
            no_synced_lyrics: Some(true),
            synced_lyrics_format: Some(LyricsFormat::Ttml),
            ..GamdlOptions::default()
        };
        let args = opts.to_cli_args_v4();
        assert!(args.iter().any(|a| a == "--no-lyrics-file"));
        assert!(!args.iter().any(|a| a == "--lyrics-file-format"));
    }

    #[test]
    fn play_ready_is_not_passed_on_until_its_install_extra_is_decided() {
        // 4.0 stops the whole run if asked for PlayReady without its
        // optional extra, which MeedyaDL does not install yet.
        let opts = GamdlOptions {
            drm_backend: Some(DrmBackend::PlayReady),
            prd_path: Some("/d/device.prd".into()),
            wvd_path: Some("/d/device.wvd".into()),
            ..GamdlOptions::default()
        };
        let args = opts.to_cli_args_v4();
        assert!(!args
            .iter()
            .any(|a| a == "--drm-backend" || a == "playready"));
        assert!(!args.iter().any(|a| a == "/d/device.prd"));
        assert_eq!(value_of(&args, "--device-path"), Some("/d/device.wvd"));
    }

    #[test]
    fn excluding_all_tags_means_no_tags() {
        let opts = GamdlOptions {
            exclude_tags: Some("lyrics,all".into()),
            ..GamdlOptions::default()
        };
        let args = opts.to_cli_args_v4();
        assert!(args.iter().any(|a| a == "--no-tag"));
        assert!(!args.iter().any(|a| a == "--exclude-tags"));
    }

    #[test]
    fn values_four_point_zero_cannot_take_are_left_out() {
        // Holds the capability lock and names its version: from 4.0.2
        // `--save-cover` IS sent, so a test running alongside that sets
        // 4.0.2 would otherwise make this one fail at random.
        let _lock = crate::services::gamdl_capabilities::capability_cache_test_lock();
        crate::services::gamdl_capabilities::set_detected_version(Some("4.0.1".to_string()));
        let opts = GamdlOptions {
            cover_format: Some(CoverFormat::Raw),
            uploaded_video_quality: Some("best".into()),
            wrapper_decrypt_ip: Some("host:notaport".into()),
            use_wrapper: Some(true),
            truncate: Some(0),
            save_cover: Some(true),
            ..GamdlOptions::default()
        };
        let args = opts.to_cli_args_v4();
        for absent in [
            "--cover-format",
            "--uploaded-video-quality",
            "--wrapper-decrypt-host",
            "--wrapper-decrypt-port",
            "--truncate",
            "--save-cover",
        ] {
            assert!(
                !args.iter().any(|a| a == absent),
                "{absent} should not be sent"
            );
        }
        crate::services::gamdl_capabilities::set_detected_version(None);
    }

    #[test]
    fn the_three_x_builder_is_unchanged_by_any_of_this() {
        // Spot check: the 3.x builder still speaks 3.x.
        let args = everything().to_cli_args();
        assert!(args.iter().any(|a| a == "--output-path"));
        assert!(!args.iter().any(|a| a == "--output-dir"));
        assert!(!args.iter().any(|a| a == "--auth-mode"));
    }
}

/// Step 1.1 of the GAMDL 5 preparation plan: what is sent to GAMDL 3.x and
/// 4.x, pinned in checked-in files before anything else changes.
#[cfg(test)]
pub(crate) mod golden_tests {
    use super::*;
    use crate::services::gamdl_capabilities::{capability_cache_test_lock, set_detected_version};
    use crate::utils::golden::{args_block, assert_golden};

    fn s(text: &str) -> Option<String> {
        Some(text.to_string())
    }

    /// Every field set, so that every option either builder reads appears.
    fn everything() -> GamdlOptions {
        GamdlOptions {
            song_codec: Some(SongCodec::Alac),
            song_codec_priority: s("alac,atmos,ac3,aac-binaural,aac,aac-legacy"),
            music_video_codec_priority: s("h265,h264"),
            music_video_resolution: Some(VideoResolution::P2160),
            music_video_remux_format: s("m4v"),
            uploaded_video_quality: s("best"),
            disable_music_video_skip: Some(true),
            synced_lyrics_format: Some(LyricsFormat::Ttml),
            no_synced_lyrics: Some(false),
            synced_lyrics_only: Some(false),
            save_cover: Some(true),
            cover_format: Some(CoverFormat::Jpg),
            cover_size: Some(10000),
            output_path: s("/music/out"),
            temp_path: s("/music/temp"),
            overwrite: Some(true),
            truncate: Some(120),
            cookies_path: s("/music/cookies.txt"),
            use_wrapper: Some(true),
            wrapper_account_url: s("http://10.0.0.5:30020"),
            wrapper_decrypt_ip: s("10.0.0.5:10020"),
            wrapper_m3u8_ip: s("10.0.0.5:20020"),
            wrapper_url: s("http://10.0.0.5:8081"),
            language: s("en-GB"),
            exclude_tags: s("track,disc,date,genre,not_a_tag,genre"),
            use_album_date: Some(true),
            date_tag_template: s("%Y-%m-%d"),
            album_folder_template: s("{album_artist}/{album}"),
            compilation_folder_template: s("Compilations/{album}"),
            no_album_folder_template: s("{artist}/Unknown Album"),
            playlist_folder_template: s("Playlists/{playlist_artist}"),
            single_disc_file_template: s("{track:02d} {title}"),
            multi_disc_file_template: s("{disc}-{track:02d} {title}"),
            no_album_file_template: s("{title}"),
            playlist_file_template: s("{playlist_title}"),
            ffmpeg_path: s("/tools/ffmpeg"),
            mp4decrypt_path: s("/tools/mp4decrypt"),
            mp4box_path: s("/tools/MP4Box"),
            nm3u8dlre_path: s("/tools/N_m3u8DL-RE"),
            wvd_path: s("/music/device.wvd"),
            drm_backend: Some(DrmBackend::PlayReady),
            prd_path: s("/music/device.prd"),
            download_mode: Some(DownloadMode::Nm3u8dlre),
            remux_mode: Some(RemuxMode::Mp4box),
            artist_auto_select: Some(ArtistAutoSelect::AllAlbums),
            log_level: Some(LogLevel::Debug),
            no_exceptions: Some(true),
            save_playlist: Some(true),
            read_urls_as_txt: Some(true),
            no_config_file: Some(true),
            word_timed_lyrics_file: None,
        }
    }

    /// The named option sets run through both builders.
    pub(crate) fn cases() -> Vec<(&'static str, GamdlOptions)> {
        let d = GamdlOptions::default;
        let all = everything;
        vec![
            ("nothing set", d()),
            ("everything, wrapper on", all()),
            (
                "everything, wrapper off",
                GamdlOptions {
                    use_wrapper: Some(false),
                    ..all()
                },
            ),
            (
                "every switch off",
                GamdlOptions {
                    disable_music_video_skip: Some(false),
                    no_synced_lyrics: Some(false),
                    synced_lyrics_only: Some(false),
                    save_cover: Some(false),
                    overwrite: Some(false),
                    use_wrapper: Some(false),
                    use_album_date: Some(false),
                    no_exceptions: Some(false),
                    save_playlist: Some(false),
                    read_urls_as_txt: Some(false),
                    no_config_file: Some(false),
                    word_timed_lyrics_file: Some(false),
                    ..d()
                },
            ),
            (
                "single codec, old AAC name",
                GamdlOptions {
                    song_codec: Some(SongCodec::AacLegacy),
                    ..d()
                },
            ),
            (
                "unknown codecs and values",
                GamdlOptions {
                    song_codec_priority: s("ask,aac-he-legacy,nonsense,aac-he-web,alac-hires"),
                    music_video_codec_priority: s("av1,h264,h264"),
                    music_video_remux_format: s("mkv"),
                    exclude_tags: s("not_a_tag"),
                    date_tag_template: s("  "),
                    cover_format: Some(CoverFormat::Raw),
                    cover_size: Some(0),
                    save_cover: Some(true),
                    truncate: Some(0),
                    ..d()
                },
            ),
            (
                "wrapper, automatic addresses",
                GamdlOptions {
                    use_wrapper: Some(true),
                    wrapper_url: s(""),
                    wrapper_decrypt_ip: s(""),
                    wrapper_account_url: s("http://127.0.0.1:30020"),
                    ..d()
                },
            ),
            (
                "wrapper, decryption address without a port",
                GamdlOptions {
                    use_wrapper: Some(true),
                    wrapper_decrypt_ip: s("justahost"),
                    ..d()
                },
            ),
            (
                "wrapper, decryption port out of range",
                GamdlOptions {
                    use_wrapper: Some(true),
                    wrapper_url: s("http://10.0.0.5"),
                    wrapper_decrypt_ip: s("10.0.0.5:99999"),
                    ..d()
                },
            ),
            (
                "word-timed lyrics file",
                GamdlOptions {
                    synced_lyrics_format: Some(LyricsFormat::Ttml),
                    word_timed_lyrics_file: Some(true),
                    ..d()
                },
            ),
            (
                "no lyrics file wins over word-timed",
                GamdlOptions {
                    synced_lyrics_format: Some(LyricsFormat::Lrc),
                    no_synced_lyrics: Some(true),
                    word_timed_lyrics_file: Some(true),
                    ..d()
                },
            ),
            (
                "lyrics only",
                GamdlOptions {
                    synced_lyrics_only: Some(true),
                    synced_lyrics_format: Some(LyricsFormat::Srt),
                    ..d()
                },
            ),
            (
                "leave out all tags, save cover at default size",
                GamdlOptions {
                    exclude_tags: s("lyrics, all"),
                    save_cover: Some(true),
                    cover_format: Some(CoverFormat::Png),
                    ..d()
                },
            ),
            (
                "other choices",
                GamdlOptions {
                    download_mode: Some(DownloadMode::Ytdlp),
                    remux_mode: Some(RemuxMode::Ffmpeg),
                    log_level: Some(LogLevel::Warning),
                    music_video_resolution: Some(VideoResolution::P480),
                    music_video_remux_format: s("mp4"),
                    artist_auto_select: Some(ArtistAutoSelect::MusicVideos),
                    drm_backend: Some(DrmBackend::Widevine),
                    ..d()
                },
            ),
        ]
    }

    /// Runs every case on every version. A block identical to the one for
    /// the previous version says so, which keeps the differences visible.
    fn table(versions: &[&str], build: impl Fn(&GamdlOptions) -> Vec<String>) -> String {
        let _lock = capability_cache_test_lock();
        let mut out = String::new();
        let mut previous: Vec<(String, String)> = Vec::new();
        for version in versions {
            set_detected_version(Some((*version).to_string()));
            let mut current = Vec::new();
            for (i, (name, options)) in cases().iter().enumerate() {
                let block = args_block(&build(options));
                out.push_str(&format!("## {version}: {name}\n"));
                match previous.get(i) {
                    Some((from, old)) if *old == block => {
                        out.push_str(&format!("  (same as {from})\n"));
                        current.push((from.clone(), block));
                    }
                    _ => {
                        out.push_str(&block);
                        current.push(((*version).to_string(), block));
                    }
                }
            }
            previous = current;
        }
        set_detected_version(None);
        out
    }

    /// Every value of the enums whose spelling reaches a command line.
    fn spellings() -> String {
        use SongCodec as C;
        use VideoResolution as R;
        let _lock = capability_cache_test_lock();
        let mut out = String::new();
        for version in ["3.5.2", "3.8.5", "3.9.1", "4.1.3"] {
            set_detected_version(Some(version.to_string()));
            let codecs: Vec<&str> = [
                C::Alac,
                C::Atmos,
                C::Ac3,
                C::AacBinaural,
                C::Aac,
                C::AacLegacy,
                C::AacHeLegacy,
                C::AacHe,
                C::AacDownmix,
                C::AacHeBinaural,
                C::AacHeDownmix,
            ]
            .iter()
            .map(SongCodec::to_runtime_cli_string)
            .collect();
            out.push_str(&format!(
                "## {version}: song codecs\n  {}\n",
                codecs.join(" ")
            ));
        }
        set_detected_version(None);
        let heights: Vec<String> = [
            R::P2160,
            R::P1440,
            R::P1080,
            R::P720,
            R::P540,
            R::P480,
            R::P360,
            R::P240,
        ]
        .iter()
        .map(|r| format!("{}={}", r.to_cli_string(), r.height()))
        .collect();
        out.push_str(&format!("## resolutions\n  {}\n", heights.join(" ")));
        use ArtistAutoSelect as A;
        let modes: Vec<String> = [
            A::MainAlbums,
            A::CompilationAlbums,
            A::LiveAlbums,
            A::SinglesEps,
            A::AllAlbums,
            A::TopSongs,
            A::MusicVideos,
        ]
        .iter()
        .map(|m| m.to_cli_string().to_string())
        .collect();
        out.push_str(&format!("## artist modes\n  {}\n", modes.join(" ")));
        out
    }

    #[test]
    fn golden_v3_cli_args() {
        let mut out = table(&["3.5.2", "3.8.5", "3.9.1"], GamdlOptions::to_cli_args);
        out.push_str(&spellings());
        assert_golden("models/golden/v3_cli_args.txt", &out);
    }

    #[test]
    fn golden_v4_cli_args() {
        let out = table(
            &["4.0.0", "4.0.2", "4.1.0", "4.1.3"],
            GamdlOptions::to_cli_args_v4,
        );
        assert_golden("models/golden/v4_cli_args.txt", &out);
    }
}
