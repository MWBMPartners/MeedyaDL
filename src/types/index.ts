/**
 * Copyright (c) 2024-2026 MeedyaSuite
 * Licensed under the MIT License. See LICENSE file in the project root.
 *
 * @file src/types/index.ts - Central TypeScript type definitions
 *
 * This file defines all TypeScript interfaces, type aliases, and constants
 * that are shared across the MeedyaDL frontend. Every type here mirrors
 * (or is derived from) a corresponding Rust struct/enum in the Tauri backend,
 * ensuring type safety across the IPC serialization boundary.
 *
 * When the Rust backend serializes data via `serde_json`, Tauri's invoke()
 * returns it as a plain JavaScript object. These TypeScript types tell the
 * compiler what shape that object will have, enabling compile-time type
 * checking on the frontend side.
 *
 * Naming conventions:
 * - TypeScript types use PascalCase (matching Rust struct names)
 * - Rust field names use snake_case, and so do these interfaces (Tauri
 *   preserves the Rust field names in serialized JSON by default)
 * - Discriminated union types (like GamdlOutputEvent) mirror Rust enums
 *   serialized with serde's `#[serde(tag = "type")]` attribute
 *
 * @see {@link https://www.typescriptlang.org/docs/handbook/2/objects.html} - TS object types
 * @see {@link https://www.typescriptlang.org/docs/handbook/2/narrowing.html#discriminated-unions} - Discriminated unions
 * @see {@link https://v2.tauri.app/develop/calling-rust/#accessing-the-webviewwindow-in-commands} - Tauri IPC serialization
 */

// ============================================================
// Audio/Video Quality Types
// ============================================================

/**
 * All audio codec options supported by GAMDL's `--song-codec` CLI flag.
 *
 * Mirrors: Rust enum `SongCodec` in `src-tauri/src/models/settings.rs`
 *
 * Each variant maps to a specific Apple Music audio stream format:
 * - `alac`: Apple Lossless Audio Codec (16/24-bit, up to 192kHz)
 * - `atmos`: Dolby Atmos spatial audio (requires compatible decoder)
 * - `ac3`: Dolby Digital surround sound
 * - `aac-binaural`: AAC 256kbps with binaural spatial rendering
 * - `aac`: Standard AAC 256kbps (up to 48kHz sample rate)
 * - `aac-legacy`: AAC 256kbps capped at 44.1kHz for older device compatibility
 * - `aac-he-legacy`: High Efficiency AAC at 64kbps (smaller files)
 * - `aac-he`: HE-AAC experimental variant
 * - `aac-downmix`: AAC with surround-to-stereo downmix (experimental)
 * - `aac-he-binaural`: HE-AAC with binaural rendering (experimental)
 * - `aac-he-downmix`: HE-AAC with downmix (experimental)
 *
 * @see {@link https://www.typescriptlang.org/docs/handbook/2/everyday-types.html#literal-types} - String literal types
 */
export type SongCodec =
  | 'alac'
  | 'atmos'
  | 'ac3'
  | 'aac-binaural'
  | 'aac'
  | 'aac-legacy'
  | 'aac-he-legacy'
  | 'aac-he'
  | 'aac-downmix'
  | 'aac-he-binaural'
  | 'aac-he-downmix';

/**
 * Video resolution options for GAMDL's `--music-video-resolution` CLI flag.
 *
 * Mirrors: Rust enum `VideoResolution` in `src-tauri/src/models/gamdl_options.rs`
 *
 * This is a **ceiling**, not a request. The download tool looks at every
 * quality the video actually comes in and picks the one closest to this
 * value without going over it. If the video was never offered at this
 * resolution or below, it falls back to the lowest quality that IS above
 * the ceiling. Either way, the tool always finds something to download —
 * a resolution on its own can never make a video unavailable. Only the
 * codec list (see {@link VideoCodec}) can do that, because a codec the
 * video simply isn't offered in has nothing for the tool to pick.
 *
 * @see {@link https://www.typescriptlang.org/docs/handbook/2/everyday-types.html#literal-types}
 */
export type VideoResolution =
  '2160p' | '1440p' | '1080p' | '720p' | '540p' | '480p' | '360p' | '240p';

/**
 * Video codec options for GAMDL's `--music-video-codec-priority` CLI flag.
 *
 * Apple Music supports two video codecs for music videos:
 * - `h265`: H.265/HEVC (High Efficiency Video Coding) -- better quality at lower bitrates,
 *   and the only codec offered above 1080p
 * - `h264`: H.264/AVC (Advanced Video Coding) -- wider compatibility, never offered above 1080p
 *
 * The download tool tries the list in order and downloads the video using the
 * first codec it is actually offered in. If none of the codecs in the list
 * are offered, the video is skipped as unavailable -- this is the one part
 * of video quality that genuinely can be unavailable (see the comment on
 * {@link VideoResolution} for why resolution never works that way).
 *
 * The tool's own codec list also accepts an "ask" value, which opens a
 * picker in a terminal so a person can choose by hand. This app never offers
 * that value, because it always runs the tool with its output captured and
 * no terminal attached -- there would be nowhere for the picker to appear.
 *
 * @see {@link https://www.typescriptlang.org/docs/handbook/2/everyday-types.html#literal-types}
 */
export type VideoCodec = 'h265' | 'h264';

/**
 * Synced lyrics output format options for GAMDL's `--synced-lyrics-format` flag.
 *
 * Mirrors: Rust enum `LyricsFormat` in `src-tauri/src/models/settings.rs`
 *
 * - `lrc`: LRC format (widely supported by music players)
 * - `srt`: SubRip subtitle format (used for video subtitles)
 * - `ttml`: Timed Text Markup Language (Apple's native lyrics format)
 */
export type LyricsFormat = 'lrc' | 'srt' | 'ttml';

/**
 * Cover art image format options for GAMDL's `--cover-format` flag.
 *
 * Mirrors: Rust enum `CoverFormat` in `src-tauri/src/models/settings.rs`
 *
 * - `jpg`: JPEG (lossy, smaller files)
 * - `png`: PNG (lossless, larger files)
 * - `raw`: Original format from Apple's servers (usually JPEG)
 */
export type CoverFormat = 'jpg' | 'png' | 'raw';

/**
 * Cover art filename (without extension).
 *
 * Mirrors: Rust enum `CoverArtName` in `src-tauri/src/models/settings.rs`
 *
 * - `cover`: Keep GAMDL's default `Cover.<ext>`
 * - `front_cover`: Rename to `FrontCover.<ext>` (matches animated artwork naming)
 * - `folder`: Rename to `Folder.<ext>` (Windows Media Player convention)
 */
export type CoverArtName = 'cover' | 'front_cover' | 'folder';

/**
 * Resolution ceiling for animated (motion) artwork HLS downloads (#972).
 *
 * Mirrors: Rust enum `AnimatedArtworkResolution` in `src-tauri/src/models/settings.rs`
 *
 * - `fhd`: Cap at ~1080p (Full HD). Smallest files; recommended default.
 * - `uhd`: Cap at ~2160p (4K / Ultra HD).
 * - `max`: No cap — always pick the highest-resolution HLS rendition available.
 */
export type AnimatedArtworkResolution = 'fhd' | 'uhd' | 'max';

/**
 * Zero-padding strategy for the `{track}` placeholder in filename templates (#587).
 *
 * Mirrors: Rust enum `TrackNumberPadding` in `src-tauri/src/models/settings.rs`
 *
 * - `auto`: Derive width from album's track_total — `01` for <100, `001` for <1000.
 * - `none`: No padding (`1`, `2`, ..., `10`, `100`).
 * - `two_digits`: 2 digits (`01`, `02`, ..., `99`, `100`) — pre-#587 behaviour.
 * - `three_digits`: 3 digits (`001`, ..., `999`).
 * - `four_digits`: 4 digits (`0001`, ..., `9999`).
 */
export type TrackNumberPadding = 'auto' | 'none' | 'two_digits' | 'three_digits' | 'four_digits';

/**
 * Zero-padding strategy for the `{disc}` placeholder in filename templates (#587).
 *
 * Mirrors: Rust enum `DiscNumberPadding` in `src-tauri/src/models/settings.rs`
 *
 * - `auto`: Derive from disc_total (1-digit for <10 discs, 2-digit for <100).
 * - `none`: No padding (`1`, `2`, `10`).
 * - `one_digit`: 1 digit (same as `none` for typical albums).
 * - `two_digits`: 2 digits (`01`, `02`, `10`, `99`).
 */
export type DiscNumberPadding = 'auto' | 'none' | 'one_digit' | 'two_digits';

/**
 * Download mode: selects which tool GAMDL uses for fetching HLS streams.
 *
 * Mirrors: Rust enum `DownloadMode` in `src-tauri/src/models/settings.rs`
 *
 * - `ytdlp`: yt-dlp (popular, widely available)
 * - `nm3u8dlre`: N_m3u8DL-RE (specialized HLS downloader, often faster)
 */
export type DownloadMode = 'ytdlp' | 'nm3u8dlre';

/**
 * Remux mode: selects which tool GAMDL uses for container conversion.
 *
 * Mirrors: Rust enum `RemuxMode` in `src-tauri/src/models/settings.rs`
 *
 * - `ffmpeg`: FFmpeg (versatile, handles all formats)
 * - `mp4box`: MP4Box from GPAC (specialized MP4 muxer, can be faster)
 */
export type RemuxMode = 'ffmpeg' | 'mp4box';

/**
 * Which method the download engine (GAMDL) uses to unlock Apple Music's
 * copy-protected tracks before they can be saved to disk.
 *
 * Mirrors: Rust enum `DrmBackend` in `src-tauri/src/models/settings.rs`
 *
 * - `widevine`: [DEFAULT] The method built into GAMDL. Needs no setup --
 *   this is what every MeedyaDL install has used until GAMDL 3.9 added
 *   a second option.
 * - `playready`: Needs a PlayReady device file (a `.prd` file) that the
 *   user supplies themselves -- MeedyaDL does not provide one and
 *   cannot obtain one. Only understood by GAMDL 3.9 and newer; see
 *   `GamdlCapabilities.play_ready_drm` in `@/lib/tauri-commands` for
 *   how the UI decides whether to offer this choice at all.
 */
export type DrmBackend = 'widevine' | 'playready';

/**
 * Companion download mode: controls whether MeedyaDL automatically downloads
 * additional format versions alongside the primary download.
 *
 * Mirrors: Rust enum `CompanionMode` in `src-tauri/src/models/settings.rs`
 *
 * When companions are enabled, specialist format files get a codec suffix
 * (e.g., `[Dolby Atmos]`, `[Lossless]`) while the most universally
 * compatible companion uses a clean filename. All versions are saved in
 * the same album folder.
 *
 * - `disabled`: No companion downloads; only the selected format
 * - `atmos_to_lossless`: [DEFAULT] Atmos → also download ALAC companion
 * - `atmos_to_lossless_and_lossy`: Atmos → ALAC + AAC companions; ALAC → AAC companion
 * - `specialist_to_lossy`: Atmos or ALAC → AAC companion
 * - `atmos_to_all_formats`: Atmos → AC3 + ALAC + AAC companions (4 files per track)
 */
export type CompanionMode =
  | 'disabled'
  | 'atmos_to_lossless'
  | 'atmos_to_lossless_and_lossy'
  | 'specialist_to_lossy'
  | 'atmos_to_all_formats'
  | 'custom';

/**
 * Log level for GAMDL's `--log-level` CLI flag.
 *
 * Mirrors: Rust enum `LogLevel` in `src-tauri/src/models/settings.rs`
 *
 * Controls the verbosity of GAMDL's stdout/stderr output,
 * which is parsed by the Rust backend into GamdlOutputEvent types.
 */
export type LogLevel = 'DEBUG' | 'INFO' | 'WARNING' | 'ERROR';

/**
 * Release channel (stability tier) the install is subscribed to.
 *
 * Mirrors: Rust enum `UpdateChannel` in `src-tauri/src/models/settings.rs`.
 * Ordered from least to most stable; the updater blocks installs whose
 * channel is less stable than the user's selection.
 */
export type UpdateChannel = 'alpha' | 'beta' | 'rc' | 'stable';

/**
 * Channels that are gated behind Dev Access (Konami-code activation).
 * The settings UI hides these from the channel dropdown unless
 * `dev_access_enabled` is true. Beta and Rc are freely selectable
 * (with a one-time stability-warning modal); Stable is the default.
 *
 * Nightly/Weekly/Monthly were removed in v1.11.0 (cron-channel cleanup).
 */
export const DEV_ACCESS_CHANNELS: ReadonlyArray<UpdateChannel> = ['alpha'];

