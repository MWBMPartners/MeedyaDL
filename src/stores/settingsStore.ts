// Copyright (c) 2024-2026 MeedyaSuite
/**
 * @file settingsStore.ts -- Application Settings State Management Store
 * @license MIT -- See LICENSE file in the project root.
 *
 * Manages the complete lifecycle of application settings:
 *
 *   **Load flow** (on app startup):
 *   1. `<App>` calls `loadSettings()` during its initial `useEffect`.
 *   2. This invokes the Rust command `get_settings` via `tauri-commands.ts`.
 *   3. The Rust backend reads `settings.json` from the app data directory,
 *      merges it with defaults for any missing keys, and returns `AppSettings`.
 *   4. The store replaces its state with the loaded settings, clears `isDirty`.
 *
 *   **Save flow** (when user clicks "Save"):
 *   1. `<SettingsPage>` calls `saveSettings()`.
 *   2. This invokes the Rust command `save_settings` via `tauri-commands.ts`,
 *      passing the current `settings` object over the Tauri IPC bridge.
 *   3. The Rust backend writes `settings.json` AND syncs relevant fields to
 *      GAMDL's `config.ini` (so the CLI tool picks up the same preferences).
 *   4. On success the store clears `isDirty`; on failure it sets `error`.
 *
 *   **Edit flow** (in-memory only):
 *   - `updateSettings(partial)` shallow-merges partial changes and sets `isDirty = true`.
 *   - The settings page can check `isDirty` to show/enable the Save button.
 *
 * Consumed by: `<SettingsPage>`, `<App>` (startup), `<DownloadPage>` (quality defaults),
 * `<Sidebar>` (collapse preference), and any component needing user preferences.
 *
 * @see {@link https://zustand.docs.pmnd.rs/guides/updating-state} -- Zustand state updates
 * @see {@link https://v2.tauri.app/develop/calling-rust/} -- Tauri `invoke()` IPC bridge
 */

// Zustand `create` builds a React hook backed by a single store instance.
// Components call `useSettingsStore(selector)` to subscribe to specific fields.
import { create } from 'zustand';

// AppSettings -- the full settings shape mirroring the Rust `AppSettings` struct.
// Every field is non-optional at rest; partial updates use `Partial<AppSettings>`.
import type { AfterQueueAction, AppSettings } from '@/types';

// Type-safe wrappers around `invoke()` -- each maps to a `#[tauri::command]` in Rust.
// `getSettings` -> Rust `get_settings`, `saveSettings` -> Rust `save_settings`.
import * as commands from '@/lib/tauri-commands';

/**
 * Default settings used as the initial store state and as a reset target.
 *
 * These values mirror the `Default` trait implementation for `AppSettings`
 * in the Rust backend (`src-tauri/src/models/settings.rs`). Keeping them
 * in sync ensures the frontend can display sensible defaults even before
 * the first `loadSettings()` call completes.
 *
 * Key defaults:
 *   - `output_path: ''`       -- Empty string signals "use OS default Music folder"
 *   - `default_song_codec: 'alac'` -- Lossless Apple audio by default
 *   - `fallback_enabled: true` -- If preferred codec unavailable, try the chain
 *   - `download_mode: 'ytdlp'` -- Use yt-dlp for stream fetching
 */
/**
 * A placeholder shown for the moment before the real settings arrive.
 *
 * **This is not where the defaults live.** The app's real defaults are in
 * the Rust code, and the Settings screen's "Reset" button asks the
 * backend for them (`getDefaultSettings`). This copy exists only because
 * the screen has to render something in the instant between the page
 * opening and the settings being read from disk.
 *
 * It used to be the defaults, and it had drifted. Three values disagreed
 * with the real ones, and two of the three were exactly the values a
 * settings upgrade step exists to REPAIR — without the identifier on the
 * end, two playlists with the same name overwrite each other's file and
 * two compilations with the same album name pile into one folder (#545,
 * #552). So pressing "Reset" and then "Save" put somebody straight back
 * onto the patterns known to lose files. There was no settings version
 * number here either, so a reset-then-save wrote version zero and re-ran
 * every upgrade step at the next launch.
 *
 * `tools/audit-checks/check_settings_defaults.py` compares this list
 * against the Rust one on every pull request, so it cannot drift again
 * without somebody being told.
 */
