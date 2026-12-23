/**
 * Copyright (c) 2024-2026 MeedyaSuite
 * Licensed under the MIT License. See LICENSE file in the project root.
 *
 * @file src/stores/settingsStore.test.ts - Unit tests for the settings store
 *
 * Tests the settingsStore's load/save lifecycle, in-memory updates,
 * reset-to-defaults functionality, and error handling.
 *
 * The Tauri IPC commands (`getSettings`, `saveSettings`) are mocked via
 * vi.mock() so tests run without a Rust backend.
 *
 * @see src/stores/settingsStore.ts - The store under test
 * @see src/lib/tauri-commands.ts - The IPC wrappers being mocked
 */

import { useSettingsStore } from '@/stores/settingsStore';
import * as commands from '@/lib/tauri-commands';

import type { AppSettings } from '@/types';

/**
 * Mock the tauri-commands module so we can control IPC responses.
 * vi.mock() is hoisted by Vitest to execute before any imports.
 */
vi.mock('@/lib/tauri-commands', () => ({
  getSettings: vi.fn(),
  saveSettings: vi.fn(),
  // "Reset" asks the backend for the real starting settings rather than
  // using this file's own copy of them, because that copy had drifted
  // from the real ones — see `DEFAULT_SETTINGS` in the store.
  getDefaultSettings: vi.fn(),
  // What the queue will actually do when it finishes. loadSettings asks
  // this for the two after-queue fields (#1222). Left unset, it returns
  // undefined, which loadSettings treats as "could not ask".
  getAfterQueueStatus: vi.fn(),
}));

/**
 * A complete mock AppSettings object for testing.
 * Uses non-default values so we can distinguish loaded settings from defaults.
 */
const MOCK_SETTINGS: AppSettings = {
  output_path: '/tmp/test-output',
  temp_path: '/tmp/test-temp',
  language: 'ja-JP',
  storefront: '',
  ui_language: 'de',
  overwrite: true,
  auto_check_updates: false,
  check_pre_releases: true,
  update_channel: 'beta',
  update_check_interval_hours: 12,
  gamdl_idle_timeout_minutes: 10,
  auto_start_queue: false,
  abort_queue_confirm: false,
  desktop_notifications: true,
  notification_style: 'native_and_in_app',
  native_notification_when: 'background_or_other_screen',
  native_notification_scope: 'important',
  notify_download_complete: true,
  notify_download_failed: true,
  notify_queue_finished: true,
  notify_clipboard_link: true,
  library_check_mode: 'shadow',
  download_check_depths: { audio: 'full', video: 'quick', sound_in_video: 'full' },
  repair_damaged_downloads: true,
  hold_replaced_files: false,
  hold_days: 30,
  staging_enabled: false,
  menu_bar_progress: 'off',
  progress_panel: false,
  save_link_folders: [],
  save_retries_immediate: 2,
  save_retries_later_runs: 3,
  save_replace_standard_tags: false,
  save_keep_modified_date: false,
  smart_redownload_detection: true,
  clipboard_monitoring: true,
  default_song_codec: 'aac',
  default_video_resolution: '1080p',
  default_video_remux_format: 'mp4',
  fallback_enabled: false,
  music_fallback_chain: ['aac', 'aac-legacy'],
  video_codec_fallback_chain: ['h264', 'h265'],
  companion_mode: 'disabled',
  custom_companion_codecs: ['aac', 'alac'],
  music_video_companion: false,
  musicbrainz_lookup: false,
  musicbrainz_search_fallback: true,
  artist_auto_select: 'main-albums',
  artist_auto_select_multi: ['main-albums', 'singles-eps'],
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
  embed_lyrics_and_sidecar: false,
  keep_lyrics_sidecar: true,
  enhanced_lrc: false,
  lyrics_fallback_enabled: true,
  generate_webvtt: false,
  generate_rich_srt: true,
  embed_subtitles: false,
  generate_ass: false,
  generate_lyricsfile: false,
  synced_lyrics_format: 'srt',
  no_synced_lyrics: true,
  synced_lyrics_only: false,
  companion_lyrics_formats: ['ttml'],
  save_cover: false,
  cover_format: 'png',
  cover_size: 600,
  cover_art_name: 'front_cover',
  music_video_embed_cover_sidecar: true,
  animated_artwork_enabled: true,
  hide_animated_artwork: false,
  artist_promo_video_enabled: false,
  animated_artwork_resolution: 'uhd',
  best_cover_art_enabled: false,
  missing_cover_from_apple_music: false,
  missing_cover_from_musicbrainz: false,
  musickit_team_id: 'TEST123456',
  musickit_key_id: 'KEY1234567',
  acoustid_enabled: true,
  acoustid_api_key: 'test-api-key',
  odesli_lookup_enabled: true,
  odesli_api_key: 'test-odesli-key',
  replaygain_enabled: true,
  replaygain_reference_level: -18.0,
  replaygain_prevent_clipping: true,
  replaygain_album_gain: true,
  album_folder_template: '{artist}/{album}',
  compilation_folder_template: 'Various/{album}',
  no_album_folder_template: '{artist}/Singles',
  playlist_folder_template: 'TestPlaylists/{playlist_artist}',
  single_disc_file_template: '{track} {title}',
  multi_disc_file_template: '{disc}-{track} {title}',
  no_album_file_template: '{title}',
  playlist_file_template: 'Playlists/{playlist_title}',
  cookies_path: '/tmp/cookies.txt',
  ffmpeg_path: null,
  mp4decrypt_path: null,
  mp4box_path: null,
  nm3u8dlre_path: null,
  mediainfo_path: null,
  download_mode: 'nm3u8dlre',
  remux_mode: 'mp4box',
  use_wrapper: true,
  auto_retry_without_wrapper: true,
  storefront_fallback_on_failure: true,
  track_number_padding: 'auto',
  disc_number_padding: 'auto',
  wrapper_account_url: 'http://localhost:9999',
  wrapper_m3u8_ip: '127.0.0.1:20020',
  wrapper_decrypt_ip: '127.0.0.1:10020',
  wrapper_url: 'http://127.0.0.1',
  drm_backend: 'widevine',
  prd_path: '',
  truncate: 100,
  content_advisory_in_filenames: false,
  exclude_tags: ['rating'],
  sentry_enabled: true,
  verbose_activity_log: false,
  verbose_gamdl_exceptions: false,
  gamdl_log_level: 'INFO',
  activity_log_path_override: '',
  dev_access_enabled: false,
  spotify_consent_acknowledged: false,
  relocation_declined: false,
  last_seen_version: '0.10.0',
  setup_completed: true,
  sidebar_collapsed: true,
  theme_override: 'dark',
  high_contrast: false,
  colour_blind_mode: '',
  after_queue_action: 'do_nothing',
  after_queue_once: null,
};