/**
 * Channels less stable than `stable`. Switching to any of these triggers
 * a stability-warning confirmation modal in the UI.
 */
export const PRE_RELEASE_CHANNELS: ReadonlyArray<UpdateChannel> = ['alpha', 'beta', 'rc'];

/**
 * Numeric stability rank used for "is channel A more stable than channel B"
 * comparisons in the UI. Mirrors the `PartialOrd` ordering of the Rust
 * `UpdateChannel` enum: Alpha(0) < Beta(1) < Rc(2) < Stable(3). Higher = more stable.
 */
export const CHANNEL_STABILITY_RANK: Record<UpdateChannel, number> = {
  alpha: 0,
  beta: 1,
  rc: 2,
  stable: 3,
};

// ============================================================
// Human-readable labels for codec/quality selectors
// ============================================================

/**
 * Display names for audio codecs, shown in UI dropdown selectors.
 *
 * Uses `Record<SongCodec, string>` to ensure every SongCodec variant
 * has a corresponding label -- TypeScript will error if a variant is missing.
 * This pattern provides exhaustiveness checking at compile time.
 *
 * Used by: SettingsPage codec selector, DownloadForm codec override dropdown
 *
 * @see {@link https://www.typescriptlang.org/docs/handbook/utility-types.html#recordkeys-type} - Record utility type
 */
export const SONG_CODEC_LABELS: Record<SongCodec, string> = {
  alac: 'Lossless (ALAC) (Experimental)',
  atmos: 'Dolby Atmos (Experimental)',
  ac3: 'Dolby Digital (AC3) (Experimental)',
  'aac-binaural': 'AAC (256kbps) Binaural (Experimental)',
  aac: 'AAC (256kbps at up to 48kHz) (Experimental)',
  'aac-legacy': 'AAC Legacy (256kbps at up to 44.1kHz)',
  'aac-he-legacy': 'AAC-HE Legacy (64kbps)',
  'aac-he': 'AAC-HE (Experimental)',
  'aac-downmix': 'AAC Downmix (Experimental)',
  'aac-he-binaural': 'AAC-HE Binaural (Experimental)',
  'aac-he-downmix': 'AAC-HE Downmix (Experimental)',
};

/**
 * Display names for companion download modes, shown in the Quality
 * settings tab dropdown selector.
 *
 * Uses `Record<CompanionMode, string>` for compile-time exhaustiveness
 * checking -- adding a new CompanionMode variant will cause a TypeScript
 * error until a label is added here.
 *
 * @see {@link https://www.typescriptlang.org/docs/handbook/utility-types.html#recordkeys-type}
 */
export const COMPANION_MODE_LABELS: Record<CompanionMode, string> = {
  disabled: 'Disabled (no companions)',
  atmos_to_lossless: 'Atmos → Lossless (ALAC)',
  atmos_to_lossless_and_lossy: 'Atmos → Lossless + Lossy; ALAC → Lossy',
  specialist_to_lossy: 'Specialist → Lossy (AAC)',
  atmos_to_all_formats: 'Atmos → All Formats (AC3 + ALAC + AAC)',
  custom: 'Custom…',
};

/**
 * Display names for artist auto-selection modes, shown in the Quality
 * settings tab dropdown selector. Maps GAMDL's `--artist-auto-select`
 * values to user-friendly labels.
 *
 * Uses `Record<ArtistAutoSelect, string>` for compile-time exhaustiveness
 * checking -- adding a new variant will cause a TypeScript error until a
 * label is added here.
 */
export const ARTIST_AUTO_SELECT_LABELS: Record<ArtistAutoSelect, string> = {
  'main-albums': 'Main Albums',
  'compilation-albums': 'Compilation Albums',
  'live-albums': 'Live Albums',
  'singles-eps': 'Singles & EPs',
  'all-albums': 'All Albums',
  'top-songs': 'Top Songs',
  'music-videos': 'Music Videos',
};

/**
 * Display names for video resolutions, shown in UI dropdown selectors.
 *
 * Uses `Record<VideoResolution, string>` for compile-time exhaustiveness.
 * Labels include common marketing names (4K, QHD, Full HD, etc.) for
 * user-friendly display alongside the technical resolution.
 *
 * Used by: SettingsPage resolution selector, DownloadForm resolution override
 *
 * @see {@link https://www.typescriptlang.org/docs/handbook/utility-types.html#recordkeys-type}
 */
export const VIDEO_RESOLUTION_LABELS: Record<VideoResolution, string> = {
  '2160p': '4K UHD (2160p)',
  '1440p': 'QHD (1440p)',
  '1080p': 'Full HD (1080p)',
  '720p': 'HD (720p)',
  '540p': 'qHD (540p)',
  '480p': 'SD (480p)',
  '360p': 'Low (360p)',
  '240p': 'Lowest (240p)',
};

/**
 * Display names for video codecs, shown in the reorderable priority list.
 *
 * Uses `Record<VideoCodec, string>` for compile-time exhaustiveness checking.
 * Labels include both the common name and technical standard for clarity.
 *
 * Used by: QualityTab video codec priority reorderable list
 *
 * @see {@link https://www.typescriptlang.org/docs/handbook/utility-types.html#recordkeys-type}
 */
export const VIDEO_CODEC_LABELS: Record<VideoCodec, string> = {
  h265: 'H.265 (HEVC)',
  h264: 'H.264 (AVC)',
};

/**
 * Every video codec the app knows about, best quality first. Mirrors Rust
 * `VideoCodec::ALL` in `src-tauri/src/models/gamdl_options.rs`. Used to
 * populate the "Available" panel in the video codec fallback chain editor,
 * the same way the audio chain's equivalent list works.
 */
export const ALL_VIDEO_CODECS: readonly VideoCodec[] = ['h265', 'h264'];

// ============================================================
// GAMDL Options (maps to every CLI flag)
// ============================================================

/**
 * Complete set of GAMDL CLI options for a single download request.
 *
 * Mirrors: Rust struct `GamdlOptions` in `src-tauri/src/models/download.rs`
 *
 * All fields are optional (`?`) because this interface is used for
 * per-download overrides. When a download is started, these options are
 * merged with the global AppSettings defaults. Only the overridden fields
 * need to be specified; missing fields fall back to the saved settings.
 *
 * Each field corresponds to a GAMDL CLI flag. The Rust backend converts
 * these into command-line arguments when spawning the GAMDL subprocess.
 *
 * @see {@link https://www.typescriptlang.org/docs/handbook/2/objects.html#optional-properties} - Optional properties
 */
export interface GamdlOptions {
  /** Audio codec to use (--song-codec flag) */
  song_codec?: SongCodec;
  /** Comma-separated codec priority for GAMDL >= 2.9.1 (--song-codec-priority flag) */
  song_codec_priority?: string;
  /** Codec priority string for music videos (e.g., "h265,h264") */
  music_video_codec_priority?: string;
  /** Maximum video resolution (--music-video-resolution flag) */
  music_video_resolution?: VideoResolution;
  /** Container format for remuxed music videos (e.g., "mp4", "mkv") */
  music_video_remux_format?: string;
  /** Quality setting for user-uploaded videos */
  uploaded_video_quality?: string;
  /** When true, does not skip music videos in album downloads */
  disable_music_video_skip?: boolean;
  /** Auto-select mode for artist URL downloads (--artist-auto-select flag, GAMDL >= 2.9.1) */
  artist_auto_select?: ArtistAutoSelect;
  /** Format for synced lyrics files (--synced-lyrics-format flag) */
  synced_lyrics_format?: LyricsFormat;
  /** When true, skips downloading synced lyrics */
  no_synced_lyrics?: boolean;
  /** When true, downloads only synced lyrics (no audio) */
  synced_lyrics_only?: boolean;
  /** When true, saves album cover art as a separate file */
  save_cover?: boolean;
  /** Image format for saved cover art */
  cover_format?: CoverFormat;
  /** Pixel dimensions for cover art (e.g., 10000 to request max available) */
  cover_size?: number;
  /** Output directory for downloaded files */
  output_path?: string;
  /** Temporary directory for intermediate files during processing */
  temp_path?: string;
  /** When true, overwrites existing files without prompting */
  overwrite?: boolean;
  /** Maximum filename length before truncation (0 = no truncation) */
  truncate?: number;
  /** Path to a Netscape-format cookies file for authentication */
  cookies_path?: string;
  /** When true, uses the Apple Music API wrapper instead of cookies */
  use_wrapper?: boolean;
  /** URL of the Apple Music API wrapper account endpoint (wrapper-v1, GAMDL <= 3.5.x) */
  wrapper_account_url?: string;
  /** IP address hint for the wrapper's decryption service (wrapper-v1, GAMDL <= 3.5.x) */
  wrapper_decrypt_ip?: string;
  /**
   * m3u8 service address (host:port) used by GAMDL v3.1+ to fetch HLS stream
   * URLs from the wrapper. Required for wrapper downloads on 3.1+ (wrapper-v1, GAMDL 3.1–3.5.x).
   */
  wrapper_m3u8_ip?: string;
  /**
   * Wrapper-v2 HTTP base URL used by GAMDL >= 3.6 (#853). Single endpoint
   * replacing the three v1 sockets above. Default: empty, meaning automatic
   * (port 80 for GAMDL 3.6 to 4.0.x, port 8080 for 4.1 and newer, #1459).
   * See https://github.com/glomatico/wrapper-v2 for the daemon spec.
   */
  wrapper_url?: string;
  /** Metadata language as a BCP 47 language tag (e.g., "en-US", "zh-Hant-TW") */
  language?: string;
  /** Comma-separated list of metadata tags to exclude from output */
  exclude_tags?: string;
  /** When true, uses album release date instead of track date */
  use_album_date?: boolean;
  /** Template string for the date tag format */
  date_tag_template?: string;
  /** Template for album folder names (supports {artist}, {album}, etc.) */
  album_folder_template?: string;
  /** Template for compilation album folder names */
  compilation_folder_template?: string;
  /** Template for folder names when album folder is disabled */
  no_album_folder_template?: string;
  /**
   * Template for playlist folder names (GAMDL v3.0+ only, #618).
   * On v2.9.x the `--playlist-folder-template` flag does not exist; the
   * Rust side gates emission behind `GamdlFeature::PlaylistFolderTemplate`.
   */
  playlist_folder_template?: string;
  /** Template for file names on single-disc albums */
  single_disc_file_template?: string;
  /** Template for file names on multi-disc albums (includes disc number) */
  multi_disc_file_template?: string;
  /** Template for file names when album folder is disabled */
  no_album_file_template?: string;
  /** Template for file names in playlist downloads */
  playlist_file_template?: string;
  /** Custom path to the FFmpeg binary */
  ffmpeg_path?: string;
  /** Custom path to the mp4decrypt binary (for DRM decryption) */
  mp4decrypt_path?: string;
  /** Custom path to the MP4Box binary (for remuxing) */
  mp4box_path?: string;
  /** Custom path to the N_m3u8DL-RE binary (for HLS downloads) */
  nm3u8dlre_path?: string;
  /** Custom path to the Widevine Device file (.wvd) */
  wvd_path?: string;
  /** Which download tool to use (yt-dlp or N_m3u8DL-RE) */
  download_mode?: DownloadMode;
  /** Which remux tool to use (FFmpeg or MP4Box) */
  remux_mode?: RemuxMode;
  /** Verbosity level for GAMDL's output */
  log_level?: LogLevel;
  /** When true, continues downloading even if some tracks fail */
  no_exceptions?: boolean;
  /** When true, saves the playlist metadata alongside downloads */
  save_playlist?: boolean;
  /** When true, reads URLs from a text file instead of CLI arguments */
  read_urls_as_txt?: boolean;
  /** When true, ignores the GAMDL config file (uses only CLI args) */
  no_config_file?: boolean;
}

// ============================================================
// Application Settings
// ============================================================

/**
 * Complete application settings, persisted as JSON on disk.
 *
 * Mirrors: Rust struct `AppSettings` in `src-tauri/src/models/settings.rs`
 *
 * This interface represents the full, flattened settings object stored
 * in the app's data directory (e.g., `~/Library/Application Support/com.meedyasuite.meedyadl/settings.json`).
 * Unlike `GamdlOptions` (where all fields are optional), all fields here
 * are required because the Rust backend provides defaults for every setting.
 *
 * Settings flow:
 * 1. On startup, the Rust backend loads settings from disk (or creates defaults)
 * 2. The frontend fetches them via `getSettings()` IPC call
 * 3. User edits are saved via `saveSettings()` IPC call
 * 4. The Rust backend also syncs relevant settings to GAMDL's own config file
 *
 * Nullable fields (`string | null`) indicate settings that have no default
 * and are truly optional (e.g., custom binary paths, cookies file).
 *
 * @see {@link https://www.typescriptlang.org/docs/handbook/2/objects.html} - TS object types
 */