const DEFAULT_SETTINGS: AppSettings = {
  output_path: '', // Resolved to ~/Music (or platform equivalent) by backend
  temp_path: '', // Resolved to {OS temp}/MeedyaDL by backend
  language: 'en-US', // Metadata language, a BCP 47 language tag
  storefront: '', // Auto-detect from language region (e.g., en-GB → gb)
  overwrite: false, // Do not overwrite existing files by default
  ui_language: '', // Auto-detect UI language from OS locale
  auto_check_updates: true, // Automatically check for updates on startup
  check_pre_releases: false, // Only show stable releases by default
  update_channel: 'stable', // Subscribe to the stable release channel
  update_check_interval_hours: 6, // Check for updates every 6 hours
  gamdl_idle_timeout_minutes: 5, // Kill hung GAMDL after 5 min of silent output (#505)
  auto_start_queue: true, // Start processing immediately when items are enqueued
  abort_queue_confirm: true, // Show confirmation modal before abort fires (#620)
  desktop_notifications: true, // Master switch for system notifications (#1431)
  notification_style: 'native_and_in_app' as const, // Both native + in-app by default
  native_notification_when: 'background_or_other_screen' as const, // System notification only while MeedyaDL is not in front (#1431)
  native_notification_scope: 'important' as const, // Only important messages become system notifications (#1431)
  notify_download_complete: true, // System notification when a download finishes (#1431)
  notify_download_failed: true, // ...when one fails or finishes with warnings (#1431)
  notify_queue_finished: true, // ...when the queue finishes (#1431)
  notify_clipboard_link: true, // ...when a copied link is found (#1431)
  library_check_mode: 'shadow' as const, // Library check: compare only (#1448)
  download_check_depths: { audio: 'full', video: 'quick', sound_in_video: 'full' }, // Recommended checks of new files (#1508)
  repair_damaged_downloads: true, // Repair damaged downloads automatically (#1508)
  hold_replaced_files: false, // Replaced files are not kept (#1448)
  hold_days: 30, // Days a kept file stays before the Trash (#1448)
  staging_enabled: false, // Put downloads together first (#1448); not shown yet
  menu_bar_progress: 'off' as const, // Nothing beside the menu-bar icon (#1603)
  progress_panel: false, // No small progress panel (#1603)
  save_link_folders: [], // No extra folders searched for a file's other names
  save_retries_immediate: 2, // Tries straight away when a file is busy
  save_retries_later_runs: 3, // More tries when the file is next saved
  save_replace_standard_tags: false, // Keep details set by other programs
  save_keep_modified_date: false, // A changed file shows today's date
  smart_redownload_detection: true, // Detect changes via API lastModifiedDate before re-downloading
  clipboard_monitoring: true, // Monitor clipboard for supported URLs
  default_song_codec: 'alac', // Preferred audio codec: Apple Lossless
  default_video_resolution: '2160p', // Preferred video quality ceiling: 4K
  default_video_remux_format: 'm4v', // Container format for remuxed music videos
  fallback_enabled: true, // Enable quality fallback chains when preferred unavailable
  // Music codec fallback chain: tried in order when `default_song_codec` is unavailable
  music_fallback_chain: [
    'alac', // 1st choice -- lossless
    'atmos', // 2nd -- Dolby Atmos spatial audio
    'ac3', // 3rd -- Dolby Digital
    'aac-binaural', // 4th -- AAC binaural mix
    'aac', // 5th -- standard AAC 256kbps
    'aac-legacy', // 6th -- legacy AAC (44.1kHz cap)
  ],
  // Video codec fallback chain: the download tool tries these in order, in
  // one run, for music video downloads. H.265 first because it is smaller
  // at the same quality and the only codec offered above 1080p; H.264 kept
  // as a fallback because it plays on almost anything.
  video_codec_fallback_chain: ['h265', 'h264'],
  companion_mode: 'atmos_to_lossless', // Atmos → also download ALAC companion (default)
  custom_companion_codecs: [], // Only relevant when companion_mode is 'custom'
  music_video_companion: false, // Disabled by default — requires MusicKit credentials
  musicbrainz_lookup: false, // MusicBrainz video/cross-platform discovery (no creds needed)
  musicbrainz_search_fallback: true, // Guarded search fallback tier; inert unless lookup above is on
  artist_auto_select: null, // No default; let GAMDL use its own default for artist URLs
  artist_auto_select_multi: [], // Multi-mode: MeedyaDL creates N downloads for artist URLs
  // Pre-queue duplicate detection (#510). On by default, skipping songs that
  // appear in multiple artist-auto-select modes (e.g. album + single + compilation).
  // Does NOT affect companion-format downloads (ALAC/Atmos/AAC/etc).
  duplicate_detection: {
    scope: 'intra_and_queued',
    preference_order: [
      'main-albums',
      'singles-eps',
      'compilation-albums',
      'live-albums',
      'top-songs',
    ],
    key_strategy: 'song_id_isrc_fallback',
  },
  embed_lyrics_and_sidecar: true, // Embed lyrics in metadata
  keep_lyrics_sidecar: true, // Keep .lrc/.srt/.ttml sidecar files alongside embedded lyrics
  enhanced_lrc: true, // Convert TTML to Enhanced LRC with word-by-word sync
  lyrics_fallback_enabled: true, // If TTML unavailable, try LRC (audio) or SRT (video)
  generate_webvtt: false, // Opt-in: generate .vtt from TTML/SRT/LRC
  generate_rich_srt: true, // On by default: strictly improves SRT quality from TTML
  embed_subtitles: false, // Opt-in: embed SRT/VTT in media containers
  generate_ass: false, // Opt-in: generate ASS subtitles from TTML/WebVTT
  generate_lyricsfile: false, // Opt-in: generate Lyricsfile (.lyrics) YAML — experimental, #596
  content_advisory_in_filenames: true, // Append [Explicit]/[Clean] to filenames
  synced_lyrics_format: 'ttml', // Default lyrics format (TTML preserves word-level timing)
  no_synced_lyrics: false, // Do download synced lyrics
  synced_lyrics_only: false, // Also download plain-text lyrics
  companion_lyrics_formats: ['srt'], // SRT as companion format
  save_cover: true, // Save album artwork alongside audio files
  cover_format: 'jpg', // JPEG default; GAMDL 2.8.4 crashes with 'raw' format
  cover_size: 10000, // Request maximum available artwork resolution from Apple CDN
  cover_art_name: 'front_cover' as const, // Rename Cover → FrontCover after download (#448)
  music_video_embed_cover_sidecar: true, // Embed MV cover into MP4 + delete sidecar (#533 / #569)
  // Animated artwork (motion cover art) -- requires MusicKit credentials
  animated_artwork_enabled: true, // Enabled by default (#449); gracefully skips when no credentials
  hide_animated_artwork: false, // Show artwork files in file browsers by default (#449)
  artist_promo_video_enabled: true, // Download artist promo video to artist folder (#453)
  animated_artwork_resolution: 'fhd' as const, // Cap animated artwork HLS renditions at ~1080p by default (#972)
  best_cover_art_enabled: false, // Cross-platform highest-resolution cover-art picker (M9-3) — opt-in
  missing_cover_from_apple_music: false, // #1621 fill a missing cover from Apple Music — opt-in
  missing_cover_from_musicbrainz: false, // #1621 then from MusicBrainz — opt-in
  musickit_team_id: null, // Apple Developer Team ID (10-char)
  musickit_key_id: null, // MusicKit private key identifier (10-char)
  // Metadata enrichment (opt-in post-download processing)
  acoustid_enabled: false, // AcoustID fingerprinting (embedded Chromaprint)
  acoustid_api_key: '', // AcoustID application API key (user-provided)
  odesli_lookup_enabled: false, // off by default: it sends the album's link to a company with nothing else to do with the download, and needs a key to work at all
  odesli_api_key: '',
  replaygain_enabled: false, // ReplayGain loudness analysis (uses FFmpeg)
  replaygain_reference_level: -18.0, // EBU R128 default (-18 LUFS)
  replaygain_prevent_clipping: true, // Limit gain to prevent clipping
  replaygain_album_gain: true, // Write album-level ReplayGain tags
  // File/folder naming templates -- use GAMDL's template variable syntax
  album_folder_template: '{album_artist}/{album}',
  compilation_folder_template: 'Compilations/{album} ({album_id})',
  no_album_folder_template: '{artist}/Unknown Album',
  // GAMDL v3.0+ only (#618). Stored unconditionally; the Rust side gates
  // CLI emission behind the detected GAMDL version so v2.9.x falls back to
  // upstream's built-in default.
  playlist_folder_template: 'Playlists/{playlist_artist}',
  single_disc_file_template: '{track:02d} {title}', // Zero-padded track number
  multi_disc_file_template: '{disc}-{track:02d} {title}', // Disc-track for multi-disc albums
  no_album_file_template: '{title}',
  playlist_file_template: 'Playlists/{playlist_artist}/{playlist_title} ({playlist_id})',
  // Padding strategies for {track} and {disc} placeholders (#587).
  // Auto-derive widths from track_total / disc_total — sorts box sets correctly.
  track_number_padding: 'auto' as const,
  disc_number_padding: 'auto' as const,
  // Tool paths -- null means "auto-detect from bundled/PATH"
  cookies_path: null, // Netscape-format cookies file for authentication
  ffmpeg_path: null, // FFmpeg binary for audio/video processing
  mp4decrypt_path: null, // Bento4 mp4decrypt for DRM decryption
  mp4box_path: null, // GPAC MP4Box for container manipulation
  nm3u8dlre_path: null, // N_m3u8DL-RE for HLS/DASH stream downloading
  mediainfo_path: null, // MediaInfo CLI for accurate codec detection
  download_mode: 'ytdlp', // Stream download backend: yt-dlp (default) or N_m3u8DL-RE
  remux_mode: 'mp4box', // Which program stitches the finished file together
  use_wrapper: false, // Whether to use a remote account wrapper service
  auto_retry_without_wrapper: false, // Auto-retry without wrapper when wrapper download fails
  storefront_fallback_on_failure: true, // Retry once with account region when URL storefront 404s (#666)
  wrapper_account_url: 'http://127.0.0.1:30020', // wrapper-v1 account URL (GAMDL <= 3.5.x)
  wrapper_m3u8_ip: '127.0.0.1:20020', // wrapper-v1 m3u8 address (GAMDL 3.1–3.5.x)
  wrapper_decrypt_ip: '', // wrapper decryption address; empty = automatic, worked out from the wrapper address (#743, #1433)
  wrapper_url: '', // wrapper-v2 web address; empty = automatic, by GAMDL version (#853, #1459)
  drm_backend: 'widevine', // Which method GAMDL uses to unlock Apple Music tracks; built-in, needs no setup (#1189, GAMDL >= 3.9 adds 'playready')
  prd_path: '', // PlayReady device file (.prd) path; only used when drm_backend is 'playready'
  truncate: null, // Max filename length in characters; null = no truncation
  exclude_tags: [], // Metadata tags to exclude from output files
  sentry_enabled: false, // Opt-in anonymous crash reporting via Sentry (default: off)
  verbose_activity_log: false, // Detailed [VERBOSE] activity log (may expose sensitive data)
  verbose_gamdl_exceptions: false, // Pass --no-exceptions to GAMDL by default; flip on for upstream bug reports
  gamdl_log_level: 'INFO', // GAMDL subprocess --log-level. Default matches GAMDL's compiled-in default; Developer Tools surface flips it to DEBUG (#768).
  activity_log_path_override: '', // Empty = use {app_data_dir}/logs/ for on-disk activity log (#541)
  dev_access_enabled: false, // Internal developer access mode (hidden, not in normal Settings UI)
  spotify_consent_acknowledged: false, // M9-4: first-run consent acknowledgment for Spotify downloads
  relocation_declined: false, // #1057: macOS self-relocation offer not declined by default
  last_seen_version: '', // Last app version the user launched (empty = first run)
  setup_completed: false, // Whether the setup wizard has been completed at least once
  sidebar_collapsed: false, // UI preference: sidebar expanded by default
  theme_override: null, // null = follow OS theme; 'light' or 'dark' to override
  high_contrast: false, // High-contrast accessibility theme (auto-activates via OS prefers-contrast)
  colour_blind_mode: '', // Colour vision deficiency mode: '', 'deuteranopia', 'protanopia', or 'tritanopia'
};