/**
 * The store's starting point for every test below -- a full `AppSettings`
 * object, used for BOTH `settings` and `savedSettings` in `beforeEach`.
 * Pulled out to a name (rather than left as two separate inline copies)
 * so `settings` and `savedSettings` start each test IDENTICAL, which is
 * what "nothing unsaved yet" actually means.
 */
const BASE_SETTINGS: AppSettings = {
  output_path: '',
  temp_path: '',
  language: 'en-US',
  storefront: '',
  ui_language: '',
  overwrite: false,
  auto_check_updates: true,
  check_pre_releases: false,
  update_channel: 'stable',
  update_check_interval_hours: 6,
  gamdl_idle_timeout_minutes: 5,
  auto_start_queue: true,
  abort_queue_confirm: true,
  desktop_notifications: true,
  notification_style: 'native_and_in_app',
  native_notification_when: 'background_or_other_screen',
  native_notification_scope: 'important',
  notify_download_complete: true,
  notify_download_failed: true,
  notify_queue_finished: true,
  notify_clipboard_link: true,
  library_check_mode: 'shadow',
  download_check_depths: { audio: 'full', video: 'quick', sound_in_video: 'full' },
  repair_damaged_downloads: true,
  hold_replaced_files: false,
  hold_days: 30,
  staging_enabled: false,
  menu_bar_progress: 'off',
  progress_panel: false,
  save_link_folders: [],
  save_retries_immediate: 2,
  save_retries_later_runs: 3,
  save_replace_standard_tags: false,
  save_keep_modified_date: false,
  smart_redownload_detection: true,
  clipboard_monitoring: true,
  default_song_codec: 'alac',
  default_video_resolution: '2160p',
  default_video_remux_format: 'm4v',
  fallback_enabled: true,
  music_fallback_chain: ['alac', 'atmos', 'ac3', 'aac-binaural', 'aac', 'aac-legacy'],
  video_codec_fallback_chain: ['h265', 'h264'],
  companion_mode: 'atmos_to_lossless',
  custom_companion_codecs: [],
  music_video_companion: false,
  musicbrainz_lookup: false,
  musicbrainz_search_fallback: true,
  artist_auto_select: null,
  artist_auto_select_multi: [],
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
  embed_lyrics_and_sidecar: true,
  keep_lyrics_sidecar: true,
  enhanced_lrc: true,
  lyrics_fallback_enabled: true,
  generate_webvtt: false,
  generate_rich_srt: true,
  embed_subtitles: false,
  generate_ass: false,
  generate_lyricsfile: false,
  synced_lyrics_format: 'ttml',
  no_synced_lyrics: false,
  synced_lyrics_only: false,
  companion_lyrics_formats: ['srt'],
  save_cover: true,
  cover_format: 'raw',
  cover_size: 10000,
  cover_art_name: 'front_cover',
  music_video_embed_cover_sidecar: true,
  animated_artwork_enabled: false,
  hide_animated_artwork: true,
  artist_promo_video_enabled: false,
  animated_artwork_resolution: 'fhd',
  best_cover_art_enabled: false,
  missing_cover_from_apple_music: false,
  missing_cover_from_musicbrainz: false,
  musickit_team_id: null,
  musickit_key_id: null,
  acoustid_enabled: false,
  acoustid_api_key: '',
  odesli_lookup_enabled: false,
  odesli_api_key: '',
  replaygain_enabled: false,
  replaygain_reference_level: -18.0,
  replaygain_prevent_clipping: true,
  replaygain_album_gain: true,
  album_folder_template: '{album_artist}/{album}',
  compilation_folder_template: 'Compilations/{album}',
  no_album_folder_template: '{artist}/Unknown Album',
  playlist_folder_template: 'Playlists/{playlist_artist}',
  single_disc_file_template: '{track:02d} {title}',
  multi_disc_file_template: '{disc}-{track:02d} {title}',
  no_album_file_template: '{title}',
  playlist_file_template: 'Playlists/{playlist_artist}/{playlist_title}',
  cookies_path: null,
  ffmpeg_path: null,
  mp4decrypt_path: null,
  mp4box_path: null,
  nm3u8dlre_path: null,
  mediainfo_path: null,
  download_mode: 'ytdlp',
  remux_mode: 'ffmpeg',
  use_wrapper: false,
  auto_retry_without_wrapper: false,
  storefront_fallback_on_failure: true,
  track_number_padding: 'auto',
  disc_number_padding: 'auto',
  wrapper_account_url: 'http://127.0.0.1:30020',
  wrapper_m3u8_ip: '127.0.0.1:20020',
  wrapper_decrypt_ip: '127.0.0.1:10020',
  wrapper_url: 'http://127.0.0.1',
  drm_backend: 'widevine',
  prd_path: '',
  truncate: null,
  content_advisory_in_filenames: true,
  exclude_tags: [],
  sentry_enabled: false,
  verbose_activity_log: false,
  verbose_gamdl_exceptions: false,
  gamdl_log_level: 'INFO',
  activity_log_path_override: '',
  dev_access_enabled: false,
  spotify_consent_acknowledged: false,
  relocation_declined: false,
  last_seen_version: '',
  setup_completed: false,
  sidebar_collapsed: false,
  theme_override: null,
  high_contrast: false,
  colour_blind_mode: '',
};