export interface AppSettings {
  /** Default output directory for downloaded files */
  output_path: string;
  /** Temp directory for intermediate files (empty = OS default) */
  temp_path: string;
  /**
   * Metadata language as a BCP 47 language tag (e.g., "en-US", "zh-Hant-TW").
   * The backend stores it in its standard form when it is saved or imported
   * (#1246); a value from an older version that is not a tag is kept as it is.
   */
  language: string;
  /** Apple Music storefront code (e.g., "gb", "us"). Empty = auto-detect from language */
  storefront: string;
  /** Whether to overwrite existing files by default */
  overwrite: boolean;
  /** UI display language code (e.g., "en", "de", "fr"). Empty = auto-detect from OS */
  ui_language: string;
  /** Whether to automatically check for updates on app startup */
  auto_check_updates: boolean;
  /** Whether to include pre-release (beta/RC) versions in update checks */
  check_pre_releases: boolean;
  /** Release channel (stability tier) the install is subscribed to.
   * The installer refuses tags from a less-stable channel than this value,
   * so users on `stable` can't accidentally be downgraded to a `nightly` build. */
  update_channel: UpdateChannel;
  /** How often (in hours) to periodically check for updates. 0 = startup only. */
  update_check_interval_hours: number;
  /** Minutes of stdout/stderr silence the companion supervisor tolerates
   * before killing a GAMDL child (#505). The watchdog pauses automatically
   * once post-processing begins, so a slow remux on a network volume will
   * not trip the killswitch. Default: 5. */
  gamdl_idle_timeout_minutes: number;
  /** Whether to auto-start queue processing when items are enqueued */
  auto_start_queue: boolean;
  /**
   * Whether the "Abort Queue" action (#620) prompts for confirmation
   * before firing. Default `true`. Users who tick "Don't ask again"
   * on the confirmation modal flip this to `false` for single-click
   * aborts from the button / keyboard shortcut.
   */
  abort_queue_confirm: boolean;
  /** Master switch for SYSTEM notifications (shown by the operating
   * system, outside the app). In-app messages always show. When and for
   * what is decided by the backend's one rule
   * (`services/notification_service.rs`, #1431) from the SAVED settings. */
  desktop_notifications: boolean;
  /** Notification style controlling how notifications are delivered.
   * 'in_app_only' = in-app toasts only
   * 'native_and_in_app' = both system notifications and in-app toasts (default)
   * 'native_only' = a plain information/success message that WAS sent to
   *   the system is not repeated in the app; anything with a button,
   *   details, a key, an error or warning, or not sent, still shows in the app. */
  notification_style: 'in_app_only' | 'native_and_in_app' | 'native_only';
  /** When a system notification is shown (#1431). */
  native_notification_when: NativeNotificationWhen;
  /** Which messages may become system notifications (#1431). */
  native_notification_scope: NativeNotificationScope;
  /** System notification when a download finishes (#1431). */
  notify_download_complete: boolean;
  /** System notification when a download fails or finishes with warnings (#1431). */
  notify_download_failed: boolean;
  /** System notification when the whole queue finishes (#1431). */
  notify_queue_finished: boolean;
  /** System notification when a copied Apple Music link is found (#1431). */
  notify_clipboard_link: boolean;
  /** The library check before a download (#1448, #1437). */
  library_check_mode: LibraryCheckMode;
  /** How deeply new songs and music videos are checked after a download. */
  download_check_depths: CheckDepths;
  /** Repair a download that fails its check by itself. */
  repair_damaged_downloads: boolean;
  /** Keep the old copy of a file MeedyaDL replaces (#1448). */
  hold_replaced_files: boolean;
  /** Days a kept file stays before it goes to the Trash. */
  hold_days: number;
  /** What to show beside the menu-bar icon on a Mac (#1603). */
  menu_bar_progress: MenuBarProgress;
  /** Show the small progress panel while downloading, Mac only (#1603). */
  progress_panel: boolean;
  /** Put a download together in a hidden folder first (#1448). Not shown yet. */
  staging_enabled: boolean;
  /** Folders, besides the download folder, searched for a file's other names
   * (hard links) before changing it. */
  save_link_folders: string[];
  /** Tries straight away when a file is busy (0 to 5). */
  save_retries_immediate: number;
  /** More tries when MeedyaDL next saves the same file (0 to 10). */
  save_retries_later_runs: number;
  /** Replace standard details set by other programs (off: keep them). */
  save_replace_standard_tags: boolean;
  /** Keep the date a file was last changed. */
  save_keep_modified_date: boolean;
  /** Smart re-download detection via Apple Music API lastModifiedDate.
   * When enabled, compares stored manifest data against fresh API response
   * to detect if an album has changed since the user's last download. */
  smart_redownload_detection: boolean;
  /** Clipboard monitoring for supported URLs.
   * When enabled, MeedyaDL periodically reads the system clipboard and
   * prompts the user when a supported URL (e.g., Apple Music) is detected. */
  clipboard_monitoring: boolean;
  /** Default audio codec for song downloads */
  default_song_codec: SongCodec;
  /** The highest video resolution to accept for music video downloads. This
   * is a ceiling, not a request -- see the comment on {@link VideoResolution}
   * for why a resolution can never make a video unavailable. */
  default_video_resolution: VideoResolution;
  /** Default container format for remuxed music videos */
  default_video_remux_format: string;
  /** Whether fallback chains are enabled. Covers both songs and music
   * videos; when off, only your preferred codec is tried, and nothing
   * steps down further. */
  fallback_enabled: boolean;
  /** Ordered list of codecs to try if the primary codec is unavailable */
  music_fallback_chain: SongCodec[];
  /** Ordered list of video codecs the download tool tries, in one run, for
   * music video downloads -- the video counterpart of `music_fallback_chain`.
   * See {@link VideoCodec} for why a codec (not a resolution) is what
   * genuinely steps down for video. */
  video_codec_fallback_chain: VideoCodec[];
  /** Companion download mode: controls automatic multi-format downloads */
  companion_mode: CompanionMode;
  /** User-selected codecs for Custom companion mode. Ignored when companion_mode is not 'custom'. */
  custom_companion_codecs: SongCodec[];
  /** Whether to download music videos as companions for audio track downloads.
   * Requires MusicKit credentials. Music videos use the video quality settings. */
  music_video_companion: boolean;
  /** When true, uses MusicBrainz to discover music videos and cross-platform links via ISRC.
   * No credentials required. Fallback for when MusicKit video lookup finds nothing. */
  musicbrainz_lookup: boolean;
  /** When true, allows the guarded MusicBrainz text-search fallback tier (S1/S2) to run
   * when exact-identifier lookups (URL-browse / ISRC / MBID) miss. Inert unless
   * musicbrainz_lookup or music_video_companion is also enabled. Default true. */
  musicbrainz_search_fallback: boolean;
  /** Default artist auto-selection mode for artist URL downloads (GAMDL >= 2.9.1) */
  artist_auto_select: ArtistAutoSelect | null;
  /** Multiple artist auto-select modes. When non-empty, takes precedence over artist_auto_select.
   * MeedyaDL creates one download per mode for artist URLs. */
  artist_auto_select_multi: ArtistAutoSelect[];
  /** Pre-queue duplicate detection settings (#510).
   * Applies only when fanning out a multi-mode artist URL. */
  duplicate_detection: DuplicateDetectionSettings;
  /** Whether to embed lyrics/captions in audio file metadata */
  embed_lyrics_and_sidecar: boolean;
  /** Whether to keep sidecar lyrics files (.lrc/.srt/.ttml) when embedding is enabled */
  keep_lyrics_sidecar: boolean;
  /** Default format for synced lyrics output */
  synced_lyrics_format: LyricsFormat;
  /** Whether to skip synced lyrics by default */
  no_synced_lyrics: boolean;
  /** Whether to download only synced lyrics (no audio) */
  synced_lyrics_only: boolean;
  /** Additional lyrics formats to download as companions after the primary download */
  companion_lyrics_formats: LyricsFormat[];
  /** When true, TTML lyrics are converted to Enhanced LRC with word-by-word sync */
  enhanced_lrc: boolean;
  /** When true and the primary lyrics format fails, automatically try fallback formats.
   * Audio: TTML → LRC → SRT. Video: TTML → SRT → LRC. */
  lyrics_fallback_enabled: boolean;
  /** When true, generates .vtt subtitle files from downloaded lyrics (TTML, SRT, or LRC). */
  generate_webvtt: boolean;
  /** When true, generates format-rich SRT from TTML with styling tags (bold, italic, colour). */
  generate_rich_srt: boolean;
  /** When true, embeds SRT/WebVTT subtitle content in MP4/M4A/M4V as freeform atoms. */
  embed_subtitles: boolean;
  /** When true, generates ASS (Advanced SubStation Alpha) subtitles from TTML/WebVTT. */
  generate_ass: boolean;
  /**
   * When true, generates Lyricsfile (.lyrics) YAML sidecars from TTML during
   * enrichment Step 2g (#596). Lyricsfile is the open, extensible format
   * endorsed by LRCGET v2.0.0 and LRCLIB. Default off — the format is
   * marked experimental by upstream.
   */
  generate_lyricsfile: boolean;
  /** When true, appends [Explicit] or [Clean] to album folder and track filenames. */
  content_advisory_in_filenames: boolean;
  /** Whether to save album cover art as separate files */
  save_cover: boolean;
  /** Default image format for saved cover art */
  cover_format: CoverFormat;
  /** Default pixel dimensions for cover art */
  cover_size: number;
  /** Filename for saved cover art image (without extension). Default: FrontCover */
  cover_art_name: CoverArtName;
  /**
   * Embed the music-video cover thumbnail as a `covr` atom in the MP4
   * and delete the sidecar `.jpg`/`.png` (#533 / #569). Default `true`.
   * Mirrors Rust field `AppSettings::music_video_embed_cover_sidecar`.
   */
  music_video_embed_cover_sidecar: boolean;
  /** Whether to download animated cover art (motion artwork) from Apple Music */
  animated_artwork_enabled: boolean;
  /** Whether to set the OS "hidden" attribute on animated artwork files */
  hide_animated_artwork: boolean;
  /** Download artist promotional video (editorial motion art) to the artist folder */
  artist_promo_video_enabled: boolean;
  /** Resolution ceiling for animated artwork HLS downloads (#972). Default: 'fhd' (~1080p) */
  animated_artwork_resolution: AnimatedArtworkResolution;
  /**
   * Cross-platform best-cover-art picker (#1159). When enabled,
   * MeedyaDL asks each platform in turn, not at the same time —
   * today that's only Deezer's public album lookup (matched by
   * release barcode); Apple Music's artwork is reused from metadata
   * already fetched elsewhere, so it costs no extra request. Picks
   * the highest-resolution candidate and embeds it only when it's
   * strictly bigger than what's already saved (Apple Music wins an
   * equal-pixel tie). Off by default since it sends the album's
   * barcode to a third party (Deezer) for every download.
   */
  best_cover_art_enabled: boolean;
  /** Fill in a missing cover from Apple Music (#1621). Off by default. */
  missing_cover_from_apple_music: boolean;
  /** Then from MusicBrainz when Apple Music had no sure match (#1621). Off by default. */
  missing_cover_from_musicbrainz: boolean;
  /** Apple MusicKit Team ID for API authentication (10-char, e.g. "ABCDE12345") */
  musickit_team_id: string | null;
  /** Apple MusicKit Key ID for API authentication (10-char, e.g. "ABC123DEFG") */
  musickit_key_id: string | null;
  /** Enable AcoustID fingerprinting for downloaded tracks (opt-in) */
  acoustid_enabled: boolean;
  /** Application API key for AcoustID lookups (register at acoustid.org/new-application) */
  acoustid_api_key: string;
  /** Ask song.link where else each album is available, and save the links into the files (opt-in, #295). Mirrors Rust `odesli_lookup_enabled`. */
  odesli_lookup_enabled: boolean;
  /** Access key for song.link. Needed since Odesli stopped answering requests that carry no key. Mirrors Rust `odesli_api_key`. */
  odesli_api_key: string;
  /** Enable ReplayGain loudness analysis for downloaded tracks (opt-in) */
  replaygain_enabled: boolean;
  /** ReplayGain reference loudness level in LUFS (default: -18.0) */
  replaygain_reference_level: number;
  /** Prevent digital clipping by limiting ReplayGain gain */
  replaygain_prevent_clipping: boolean;
  /** Compute and write album-level ReplayGain tags (album gain + album peak) */
  replaygain_album_gain: boolean;
  /** Template for album folder naming */
  album_folder_template: string;
  /** Template for compilation album folder naming */
  compilation_folder_template: string;
  /** Template for folder naming when album folders are disabled */
  no_album_folder_template: string;
  /**
   * Template for playlist folder naming (GAMDL v3.0+ only, #618).
   * MeedyaDL stores this unconditionally; the Rust side gates emission
   * behind `GamdlFeature::PlaylistFolderTemplate` so v2.9.x users just
   * fall back to GAMDL's upstream default layout.
   */
  playlist_folder_template: string;
  /** Template for file naming on single-disc albums */
  single_disc_file_template: string;
  /** Template for file naming on multi-disc albums */
  multi_disc_file_template: string;
  /** Template for file naming when album folders are disabled */
  no_album_file_template: string;
  /** Template for file naming in playlist downloads */
  playlist_file_template: string;
  /**
   * Zero-padding strategy for the `{track}` placeholder in templates (#587).
   * Default: `'auto'` — derive width from the album's `track_total`.
   */
  track_number_padding: TrackNumberPadding;
  /**
   * Zero-padding strategy for the `{disc}` placeholder in templates (#587).
   * Default: `'auto'` — single-digit for <10 discs, 2-digit for <100.
   */
  disc_number_padding: DiscNumberPadding;
  /** Path to Netscape-format cookies file, or null if not set */
  cookies_path: string | null;
  /** Custom FFmpeg binary path, or null to use bundled/PATH version */
  ffmpeg_path: string | null;
  /** Custom mp4decrypt binary path, or null to use bundled/PATH version */
  mp4decrypt_path: string | null;
  /** Custom MP4Box binary path, or null to use bundled/PATH version */
  mp4box_path: string | null;
  /** Custom N_m3u8DL-RE binary path, or null to use bundled/PATH version */
  nm3u8dlre_path: string | null;
  /** Custom MediaInfo CLI binary path, or null to use bundled/PATH version */
  mediainfo_path: string | null;
  /** Which download tool to use by default */
  download_mode: DownloadMode;
  /** Which remux tool to use by default */
  remux_mode: RemuxMode;
  /** Whether to use the Apple Music API wrapper */
  use_wrapper: boolean;
  /** Auto-retry without wrapper when a wrapper download fails terminally */
  auto_retry_without_wrapper: boolean;
  /**
   * When `true`, a download that fails with the AMP "Resource Not Found"
   * shape against the URL's storefront is automatically retried once
   * with the user's account-region storefront (#666). Default: `true`.
   */
  storefront_fallback_on_failure: boolean;
  /** URL for the API wrapper account endpoint */
  wrapper_account_url: string;
  /**
   * m3u8 service address (host:port) used by GAMDL v3.1+ to fetch the HLS
   * master playlist from the wrapper instead of Apple's API. Required for
   * wrapper downloads on GAMDL 3.1+. Default: `"127.0.0.1:20020"`.
   */
  wrapper_m3u8_ip: string;
  /**
   * Decryption service address (host:port) used by GAMDL when the wrapper
   * is enabled. GAMDL opens an outbound TCP connection here to send
   * encrypted samples for FairPlay decryption (the third leg of the
   * wrapper triangle alongside `wrapper_account_url` + `wrapper_m3u8_ip`).
   * Without this surfaced, remote-wrapper LAN setups silently fail at the
   * decryption stage because GAMDL falls back to its built-in default
   * (#743). Empty means automatic: worked out from the wrapper address (#1433).
   */
  wrapper_decrypt_ip: string;
  /**
   * Wrapper-v2 HTTP base URL used by GAMDL >= 3.6 (#853). Single
   * endpoint replacing the three v1 sockets above when the detected
   * GAMDL release is on the new wrapper-v2 dispatch path. Default:
   * empty, meaning automatic: `http://127.0.0.1` (port 80) for GAMDL 3.6
   * to 4.0.x and `http://127.0.0.1:8080` for 4.1 and newer (#1459).
   */
  wrapper_url: string;
  /**
   * Which method GAMDL uses to unlock Apple Music's copy-protected
   * tracks. Default `'widevine'` -- the method built into GAMDL that
   * needs no setup. `'playready'` needs a device file the user
   * supplies (see `prd_path`) and is only understood by GAMDL 3.9+
   * (#1189 -- GAMDL added PlayReady as a second unlocking method
   * alongside its original Widevine one).
   */
  drm_backend: DrmBackend;
  /**
   * Path to a PlayReady device file (a `.prd` file), or empty string
   * if none is set. Only used when `drm_backend` is `'playready'`.
   * MeedyaDL never generates or ships one of these -- it has to come
   * from the user. A PlayReady SL3000 device is one of only two ways
   * to unlock 4K music videos (the other being a Widevine L1 `.wvd`
   * device); the built-in Widevine method alone cannot reach 4K.
   */
  prd_path: string;
  /** Maximum filename length, or null for no truncation */
  truncate: number | null;
  /** List of metadata tags to exclude from output files */
  exclude_tags: string[];
  /** Whether to send anonymous crash reports to Sentry (opt-in, default: false) */
  sentry_enabled: boolean;
  /** When true, emits detailed [VERBOSE] messages to Activity Log (may expose sensitive data). */
  verbose_activity_log: boolean;
  /**
   * When true, MeedyaDL stops passing `--no-exceptions` to GAMDL so full Python
   * tracebacks reach stderr on uncaught exceptions. Default false keeps v3.0's
   * structlog output readable by collapsing failures to a single line. Mirrors
   * Rust field `AppSettings::verbose_gamdl_exceptions`.
   */
  verbose_gamdl_exceptions: boolean;
  /**
   * GAMDL subprocess log level. Surfaced behind Developer Tools only
   * (gated on `dev_access_enabled`). Default `'INFO'` matches GAMDL's
   * compiled-in default; flipping to `'DEBUG'` surfaces v3.5.2+
   * structlog diagnostics (e.g. `m3u8_master_url=…`) that are
   * otherwise invisible to MeedyaDL (#768). Mirrors Rust field
   * `AppSettings::gamdl_log_level` (enum `LogLevel`).
   */
  gamdl_log_level: LogLevel;
  /**
   * Optional user-chosen directory for the persistent on-disk activity log
   * (`activity-YYYY-MM-DD.log` files, #541). Empty string = use default
   * `{app_data_dir}/logs/`. Changes apply on the next app restart.
   * Mirrors Rust field `AppSettings::activity_log_path_override`.
   */
  activity_log_path_override: string;
  /** Internal developer access mode. Unlocks enhanced features. Not visible in normal Settings UI. */
  dev_access_enabled: boolean;
  /**
   * Spotify-download first-run consent acknowledgment (M9-4).
   * Even with `dev_access_enabled` on, the first Spotify queue
   * attempt requires the user to acknowledge the account-ban risk.
   * Persisted here so the modal doesn't recur. Set to `true` via
   * the `acknowledge_spotify_consent` IPC.
   */
  spotify_consent_acknowledged: boolean;
  /**
   * macOS self-relocation offer declined (#1057). When `true`, the
   * startup prompt offering to move MeedyaDL into
   * `/Applications/MeedyaSuite` is not shown again. Set to `true` by
   * `AppRelocationModal`'s "Not now" button. Mirrors Rust field
   * `AppSettings::relocation_declined`.
   */
  relocation_declined: boolean;
  /** The last app version the user launched (empty = first run). Used to detect version changes for pre-release notices. */
  last_seen_version: string;
  /** Whether the setup wizard has been completed at least once */
  setup_completed: boolean;
  /** Whether the sidebar is in collapsed (icon-only) mode */
  sidebar_collapsed: boolean;
  /** CSS theme override string, or null for auto-detection */
  theme_override: string | null;
  /** Whether to apply the high-contrast accessibility theme (stronger borders, pure B/W text, thicker focus indicators) */
  high_contrast: boolean;
  /** Colour vision deficiency mode: '' (disabled), 'deuteranopia', 'protanopia', or 'tritanopia' */
  colour_blind_mode: string;
  /** Auto-dismiss duration for transient in-app messages (seconds). Range: 3-60. Default: 5. */
  notification_auto_dismiss_seconds?: number;
  /** Whether the user has accepted the Terms of Service. Shown on first launch. */
  terms_accepted?: boolean;
  /** Whether the crash report opt-in prompt has been shown. Prevents re-prompting. */
  crash_report_prompt_shown?: boolean;
  /** Whether anonymous usage analytics are enabled (opt-in, default off). */
  analytics_enabled?: boolean;
  /** Whether BPM (tempo) analysis is enabled during enrichment (opt-in, default off). */
  bpm_analysis_enabled?: boolean;
  /** Per-service settings (Apple Music, Spotify, YouTube). Optional for backwards compat. */
  service_settings?: PerServiceSettings;
  /** Persistent after-queue action (applies to every queue completion). Default: 'do_nothing'. */
  after_queue_action?: AfterQueueAction;
  /** One-shot after-queue action (applies to next queue completion only, then resets). */
  after_queue_once?: AfterQueueAction | null;
}