/**
 * Combined state + actions interface for the settings store.
 *
 * Zustand stores co-locate state and actions in a single object, unlike Redux
 * which separates them into reducers and action creators. This keeps the API
 * surface small: components call `useSettingsStore((s) => s.someField)` for
 * reactive reads and `useSettingsStore.getState().someAction()` for fire-and-forget.
 *
 * The async actions (`loadSettings`, `saveSettings`) communicate with the Rust
 * backend via the Tauri IPC bridge (see `@/lib/tauri-commands.ts`).
 */
interface SettingsState {
  // ---------------------------------------------------------------------------
  // State fields
  // ---------------------------------------------------------------------------

  /**
   * The current in-memory settings object. Initialized to `DEFAULT_SETTINGS`
   * and replaced wholesale on `loadSettings()` success. Individual fields are
   * updated via `updateSettings(partial)`.
   */
  settings: AppSettings;

  /**
   * The most recently confirmed ON-DISK settings -- what the app will
   * really act on, as opposed to `settings` above, which is whatever the
   * Settings screen currently shows (which may hold edits nobody has
   * pressed "Save" on yet).
   *
   * Kept in step with the file, never with the screen:
   *   - `loadSettings()` success sets this to the settings just read
   *     from disk, EXCEPT the two after-queue fields, which come from
   *     what the running app will act on (`getAfterQueueStatus`) when
   *     that can be asked -- see `loadSettings` for the two cases where
   *     the file and the running app disagree.
   *   - `saveSettings()` success sets this to a snapshot of `settings`
   *     taken BEFORE the save started (see the comment inside
   *     `saveSettings` for why a snapshot rather than whatever
   *     `settings` holds after the `await` -- the person can keep
   *     typing while the save is in flight).
   *   - `syncSidebarCollapsed`, `syncAfterQueueOnce`, and `syncSaved`
   *     apply their fields to BOTH `settings` and this copy, because
   *     each of those is a one-field write that has already reached
   *     disk by its own narrow command -- it is exactly as "saved" as
   *     anything `loadSettings()` would read back.
   *   - `updateSettings()` and `resetToDefaults()` never touch this: both
   *     produce an unsaved edit, which by definition is not yet on disk.
   *
   * Exists for #1222. The status bar's "after queue" indicator used to
   * read `settings` directly, so changing the after-queue dropdown on
   * the Settings screen and walking away without pressing Save made the
   * bar show nothing was going to happen -- while the file the download
   * queue actually reads still said "shut down". That is the dangerous
   * direction: a screen that goes quiet right before the computer turns
   * itself off. Anything that needs to say what WILL happen reads
   * `savedSettings`; the Settings screen itself keeps reading and
   * writing `settings`, since that is the copy it is meant to edit.
   *
   * Who else reads it (#1233): the three ways of aborting the queue
   * (`abort_queue_confirm`), the clipboard watcher
   * (`clipboard_monitoring`) and a message's auto-dismiss time
   * (`notification_auto_dismiss_seconds`), so that an edit nobody saved
   * changes nothing.
   *
   * What this can NOT promise for every field. A new reader must check
   * both points for its field first:
   *   - Some callers of `syncSaved` / `syncSidebarCollapsed` update the
   *     page's copies BEFORE their own write has finished, and not all of
   *     them undo it if the write fails (setup finished, the
   *     crash-reporting answer, "Not now" on moving the app, the sidebar).
   *     Their field can be here although it never reached disk.
   *   - The backend tidies some values as it saves them (it trims and
   *     upper-cases the MusicKit IDs, for example), and a save records the
   *     value as it was sent, not as it was written.
   * None of the fields read above is affected: nothing tidies them, and
   * the one early update among them ("don't ask again") is undone if its
   * write fails.
   */
  savedSettings: AppSettings;