/**
 * Reset the store and mocks before each test to prevent state leakage.
 *
 * `settings` and `savedSettings` both start as `BASE_SETTINGS` -- the
 * same object reference is fine here (nothing mutates it in place; every
 * store action produces a fresh object via spread), and starting them
 * equal is the point: at the top of a test, nothing is unsaved yet.
 */
beforeEach(() => {
  vi.clearAllMocks();
  useSettingsStore.setState({
    settings: BASE_SETTINGS,
    savedSettings: BASE_SETTINGS,
    isLoading: false,
    hasLoaded: true,
    isDirty: false,
    error: null,
  });
});

describe('settingsStore', () => {
  // =========================================================================
  // Initial State
  // =========================================================================
  describe('initial state', () => {
    it('starts with default settings', () => {
      const { settings } = useSettingsStore.getState();
      expect(settings.default_song_codec).toBe('alac');
      expect(settings.output_path).toBe('');
      expect(settings.fallback_enabled).toBe(true);
    });

    it('starts not loading', () => {
      expect(useSettingsStore.getState().isLoading).toBe(false);
    });

    it('starts not dirty', () => {
      expect(useSettingsStore.getState().isDirty).toBe(false);
    });

    it('starts with no error', () => {
      expect(useSettingsStore.getState().error).toBeNull();
    });
  });

  // =========================================================================
  // loadSettings
  // =========================================================================
  describe('loadSettings', () => {
    it('loads settings from the backend and updates the store', async () => {
      vi.mocked(commands.getSettings).mockResolvedValueOnce(MOCK_SETTINGS);

      await useSettingsStore.getState().loadSettings();

      const state = useSettingsStore.getState();
      expect(state.settings.output_path).toBe('/tmp/test-output');
      expect(state.settings.default_song_codec).toBe('aac');
      expect(state.settings.language).toBe('ja-JP');
      expect(state.isLoading).toBe(false);
      expect(state.isDirty).toBe(false);
    });

    it('sets isLoading during the load', async () => {
      /* Create a promise we control to inspect intermediate state */
      let resolve!: (value: AppSettings) => void;
      const pending = new Promise<AppSettings>((r) => {
        resolve = r;
      });
      vi.mocked(commands.getSettings).mockReturnValueOnce(pending);

      const loadPromise = useSettingsStore.getState().loadSettings();
      expect(useSettingsStore.getState().isLoading).toBe(true);

      resolve(MOCK_SETTINGS);
      await loadPromise;
      expect(useSettingsStore.getState().isLoading).toBe(false);
    });

    it('sets error on backend failure', async () => {
      vi.mocked(commands.getSettings).mockRejectedValueOnce(new Error('File not found'));

      await useSettingsStore.getState().loadSettings();

      const state = useSettingsStore.getState();
      expect(state.error).toBe('File not found');
      expect(state.isLoading).toBe(false);
    });

    it('handles non-Error rejections', async () => {
      vi.mocked(commands.getSettings).mockRejectedValueOnce('string error');

      await useSettingsStore.getState().loadSettings();

      expect(useSettingsStore.getState().error).toBe('string error');
    });

    it('clears previous error on new load', async () => {
      /* First load fails */
      vi.mocked(commands.getSettings).mockRejectedValueOnce(new Error('fail'));
      await useSettingsStore.getState().loadSettings();
      expect(useSettingsStore.getState().error).toBe('fail');

      /* Second load succeeds */
      vi.mocked(commands.getSettings).mockResolvedValueOnce(MOCK_SETTINGS);
      await useSettingsStore.getState().loadSettings();
      expect(useSettingsStore.getState().error).toBeNull();
    });

    it('takes the after-queue fields from what the queue will do, not from the file (#1222)', async () => {
      /*
       * The file says "do nothing" -- a damaged file reads back as the
       * defaults -- and still names a one-off the queue has already used.
       * The running app says "shut down", with no one-off. The status bar
       * must show the shutdown, and must not show the used-up one-off.
       */
      vi.mocked(commands.getSettings).mockResolvedValueOnce({
        ...MOCK_SETTINGS,
        after_queue_action: 'do_nothing',
        after_queue_once: 'hibernate_computer',
      });
      vi.mocked(commands.getAfterQueueStatus).mockResolvedValueOnce({
        after_queue_action: 'shutdown_computer',
        after_queue_once: null,
      });

      await useSettingsStore.getState().loadSettings();

      const state = useSettingsStore.getState();
      expect(state.savedSettings.after_queue_action).toBe('shutdown_computer');
      expect(state.savedSettings.after_queue_once).toBeNull();
      // The screen keeps the file's standing action (the value it edits
      // and saves), but takes the queue's one-off (which it never edits).
      expect(state.settings.after_queue_action).toBe('do_nothing');
      expect(state.settings.after_queue_once).toBeNull();
      // What an edit is measured against: the file (#1233).
      expect(state.fileAfterQueueAction).toBe('do_nothing');
      // Everything else still comes from the file.
      expect(state.savedSettings.output_path).toBe('/tmp/test-output');
    });

    it('still shows an armed action when the settings file cannot be read at all', async () => {
      // Codex, review of 69dc951d: the queue used to be asked only after a
      // successful file read, so an unreadable file left the bar on its
      // placeholder while a shutdown was armed in the running app.
      vi.mocked(commands.getSettings).mockRejectedValueOnce(new Error('Permission denied'));
      vi.mocked(commands.getAfterQueueStatus).mockResolvedValueOnce({
        after_queue_action: 'shutdown_computer',
        after_queue_once: 'hibernate_computer',
      });

      await useSettingsStore.getState().loadSettings();

      const state = useSettingsStore.getState();
      expect(state.error).toBe('Permission denied');
      expect(state.savedSettings.after_queue_action).toBe('shutdown_computer');
      expect(state.savedSettings.after_queue_once).toBe('hibernate_computer');
      expect(state.settings.after_queue_once).toBe('hibernate_computer');
    });

    it('falls back to the file for the after-queue fields when the queue cannot be asked', async () => {
      vi.mocked(commands.getSettings).mockResolvedValueOnce({
        ...MOCK_SETTINGS,
        after_queue_action: 'play_sound',
        after_queue_once: 'restart_computer',
      });
      vi.mocked(commands.getAfterQueueStatus).mockRejectedValueOnce(new Error('no backend'));
      const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});

      await useSettingsStore.getState().loadSettings();

      const state = useSettingsStore.getState();
      expect(state.error).toBeNull();
      expect(state.savedSettings.after_queue_action).toBe('play_sound');
      expect(state.savedSettings.after_queue_once).toBe('restart_computer');
      expect(state.settings.after_queue_once).toBe('restart_computer');
      warn.mockRestore();
    });
  });

  // =========================================================================
  // saveSettings
  // =========================================================================
  describe('saveSettings', () => {
    it('refuses to save before a load has succeeded (#1237)', async () => {
      useSettingsStore.setState({ hasLoaded: false });
      await expect(useSettingsStore.getState().saveSettings()).rejects.toThrow(
        'Settings could not be loaded, so they were not saved. Try again or restart MeedyaDL.'
      );
      expect(commands.saveSettings).not.toHaveBeenCalled();
    });

    it('a failed load keeps saving refused, a later successful load allows it', async () => {
      useSettingsStore.setState({ hasLoaded: false });
      vi.mocked(commands.getSettings).mockRejectedValueOnce(new Error('boom'));
      await useSettingsStore.getState().loadSettings();
      expect(useSettingsStore.getState().hasLoaded).toBe(false);
      vi.mocked(commands.getSettings).mockResolvedValueOnce(BASE_SETTINGS);
      await useSettingsStore.getState().loadSettings();
      expect(useSettingsStore.getState().hasLoaded).toBe(true);
    });

    it('measures later edits against the after-queue action just saved (#1233)', async () => {
      vi.mocked(commands.saveSettings).mockResolvedValueOnce(undefined);
      useSettingsStore.getState().updateSettings({ after_queue_action: 'play_sound' });

      await useSettingsStore.getState().saveSettings();

      expect(useSettingsStore.getState().fileAfterQueueAction).toBe('play_sound');
    });

    it('saves current settings to the backend', async () => {
      vi.mocked(commands.saveSettings).mockResolvedValueOnce(undefined);

      /* Mark as dirty first */
      useSettingsStore.getState().updateSettings({ output_path: '/new/path' });
      expect(useSettingsStore.getState().isDirty).toBe(true);

      await useSettingsStore.getState().saveSettings();

      /* Verify the save command was called with the current settings */
      expect(commands.saveSettings).toHaveBeenCalledWith(
        expect.objectContaining({ output_path: '/new/path' })
      );
      expect(useSettingsStore.getState().isDirty).toBe(false);
    });

    it('sets error and re-throws on backend failure', async () => {
      vi.mocked(commands.saveSettings).mockRejectedValueOnce(new Error('Disk full'));

      await expect(useSettingsStore.getState().saveSettings()).rejects.toThrow('Disk full');

      expect(useSettingsStore.getState().error).toBe('Disk full');
    });
  });

  // =========================================================================
  // updateSettings (in-memory)
  // =========================================================================
  describe('updateSettings', () => {
    it('merges partial updates into settings', () => {
      useSettingsStore.getState().updateSettings({
        default_song_codec: 'atmos',
        cover_size: 500,
      });

      const { settings } = useSettingsStore.getState();
      expect(settings.default_song_codec).toBe('atmos');
      expect(settings.cover_size).toBe(500);
      /* Other fields should be preserved */
      expect(settings.language).toBe('en-US');
    });

    it('marks the store as dirty', () => {
      useSettingsStore.getState().updateSettings({ language: 'fr-FR' });
      expect(useSettingsStore.getState().isDirty).toBe(true);
    });

    it('preserves all other settings when updating one field', () => {
      const before = { ...useSettingsStore.getState().settings };
      useSettingsStore.getState().updateSettings({ overwrite: true });

      const after = useSettingsStore.getState().settings;
      /* Only overwrite should have changed */
      expect(after.overwrite).toBe(true);
      expect(after.default_song_codec).toBe(before.default_song_codec);
      expect(after.output_path).toBe(before.output_path);
      expect(after.music_fallback_chain).toEqual(before.music_fallback_chain);
    });
  });

  // =========================================================================
  // resetToDefaults
  // =========================================================================
  describe('resetToDefaults', () => {
    /*
     * The starting settings the backend would hand back. Deliberately
     * NOT this file's own `MOCK_SETTINGS` and not the store's own
     * placeholder copy: the whole point of the change these tests cover
     * is that the real values come from one place, the Rust code, and
     * the page asks for them.
     */
    const BACKEND_DEFAULTS = {
      ...MOCK_SETTINGS,
      default_song_codec: 'alac',
      cover_size: 10000,
      output_path: '',
    } as AppSettings;

    it('takes the starting settings from the backend, not from its own copy', async () => {
      vi.mocked(commands.getDefaultSettings).mockResolvedValue(BACKEND_DEFAULTS);

      /* First change some settings */
      useSettingsStore.getState().updateSettings({
        default_song_codec: 'atmos',
        cover_size: 500,
        output_path: '/custom/path',
      });

      await useSettingsStore.getState().resetToDefaults();

      expect(commands.getDefaultSettings).toHaveBeenCalled();
      const { settings } = useSettingsStore.getState();
      expect(settings.default_song_codec).toBe('alac');
      expect(settings.cover_size).toBe(10000);
      expect(settings.output_path).toBe('');
    });

    it('marks the store as dirty after reset', async () => {
      vi.mocked(commands.getDefaultSettings).mockResolvedValue(BACKEND_DEFAULTS);
      await useSettingsStore.getState().resetToDefaults();
      expect(useSettingsStore.getState().isDirty).toBe(true);
    });

    it('changes nothing when the backend cannot be reached', async () => {
      /*
       * Deliberately no falling back to the page's own copy of the
       * defaults. That copy is a placeholder and had drifted from the
       * real values — handing it back at the exact moment somebody is
       * trying to get to a known-good state is the worst time to use a
       * list we know can be wrong. Failing and changing nothing is
       * recoverable; half-resetting is not.
       */
      vi.mocked(commands.getDefaultSettings).mockRejectedValue(new Error('no backend'));

      useSettingsStore.getState().updateSettings({ output_path: '/keep/me' });
      const before = useSettingsStore.getState().settings;

      await expect(useSettingsStore.getState().resetToDefaults()).rejects.toThrow();
      expect(useSettingsStore.getState().settings).toEqual(before);
    });
  });

  // =========================================================================
  // No whole-object auto-save (#1175)
  // =========================================================================
  describe('no whole-object auto-save', () => {
    /*
     * There used to be a `debouncedSave()` on this store that wrote every
     * setting from memory after a short delay. It was deleted because
     * nothing was calling it and the one job it still had was to be the
     * method the next person reached for when they wanted to remember one
     * small preference -- which is how clicking the sidebar arrow came to
     * save half-finished Settings edits over the file.
     *
     * The deletion itself is the real guard: putting it back is now a
     * TypeScript error that the build catches. This test is here to say
     * out loud, to whoever reads the file next, that its absence is the
     * point and not an oversight.
     */
    it('offers no method that saves every setting on a timer', () => {
      expect('debouncedSave' in useSettingsStore.getState()).toBe(false);
    });

    it('keeps the sidebar position in step without claiming there are unsaved edits', () => {
      useSettingsStore.setState({ isDirty: false });

      useSettingsStore.getState().syncSidebarCollapsed(true);

      expect(useSettingsStore.getState().settings.sidebar_collapsed).toBe(true);
      // Being told the sidebar moved is not the same as the person
      // having edits they have not committed. The "Save Changes" button
      // must stay disabled.
      expect(useSettingsStore.getState().isDirty).toBe(false);
    });
  });
  describe('the one-off after-queue action is not a Settings-screen edit', () => {
    it('syncAfterQueueOnce does not mark the Settings screen as unsaved', () => {
      useSettingsStore.setState({ isDirty: false });
      useSettingsStore.getState().syncAfterQueueOnce('shutdown_computer');
      expect(useSettingsStore.getState().settings.after_queue_once).toBe('shutdown_computer');
      expect(useSettingsStore.getState().isDirty).toBe(false);
    });

    it('Reset to Defaults keeps the one-off as it was', async () => {
      useSettingsStore.getState().syncAfterQueueOnce('hibernate_computer');
      vi.mocked(commands.getDefaultSettings).mockResolvedValueOnce({
        ...MOCK_SETTINGS,
        after_queue_once: null,
      });
      await useSettingsStore.getState().resetToDefaults();
      expect(useSettingsStore.getState().settings.after_queue_once).toBe('hibernate_computer');
    });
  });

  // =========================================================================
  // savedSettings (#1222) -- what the status bar and anything else that
  // needs to say what WILL happen should read, kept in step with disk
  // rather than with whatever the Settings screen currently shows.
  // =========================================================================
  describe('savedSettings tracks what is actually on disk (#1222)', () => {
    it('loadSettings sets savedSettings to the freshly loaded settings', async () => {
      vi.mocked(commands.getSettings).mockResolvedValueOnce(MOCK_SETTINGS);

      await useSettingsStore.getState().loadSettings();

      const state = useSettingsStore.getState();
      expect(state.savedSettings).toEqual(MOCK_SETTINGS);
      /* And it should match `settings`, since a fresh load has nothing unsaved. */
      expect(state.savedSettings).toEqual(state.settings);
    });

    it('saveSettings sets savedSettings to the settings that were actually sent, not to a later edit', async () => {
      /*
       * The point being tested: the snapshot is taken BEFORE the
       * backend call resolves. If somebody edits `settings` again while
       * the save promise is still pending, that edit belongs to the
       * NEXT save -- `savedSettings` must reflect what was actually
       * written this time, not whatever `settings` holds once the
       * `await` finally returns.
       */
      let resolveSave!: () => void;
      const pendingSave = new Promise<void>((r) => {
        resolveSave = r;
      });
      vi.mocked(commands.saveSettings).mockReturnValueOnce(pendingSave);

      useSettingsStore.getState().updateSettings({ output_path: '/snapshot/path' });
      const savePromise = useSettingsStore.getState().saveSettings();

      /* Edit again while the save is still in flight. */
      useSettingsStore.getState().updateSettings({ output_path: '/edited/during/save' });

      resolveSave();
      await savePromise;

      const { savedSettings, settings } = useSettingsStore.getState();
      expect(savedSettings.output_path).toBe('/snapshot/path');
      /* The Settings screen itself keeps the later edit -- only `savedSettings` is pinned to the snapshot. */
      expect(settings.output_path).toBe('/edited/during/save');
    });

    it("saveSettings keeps savedSettings.after_queue_once as it already was, not the snapshot's copy", async () => {
      /*
       * The backend restores `after_queue_once` from disk on every
       * whole-settings save, regardless of what the payload says (see
       * `keep_fields_the_settings_screen_cannot_change` in
       * `commands/settings.rs`) -- the Settings screen never edits or
       * saves this field. So even if `settings.after_queue_once` holds
       * some other value at save time, `savedSettings` must keep its
       * OWN previous value for that one field rather than taking the
       * snapshot's, because the snapshot's copy is not what ended up on
       * disk.
       */
      vi.mocked(commands.saveSettings).mockResolvedValueOnce(undefined);

      /* savedSettings already knows the one-off is armed, via its own narrow write. */
      useSettingsStore.getState().syncAfterQueueOnce('hibernate_computer');
      expect(useSettingsStore.getState().savedSettings.after_queue_once).toBe('hibernate_computer');

      /*
       * Simulate the Settings screen's in-memory copy going stale for
       * this field (it should never actually get here through the UI,
       * but the store itself must not trust it either).
       */
      useSettingsStore.setState((state) => ({
        settings: { ...state.settings, after_queue_once: null },
      }));

      await useSettingsStore.getState().saveSettings();

      expect(useSettingsStore.getState().savedSettings.after_queue_once).toBe('hibernate_computer');
    });

    it("saveSettings keeps savedSettings.dev_access_enabled as it already was, not the snapshot's copy", async () => {
      /*
       * Same rule as the one-off above: the backend always keeps
       * `dev_access_enabled` from disk on a whole-settings save, so the
       * snapshot's copy of it is never what ends up on disk.
       */
      vi.mocked(commands.saveSettings).mockResolvedValueOnce(undefined);

      useSettingsStore.setState((state) => ({
        savedSettings: { ...state.savedSettings, dev_access_enabled: false },
        settings: { ...state.settings, dev_access_enabled: true },
      }));

      await useSettingsStore.getState().saveSettings();

      expect(useSettingsStore.getState().savedSettings.dev_access_enabled).toBe(false);
    });

    it('syncSidebarCollapsed updates savedSettings as well as settings', () => {
      useSettingsStore.getState().syncSidebarCollapsed(true);

      const { settings, savedSettings } = useSettingsStore.getState();
      expect(settings.sidebar_collapsed).toBe(true);
      expect(savedSettings.sidebar_collapsed).toBe(true);
    });

    it('syncAfterQueueOnce updates savedSettings as well as settings', () => {
      useSettingsStore.getState().syncAfterQueueOnce('shutdown_computer');

      const { settings, savedSettings } = useSettingsStore.getState();
      expect(settings.after_queue_once).toBe('shutdown_computer');
      expect(savedSettings.after_queue_once).toBe('shutdown_computer');
    });

    it('syncSaved updates savedSettings as well as settings', () => {
      useSettingsStore.getState().syncSaved({ dev_access_enabled: true });

      const { settings, savedSettings } = useSettingsStore.getState();
      expect(settings.dev_access_enabled).toBe(true);
      expect(savedSettings.dev_access_enabled).toBe(true);
    });

    it('updateSettings never touches savedSettings -- an in-memory edit is not yet on disk', () => {
      const before = useSettingsStore.getState().savedSettings;

      useSettingsStore.getState().updateSettings({ output_path: '/unsaved/edit' });

      const after = useSettingsStore.getState();
      expect(after.savedSettings).toBe(before);
      expect(after.savedSettings.output_path).not.toBe('/unsaved/edit');
      /* `settings`, the screen's own copy, does change. */
      expect(after.settings.output_path).toBe('/unsaved/edit');
    });

    it('resetToDefaults never touches savedSettings -- pressing Reset does not write to disk', async () => {
      vi.mocked(commands.getDefaultSettings).mockResolvedValueOnce({
        ...MOCK_SETTINGS,
        default_song_codec: 'aac-legacy',
      });
      const before = useSettingsStore.getState().savedSettings;

      await useSettingsStore.getState().resetToDefaults();

      const after = useSettingsStore.getState();
      expect(after.savedSettings).toBe(before);
      expect(after.savedSettings.default_song_codec).not.toBe('aac-legacy');
      /* `settings`, the screen's own copy, does change. */
      expect(after.settings.default_song_codec).toBe('aac-legacy');
    });
  });

  describe('noteMetadataLanguageSeen (Codex catch-up review of #1244, finding 2)', () => {
    beforeEach(() => useSettingsStore.setState({ seenMetadataLanguages: [] }));

    it('remembers a new value once, ignores an empty one', () => {
      const note = useSettingsStore.getState().noteMetadataLanguageSeen;
      note('zh-CN');
      note('zh-CN');
      note('');
      expect(useSettingsStore.getState().seenMetadataLanguages).toEqual(['zh-CN']);
    });

    it('does not remember a value differing only by case beside one it already has', () => {
      const note = useSettingsStore.getState().noteMetadataLanguageSeen;
      note('en-us');
      note('EN-US');
      expect(useSettingsStore.getState().seenMetadataLanguages).toEqual(['en-us']);
    });
  });
});