/**
 * Action to perform after the download queue finishes processing.
 * Mirrors: Rust enum `AfterQueueAction` in `src-tauri/src/models/settings.rs`
 */
export type AfterQueueAction =
  | 'do_nothing'
  | 'open_output_folder'
  | 'play_sound'
  | 'close_meedyadl'
  | 'restart_computer'
  | 'hibernate_computer'
  | 'shutdown_computer';

/**
 * Per-service settings container.
 * Each service has its own configuration nested under its key.
 */
export interface PerServiceSettings {
  /** Apple Music-specific settings */
  'apple-music'?: AppleMusicServiceSettings;
  /** Spotify-specific settings (stub) */
  spotify?: SpotifyServiceSettings;
  /** YouTube/YouTube Music-specific settings (stub) */
  youtube?: YouTubeServiceSettings;
  /** User-overridden engine priority per platform. Keys are platform IDs
   * (e.g., "bbc-iplayer"), values are ordered engine IDs. When empty,
   * the default order from engines.toml is used. */
  engine_priority?: Record<string, string[]>;
}

/** Apple Music-specific service settings */
export interface AppleMusicServiceSettings {
  storefront: string;
  cookies_path: string | null;
  musickit_team_id: string | null;
  musickit_key_id: string | null;
  animated_artwork_enabled: boolean;
  hide_animated_artwork: boolean;
  enhanced_lrc: boolean;
  content_advisory_in_filenames: boolean;
}

/** Spotify-specific service settings (M9-1..M9-6) */
export interface SpotifyServiceSettings {
  cookies_path: string | null;
  /**
   * Session type — `"librespot"` (free-tier, Vorbis only),
   * `"desktop"` (premium + Spotify DLL for FLAC — M9-5),
   * or `"web"` (premium + Widevine `.wvd` for FLAC — M9-6).
   * Null falls through to votify's default (`librespot`).
   */
  session_type: string | null;
  /** Path to Spotify desktop DLL for `session_type = "desktop"` FLAC (M9-5) */
  spotify_dll_path: string | null;
  /** Path to Widevine `.wvd` for `session_type = "web"` FLAC (M9-6) */
  wvd_path: string | null;
  /** Anti-ban configuration block — see AntiBanSettings (M9-4) */
  anti_ban: AntiBanSettings;
}

/**
 * Anti-ban configuration for Spotify downloads (M9-4).
 * Mirrors `models::spotify_anti_ban::AntiBanSettings`.
 */
export interface AntiBanSettings {
  /** Real-time playback-speed throttle (the flagship mitigation). */
  playback_speed_throttle_enabled: boolean;
  /** Base seconds to wait between successive track downloads. */
  inter_track_delay_seconds: number;
  /** Maximum jitter to layer on top of the base delay. */
  inter_track_jitter_seconds: number;
  /** Hard daily ceiling. `0` is the "unlimited" sentinel. */
  daily_download_cap: number;
}

/**
 * Dispatch-gate outcome for a Spotify download request (M9-4 + M9-6).
 *
 * Returned by both the `check_spotify_dispatch_allowed` preview IPC
 * and the `start_download` enforcement path. Routes on `kind` —
 * the discriminator is serialised as snake_case via Rust's
 * `#[serde(tag = "kind", rename_all = "snake_case")]`.
 */
export type DispatchGateOutcome =
  | { kind: 'allowed' }
  | { kind: 'dev_access_required' }
  | { kind: 'consent_required' }
  | { kind: 'missing_spotify_dll' }
  | { kind: 'missing_wvd' }
  | { kind: 'daily_cap_reached'; count: number; cap: number };

/** YouTube/YouTube Music service settings (stub for M10) */
export interface YouTubeServiceSettings {
  cookies_path: string | null;
}