  /**
   * The standing after-queue action as the Settings screen last got it from
   * the file, or put it there. `savedSettings` cannot answer "has this been
   * edited?" for it, because that holds what the running app will do, which
   * can differ from the file (a damaged file, a restored backup). The status
   * bar compared against it and showed "(unsaved change)" when nobody had
   * edited anything (#1233).
   */
  fileAfterQueueAction: AppSettings['after_queue_action'];

  /**
   * `true` while `loadSettings()` is awaiting the Rust backend response.
   * Components can show a loading spinner while this is set.
   */
  isLoading: boolean;

  /**
   * `true` once a `loadSettings()` has succeeded. Until then `settings` is
   * the built-in placeholder, and saving it would overwrite the person's
   * real file with placeholder values (#1237), so `saveSettings()` refuses.
   */
  hasLoaded: boolean;

  /**
   * `true` when `updateSettings()` has been called but `saveSettings()` has not
   * yet been called (or has failed). The `<SettingsPage>` uses this to
   * conditionally enable the "Save" button and show an unsaved-changes indicator.
   */
  isDirty: boolean;

  /**
   * Human-readable error message from the most recent `loadSettings()` or
   * `saveSettings()` failure. `null` when there is no error.
   */
  error: string | null;

  // ---------------------------------------------------------------------------
  // Actions
  // ---------------------------------------------------------------------------

  /**
   * Load settings from the Rust backend.
   * Calls `commands.getSettings()` -> Rust `get_settings` command.
   * On success: replaces `settings` and clears `isDirty`.
   * On failure: sets `error` with the failure message.
   */
  loadSettings: () => Promise<void>;

  /**
   * Persist the current in-memory settings to disk via the Rust backend.
   * Calls `commands.saveSettings(settings)` -> Rust `save_settings` command.
   * The backend writes both `settings.json` and syncs to GAMDL `config.ini`.
   * On success: clears `isDirty`.
   * On failure: sets `error` and re-throws so the calling component can react.
   */
  saveSettings: () => Promise<void>;

  /**
   * Bring the in-memory copy of `sidebar_collapsed` into line with what
   * has just been written to disk by the sidebar's own narrow save.
   *
   * There used to be a `debouncedSave()` here that wrote the WHOLE
   * settings object after a short delay. It has been deleted on purpose.
   * Nothing was calling it, and the one thing it was still good for was
   * being the method the next person reached for when they wanted to
   * remember a single small preference — which is exactly how clicking
   * the sidebar arrow came to save half-finished Settings edits over the
   * file, twice (#1175). A single field now gets its own narrow command;
   * there is deliberately no way from this store to auto-save everything.
   *
   * @param collapsed -- the value that has just been written to disk
   */
  syncSidebarCollapsed: (collapsed: boolean) => void;

  /**
   * Set the in-memory one-off after-queue action without marking the
   * Settings screen as having unsaved changes. See the implementation.
   */
  syncAfterQueueOnce: (action: AfterQueueAction | null) => void;

  /**
   * Set in-memory fields that have just been saved by their own one-field
   * command, without marking the Settings screen as unsaved.
   */
  syncSaved: (fields: Partial<AppSettings>) => void;

  /**
   * Merge partial changes into the current settings (in-memory only).
   * Uses the spread operator to produce a new `settings` object, ensuring
   * Zustand detects the change via reference inequality.
   * Marks `isDirty = true` to signal unsaved changes.
   * @param partial -- One or more `AppSettings` fields to overwrite
   */
  updateSettings: (partial: Partial<AppSettings>) => void;

  /**
   * Put every setting back to what a brand-new install would have.
   *
   * Asks the backend for them rather than using this file's placeholder
   * copy, because two copies of the same list always drift — and this
   * one had, in a way that put back a bug a settings upgrade step exists
   * to repair. See `DEFAULT_SETTINGS` above.
   *
   * Marks the settings as unsaved, so nothing is written until the
   * person presses Save.
   *
   * Rejects if the backend cannot be reached, leaving the settings
   * exactly as they were. That is the right way round: doing nothing and
   * saying so is recoverable, and half-resetting is not.
   */
  resetToDefaults: () => Promise<void>;