// ============================================================
// Download Types
// ============================================================

/**
 * A download request submitted from the UI to the Rust backend.
 *
 * Mirrors: Rust struct `DownloadRequest` in `src-tauri/src/models/download.rs`
 *
 * Sent via the `start_download` IPC command. The backend creates a new
 * queue item, merges the optional overrides with saved settings, and
 * starts the GAMDL subprocess.
 *
 * @see src/lib/tauri-commands.ts - startDownload() wrapper
 */
export interface DownloadRequest {
  /** One or more Apple Music URLs to download */
  urls: string[];
  /** Optional per-download overrides (merged with global settings) */
  options?: GamdlOptions;
  /**
   * Per-item music-video-companion override (#717 sub-feature 5e).
   *
   * - `undefined`/`null` — inherit `AppSettings.music_video_companion`.
   *   Default for normal queue additions.
   * - `true` — force-enable MV companion downloads for THIS item only,
   *   regardless of the global setting. Used by Library Scan gap-fill
   *   when the user opts in.
   * - `false` — force-disable MV companion downloads for THIS item only.
   *   Used when the user opts out of MVs on a re-download where the
   *   global setting is on.
   *
   * Mirrors: Rust field `mv_companion_override` on `DownloadRequest`.
   */
  mv_companion_override?: boolean | null;
}

/**
 * Response from the `start_download` Tauri command.
 *
 * Mirrors: Rust struct `StartDownloadResult` in `src-tauri/src/models/download.rs`
 *
 * Contains the download ID and an optional duplicate warning when the
 * submitted URL is already present in the active queue.
 */
export interface StartDownloadResult {
  /** The unique download ID (UUID v4) assigned to this download */
  download_id: string;
  /** Optional warning when a duplicate URL is detected in the queue */
  duplicate_warning?: string | null;
}

/**
 * Possible states of a download queue item (state machine).
 *
 * Mirrors: Rust enum `DownloadState` in `src-tauri/src/models/download.rs`
 *
 * State transitions:
 * - queued -> downloading (when the GAMDL subprocess starts)
 * - downloading -> processing (when download completes, post-processing begins)
 * - downloading -> error (on GAMDL failure or crash)
 * - downloading -> cancelled (on user cancellation)
 * - processing -> complete (when all post-processing finishes)
 * - processing -> error (on post-processing failure)
 * - error -> queued (on retry)
 * - cancelled -> queued (on retry)
 */
export type DownloadState =
  'queued' | 'downloading' | 'processing' | 'complete' | 'error' | 'cancelled';

/**
 * Detailed status of a single download queue item.
 *
 * Mirrors: Rust struct `QueueItemStatus` in `src-tauri/src/models/download.rs`
 *
 * This is the primary data structure for rendering queue items in the
 * DownloadQueue component. Updated in real-time via Tauri events.
 */
export interface QueueItemStatus {
  /** Unique identifier for this download (UUID v4) */
  id: string;
  /** The URL(s) being downloaded */
  urls: string[];
  /** Detected media service (e.g., "apple-music", "spotify"), or null for legacy items */
  service?: string | null;
  /** Download engine used (e.g., "gamdl", "votify"), or null for legacy items */
  engine?: string | null;
  /** Current state in the download lifecycle */
  state: DownloadState;
  /** Download progress as a percentage (0-100) */
  progress: number;
  /** Name of the track currently being downloaded, or null if not started */
  current_track: string | null;
  /** Album name extracted from URL at enqueue time, or null */
  album_name?: string | null;
  /** Artist name from Apple Music API (populated during enrichment), or null */
  artist_name?: string | null;
  /**
   * Pre-resolved 120×120 JPEG thumbnail URL for the album cover, used
   * by the queue-row Tier 1 album-art column (#911-2). Populated at
   * enqueue time alongside `album_name` / `artist_name`; `null` for
   * items queued before the early-metadata fetch returns, for
   * non-Apple-Music services, or when the album lacks artwork.
   *
   * Render via `<img src={artwork_url} loading="lazy" />`. Fall back to
   * a generic music-note placeholder on load failure or missing URL.
   */
  artwork_url?: string | null;
  /** Total number of tracks in this download, or null if unknown */
  total_tracks: number | null;
  /** Number of tracks completed so far, or null if not applicable */
  completed_tracks: number | null;
  /** Current download speed string (e.g., "2.5 MB/s"), or null */
  speed: string | null;
  /** Estimated time remaining string (e.g., "00:45"), or null */
  eta: string | null;
  /** Processing activity label (e.g., "Enriching metadata...", "Companion: ALAC 5/28") */
  processing_label: string | null;
  /**
   * Intra-Processing progress fraction in the range 0.0–1.0 (#576).
   *
   * Set by each enrichment stage at its start so the queue-level
   * progress bar shows visible forward motion DURING the Processing
   * state rather than a single 0→1 jump at completion. `null` when the
   * item isn't in Processing state or when no stage has updated yet.
   */
  processing_progress: number | null;
  /** Error message if state is 'error', otherwise null */
  error: string | null;
  /** Output directory where files were saved, or null if not complete */
  output_path: string | null;
  /** Actual codec used (may differ from requested if fallback occurred) */
  codec_used: string | null;
  /** Whether the audio codec fallback chain was used — the file was made
   * with a different codec than the user's first preference. Music videos
   * never set this: their codec order is walked by GAMDL in one run, and the
   * resolution is a ceiling that cannot fail. */
  fallback_occurred: boolean;
  /** Whether this download was attempted using wrapper authentication.
   * Used to conditionally show the "Retry without Wrapper" button. */
  used_wrapper: boolean;
  /** Whether output_path points to a directory (album) rather than a single file.
   * When true, "Open File" is hidden and "Open Folder" opens the path directly. */
  output_is_directory: boolean;
  /** Non-fatal warnings from the download (e.g., GAMDL errors that didn't prevent completion) */
  warnings: string[];
  /** Union of audioTraits across all tracks in this download (e.g.,
   * `["atmos", "lossless", "lossy-stereo", "spatial"]`) used by the
   * companion planner to skip unavailable codecs (#504). */
  audio_traits: string[];
  /** Number of music-video companions discovered for this item, once
   * the enrichment task has run its MV-relation lookup (#776). `null`
   * before the lookup runs (or when MV companions are disabled);
   * a number once the count is known. Used by the completion-task
   * companion-wait deadline so it can scale against the real MV
   * count instead of a heuristic estimate. */
  mv_companion_count: number | null;
  /** ISO 8601 timestamp when this download was queued */
  created_at: string;
}

// ============================================================
// Pre-flight Health Check Types
// ============================================================

/**
 * Identifies which pre-flight health check produced a warning.
 *
 * Mirrors: Rust enum `PreflightCheck` in `src-tauri/src/services/health_check_service.rs`
 */
export type PreflightCheck =
  | 'internet'
  | 'cookies'
  | 'wrapper'
  | 'wrapper_m3u8'
  | 'wrapper_decrypt'
  | 'wrapper_v2_health'
  | 'wrapper_v2_auth'
  | 'output_path';

/**
 * Payload of a `"preflight-warning"` Tauri event, emitted by the Rust
 * backend before queue processing begins.
 *
 * Mirrors: Rust struct `PreflightWarning` in `src-tauri/src/services/health_check_service.rs`
 */
export interface PreflightWarning {
  /** Which health check produced this warning */
  check: PreflightCheck;
  /** Human-readable warning message */
  message: string;
}

/**
 * Status of the entire download queue (aggregate view).
 *
 * Mirrors: Rust struct `QueueStatus` in `src-tauri/src/models/download.rs`
 *
 * Returned by the `get_queue_status` IPC command. Contains both
 * aggregate counts and the full list of individual queue items.
 * Used by the DownloadQueue component and the sidebar badge counter.
 */
export interface QueueStatus {
  /** Total number of items in the queue (all states) */
  total: number;
  /** Number of currently downloading/processing items */
  active: number;
  /** Number of items waiting to start */
  queued: number;
  /** Number of successfully completed items */
  completed: number;
  /** Number of failed items */
  failed: number;
  /** Full list of queue items with detailed status */
  items: QueueItemStatus[];
}

// ============================================================
// Queue Export/Import Types
// ============================================================

/**
 * Top-level schema for a `.meedyadl` queue export file.
 *
 * Mirrors: Rust struct `QueueExportFile` in `src-tauri/src/services/download_queue/mod.rs`
 *
 * Used for cross-device queue transfer: export on one machine, import on another.
 * The `version` field enables forward-compatible schema evolution.
 */
export interface QueueExportFile {
  /** Schema version (always 1 for the initial format) */
  version: number;
  /** Application identifier (always "MeedyaDL") */
  app: string;
  /** ISO 8601 timestamp of when the export was created */
  exported_at: string;
  /** The queue items included in the export */
  items: ExportedItem[];
}

/**
 * A single item within a `.meedyadl` export file.
 *
 * Mirrors: Rust struct `ExportedItem` in `src-tauri/src/services/download_queue/mod.rs`
 *
 * Contains only URLs and per-download overrides; the importing device
 * merges these with its own global settings on import.
 */
export interface ExportedItem {
  /** Apple Music URL(s) for this download */
  urls: string[];
  /** Per-download quality/format overrides (null = use importing device's defaults) */
  options: GamdlOptions | null;
}

// ============================================================
// Dependency Types
// ============================================================

/**
 * Status of a single external dependency (Python, GAMDL, or tool).
 *
 * Mirrors: Rust struct `DependencyStatus` in `src-tauri/src/models/dependency.rs`
 *
 * Returned by dependency check IPC commands. Used by the setup wizard
 * to determine which dependencies need to be installed, and by the
 * settings page to show installation status.
 */
/** What a GAMDL install request came to (`gamdl_install::InstallOutcome`). */
export type GamdlInstallOutcome =
  | { status: 'installed'; version: string }
  | {
      /** Nothing was changed: the person must be asked first. */
      status: 'needs_consent';
      version: string;
      /** Plain words on why the files cannot be checked. */
      reason: string;
      /** The GAMDL installed now, if any. */
      current: string | null;
    };

/** The status of one thing MeedyaDL depends on. */
export interface DependencyStatus {
  /** Human-readable name of the dependency (e.g., "Python", "FFmpeg") */
  name: string;
  /** Whether this dependency is required for basic operation */
  required: boolean;
  /** Whether the dependency is currently installed and accessible */
  installed: boolean;
  /** Detected version string (e.g., "3.12.1"), or null if not installed */
  version: string | null;
  /** Filesystem path to the binary, or null if not installed */
  path: string | null;
  /** Where the tool was installed from: "system" (from PATH) or "managed" (downloaded) */
  source: string | null;
  /**
   * GAMDL-only: how the installed version compares to this MeedyaDL
   * build's tested support window, computed backend-side by
   * `gamdl_capabilities::classify_for_platform` — the authoritative
   * answer, not a client-side approximation. One of "supported" |
   * "untested" | "unsupported" | "known-bad". `null` for every other
   * component, and for GAMDL itself before a version has been detected.
   */
  classification: string | null;
  /**
   * GAMDL-only, populated exactly when `classification` is
   * `"known-bad"`: a ready-to-show plain-English sentence naming the
   * specific fault and the release to move to instead. `null` for
   * every other classification and every other component.
   */
  known_bad_message: string | null;
}

/**
 * Read-only info about a `gamdl` entry point installed OUTSIDE MeedyaDL's
 * managed venv (typically `pipx install gamdl`).
 *
 * Mirrors: Rust struct `ExternalGamdlInfo` in
 * `src-tauri/src/commands/dependencies.rs`.
 *
 * Purely informational — MeedyaDL keeps and uses its own tested, version-
 * controlled GAMDL and never consumes or updates an external copy.
 */
export interface ExternalGamdlInfo {
  /** Absolute path to the external `gamdl` entry-point binary. */
  path: string;
  /** Detected version, e.g. "3.9.0". */
  version: string;
  /** Provenance marker, e.g. "pipx:gamdl" or "system". */
  source: string;
  /** Whether that version is inside MeedyaDL's tested support window. */
  in_support_window: boolean;
  /** Classification: "supported" | "untested" | "unsupported" | "known-bad". */
  classification: string;
}

/**
 * A compatible Python interpreter discovered on the user's system (#1017).
 *
 * Mirrors: Rust struct `SystemPython` in
 * `src-tauri/src/services/python_manager.rs` (serialized `camelCase`).
 *
 * Offered by the setup wizard as an alternative to downloading the portable
 * runtime — choosing one provisions a venv from it at `{app_data}/python/`.
 */
export interface SystemPython {
  /** Canonical interpreter path (`sys.executable`). */
  path: string;
  /** Detected version string, e.g. "3.14.6". */
  version: string;
  /** Whether the version meets GAMDL's floor (Python 3.10+). */
  meetsFloor: boolean;
  /** Human-readable provenance label (e.g. "Homebrew", "python.org", "pyenv"). */
  source: string;
}

/**
 * Discriminant for {@link PythonVenvHealthDto.status}.
 *
 * Mirrors: Rust enum `PythonVenvHealthStatus` in
 * `src-tauri/src/services/python_manager.rs` (serialized `snake_case`).
 */
export type PythonVenvHealthStatus = 'ok' | 'broken_system_venv' | 'not_installed';

/**
 * Diagnosis of the managed Python's health, returned by `diagnosePythonVenv()`.
 *
 * Mirrors: Rust struct `PythonVenvHealthDto` in
 * `src-tauri/src/services/python_manager.rs` (serialized `camelCase`).
 *
 * A flat, all-fields-present shape — only the fields relevant to `status`
 * are non-null:
 *   - `ok`: `version` is set, the rest are `null`.
 *   - `broken_system_venv`: `recordedInterpreter` / `recordedVersion` /
 *     `recordedInterpreterExists` are set (the first two may still be `null`
 *     if the marker itself lacked them), `version` is `null`.
 *   - `not_installed`: everything besides `status` is `null`.
 */
export interface PythonVenvHealthDto {
  status: PythonVenvHealthStatus;
  /** Set only when `status === 'ok'`. */
  version: string | null;
  /** Set only when `status === 'broken_system_venv'`. */
  recordedInterpreter: string | null;
  /** Set only when `status === 'broken_system_venv'`. */
  recordedVersion: string | null;
  /**
   * Whether `recordedInterpreter` still exists as a file on disk. Set only
   * when `status === 'broken_system_venv'` — determines whether a one-click
   * rebuild from the SAME interpreter can be offered, or whether the user
   * must pick a different one.
   */
  recordedInterpreterExists: boolean | null;
}

/**
 * Version information for a single MeedyaDL component.
 *
 * Mirrors: Rust struct `ComponentVersion` in `src-tauri/src/commands/dependencies.rs`
 *
 * Used by Help > About "Component Library" section and Activity Log
 * startup messages to display installed component versions.
 */
export interface ComponentVersion {
  /** Component display name (e.g., "Python", "GAMDL", "FFmpeg") */
  name: string;
  /** Detected version string, or null if not installed */
  version: string | null;
  /** Whether the component is currently installed */
  installed: boolean;
}

// ============================================================
// System Types
// ============================================================

/**
 * Platform information returned by the Rust backend.
 *
 * Mirrors: Rust struct `PlatformInfo` in `src-tauri/src/commands/system.rs`
 *
 * Used for platform detection, download URL selection (choosing the
 * correct binary architecture), and UI theme selection.
 */
export interface PlatformInfo {
  /** OS identifier: "macos", "windows", or "linux" */
  platform: string;
  /** CPU architecture: "x86_64", "aarch64", etc. */
  arch: string;
  /** OS type string from the Rust `std::env::consts::OS` */
  os_type: string;
}

/**
 * Result of validating a Netscape-format cookies file.
 *
 * Mirrors: Rust struct `CookieValidation` in `src-tauri/src/commands/settings.rs`
 *
 * Returned by the `validate_cookies_file` IPC command. The setup wizard
 * and settings page use this to show the user whether their cookies file
 * is valid and contains the necessary Apple Music authentication cookies.
 */
export interface CookieValidation {
  /** Whether the file is a valid Netscape cookies file */
  valid: boolean;
  /** Total number of cookies found in the file */
  cookie_count: number;
  /** List of unique domains found in the cookies */
  domains: string[];
  /** Number of cookies specifically for Apple Music domains */
  apple_music_cookies: number;
  /** Whether any cookies have expired */
  expired: boolean;
  /** Warning messages (e.g., "Some cookies are expired") */
  warnings: string[];
}

/**
 * Result of the pre-download cookie readiness check.
 *
 * Mirrors: Rust struct `CookieCheckResult` in `src-tauri/src/commands/settings.rs`
 *
 * Returned by the `check_cookies_before_download` IPC command. The download
 * form uses this to block queuing when cookies are missing or expired.
 */
export interface CookieCheckResult {
  /** Whether cookies are valid and ready for downloading */
  ready: boolean;
  /** Human-readable explanation when ready is false */
  message: string | null;
}

// ============================================================
// Language identity (Codex's catch-up review of #1244)
// ============================================================

/**
 * One tag's standard form and grouping identity, as the shared language
 * policy defines them (not as `Intl.Locale` guesses them).
 *
 * Mirrors: Rust struct `LanguageIdentity` in `src-tauri/src/commands/language.rs`.
 * Returned by `language_identities`; fetched only through `useLanguageIdentities`.
 */
export interface LanguageIdentity {
  /** The value exactly as asked about. */
  raw: string;
  /** Its standard form (`raw` itself when it is not a tag). */
  standard: string;
  /** The identity to group it by (its primary language, for a real tag). */
  primary: string;
}

// ============================================================
// Browser Cookie Import Types
// ============================================================

/**
 * Information about a detected browser installation.
 *
 * Mirrors: Rust struct `DetectedBrowser` in `src-tauri/src/services/cookie_service.rs`
 *
 * Returned by the `detect_browsers` IPC command. The setup wizard and
 * settings page display these as options for auto-importing Apple Music
 * cookies. No cookies are read during detection -- only filesystem checks
 * for known browser profile directories.
 */
export interface DetectedBrowser {
  /** Machine-readable identifier (e.g., "chrome", "firefox", "safari") */
  id: string;
  /** Human-readable display name (e.g., "Google Chrome") */
  name: string;
  /** Icon hint for the frontend (typically matches `id`) */
  icon_hint: string;
  /** Whether this browser requires macOS Full Disk Access to read cookies */
  requires_fda: boolean;
}

/**
 * Result of an automated cookie import operation.
 *
 * Mirrors: Rust struct `CookieImportResult` in `src-tauri/src/services/cookie_service.rs`
 *
 * Returned by the `import_cookies_from_browser` IPC command after extracting
 * cookies from a browser, converting them to Netscape format, and saving
 * the file to the app data directory.
 */
export interface CookieImportResult {
  /** Whether the import completed successfully with usable Apple Music cookies */
  success: boolean;
  /** Total number of cookies extracted (across all matching domains) */
  cookie_count: number;
  /** Number of cookies specifically for Apple Music domains */
  apple_music_cookies: number;
  /** Warning messages (e.g., "Some cookies are expired") */
  warnings: string[];
  /** Absolute path where the cookies file was saved */
  path: string;
}

// ============================================================
// GAMDL Output Events (from subprocess parsing)
// ============================================================

/**
 * Structured event parsed from GAMDL's stdout/stderr output.
 *
 * Mirrors: Rust enum `GamdlOutputEvent` in `src-tauri/src/utils/process.rs`
 *
 * This is a discriminated union type -- the `type` field acts as the
 * discriminant, allowing TypeScript to narrow the type in switch/if blocks.
 * The Rust backend parses raw GAMDL subprocess output lines and converts
 * them into these structured events via regex pattern matching.
 *
 * Variants:
 * - `track_info`: Emitted when GAMDL starts downloading a new track
 * - `download_progress`: Emitted periodically with progress percentage
 * - `processing_step`: Emitted during post-download processing (remux, tag, etc.)
 * - `error`: Emitted when GAMDL reports an error
 * - `complete`: Emitted when a track finishes successfully with output path
 * - `unknown`: Fallback for unparseable output lines (contains raw text)
 *
 * @see {@link https://www.typescriptlang.org/docs/handbook/2/narrowing.html#discriminated-unions} - Discriminated unions
 */
export type GamdlOutputEvent =
  | {
      type: 'track_info';
      title: string;
      artist: string;
      album: string;
      track_number?: number;
      track_total?: number;
    }
  | { type: 'download_progress'; percent: number; speed: string; eta: string }
  | { type: 'processing_step'; step: string }
  | { type: 'error'; message: string }
  | { type: 'complete'; path: string }
  | { type: 'unknown'; raw: string };

/**
 * Progress event payload emitted via the `gamdl-output` Tauri event.
 *
 * Mirrors: Rust struct `GamdlProgress` in `src-tauri/src/services/gamdl_service.rs`
 *
 * The Rust backend emits this via `app_handle.emit("gamdl-output", payload)`
 * whenever the GAMDL subprocess produces parseable output. The frontend
 * listens for these events in App.tsx and delegates to the download store.
 *
 * @see App.tsx Effect 5 for the event listener registration
 */
export interface GamdlProgress {
  /** Links this event to a specific queue item */
  download_id: string;
  /** The parsed event data (discriminated union) */
  event: GamdlOutputEvent;
}

/**
 * Payload for the 'activity-log' Tauri event, emitted for both download-specific
 * and system-level activity. Used by the Activity Log page to show a live
 * terminal-style view of all application activity.
 *
 * Two kinds of entries:
 * - **Download events**: `download_id` is a UUID — per-download subprocess output
 *   and internal messages (enrichment, companions, fallback decisions).
 * - **System events**: `download_id` is `"system"` — app-wide actions like update
 *   checks, dependency installs, settings saves, queue operations, and startup.
 *
 * @see ActivityLog component for the live log viewer
 * @see activityStore for the Zustand store that accumulates entries
 */
/**
 * Severity classification for an activity-log entry (#793).
 *
 * Drives the per-entry text colour in `ActivityLog.tsx`:
 *   - `info` — default text colour (no override)
 *   - `warning` — `text-status-warning-text` (amber/yellow), theme-aware
 *   - `error` — `text-status-error-text` (red), theme-aware
 *
 * The `-text` suffix matters: this colours actual log-line TEXT, which
 * needs WCAG's 4.5:1 text-contrast floor, not the plain `text-status-*`
 * colour (tuned for icons/pills, which only need 3:1). See base.css for
 * the contrast arithmetic behind the two separate sets of tokens.
 *
 * Optional in the wire format so older Rust builds / persisted
 * records default cleanly to `info` (deserialised via
 * `#[serde(default)]` on the Rust side).
 */
export type LogSeverity = 'info' | 'warning' | 'error';

export interface ActivityLogEntry {
  /** Unique download ID this line belongs to, or `"system"` for app-wide events */
  download_id: string;
  /** Which output stream the line came from.
   * 'internal' is used for MeedyaDL's own messages (enrichment, companions). */
  stream: 'stdout' | 'stderr' | 'internal';
  /** The raw line content (untrimmed) */
  line: string;
  /** ISO 8601 timestamp when the line was captured */
  timestamp: string;
  /**
   * Severity classification (#793). Defaults to `'info'` if the
   * Rust backend didn't include the field (older builds /
   * persisted records). The frontend coerces missing → `'info'`
   * before rendering.
   */
  severity?: LogSeverity;
  /** Auto-incrementing ID assigned by the activity store for stable React keys.
   * Not present in the Rust-emitted payload — assigned on ingestion. */
  _id?: number;
}

/**
 * Result of testing connectivity to the wrapper service.
 * Returned by the `test_wrapper_connection` Tauri command.
 *
 * @see AdvancedTab "Test Connection" button
 */
export interface WrapperTestResult {
  /** Whether the wrapper service responded at all */
  reachable: boolean;
  /** HTTP status code if a response was received */
  status_code: number | null;
  /** Round-trip time in milliseconds */
  response_time_ms: number | null;
  /** Human-readable error message if connection failed */
  error: string | null;
  /** Whether the wrapper that answered suits the installed GAMDL; null when nothing answered */
  compatibility: 'compatible' | 'incompatible' | 'unchecked' | null;
  /** Why it does not suit, or why that could not be told */
  compatibility_message: string | null;
}

/**
 * Result of a word-level (syllable) lyrics connectivity probe (#934).
 * Returned by the `test_lyrics_connection` Tauri command.
 *
 * @see LyricsTab "Test word-level lyrics connection" button
 */
export interface TestLyricsConnectionResult {
  /** Which mechanism supplied the MusicKit developer token, or `null` if none resolved. */
  token_source: 'user_credentials' | 'web_player' | null;
  /** Whether a (non-expired) Media-User-Token cookie was found. */
  music_user_token_present: boolean;
  /** Coarse outcome classification of the probe. */
  granularity: 'word' | 'line' | 'none' | 'skipped';
  /** Human-readable guidance when the result isn't a clean "word" success. */
  error_hint: string | null;
  /** Overall pass/fail. `true` only for a "word" or "line" outcome. */
  success: boolean;
}