  /**
   * Metadata language values that are NOT in the offered list (an old
   * `zh-CN`, or anything a settings file brought in) which the Metadata
   * Language list has shown as the setting during this run of the app
   * (#1249).
   *
   * Kept here rather than in the list's own component state so that such a
   * value stays in the list after the person picks a different entry AND
   * leaves the Settings tab and comes back: the component is unmounted on a
   * tab switch, which threw its own state away, and the old value then
   * vanished (independent review). Policy UI-050 says choosing an entry must
   * not change the menu.
   *
   * Deliberately NOT part of `savedSettings` (whose other fields are not
   * exact), never written to disk, and never cleared during a run -- it only
   * grows. On the next launch it starts empty, and the list then shows
   * whatever is saved.
   */
  seenMetadataLanguages: string[];

  /**
   * Record a metadata language value the list has shown. A no-op for an
   * empty value or one already recorded, so it is safe to call on every
   * render of the list. The caller decides which values are worth
   * recording (only those not in the offered list).
   */
  noteMetadataLanguageSeen: (value: string) => void;
}

/**
 * Zustand store hook for application settings.
 *
 * Usage in components:
 *   const codec = useSettingsStore((s) => s.settings.default_song_codec);
 *   const { saveSettings } = useSettingsStore();
 *
 * The store creator receives both `set` (for state updates) and `get` (for
 * reading current state inside async actions without stale closures).
 *
 * @see {@link https://zustand.docs.pmnd.rs/guides/updating-state}
 */
/**
 * Asks the backend what the queue will actually do when it finishes (the
 * running app's one-off and standing after-queue actions), for the status
 * bar. Never throws: `null` means "could not ask", and the caller then
 * keeps what it already had. See `loadSettings` for why this is asked
 * separately from reading the settings file (#1222).
 */
async function askWhatTheQueueWillDo(): Promise<Pick<
  AppSettings,
  'after_queue_once' | 'after_queue_action'
> | null> {
  try {
    const willHappen = await commands.getAfterQueueStatus();
    if (willHappen && typeof willHappen.after_queue_action === 'string') {
      return {
        after_queue_once: willHappen.after_queue_once ?? null,
        after_queue_action: willHappen.after_queue_action,
      };
    }
    return null;
  } catch (e) {
    console.warn('Could not ask what the queue will do when it finishes:', e);
    return null;
  }
}