/**
 * Result of a wrapper-v2 interactive sign-in attempt (#1029).
 *
 * wrapper-v2 is a self-authenticating daemon -- it runs Apple's own
 * sign-in flow itself and mints its own session. Both the
 * `wrapper_sign_in` and `wrapper_submit_2fa` Tauri commands return
 * this shape.
 *
 * @see AdvancedTab "Sign in to wrapper" modal
 */
export interface WrapperV2LoginResult {
  /**
   * - `'authenticated'` -- sign-in succeeded; the daemon now holds a
   *   persisted Apple ID session.
   * - `'awaiting_2fa'` -- Apple demanded a 6-digit verification code
   *   sent to a trusted device; follow up with `wrapper_submit_2fa`.
   * - `'failed'` -- Apple rejected the credentials (e.g. wrong
   *   password or code).
   * - `'error'` -- an unexpected error occurred talking to Apple or
   *   the wrapper daemon.
   */
  status: 'authenticated' | 'awaiting_2fa' | 'failed' | 'error';
  /** Human-readable detail message, or null when there's nothing to add. */
  message: string | null;
}

// ============================================================
// Crash Report Types
// ============================================================

/**
 * A single crash or error report from the local crash report storage.
 *
 * Mirrors: Rust struct `CrashReport` in `src-tauri/src/models/crash_report.rs`
 *
 * Created by the Rust panic handler (`setup_panic_handler()` in `lib.rs`)
 * or by the `log_frontend_error` IPC command when the React frontend
 * catches an unhandled error. Reports are stored as JSON files in
 * `{app_data_dir}/crashes/` and can be listed, viewed, exported as
 * Markdown, or reported to GitHub Issues via a pre-filled URL.
 *
 * @see {@link https://v2.tauri.app/develop/calling-rust/} - Tauri IPC serialization
 */
export interface CrashReport {
  /** Unique identifier (UUID v4) */
  id: string;
  /** ISO 8601 timestamp of when the crash occurred */
  timestamp: string;
  /** Application version at the time of the crash (e.g., "0.5.3") */
  app_version: string;
  /** Operating system (e.g., "macos", "windows", "linux") */
  os: string;
  /** CPU architecture (e.g., "aarch64", "x86_64") */
  arch: string;
  /** Origin of the error report: "rust_panic", "frontend_error", or "unhandled_rejection" */
  source: string;
  /** The error/panic message (if available) */
  panic_message: string | null;
  /** Source code location where the panic/error occurred */
  location: string | null;
  /** Stack trace / backtrace (if available) */
  backtrace: string | null;
  /** Additional key-value context (e.g., component stack, URL, settings) */
  context: Record<string, string>;
}

// ============================================================
// URL Parser Types
// ============================================================

/**
 * Content types that can be detected from Apple Music URLs.
 *
 * Used by the URL parser (src/lib/url-parser.ts) and the DownloadForm
 * component to show content-type indicators and apply appropriate
 * default options (e.g., video options for music-video URLs).
 *
 * The 'unknown' variant is used when a URL cannot be classified,
 * either because it's not a valid Apple Music URL or the path
 * structure doesn't match any known pattern.
 */
export type AppleMusicContentType =
  'song' | 'album' | 'playlist' | 'music-video' | 'artist' | 'library' | 'recording' | 'unknown';

/**
 * Artist content auto-selection modes for GAMDL's --artist-auto-select flag.
 * Controls what content is downloaded when the user provides an artist URL.
 * New in GAMDL 2.9.1.
 */
export type ArtistAutoSelect =
  | 'main-albums'
  | 'compilation-albums'
  | 'live-albums'
  | 'singles-eps'
  | 'all-albums'
  | 'top-songs'
  | 'music-videos';

/**
 * Scope of the pre-queue duplicate-detection feature (#510).
 *
 * Mirrors `DuplicateDetectionScope` in `src-tauri/src/models/settings.rs`.
 */
export type DuplicateDetectionScope =
  'off' | 'intra_session' | 'intra_and_queued' | 'intra_and_queued_and_history';

/**
 * Which key is used to match two tracks as duplicates (#510).
 *
 * Mirrors `DedupKeyStrategy` in `src-tauri/src/models/settings.rs`.
 */
export type DedupKeyStrategy = 'song_id_isrc_fallback' | 'isrc_only' | 'song_id_only';

/**
 * Pre-queue duplicate detection settings (#510).
 *
 * Applies when an Apple Music artist URL is fanned out into multiple
 * queue items (one per `artist_auto_select_multi` mode). The Apple
 * Music catalog API is queried to enumerate each mode's tracks, and
 * duplicates across modes / queue / download history are filtered out
 * according to the preference order so any given song is downloaded
 * exactly once. Does NOT affect companion-format downloads — a song
 * chosen from one mode still runs the full companion chain.
 */
export interface DuplicateDetectionSettings {
  /** Which scopes to consult when matching duplicates. */
  scope: DuplicateDetectionScope;
  /**
   * Ordered priority list of artist-auto-select modes. The mode
   * earliest in this list wins the track; later modes have the
   * duplicate skipped. Modes not in the list fall back to natural order.
   */
  preference_order: ArtistAutoSelect[];
  /** Which key to use when matching tracks. */
  key_strategy: DedupKeyStrategy;
}

/**
 * Result of parsing an Apple Music URL.
 *
 * Returned by `parseAppleMusicUrl()` in src/lib/url-parser.ts.
 * Used by the DownloadForm to validate URLs and display content-type
 * badges next to each URL in the input list.
 */
export interface ParsedUrl {
  /** The original URL string (trimmed of whitespace) */
  url: string;
  /** Detected content type based on URL path analysis */
  contentType: AppleMusicContentType;
  /** Whether the URL is a valid, classifiable Apple Music URL */
  isValid: boolean;
}

// ============================================================
// Download History Types
// ============================================================

/**
 * A single download history entry.
 *
 * Mirrors: Rust struct `HistoryEntry` in `src-tauri/src/services/history_service.rs`
 *
 * Recorded after a download reaches a terminal state (success or failure).
 * Contains enough metadata to identify the download and its outcome.
 */
export interface HistoryEntry {
  /** Unique identifier (UUID v4) */
  id: string;
  /** The Apple Music URL that was downloaded */
  url: string;
  /** Track or album title (if known) */
  title?: string;
  /** Artist name (if known) */
  artist?: string;
  /** Album name (if known) */
  album?: string;
  /** Audio codec used (e.g., "alac", "aac", "atmos") */
  codec?: string;
  /** Absolute path to the output file or directory */
  file_path?: string;
  /** ISO 8601 timestamp when the download was queued */
  started_at: string;
  /** ISO 8601 timestamp when the download completed or failed */
  completed_at: string;
  /** Outcome: "success" or "failed" */
  status: string;
  /** Error message (only for failed downloads) */
  error_message?: string;
}

// ============================================================
// UI Types
// ============================================================

/**
 * Navigation pages in the sidebar.
 *
 * These string literals correspond to the page components rendered by
 * the `renderPage()` function in App.tsx. The uiStore's `currentPage`
 * field holds one of these values, driving the lightweight client-side router.
 *
 * @see App.tsx renderPage() for the page-to-component mapping
 */
export type AppPage =
  | 'download'
  | 'queue'
  | 'library' // Phase 5 (#717): scan an existing on-disk library for re-download gaps
  | 'history'
  | 'activity'
  | 'updates'
  | 'settings'
  | 'help';

/**
 * Toast notification severity levels.
 *
 * Controls the visual style (color, icon) of toast notifications:
 * - `success`: green, checkmark icon
 * - `error`: red, X icon
 * - `warning`: amber, exclamation icon
 * - `info`: blue, info icon
 */
export type ToastType = 'success' | 'error' | 'warning' | 'info';

/**
 * When a system notification is shown (#1431). Mirrors the Rust
 * `NativeNotificationWhen` enum in `models/settings.rs`.
 * - `background_or_other_screen` (default): when MeedyaDL's window is not
 *   in front, is minimised or hidden, or the pointer is on another screen.
 * - `other_screen_only`: only when the pointer is on another screen.
 * - `always`: every time.
 */
/** Mirrors the `MenuBarProgress` enum in `models/settings.rs` (#1603). */
export type MenuBarProgress = 'off' | 'percent' | 'percent_and_count';

export type NativeNotificationWhen = 'background_or_other_screen' | 'other_screen_only' | 'always';

/** How deeply one part of a downloaded file is checked. */
export type CheckDepth = 'off' | 'quick' | 'full';

/** The depth for each kind of content (Rust `CheckDepths`). */
export interface CheckDepths {
  /** The sound of an audio file. */
  audio: CheckDepth;
  /** The pictures of a video. */
  video: CheckDepth;
  /** The sound inside a video. */
  sound_in_video: CheckDepth;
}

/**
 * What MeedyaDL does with its look through the library before a download
 * (#1448). Mirrors the Rust `LibraryCheckMode` enum.
 * - `off`: no check.
 * - `shadow` (default): check, and only note the comparison in the activity log.
 * - `use`: ask only for the songs that are missing (still being tested).
 */
export type LibraryCheckMode = 'off' | 'shadow' | 'use';

/**
 * Which messages may become system notifications (#1431). Mirrors the Rust
 * `NativeNotificationScope` enum.
 */
export type NativeNotificationScope = 'important' | 'important_and_errors' | 'everything';

/**
 * What a message is about, for the notification rule (#1431). Mirrors the
 * Rust `NotifyKind` enum in `services/notification_service.rs`. Page
 * messages without a kind are `error` (for error toasts) or `general`.
 */
export type NotifyKind =
  | 'download_complete'
  | 'download_failed'
  | 'download_warnings'
  | 'queue_finished'
  | 'clipboard_link'
  | 'power_action'
  | 'update_ready'
  | 'error'
  | 'general';

/** Extra, optional facts about a toast, for the notification rule (#1431). */
export interface ToastOptions {
  /** What the message is about. Default: `error` for error toasts, else `general`. */
  kind?: NotifyKind;
  /** Title for the system notification. Default: "MeedyaDL" (with a word for errors and warnings). */
  systemTitle?: string;
  /** Text for the system notification, when it should differ from the
   * in-app message (for example because the in-app one has a button). */
  systemBody?: string;
  /** `false` = never ask for a system notification (used for messages the
   * backend has already decided about). Default: ask. */
  system?: boolean;
  /** When the system copy is sent, keep the in-app message until it is
   * dismissed (for a message the system notification tells the person to
   * go and find, such as the copied-link prompt with its Download button). */
  keepUntilDismissedIfSent?: boolean;
}

/**
 * Toast notification data structure.
 *
 * Managed by the uiStore's toast queue. Toasts auto-dismiss after
 * `duration` milliseconds (default varies by type).
 */
export interface Toast {
  /** Unique identifier for this toast (UUID, used as React key) */
  id: string;
  /** The message text displayed in the toast */
  message: string;
  /** Severity level controlling visual style */
  type: ToastType;
  /** Auto-dismiss duration in milliseconds (optional, has defaults per type) */
  duration?: number;
  /**
   * Absolute deadline (Unix ms, `Date.now()` units) after which the
   * centralised dismissal worker removes this toast (#894). `null` means
   * the toast is persistent — the user must dismiss it manually.
   *
   * Populated when the toast is added; not exposed to UI components
   * (they just render the toast; the worker handles expiry). Required
   * because the worker is event-loop-based rather than per-toast
   * setTimeout closures.
   */
  expiresAt?: number | null;
  /** When the toast was added (Unix ms). Used to give back exactly the
   * time a toast spent paused while the pointer or focus was on the stack. */
  createdAt?: number;
  /**
   * Optional deduplication/category key. When set:
   * - Only one toast per key can be on screen at a time (new replaces old).
   * - Toasts can be dismissed by key via `removeToastsByKey()`.
   * Example: `"preflight:Wrapper"` for wrapper health check warnings.
   */
  key?: string;
  /**
   * Optional action button rendered alongside the toast message.
   * Clicking the action dismisses the toast and invokes the callback.
   * Used by clipboard monitoring to offer a "Download" action.
   */
  action?: {
    label: string;
    onClick: () => void;
  };
  /**
   * Optional technical text (a backend error, a traceback) shown folded
   * under "Details" below the message. The message itself must make sense
   * without it -- see lib/errorMessages.ts. Never sent to the OS
   * notification, which shows the message only.
   */
  details?: string;
}

/**
 * Setup wizard step identifiers.
 *
 * The wizard progresses through these steps in order:
 * 1. `welcome` - Introduction and system requirements check
 * 2. `python` - Install or detect Python runtime
 * 3. `gamdl` - Install GAMDL via pip
 * 4. `dependencies` - Install external tools (FFmpeg, mp4decrypt, etc.)
 * 5. `cookies` - Configure Apple Music authentication cookies
 * 6. `complete` - Summary and launch into main application
 *
 * @see ./components/setup/SetupWizard.tsx for the step renderer
 */
export type SetupStep = 'welcome' | 'python' | 'gamdl' | 'dependencies' | 'cookies' | 'complete';

// ============================================================
// Music Service Types (extensibility architecture)
// ============================================================

/**
 * Identifies which music service a download targets.
 *
 * Apple Music is fully implemented, and so is Spotify's backend
 * (votify, M9) -- though Spotify still sits behind a dev-access-only
 * preview flag until it's ready for regular users, so it isn't a
 * normal option yet. YouTube Music, YouTube, and BBC iPlayer are
 * defined here for future extensibility -- the architecture supports
 * multiple service backends with different capabilities.
 *
 * Used by the DownloadForm to determine which URL patterns and options
 * are applicable for a given download.
 */
export type MediaServiceId =
  'apple-music' | 'youtube-music' | 'youtube' | 'spotify' | 'bbc-iplayer';

/**
 * Display labels for music services, shown in UI dropdowns and badges.
 *
 * Uses `Record<MediaServiceId, string>` for compile-time exhaustiveness
 * checking -- adding a new MediaServiceId variant will cause a TypeScript
 * error until a label is added here.
 *
 * @see {@link https://www.typescriptlang.org/docs/handbook/utility-types.html#recordkeys-type}
 */
export const MEDIA_SERVICE_LABELS: Record<MediaServiceId, string> = {
  'apple-music': 'Apple Music',
  'youtube-music': 'YouTube Music',
  youtube: 'YouTube',
  spotify: 'Spotify',
  'bbc-iplayer': 'BBC iPlayer',
};

/**
 * CSS custom-property references for service brand colours (#911-7).
 *
 * The actual hex values live in the theme CSS files
 * (`src/styles/themes/base.css` and the a11y variants) so they adapt
 * automatically to light / dark / high-contrast / colour-vision-
 * deficiency modes. This constant exists so JavaScript code paths
 * (e.g. dynamic inline styles, future filter-chip components) can
 * still refer to the brand colour symbolically without hardcoding
 * the hex.
 *
 * **Anti-pattern 2 reminder** (per
 * `.claude/memory/project_multi_service_ui_direction.md`): brand
 * colour and status colour MUST use distinct hue ranges. Don't use
 * this constant to colour status indicators — that's what the
 * `--status-*` token family is for. The `<StatusPill>` component
 * (`src/components/common/StatusPill.tsx`) deliberately avoids
 * importing this constant for exactly that reason.
 *
 * Tailwind utility classes are also generated from these tokens via
 * `tailwind.config.js`'s `theme.colors.service.*`, so the same
 * lookup is available as `text-service-apple-music`, `bg-service-
 * spotify/15`, `border-service-bbc-iplayer/30`, etc.
 *
 * Uses `Record<MediaServiceId, string>` for compile-time exhaustiveness
 * checking — adding a new MediaServiceId variant will cause a TypeScript
 * error here until a brand colour is added.
 */
export const SERVICE_BRAND_COLOURS: Record<MediaServiceId, string> = {
  'apple-music': 'var(--service-apple-music)',
  'youtube-music': 'var(--service-youtube-music)',
  youtube: 'var(--service-youtube)',
  spotify: 'var(--service-spotify)',
  'bbc-iplayer': 'var(--service-bbc-iplayer)',
};

/**
 * CSS custom-property references for the soft tinted backgrounds that
 * pair with the brand colours above (#911-7). Used by filter chips,
 * service-tinted pills, and any other context where the brand colour
 * is rendered against a tinted backdrop rather than the default
 * surface. Mirrors the `--status-*-bg` pattern used by status pills.
 */
export const SERVICE_BRAND_BACKGROUNDS: Record<MediaServiceId, string> = {
  'apple-music': 'var(--service-apple-music-bg)',
  'youtube-music': 'var(--service-youtube-music-bg)',
  youtube: 'var(--service-youtube-bg)',
  spotify: 'var(--service-spotify-bg)',
  'bbc-iplayer': 'var(--service-bbc-iplayer-bg)',
};

/**
 * Capabilities that a music service may support.
 *
 * This interface enables the UI to adapt based on what a given service
 * supports. For example, if a service doesn't support lossless audio,
 * the codec selector can hide lossless options automatically.
 *
 * Designed for future multi-service support. Currently, Apple Music
 * is the only fully implemented service.
 */
export interface ServiceCapabilities {
  /** Whether the service offers lossless audio streams */
  supports_lossless: boolean;
  /** Whether the service offers spatial/Atmos audio */
  supports_spatial_audio: boolean;
  /** Whether the service hosts music videos */
  supports_music_videos: boolean;
  /** Whether the service provides synced lyrics */
  supports_lyrics: boolean;
  /** Whether the service provides album cover art */
  supports_cover_art: boolean;
  /** Whether the service requires cookie-based authentication */
  requires_cookies: boolean;
  /** Whether the service requires OAuth token authentication */
  requires_oauth: boolean;
  /** Content types supported by this service (e.g., ["song", "album"]) */
  supported_content_types: string[];
}

// ============================================================
// Update Types
// ============================================================

/**
 * Update status for a single application component.
 *
 * Mirrors: Rust struct `ComponentUpdate` in `src-tauri/src/services/update_checker.rs`
 *
 * Returned as part of `UpdateCheckResult`. Each component (GAMDL, the GUI
 * app itself, Python runtime) has its own update status. The UpdateBanner
 * component and settings page use this to show available updates.
 */
export interface ComponentUpdate {
  /** Component name (e.g., "gamdl", "meedyadl", "python") */
  name: string;
  /** Currently installed version, or null if not installed */
  current_version: string | null;
  /** Latest available version from the update source, or null if check failed */
  latest_version: string | null;
  /** Whether an update is available (latest > current) */
  update_available: boolean;
  /** Whether the latest version is compatible with this app version */
  is_compatible: boolean;
  /**
   * Set when MeedyaDL could NOT work out whether there is an update,
   * carrying the reason in plain words.
   *
   * "We could not check" and "we checked and there is nothing new" both
   * arrive as `update_available: false`, and they are not the same thing
   * — one means you are up to date, the other means nobody knows.
   *
   * This has a field of its own rather than being left to the wording of
   * `description`, because the Updates page keeps only entries where an
   * update IS available. Without it, a programme nobody could check
   * simply vanished from the page, looking exactly like one that had
   * been checked and found current.
   */
  not_checkable_reason?: string | null;
  /**
   * Whether the latest version is **above** the `maximum_tested_version`
   * declared in this MeedyaDL build's `tool-versions.toml`.
   *
   * `true` here means the upgrade has not been validated against MeedyaDL's
   * GAMDL CLI / INI surface — the install will work (an explicit-version
   * pin bypasses the bounded support-window spec) but the user should
   * understand they're upgrading ahead of our audit cycle. The Updates
   * page renders an amber "Untested" badge plus a short disclaimer when
   * this flag is set. Currently only set for the GAMDL component.
   */
  is_untested: boolean;
  /**
   * Whether the latest available version has **no installable wheel**
   * for the Python interpreter bundled with this MeedyaDL build.
   *
   * `true` means installing this release would fall through to a
   * source (sdist) build — which the bundled Python runtime has no
   * compiler toolchain for — and is guaranteed to fail. This is a
   * harder blocker than `is_untested`: the Updates page disables the
   * Upgrade button and shows a "not installable" note instead of just
   * warning. Currently only set for the GAMDL component; always
   * `false` for other components, and defaults to `false` on any
   * network/parse error (never a false alarm on a transient failure).
   */
  no_compatible_wheel: boolean;
  /**
   * Plain-English warning, set only for the GAMDL row when the person uses
   * the wrapper and this update would move them to a GAMDL that needs a
   * different wrapper version. The update is never blocked.
   */
  wrapper_note?: string | null;
  /** True when `wrapper_note` is set but the wrapper's version could not be read ("may need"). */
  wrapper_note_uncertain?: boolean;
  /** Release notes or description of the update, or null */
  description: string | null;
  /** URL to the release page (GitHub releases, PyPI, etc.), or null */
  release_url: string | null;
  /** Full release notes body from GitHub (untruncated), or null */
  release_body: string | null;
  /** Whether this update is a pre-release (beta/RC) version */
  is_prerelease: boolean;
  /** Git tag name for this release (e.g., "v0.3.7"), used for download URL construction */
  tag_name: string | null;
  /** PyPI package name for pip-based engines (e.g., "ofscraper", "votify"), or null for non-pip components */
  pip_package: string | null;
  /** Canonical tool ID for binary tools (e.g., "ffmpeg", "nm3u8dlre"), or null for non-tool components */
  tool_id: string | null;
  /**
   * Human-readable label for the package manager that owns this tool's
   * install (e.g. "Homebrew", "APT", "pipx"), read from the tool's
   * `.source` provenance marker. `undefined`/absent when the tool is
   * not package-manager-owned (MeedyaDL-managed download, plain
   * `$PATH` detection with no identifiable owner, or a component with
   * no package-manager concept at all, e.g. GAMDL or the app itself).
   *
   * Package-manager abstraction, Phase 2a -- see
   * `.github/audits/package-manager-abstraction-design-2026-08-10.md` §3.D/§4.2.
   */
  managed_by?: string;
  /**
   * The exact command a user could run themselves to update this tool
   * via its owning package manager (e.g. `"brew upgrade ffmpeg"` or
   * `"sudo apt install --only-upgrade ffmpeg"`). `undefined`/absent
   * when no such guidance applies. Backend-provided text -- render as
   * a plain text child only, never as HTML.
   */
  manual_update_command?: string;
}

/**
 * Combined update check result for all application components.
 *
 * Mirrors: Rust struct `UpdateCheckResult` in `src-tauri/src/services/update_checker.rs`
 *
 * Returned by the `check_all_updates` IPC command. The `has_updates` flag
 * is a convenience field that is true if any component has an update.
 * The `errors` array captures non-fatal errors (e.g., network timeout
 * when checking one component -- others may still succeed).
 */
export interface UpdateCheckResult {
  /** ISO 8601 timestamp of when this check was performed */
  checked_at: string;
  /** Convenience flag: true if any component has update_available == true */
  has_updates: boolean;
  /** Individual update status for each component */
  components: ComponentUpdate[];
  /** Non-fatal error messages from the update check process */
  errors: string[];
  /** When running a pre-release, the latest stable version for rollback (#267) */
  rollback_version?: string | null;
  /** Git tag for the rollback release (e.g., "v0.32.1") */
  rollback_tag?: string | null;
}

// ============================================================
// Animated Artwork Types
// ============================================================

/**
 * Result of an animated artwork download attempt.
 *
 * Mirrors: Rust struct `ArtworkResult` in
 * `src-tauri/src/services/animated_artwork_service.rs`
 *
 * Returned by the `download_animated_artwork` Tauri command after
 * attempting to fetch and save animated cover art for an album.
 */
export interface ArtworkResult {
  /** Whether the square (1:1) animated cover was downloaded as FrontCover.mp4 */
  square_downloaded: boolean;
  /** Whether the portrait (3:4) animated cover was downloaded as FrontCoverPortrait.mp4 */
  portrait_downloaded: boolean;
}

// ============================================================
// API Field Audit Types
// ============================================================

/** Result of auditing an Apple Music API response against the shared tag list. */
export interface ApiAuditResult {
  /** Apple Music album ID that was audited */
  album_id: string;
  /** Album name (for display) */
  album_name: string | null;
  /** Total unique JSON attribute paths found in the album-level response */
  total_album_fields: number;
  /** Total unique JSON attribute paths found in the first track's response */
  total_track_fields: number;
  /** Fields that are mapped to tags in the shared tag list */
  known_fields: AuditField[];
  /** Fields in the API response but NOT in the shared tag list */
  unknown_fields: AuditField[];
  /** Tag IDs defined in the shared tag list but not found in this API response */
  missing_fields: string[];
  /** Number of tracks in the album */
  track_count: number;
}

/** A single field discovered in the API response during an audit. */
export interface AuditField {
  /** Scope: "album" or "track" */
  scope: string;
  /** Dotted JSON path (e.g., "attributes.playParams.id") */
  json_path: string;
  /** JSON value type ("string", "number", "boolean", "array", "object", "null") */
  value_type: string;
  /** Sample value (truncated to 200 chars) */
  sample_value: string | null;
  /** Which tag ID in the shared tag list maps to this field (null for unknown fields) */
  mapped_tag_id: string | null;
}