export const useSettingsStore = create<SettingsState>((set, get) => ({
  // -------------------------------------------------------------------------
  // Initial state -- populated with defaults until loadSettings() completes
  // -------------------------------------------------------------------------
  settings: DEFAULT_SETTINGS,
  savedSettings: DEFAULT_SETTINGS, // Nothing has been loaded from disk yet, so this is the same placeholder
  fileAfterQueueAction: DEFAULT_SETTINGS.after_queue_action,
  isLoading: false, // No load in progress at creation time
  hasLoaded: false, // No successful load yet: saving is refused until there is one (#1237)
  isDirty: false, // No unsaved changes at creation time
  error: null, // No error at creation time
  seenMetadataLanguages: [], // Nothing shown yet this run (#1249)

  // -------------------------------------------------------------------------
  // Actions
  // -------------------------------------------------------------------------

  /**
   * Asynchronously load settings from the Rust backend.
   * Sets `isLoading` before the IPC call and clears it on completion.
   *
   * IPC call: `commands.getSettings()` -> Rust `get_settings` (#[tauri::command])
   * The Rust handler reads `settings.json` from the app data directory, merges
   * with struct defaults for any missing fields (forward compatibility), and
   * returns the fully-populated `AppSettings` struct.
   */
  loadSettings: async () => {
    // Signal loading state and clear any previous error before the IPC call.
    set({ isLoading: true, error: null });

    // What the QUEUE will do when it finishes, asked whether or not the
    // settings FILE can be read. It used to be asked only after a
    // successful file read, so an unreadable file left the status bar on
    // its placeholder ("nothing will happen") while a shutdown was still
    // armed in the running app -- the dangerous direction (Codex, review
    // of 69dc951d). Started first so the two questions run side by side.
    const queueSaysPromise = askWhatTheQueueWillDo();

    try {
      // Invoke the Rust `get_settings` command over the Tauri IPC bridge.
      const fromFile = await commands.getSettings();

      // The two after-queue fields are taken from what the QUEUE will act
      // on, not from the file. The queue reads the running app's copy of
      // the settings, and `get_settings` reads the file; the two can
      // differ, and the status bar (which reads `savedSettings`) must
      // show what will really happen (Codex, #1222 review):
      //   - a used-up one-off whose clearing could not be written to the
      //     file: the file still names it, the queue will not do it;
      //   - a damaged file, which reads back as the DEFAULTS: the file
      //     says "do nothing" while the running app still holds, say,
      //     "shut down" -- the dangerous direction.
      // If the queue cannot be asked, the file's values are used, as
      // before; that is the best knowledge available.
      const queueSays = await queueSaysPromise;

      // The Settings screen's copy keeps the FILE's standing action,
      // because that is the value the screen edits and saves. It takes
      // the queue's one-off, which the screen neither edits nor saves.
      const settings: AppSettings = queueSays
        ? { ...fromFile, after_queue_once: queueSays.after_queue_once }
        : fromFile;
      // `savedSettings` is what the app will act on.
      const savedSettings: AppSettings = { ...fromFile, ...(queueSays ?? {}) };

      // Replace the entire settings object and mark as clean (not dirty).
      set({
        settings,
        savedSettings,
        fileAfterQueueAction: fromFile.after_queue_action,
        isLoading: false,
        isDirty: false,
        hasLoaded: true,
      });
    } catch (e) {
      // Normalize the error to a string regardless of its runtime type.
      const message = e instanceof Error ? e.message : String(e);
      // The file could not be read, but the queue's answer still says
      // what will happen, so the status bar can still tell the truth.
      const queueSays = await queueSaysPromise;
      set((state) => ({
        error: message,
        isLoading: false,
        ...(queueSays
          ? {
              savedSettings: { ...state.savedSettings, ...queueSays },
              settings: { ...state.settings, after_queue_once: queueSays.after_queue_once },
            }
          : {}),
      }));
    }
  },

  /**
   * Persist the current in-memory settings to the Rust backend.
   * Uses `get()` to read the latest settings snapshot at call time,
   * avoiding stale closures when the action is called from an event handler.
   *
   * IPC call: `commands.saveSettings(settings)` -> Rust `save_settings`
   * The Rust handler writes `settings.json` to disk AND translates relevant
   * fields into GAMDL's `config.ini` format for CLI compatibility.
   *
   * On failure, the error is both stored in state (for UI display) and
   * re-thrown so the calling component's catch block can take additional action
   * (e.g., showing a toast notification).
   */
  saveSettings: async () => {
    // Never write the placeholder values over the real file (#1237).
    if (!get().hasLoaded) {
      const message =
        'Settings could not be loaded, so they were not saved. Try again or restart MeedyaDL.';
      set({ error: message });
      throw new Error(message);
    }
    // Clear any stale error before attempting the save.
    set({ error: null });
    // Snapshot `settings` BEFORE the `await` below, not after. The
    // Settings screen keeps working while the save is in flight -- if
    // somebody changes a field in that window, that edit belongs to
    // the NEXT save, not this one. Reading `get().settings` again after
    // the `await` would record whatever they had typed by the time the
    // IPC call happened to resolve, not what was actually sent to disk.
    const snapshot = get().settings;
    try {
      await commands.saveSettings(snapshot);
      // Mark as clean: no unsaved changes after a successful save.
      // `savedSettings` becomes the snapshot that was actually written
      // -- with two exceptions. The backend keeps `after_queue_once` and
      // `dev_access_enabled` exactly as they already were on disk no
      // matter what this payload says (see
      // `keep_fields_the_settings_screen_cannot_change` in
      // `commands/settings.rs` -- the Settings screen neither edits nor
      // saves either of them, so a whole-settings save can never change
      // them). Taking the snapshot's copy of those fields here would
      // record values that were never actually written, so this keeps
      // whatever `savedSettings` already held for them instead.
      set((state) => ({
        isDirty: false,
        fileAfterQueueAction: snapshot.after_queue_action,
        savedSettings: {
          ...snapshot,
          after_queue_once: state.savedSettings.after_queue_once,
          dev_access_enabled: state.savedSettings.dev_access_enabled,
        },
      }));
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      // Store the error for reactive UI display.
      set({ error: message });
      // Re-throw so callers can chain their own error handling.
      throw new Error(message, { cause: e });
    }
  },

  /**
   * Match the in-memory `sidebar_collapsed` to the value the sidebar has
   * just written to disk by itself.
   *
   * Deliberately does NOT set `isDirty`. `isDirty` means "this person has
   * edits they have not committed yet", and it is what arms the "Save
   * Changes" button. Clicking the sidebar's arrow is not an uncommitted
   * edit — it is already saved, by a different route, before this runs.
   * Arming the Save button over it would be telling the person they have
   * unsaved work when they do not.
   *
   * Without this the store would keep whatever value it loaded at
   * startup, so an open Settings screen would later write that stale
   * value back over the sidebar's. No data would be lost, but the
   * sidebar would appear to forget itself, which is worth two lines to
   * avoid.
   *
   * Updates `savedSettings` too, not just `settings` -- this value has
   * already reached disk by its own narrow command, so it is exactly
   * as "saved" as anything a fresh `loadSettings()` would read back.
   */
  syncSidebarCollapsed: (collapsed) =>
    set((state) => ({
      settings: { ...state.settings, sidebar_collapsed: collapsed },
      savedSettings: { ...state.savedSettings, sidebar_collapsed: collapsed },
    })),

  /**
   * Match the in-memory one-off after-queue action to what is on disk (or,
   * when the disk cannot be read, to the best guess available).
   *
   * Deliberately does NOT set `isDirty`, for the same reason as
   * `syncSidebarCollapsed`: this value is written to disk by its own
   * narrow command, and the Settings screen neither edits nor saves it.
   * Going through `updateSettings` armed the "Save Changes" button just for
   * choosing an after-queue action on the Download page — telling the
   * person they had unsaved work when they had none (stand-in review, 24
   * Sept 2026).
   *
   * Updates `savedSettings` too, not just `settings` -- the one-off is
   * written straight to disk by its own command, so this copy is
   * exactly as "saved" as anything a fresh `loadSettings()` would read
   * back. The status bar reads `savedSettings` for exactly this reason
   * (#1222): a one-off armed here must show there straight away.
   */
  syncAfterQueueOnce: (action) =>
    set((state) => ({
      settings: { ...state.settings, after_queue_once: action },
      savedSettings: { ...state.savedSettings, after_queue_once: action },
    })),

  /**
   * Match the in-memory copy to fields that have JUST been written to disk
   * by their own one-field command — without setting `isDirty`.
   *
   * Every one-field write (the crash-reporting answer, "don't ask again"
   * before an abort, the "move MeedyaDL" answer, the setup wizard's choices)
   * used to update the page's copy with `updateSettings`, which also sets
   * `isDirty`. So after a successful save the Settings screen still said
   * there were unsaved changes, and the "Re-run Setup Wizard" confirmation
   * warned about edits that did not exist (Codex, batch-3 review). Any
   * edit the person really has pending is left exactly as it is, and so is
   * the flag.
   *
   * Updates `savedSettings` too, not just `settings` -- every field this
   * is called with has already been written to disk by its own
   * one-field command, so it is exactly as "saved" as anything a fresh
   * `loadSettings()` would read back.
   */
  syncSaved: (fields) =>
    set((state) => ({
      settings: { ...state.settings, ...fields },
      savedSettings: { ...state.savedSettings, ...fields },
    })),

  /**
   * Merge a partial settings update into the current settings object.
   * Produces a new object reference via spread so Zustand detects the change.
   *
   * Example: `updateSettings({ default_song_codec: 'aac' })` changes only
   * the codec while preserving all other ~40 settings fields.
   *
   * This is an in-memory-only operation -- call `saveSettings()` afterward
   * to persist the change to disk.
   *
   * Deliberately leaves `savedSettings` untouched. That field means "what
   * is on disk right now", and an edit here has not reached disk -- it is
   * exactly the kind of change `savedSettings` exists to stay unaware of,
   * until `saveSettings()` actually runs.
   */
  updateSettings: (partial) =>
    set((state) => ({
      settings: { ...state.settings, ...partial },
      isDirty: true, // Flag that there are unsaved changes
    })),

  /**
   * Reset all settings fields back to `DEFAULT_SETTINGS`.
   * Creates a fresh copy via spread to ensure referential inequality.
   * Marks `isDirty = true` because the reset has not been saved to disk yet.
   *
   * Leaves `savedSettings` untouched for the same reason as
   * `updateSettings`: pressing "Reset" only changes what the Settings
   * screen shows, not what is on disk -- that only happens if the person
   * goes on to press "Save".
   */
  resetToDefaults: async () => {
    // The real defaults come from the backend, which is the one place
    // they are written down. This used to spread this file's own copy,
    // which had drifted from it — see `DEFAULT_SETTINGS` above for what
    // that cost.
    //
    // Deliberately no fallback to the local copy when this fails. A
    // fallback would quietly hand back a list we already know can be
    // wrong, at the exact moment somebody is trying to get back to a
    // known-good state. Failing out loud is better.
    const defaults = await commands.getDefaultSettings();
    // The one-off "after the queue, do this once" is not a setting the
    // Settings screen edits or saves (save_settings keeps the value on
    // disk), so Reset leaves this page's copy of it as it was. Replacing
    // it with the default (nothing) made the status bar show no one-off
    // while one was still armed on disk (stand-in review, 24 Sept 2026).
    set((state) => ({
      settings: { ...defaults, after_queue_once: state.settings.after_queue_once },
      isDirty: true,
    }));
  },

  /**
   * See the declaration in `SettingsState`. Returning the unchanged state
   * when there is nothing to add means Zustand notifies nobody, so calling
   * this after every render of the list costs nothing.
   */
  noteMetadataLanguageSeen: (value) =>
    set((state) => {
      if (value === '') return state;
      // Case-insensitive: all a synchronous action can do without the
      // backend (Codex's catch-up review of #1244, finding 2). The real
      // check is the caller's, by standard form; this is a backstop so
      // `"EN-us"` is not remembered beside an already-remembered `"en-us"`.
      const already = state.seenMetadataLanguages.some(
        (seen) => seen.toLowerCase() === value.toLowerCase()
      );
      return already ? state : { seenMetadataLanguages: [...state.seenMetadataLanguages, value] };
    }),
}));
