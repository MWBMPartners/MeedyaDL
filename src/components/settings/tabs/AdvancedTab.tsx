/**
 * Copyright (c) 2024-2026 MeedyaSuite
 * Licensed under the MIT License. See LICENSE file in the project root.
 *
 * @file AdvancedTab.tsx -- Advanced options settings tab.
 *
 * Renders the "Advanced" tab within the {@link SettingsPage} component.
 * This tab exposes expert-level settings that most users will not need to
 * change, organised into sections:
 *
 * ## Section 1: Processing
 *
 *   - **Download Mode** -- Selects which tool is used for fetching HLS
 *     streams from Apple Music's CDN. Maps to `settings.download_mode`
 *     and GAMDL's `--download-mode` flag.
 *       - `ytdlp` (recommended): Uses yt-dlp, the standard choice
 *       - `nm3u8dlre`: Uses N_m3u8DL-RE as an alternative
 *
 *   - **Remux Mode** -- Selects which tool remuxes downloaded streams into
 *     the final container format. Maps to `settings.remux_mode` and
 *     GAMDL's `--remux-mode` flag.
 *       - `ffmpeg` (recommended): Uses FFmpeg for remuxing
 *       - `mp4box`: Uses MP4Box as an alternative
 *
 * ## Section 2: Wrapper
 *
 *   - **Use Wrapper** -- Toggle to use a wrapper service for account
 *     authentication instead of cookies. Maps to `settings.use_wrapper`.
 *   - **Wrapper Account URL** -- The endpoint URL for the wrapper service.
 *     Only shown when the wrapper toggle is enabled (conditional render).
 *     Maps to `settings.wrapper_account_url`.
 *   - **Sign in to wrapper** (#1029, wrapper-v2 only) -- Button + status
 *     line (`WrapperSignInSection`) that opens a modal (`WrapperSignInModal`)
 *     for interactive Apple ID sign-in against the wrapper-v2 daemon. The
 *     daemon runs Apple's own sign-in flow and persists its own session;
 *     the password/2FA code exist only in the modal's local React state and
 *     are never written to settings.
 *
 * ## Section 2b: Unlocking Method (#1189)
 *
 *   - **Unlocking Method** -- Choice between Widevine (built in, the only
 *     option before GAMDL 3.9) and PlayReady (needs a user-supplied `.prd`
 *     device file; only understood by GAMDL 3.9+). Maps to
 *     `settings.drm_backend`.
 *   - **PlayReady Device File** -- Only shown when PlayReady is selected.
 *     Maps to `settings.prd_path`.
 *   - This whole section is hidden unless `GamdlCapabilities.play_ready_drm`
 *     is true (installed GAMDL is 3.9+), with one exception: if
 *     `drm_backend` is already `'playready'` from an earlier, newer GAMDL
 *     install, the section stays visible with an explanatory note rather
 *     than disappearing and leaving an active setting unexplained. See
 *     `showDrmBackendSection` in the component body for the exact logic.
 *
 * ## Section 3: File Options
 *
 *   - **Truncate Filenames** -- Maximum filename length in characters.
 *     When set, filenames exceeding this length are truncated. Maps to
 *     `settings.truncate` (nullable number).
 *   - **Excluded Tags** -- Comma-separated list of metadata tags to strip
 *     from downloaded files (e.g., "lyrics, comment"). Maps to
 *     `settings.exclude_tags: string[]`.
 *
 * ## Section 4: Error Reporting
 *
 *   - **Send Anonymous Crash Reports** -- Toggle for opt-in crash
 *     telemetry. Maps to `settings.sentry_enabled`.
 *   - **Recent Crash Reports** -- List of locally saved crash reports
 *     with "Report" (opens GitHub Issue) and "Delete" actions.
 *     Rendered by {@link CrashReportSection}.
 *
 * ## Section 5: Diagnostics
 *
 *   - **Verbose Activity Log** -- Session-only toggle for detailed
 *     [VERBOSE] messages in the Activity Log.
 *
 * ## Section 6: API Credentials
 *
 *   - **MusicKit (Apple Developer)** -- Team ID, Key ID, and private key
 *     for Apple Music API access. Used by animated artwork, metadata
 *     enrichment, and music video companion downloads. Private key stored
 *     through `storeCredential` / `getCredential` IPC. Where it is kept
 *     (and the choice Linux has) is in `KeyStorage.tsx`.
 *   - **AcoustID** -- Optional API key override. Release builds ship with
 *     a built-in key; users can provide their own if desired.
 *   - **song.link (Odesli)** -- Access key for the "Links on Other Music
 *     Services" option in Settings &gt; Metadata. Required since Odesli
 *     closed free public access to song.link in 2026.
 *   - **API Field Audit** -- Developer tool: fetch an album from the
 *     Apple Music API and compare its fields against the shared tag list.
 *
 * ## Section 7: Setup
 *
 *   - **Re-run Setup Wizard** -- Button that resets `setup_completed` to
 *     `false`, saves settings, and reloads the app. The setup wizard then
 *     appears on reload to verify and reinstall dependencies.
 *
 * ## Store Connection
 *
 * Reads and writes the Zustand `settingsStore`.
 *
 * @see {@link ../SettingsPage.tsx}        -- Parent container
 * @see {@link @/stores/settingsStore.ts}  -- Zustand store
 * @see {@link @/types/index.ts}           -- DownloadMode, RemuxMode types
 */

import { useId, useState, useEffect, useCallback, useMemo, useRef, type FormEvent } from 'react';

// Zustand store hooks. `useSettingsStore` is retained for the
// `saveSettings` and `loadSettings` actions only (used by the setup
// wizard reset and DevToolsSection's deactivate flow). Per-field
// reads/writes go through `useSettingsField` (audit v2 #6).
import { useSettingsStore } from '@/stores/settingsStore';
import { useSettingsField } from '@/hooks/useSettingsField';

// Shared form components: Select for mode dropdowns, Toggle for boolean switches,
// Input for text/number fields, Button for actions, Modal for the wrapper-v2
// interactive sign-in dialog (#1029), FilePickerButton for the PlayReady
// device file picker (#1189 -- same "Browse" pattern already used for tool
// binary paths in ToolsTab.tsx, rather than a hand-rolled dialog call).
import {
  Select,
  Toggle,
  Input,
  Button,
  DisclosureButton,
  HelpButton,
  InlineError,
  SettingsSection,
  Modal,
  FilePickerButton,
  TextButton,
} from '@/components/common';
import { deriveWrapperDecryptAddress } from '@/lib/wrapperDecryptAddress';
import { wrapperTestAddress } from '@/lib/wrapperTestAddress';
import { effectiveWrapperUrl, type WrapperEraName } from '@/lib/wrapperUrl';
import { GamdlFourNote } from '@/components/settings/GamdlFourNote';

// TypeScript union types for download and remux mode values.
import type {
  LibraryCheckMode,
  DownloadMode,
  RemuxMode,
  DrmBackend,
  WrapperTestResult,
  WrapperV2LoginResult,
  ApiAuditResult,
  LogLevel,
  CheckDepth,
  CheckDepths,
} from '@/types';

// Platform detection hook for Wrapper feature gating.
import { usePlatform, type Platform } from '@/hooks/usePlatform';

// IPC commands for wrapper testing, credentials, AcoustID key check, and API audit.
import {
  testWrapperConnection,
  wrapperSignIn,
  wrapperSubmit2fa,
  wrapperCancel2fa,
  wrapperSignOut,
  wrapperAuthStatus,
  storeCredential,
  getCredential,
  switchKeyStore,
  validateMusicKitCredentialsWithInput,
  hasEmbeddedAcoustidKey,
  auditApiFields,
  hasWebplayerToken,
  clearWebplayerToken,
  deactivateDevAccess,
  getLogsFolderPath,
  buildDiagnosticBundle,
  getComponentVersions,
  getGamdlCapabilities,
  getNotificationDiagnostics,
  runIntegrityScan,
  type DiagnosticBundle,
  type GamdlCapabilities,
  type NotificationDiagnostics,
  type IntegrityScanReport,
  setStoredPreference,
} from '@/lib/tauri-commands';
import { useActivityStore } from '@/stores/activityStore';

// Toast notifications for the "Open folder" button failure modes.
import { useUiStore } from '@/stores/uiStore';

// Crash report list sub-component with GitHub reporting functionality.
import { CrashReportSection } from './CrashReportSection';

// Wrapper-URL host classifier (#891 follow-up): surfaces a security
// hint when the user points MeedyaDL at a non-loopback wrapper-v2
// instance. Wrapper-v2 has no network-layer auth, so LAN/public
// hosts deserve a tooltip note.
import {
  classifyWrapperUrl,
  shouldShowSecurityHint,
  type WrapperUrlClass,
} from '@/lib/wrapper-url-classifier';
import { whereToLookForNotifications } from '@/lib/notificationAdvice';
import {
  LOGS_FOLDER_FAILED,
  WRAPPER_SIGN_IN_FAILED,
  explainError,
  rawError,
  showBackendError,
  showError,
} from '@/lib/errorMessages';
import { fileOfferReason, keyPlace, useKeyStoreStatus, type FileOfferReason } from '@/lib/keyStore';
import { KeyStoreSettings, NoKeyringDialog } from './KeyStorage';
import { KeptFilesSection } from './KeptFilesSection';

/**
 * Download mode dropdown options.
 * yt-dlp is the recommended default; N_m3u8DL-RE is provided as an
 * alternative for users who prefer or require it.
 */
const DOWNLOAD_MODE_OPTIONS = [
  { value: 'ytdlp', label: 'yt-dlp (recommended)' },
  { value: 'nm3u8dlre', label: 'N_m3u8DL-RE (alternative)' },
];

/**
 * Remux mode dropdown options.
 * MP4Box is the recommended default — handles subtitle/CC tracks in music
 * videos better than FFmpeg (avoids "Invalid data" errors).
 */
const REMUX_MODE_OPTIONS = [
  { value: 'mp4box', label: 'MP4Box (recommended)' },
  { value: 'ffmpeg', label: 'FFmpeg (alternative)' },
];

/**
 * GAMDL idle-output timeout options, in minutes (#507).
 * Values passed to `settings.gamdl_idle_timeout_minutes`; the watchdog
 * in `services::companion_supervisor` treats this as the max span between
 * stdout/stderr lines during the active-download phase before killing
 * the child. For the built-in programs the watchdog pauses automatically
 * once post-processing starts so a slow remux on a network volume doesn't
 * trip it. The engine runner (`services::engine_runner`) applies the same
 * limit to other engines, but its timer never pauses.
 */
const GAMDL_IDLE_TIMEOUT_OPTIONS = [
  { value: '2', label: '2 minutes' },
  { value: '5', label: '5 minutes (default)' },
  { value: '10', label: '10 minutes' },
  { value: '15', label: '15 minutes' },
  { value: '30', label: '30 minutes' },
];

/** The library check choices (#1448). "Use" is marked as still being tested. */
const LIBRARY_CHECK_OPTIONS: { value: LibraryCheckMode; label: string }[] = [
  { value: 'off', label: 'Off' },
  { value: 'shadow', label: 'Compare only (default)' },
  { value: 'use', label: 'Download only what is missing (testing)' },
];

/** Tries straight away when a file is busy. */
const SAVE_IMMEDIATE_OPTIONS = [0, 1, 2, 3, 4, 5].map((n) => ({
  value: String(n),
  label: n === 2 ? '2 (default)' : String(n),
}));

/** Further tries, one each time MeedyaDL starts or next saves the file. */
const SAVE_LATER_OPTIONS = [0, 1, 2, 3, 5, 10].map((n) => ({
  value: String(n),
  label: n === 3 ? '3 (default)' : String(n),
}));

/**
 * `options`, plus the stored value when it is not one of them (a settings file
 * edited by hand), labelled with the number that is really used: the app never
 * goes above `most`.
 */
function withStoredValue(
  options: { value: string; label: string }[],
  stored: number,
  most: number
) {
  const value = String(stored);
  if (options.some((o) => o.value === value)) return options;
  const used = Math.min(stored, most);
  return [...options, { value, label: `${used} (from your settings file)` }];
}

/**
 * The list of other folders searched for a file's other names: pick a folder,
 * add it, and remove any row.
 */
function SaveLinkFoldersField({
  folders,
  onChange,
}: {
  folders: string[];
  onChange: (folders: string[]) => void;
}) {
  const [picked, setPicked] = useState<string | null>(null);
  const add = () => {
    if (!picked) return;
    if (!folders.includes(picked)) onChange([...folders, picked]);
    setPicked(null);
  };
  return (
    <div className="space-y-2">
      <FilePickerButton
        label="Other folders to search for a file's other names"
        description="Only needed if you use hard links (one file with names in several folders). The download folder is always searched."
        directory
        value={picked}
        onChange={setPicked}
        placeholder="No folder selected"
      />
      <Button variant="secondary" size="sm" onClick={add} disabled={!picked}>
        Add folder
      </Button>
      {folders.length > 0 && (
        <ul className="space-y-1">
          {folders.map((folder) => (
            <li key={folder} className="flex items-center justify-between gap-2">
              <span className="truncate text-sm text-content-primary">{folder}</span>
              <Button
                variant="ghost"
                size="sm"
                onClick={() => onChange(folders.filter((f) => f !== folder))}
                aria-label={`Remove ${folder}`}
              >
                Remove
              </Button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/**
 * Unlocking-method dropdown options (#1189).
 * Widevine is the method built into GAMDL and needs no setup -- it's
 * what every MeedyaDL install has used up to this point. PlayReady is
 * a second method GAMDL 3.9 learned to speak, but it only works once
 * the user supplies their own device file (see the PlayReady Device
 * File picker below this dropdown) -- MeedyaDL has no way to provide
 * one itself.
 */
const DRM_BACKEND_OPTIONS = [
  { value: 'widevine', label: 'Widevine (built in)' },
  { value: 'playready', label: 'PlayReady' },
];

/**
 * The Wrapper Decryption Address (#1433). An empty stored value is
 * automatic: the app works the address out from the wrapper address when it
 * needs it, and this field shows that address as its placeholder. Typing
 * stores the person's own value; the text button clears it again. Nothing
 * is written just by showing the field.
 */
function WrapperDecryptField({
  stored,
  onChange,
  wrapperAddress,
  wrapperAddressName,
}: {
  stored: string;
  onChange: (value: string) => void;
  wrapperAddress: string;
  /** What the address it follows is called on this screen. */
  wrapperAddressName: 'Wrapper URL' | 'Wrapper Account URL';
}) {
  // A spaces-only value counts as blank (automatic).
  const isAutomatic = stored.trim() === '';
  const automatic = deriveWrapperDecryptAddress(wrapperAddress) ?? '127.0.0.1:10020';
  return (
    <div className="space-y-1">
      <Input
        label="Wrapper Decryption Address"
        description="Used by your wrapper. Leave this blank to use the address worked out from the wrapper address above (its host, with the standard port 10020). Type your own only if your wrapper listens on a different address or port."
        value={isAutomatic ? '' : stored}
        onChange={(e) => onChange(e.target.value.trim() === '' ? '' : e.target.value)}
        placeholder={automatic}
      />
      {!isAutomatic && (
        <TextButton size="xs" onClick={() => onChange('')}>
          Use the address from the {wrapperAddressName}
        </TextButton>
      )}
    </div>
  );
}

/**
 * AdvancedTab -- Renders the Advanced settings tab.
 *
 * Contains sections: Processing, Wrapper, File Options, Saving Changes to
 * Files, Checking Downloaded Files, Error Reporting, Diagnostics, API Credentials (with API Field Audit), and Setup.
 */
export function AdvancedTab() {
  /** Fix 9 (a11y audit): ties the "MusicKit Private Key (.p8)" <label> to its <textarea>. */
  const musicKitPrivateKeyId = useId();

  // Per-field bindings (audit v2 #6).
  const downloadMode = useSettingsField('download_mode');
  const remuxMode = useSettingsField('remux_mode');
  const gamdlIdleTimeout = useSettingsField('gamdl_idle_timeout_minutes');
  const libraryCheckMode = useSettingsField('library_check_mode');
  const saveKeepModifiedDate = useSettingsField('save_keep_modified_date');
  const saveReplaceStandardTags = useSettingsField('save_replace_standard_tags');
  const saveRetriesImmediate = useSettingsField('save_retries_immediate');
  const saveRetriesLaterRuns = useSettingsField('save_retries_later_runs');
  const saveLinkFolders = useSettingsField('save_link_folders');
  const truncate = useSettingsField('truncate');
  const excludeTags = useSettingsField('exclude_tags');
  const sentryEnabled = useSettingsField('sentry_enabled');
  /*
   * Deliberately not bound to the switch below (#1155).
   *
   * The usage-analytics switch is shown but cannot be changed, because
   * nothing collects usage data yet. The stored value is left untouched so a
   * preference somebody set earlier survives until there is something to
   * apply it to. Kept as a named read rather than deleted so the next person
   * can see the field still exists and why nothing reads it.
   */
  void useSettingsField('analytics_enabled');
  const verboseActivityLog = useSettingsField('verbose_activity_log');
  const verboseGamdlExceptions = useSettingsField('verbose_gamdl_exceptions');
  const activityLogPathOverride = useSettingsField('activity_log_path_override');
  const useWrapper = useSettingsField('use_wrapper');
  const autoRetryWithoutWrapper = useSettingsField('auto_retry_without_wrapper');
  const wrapperAccountUrl = useSettingsField('wrapper_account_url');
  const wrapperM3u8Ip = useSettingsField('wrapper_m3u8_ip');
  const wrapperDecryptIp = useSettingsField('wrapper_decrypt_ip');
  const wrapperUrl = useSettingsField('wrapper_url');
  // Which method GAMDL uses to unlock Apple Music's copy-protected
  // tracks, and the device file PlayReady needs to do it (#1189).
  const drmBackend = useSettingsField('drm_backend');
  const prdPath = useSettingsField('prd_path');

  /**
   * Classify the current `wrapper_url` value (#891 follow-up) so we
   * can render a security hint when the user is pointing MeedyaDL
   * at a non-loopback wrapper instance. Wrapper-v2 has no
   * network-layer auth, so a LAN-bound wrapper is reachable
   * (and usable) by every device on the network.
   */
  const wrapperUrlClass = useMemo(() => classifyWrapperUrl(wrapperUrl.value), [wrapperUrl.value]);
  const musickitTeamId = useSettingsField('musickit_team_id');
  const musickitKeyId = useSettingsField('musickit_key_id');
  const acoustidApiKey = useSettingsField('acoustid_api_key');
  const odesliApiKey = useSettingsField('odesli_api_key');
  const setupCompleted = useSettingsField('setup_completed');
  const devAccessEnabled = useSettingsField('dev_access_enabled');
  /** Platform detection for Wrapper feature gating (Linux x86_64 only) */
  const { platform, supportsWrapper } = usePlatform();

  /** Wrapper connection test state */
  const [testState, setTestState] = useState<
    'idle' | 'testing' | 'success' | 'unchecked' | 'error'
  >('idle');
  const [testResult, setTestResult] = useState<WrapperTestResult | null>(null);

  // ── MusicKit credential state ──
  /** Whether a private key is saved */
  const [keyStored, setKeyStored] = useState(false);
  /** Current private key textarea input */
  const [keyInput, setKeyInput] = useState('');
  /** Status message after saving the key */
  const [keyStatus, setKeyStatus] = useState<'idle' | 'saving' | 'saved' | 'error'>('idle');
  /** What saving the key threw, if it failed (shown with InlineError). */
  const [keySaveError, setKeySaveError] = useState<unknown>(null);
  /** Where keys are kept; Linux has a choice (see KeyStorage.tsx). */
  const keyStore = useKeyStoreStatus();
  const refreshKeyStore = keyStore.refresh;
  /** Why the "save in a file?" question is open, or null when it is closed. */
  const [fileOffer, setFileOffer] = useState<FileOfferReason | null>(null);
  /** True while the file is being set up and the key saved in it. */
  const [savingInFile, setSavingInFile] = useState(false);
  /** What went wrong when saving in the file. */
  const [fileSaveError, setFileSaveError] = useState<unknown>(null);
  /** Whether a credential validation test is in progress */
  const [validating, setValidating] = useState(false);
  /** Result message from the credential validation test */
  const [validationResult, setValidationResult] = useState<string | null>(null);
  /** What the credentials check threw, if it failed (shown with InlineError). */
  const [validationError, setValidationError] = useState<unknown>(null);

  // ── AcoustID state ──
  /** Whether a built-in AcoustID API key is available (embedded at compile time) */
  const [hasBuiltInKey, setHasBuiltInKey] = useState(false);

  // ── GAMDL capabilities (#853) ──
  /**
   * Active GAMDL capability flags. Populated from the backend on mount.
   * Defaults to all-false (matches the Rust-side cache-empty default) so
   * the UI renders the conservative wrapper-v1 layout before the IPC
   * completes — same fields the user had pre-3.6.
   */
  const [gamdlCaps, setGamdlCaps] = useState<GamdlCapabilities>({
    wrapper_v2: false,
    native_muxing: false,
    aac_web_codec_rename: false,
    music_video_remux_mode: true, // accept the legacy CLI flag by default
    wrapper_m3u8_ip: false,
    playlist_folder_template: false,
    native_codec_priority: false,
    // `ffmpeg_path` defaults `false` here for the same reason every
    // other capability does: cache is empty until the dependency probe
    // runs. The Tools tab greys out the FFmpeg-path input on the false
    // branch — safer than incorrectly enabling it on a 3.6.x install
    // where the flag has been removed (#867).
    ffmpeg_path: false,
    // Defaults `false` until the dependency probe runs, matching every
    // other capability's cache-empty default (#963, #1002).
    assets_api_unlocks_lossy_codecs: false,
    wrapper_decrypt_host_port: false,
    // Defaults `false` for the same reason as every other capability
    // above -- the "Unlocking Method" section below stays hidden until
    // the probe confirms the installed GAMDL actually understands
    // PlayReady (#1189).
    play_ready_drm: false,
    gamdl_v4: false,
    gamdl_four_saves_album_cover: false,
    wrapper_era: null,
    required_wrapper_version: null,
    wrapper_accepts_newer_1x: false,
  });
  /**
   * Whether the very first `getGamdlCapabilities()` call (below) has
   * settled yet. Every other capability-gated bit of this tab is fine
   * rendering its conservative default while loading -- the Wrapper
   * section, for instance, just shows the older wrapper-v1 fields for
   * a moment. The "Unlocking Method" section is different: it can go
   * from completely absent to present (or vice versa) once the real
   * capability arrives, and a section popping in or out reads as a
   * glitch rather than a state change. So that one section waits for
   * this flag instead of rendering against the default.
   */
  const [gamdlCapsLoading, setGamdlCapsLoading] = useState(true);

  // ── API Field Audit state ──
  const [auditUrl, setAuditUrl] = useState('');
  const [auditLoading, setAuditLoading] = useState(false);
  const [auditResult, setAuditResult] = useState<ApiAuditResult | null>(null);
  const [auditError, setAuditError] = useState<string | null>(null);
  const [auditExpanded, setAuditExpanded] = useState(false);

  /** Whether MusicKit credentials are configured (required for audit) */
  const hasMusicKitCredentials = !!musickitTeamId.value?.trim() && !!musickitKeyId.value?.trim();

  /**
   * Whether to render the "Unlocking Method" section at all (#1189).
   *
   * Two conditions, either one is enough on its own:
   *   1. `gamdlCaps.play_ready_drm` -- the installed GAMDL (3.9+)
   *      actually understands PlayReady, so the choice is real.
   *   2. `drmBackend.value === 'playready'` -- someone already chose
   *      PlayReady, most likely on a newer GAMDL, and has since gone
   *      back to (or reinstalled) an older one that doesn't understand
   *      it. The setting is still switched on even though the capability
   *      is now false, and hiding the section in that state would hide
   *      the fact that it's silently not doing what the user asked for.
   *      A setting that's on but invisible is worse than one that's on,
   *      visible, and explained -- so the section stays up and shows a
   *      note instead (see `drmBackendIsStale` below).
   *
   * Deliberately excludes the loading state: while the capability
   * fetch is still in flight, this whole section stays hidden rather
   * than rendering against the conservative "not supported" default
   * and then possibly popping in once the real answer arrives -- see
   * `gamdlCapsLoading`'s own comment above.
   */
  const showDrmBackendSection =
    !gamdlCapsLoading && (gamdlCaps.play_ready_drm || drmBackend.value === 'playready');

  /**
   * True exactly in case 2 above: PlayReady is selected but the
   * installed GAMDL doesn't understand it. Downloads still work in
   * this state -- MeedyaDL never blocks a download over this setting
   * -- they just quietly fall back to the built-in Widevine method,
   * which is the one thing the note below has to make unmistakable.
   */
  const drmBackendIsStale = !gamdlCaps.play_ready_drm && drmBackend.value === 'playready';

  // The address the "Test Connection" button tries: the one for the
  // wrapper kind in use (the newer wrapper's single URL on GAMDL 3.6+,
  // the account URL before that).
  const testAddress = wrapperTestAddress(
    gamdlCaps.wrapper_v2,
    wrapperAccountUrl.value,
    wrapperUrl.value,
    gamdlCaps.wrapper_era
  );

  // Reset test result when the tested address changes
  useEffect(() => {
    setTestState('idle');
    setTestResult(null);
  }, [testAddress]);

  /** Asks whether a MusicKit private key is saved. */
  const checkKeyStored = useCallback(() => {
    getCredential('musickit_private_key')
      .then((val) => setKeyStored(!!val))
      .catch(() => setKeyStored(false));
  }, []);

  // Check for a saved MusicKit private key on mount
  useEffect(() => {
    checkKeyStored();
  }, [checkKeyStored]);

  // Check for built-in AcoustID key on mount
  useEffect(() => {
    hasEmbeddedAcoustidKey()
      .then(setHasBuiltInKey)
      .catch(() => setHasBuiltInKey(false));
  }, []);

  // Load GAMDL capability flags on mount (#853). Determines whether the
  // wrapper section renders the v1 three-fields UI or the v2 single-URL
  // UI, and whether the "Unlocking Method" section below is offered at
  // all (#1189). Re-runs when the component re-mounts (e.g. user
  // navigates back to Settings) so capability changes after a GAMDL
  // upgrade are picked up without an app restart.
  useEffect(() => {
    getGamdlCapabilities()
      .then(setGamdlCaps)
      .catch(() => {
        // Stay with the defensive default (wrapper-v1 UI, no PlayReady
        // offer). The cache is populated by the startup dependency
        // probe, so this catch path only fires in unusual scenarios.
      })
      .finally(() => setGamdlCapsLoading(false));
  }, []);

  /** Handles the "Test Connection" button click */
  const handleTestConnection = async () => {
    if (!testAddress) return;
    setTestState('testing');
    try {
      const result = await testWrapperConnection(testAddress);
      setTestResult(result);
      // An answer is only a success if what answered suits the installed GAMDL.
      if (!result.reachable || result.compatibility === 'incompatible') setTestState('error');
      else setTestState(result.compatibility === 'compatible' ? 'success' : 'unchecked');
    } catch {
      setTestResult(null);
      setTestState('error');
    }
  };

  /**
   * Saves the MusicKit private key. If that fails on Linux because the
   * keyring is missing or not answering, asks whether to save it in a file
   * instead. A locked keyring only ever shows the backend's "unlock it"
   * message.
   */
  const handleSaveKey = useCallback(async () => {
    if (!keyInput.trim()) return;
    setKeyStatus('saving');
    try {
      await storeCredential('musickit_private_key', keyInput.trim());
      setKeyStatus('saved');
      setKeyStored(true);
      setKeyInput('');
      await refreshKeyStore();
    } catch (err) {
      // The backend says what is wrong with the secure store (locked, not
      // running and so on), so keep it to show under the button.
      setKeySaveError(err);
      setKeyStatus('error');
      const reason = fileOfferReason(await refreshKeyStore());
      if (reason) {
        setFileSaveError(null);
        setFileOffer(reason);
      }
    }
  }, [keyInput, refreshKeyStore]);

  /** Chooses the key file, then saves the key the person typed in it. */
  const handleSaveInFile = useCallback(async () => {
    setSavingInFile(true);
    setFileSaveError(null);
    try {
      // Keys may be left in the keyring only if the question said so.
      const report = await switchKeyStore('file', fileOffer === 'not_answering');
      if (report.conflicts.length > 0) {
        throw 'Nothing was moved. Close this, and under Where keys are saved choose which copy to keep.';
      }
      await storeCredential('musickit_private_key', keyInput.trim());
      setFileOffer(null);
      setKeyStatus('saved');
      setKeyStored(true);
      setKeyInput('');
    } catch (err) {
      setFileSaveError(err);
    } finally {
      setSavingInFile(false);
      await refreshKeyStore();
    }
  }, [fileOffer, keyInput, refreshKeyStore]);

  /** After keys are moved: ask again what is saved and where. */
  const handleKeysMoved = useCallback(() => {
    checkKeyStored();
    void refreshKeyStore();
  }, [checkKeyStored, refreshKeyStore]);

  /** Tests MusicKit credentials by generating a JWT and hitting the Apple Music API. */
  const handleTestCredentials = useCallback(async () => {
    setValidating(true);
    setValidationResult(null);
    setValidationError(null);
    try {
      const result = await validateMusicKitCredentialsWithInput(
        musickitTeamId.value ?? null,
        musickitKeyId.value ?? null
      );
      setValidationResult(result);
    } catch (err) {
      // Shown under the button as a plain message with the backend's
      // reason folded away (it used to read "Error: Keychain error: ...").
      setValidationError(err);
    } finally {
      setValidating(false);
    }
  }, [musickitKeyId.value, musickitTeamId.value]);

  /**
   * Opens a URL in the system default browser via the Tauri shell plugin.
   * Used for the AcoustID registration link.
   */
  const openExternal = useCallback(async (url: string) => {
    const { open } = await import('@tauri-apps/plugin-shell');
    await open(url);
  }, []);

  /** Run the API field audit */
  const handleAudit = async () => {
    if (!auditUrl.trim()) return;
    setAuditLoading(true);
    setAuditError(null);
    setAuditResult(null);
    try {
      const result = await auditApiFields(auditUrl.trim());
      setAuditResult(result);
    } catch (err) {
      setAuditError(typeof err === 'string' ? err : String(err));
    } finally {
      setAuditLoading(false);
    }
  };

  return (
    <div className="space-y-3">
      {/* ── Processing ── */}
      {/* Polish pass L8: each description opens with a plain sentence; the
          technical words ("HLS", "remux") come after it, for the people who
          look here for them. */}
      <SettingsSection
        title="Processing"
        description="Which helper programs fetch and package your downloads. The defaults suit almost everyone."
      >
        <Select
          label="Download Mode"
          description="Which helper program fetches the audio and video. Leave it on the default unless downloads keep failing. (Technically: the tool that downloads Apple's HLS streams.)"
          options={DOWNLOAD_MODE_OPTIONS}
          value={downloadMode.value}
          onChange={(e) => downloadMode.set(e.target.value as DownloadMode)}
        />
        <GamdlFourNote show={gamdlCaps.gamdl_v4}>
          not used; GAMDL 4 fetches audio and video itself.
        </GamdlFourNote>
        <Select
          label="Remux Mode"
          description="Which helper program puts a music video's picture, sound and subtitles together into one file (remuxing). MP4Box keeps subtitles and captions more reliably."
          options={REMUX_MODE_OPTIONS}
          value={remuxMode.value}
          onChange={(e) => remuxMode.set(e.target.value as RemuxMode)}
        />
        <GamdlFourNote show={gamdlCaps.gamdl_v4}>
          not used; GAMDL 4 puts music videos together itself.
        </GamdlFourNote>
        <Select
          label="Stop a Stalled Download After"
          description="If the download tool shows no sign of progress for this many minutes, MeedyaDL stops it so the queue can move on. For downloads by the built-in programs the timer pauses while a finished download is being decrypted and packaged, so a slow save to a network drive is not cut short; other downloads stop after the same quiet time."
          options={GAMDL_IDLE_TIMEOUT_OPTIONS}
          value={String(gamdlIdleTimeout.value)}
          onChange={(e) => gamdlIdleTimeout.set(Number(e.target.value))}
        />
      </SettingsSection>

      {/* ── Library check ── */}
      <SettingsSection
        title="Library Check"
        description="Before downloading an album or song, MeedyaDL can look at what you already have."
      >
        <Select
          label="Check Your Library Before Downloading"
          description="Compare only: downloads start as before; the check runs alongside, may add up to two seconds afterwards, and notes in the activity log how it compares. Download only what is missing is still being tested: it checks first (up to 30 seconds), then leaves out songs you already have under labelled names, such as [Lossless]. AAC downloads are never narrowed. Neither does anything when Overwrite Existing Files is on."
          options={LIBRARY_CHECK_OPTIONS}
          value={libraryCheckMode.value}
          onChange={(e) => libraryCheckMode.set(e.target.value as LibraryCheckMode)}
        />
      </SettingsSection>

      {/* ── File Options ── */}
      <SettingsSection
        title="File Options"
        description="How long file names may be, and which details are left out of your files."
      >
        <Input
          label="Truncate Filenames"
          description="The longest a file name may be. Leave empty for no limit."
          type="number"
          min={10}
          max={255}
          value={truncate.value?.toString() ?? ''}
          placeholder="No limit"
          onChange={(e) => {
            const val = e.target.value;
            truncate.set(val ? parseInt(val, 10) : null);
          }}
        />
        <Input
          label="Excluded Tags"
          description="Details to leave out of your downloaded files, separated by commas. (Technically: metadata tags to exclude.)"
          value={excludeTags.value.join(', ')}
          placeholder="e.g., lyrics, comment"
          onChange={(e) => {
            const tags = e.target.value
              .split(',')
              .map((t) => t.trim())
              .filter(Boolean);
            excludeTags.set(tags);
          }}
        />
      </SettingsSection>

      {/* ── Saving changes to files ── */}
      <SettingsSection
        title="Saving Changes to Files"
        description="What happens when MeedyaDL adds details to your music and video files."
      >
        <Toggle
          label="Keep the date a file was last changed"
          description="Off: a file MeedyaDL changes shows today's date."
          checked={saveKeepModifiedDate.value}
          onChange={saveKeepModifiedDate.set}
        />
        <Toggle
          label="Replace details set by other programs"
          description="Off: album artist, composer, genre, copyright and similar standard details already in a file (often from the download tool) are kept."
          checked={saveReplaceStandardTags.value}
          onChange={saveReplaceStandardTags.set}
        />
        <Select
          label="Tries straight away when a file is busy"
          description="How many more times MeedyaDL tries at once when a file is in use or the drive does not answer."
          options={withStoredValue(SAVE_IMMEDIATE_OPTIONS, saveRetriesImmediate.value, 5)}
          value={String(saveRetriesImmediate.value)}
          onChange={(e) => saveRetriesImmediate.set(Number(e.target.value))}
        />
        <Select
          label="Later tries"
          description="How many more times MeedyaDL tries when it next starts, or next saves that file."
          options={withStoredValue(SAVE_LATER_OPTIONS, saveRetriesLaterRuns.value, 10)}
          value={String(saveRetriesLaterRuns.value)}
          onChange={(e) => saveRetriesLaterRuns.set(Number(e.target.value))}
        />
        <SaveLinkFoldersField folders={saveLinkFolders.value} onChange={saveLinkFolders.set} />
      </SettingsSection>

      {/* ── Checking downloaded files ── */}
      <CheckingFilesSection />
      <KeptFilesSection />

      {/* ── Error Reporting ── */}
      <SettingsSection
        title="Error Reporting"
        description="Crash report settings and local error history."
      >
        <Toggle
          label="Send Anonymous Crash Reports"
          description="Sends us an anonymous report when something goes wrong, so we can find and fix the fault. A report holds the error message, where in the program it happened (the stack trace), the app version and your operating system. No personal data, download history, or account information is ever included. Takes effect after you restart MeedyaDL."
          checked={sentryEnabled.value}
          onChange={sentryEnabled.set}
        />
        {/*
          Switched off and not clickable, on purpose (#1155).

          This switch described something the app does not do. There is no
          usage-reporting code anywhere in MeedyaDL — the switch shipped when
          #405 was closed with the collecting half deferred, so turning it on
          changed nothing and there was no way for anyone to tell.

          It is left visible rather than removed because the capability is
          genuinely planned, through MWBM's own service, and because a switch
          that quietly disappears is its own small confusion. What it must not
          do is keep claiming to send data.

          `checked` is forced to false rather than reading the stored value:
          somebody may have turned this on months ago believing it did
          something, and showing it on would repeat the original untruth. The
          stored value is deliberately left alone so their preference is still
          there when there is something to apply it to.
        */}
        <Toggle
          label="Anonymous Usage Analytics"
          description="Not available yet. Nothing is collected or sent. When this is built it will report only which features get used and on which platform — never your downloads, links, or anything identifying you — and it will stay off unless you turn it on."
          checked={false}
          disabled
          onChange={() => {
            /* Nothing to turn on yet. Left empty rather than removed because
               Toggle requires the handler. */
          }}
        />
        <p className="text-xs text-content-tertiary">
          Error reports (crashes and download failures) are always saved locally to your app data
          directory regardless of this setting. You can view and report them below.
        </p>
        <CrashReportSection />
      </SettingsSection>

      {/* ── Diagnostics ── */}
      <SettingsSection title="Diagnostics" description="Extra detail for tracking down problems.">
        {/* Notification facts (#834, reworked #1431): the saved switch
            and style, the platform, whether this is a development build,
            and on Windows the app identity. Read-only. */}
        <NotificationDiagnosticsRow />

        {/* Output-directory integrity scan (#537 chunk B). User-initiated
            walk that detects historic damage from pre-v1.6 broken
            builds — `[Unknown]/-.mp4`, `Unknown Album/-.jpg`, zero-byte
            cover files. Read-only: only DETECTS and REPORTS. Quarantine
            UI lands as a follow-up. */}
        <IntegrityScanSection />

        <Toggle
          label="Verbose Activity Log"
          description="Writes much more detail to the Activity Log, to help track down a problem. These lines are marked [VERBOSE]. On alpha, beta and release-candidate builds (and any build before 1.0), this setting is kept across restarts. On full releases, it resets to off on each restart as a safety measure."
          checked={verboseActivityLog.value}
          onChange={verboseActivityLog.set}
        />
        {verboseActivityLog.value && (
          <div className="p-3 rounded-platform-lg bg-status-warning-bg border border-status-warning">
            <p className="text-xs font-semibold text-status-warning-text mb-1">
              Sensitive Data Warning
            </p>
            <p className="text-xs text-status-warning-text">
              Verbose logging includes detailed information that may contain sensitive data such as
              cookie file paths/values, wrapper URLs with authentication tokens, Apple Music API
              responses, MusicKit credentials, and full download URLs. Disable this setting before
              sharing activity logs with others.
            </p>
            <p className="text-xs text-status-warning-text mt-2">
              On alpha, beta and release-candidate builds (and any build before 1.0), this setting
              is kept across restarts to aid debugging. In full releases, it automatically resets to
              off on restart. You may need to re-enable it each session in full release builds.
            </p>
          </div>
        )}
        <Toggle
          label="Show Full GAMDL Tracebacks"
          description="When the download tool (GAMDL) fails unexpectedly, show its whole technical error report instead of one line. Helps when reporting a fault in GAMDL, but fills the Activity Log in everyday use. (Technically: MeedyaDL stops passing --no-exceptions.)"
          checked={verboseGamdlExceptions.value}
          onChange={verboseGamdlExceptions.set}
        />

        {/* ── On-disk activity log location (#541) ── */}
        <div className="pt-2">
          <div className="flex items-center justify-between mb-1">
            <label className="text-sm font-medium text-content-primary">
              On-disk activity log location
            </label>
            <div className="flex items-center gap-2">
              <Button
                variant="secondary"
                size="sm"
                onClick={async () => {
                  try {
                    const { open } = await import('@tauri-apps/plugin-dialog');
                    const selected = await open({
                      multiple: false,
                      directory: true,
                      title: 'Choose a folder for MeedyaDL activity logs',
                    });
                    if (typeof selected === 'string' && selected.length > 0) {
                      activityLogPathOverride.set(selected);
                    }
                  } catch {
                    /* User cancelled */
                  }
                }}
              >
                Browse…
              </Button>
              {/*
                Reveal the currently-configured log folder in the OS
                native file viewer (Finder / Explorer / Nautilus). Uses
                the same `get_logs_folder_path` IPC + `plugin-opener`
                revealItemInDir() pattern that powers the Activity Log
                page's "Reveal" button, so the behaviour is consistent
                across the two entry points (#581). NOT the shell
                plugin used elsewhere on this page for web addresses --
                its `open()` only accepts things that look like
                `https://...`, so a filesystem path was always
                silently refused by it.
              */}
              <Button
                variant="secondary"
                size="sm"
                onClick={async () => {
                  try {
                    const path = await getLogsFolderPath();
                    const { revealItemInDir } = await import('@tauri-apps/plugin-opener');
                    await revealItemInDir(path);
                  } catch (err) {
                    showError(LOGS_FOLDER_FAILED, err);
                  }
                }}
              >
                Open folder
              </Button>
              <Button
                variant="ghost"
                size="sm"
                disabled={!activityLogPathOverride.value}
                onClick={() => activityLogPathOverride.set('')}
              >
                Reset
              </Button>
            </div>
          </div>
          <Input
            value={activityLogPathOverride.value}
            onChange={(e) => activityLogPathOverride.set(e.target.value)}
            placeholder="Default — uses the app data directory"
            aria-label="On-disk activity log path override"
          />
          <p className="text-xs text-content-secondary mt-1">
            Optional. Leave blank to store on-disk activity logs in the default location alongside
            the tracing log. Pointing at an external drive can save space on the system disk. Files
            older than 7 days are pruned automatically.{' '}
            <strong>Applies on the next app restart.</strong>
          </p>
        </div>

        {/* Diagnostic bundle (#572 Phase 1) */}
        <DiagnosticBundleSection />
      </SettingsSection>

      {/* ── Setup ── */}
      <SettingsSection title="Setup" description="Re-run the first-time setup wizard.">
        <p className="text-xs text-content-secondary">
          Verify and reinstall dependencies. Your saved settings will be preserved.
        </p>
        <Button
          variant="secondary"
          size="sm"
          onClick={async () => {
            // "Your settings are kept" is true of SAVED settings only. The
            // reload below throws away anything changed on this screen and
            // not yet saved — so when there is such an edit, say so, and
            // let the person cancel and save first. It used to promise the
            // settings were kept either way (Codex, batch-3 review).
            const hasUnsaved = useSettingsStore.getState().isDirty;
            const confirmed = window.confirm(
              hasUnsaved
                ? 'You have changed settings that are not saved yet. Starting the setup ' +
                    'wizard reloads MeedyaDL and those changes will be lost. Your saved ' +
                    'settings are kept.\n\nPress Cancel, then Save Changes, to keep them — ' +
                    'or OK to continue without them.'
                : 'This will start the setup wizard again and reload MeedyaDL. ' +
                    'Your settings are kept. Continue?'
            );
            if (!confirmed) return;

            // Writes ONE setting, not all of them.
            //
            // This used to call the whole-settings save. That is the last
            // remaining wide write triggered by a narrow intention, and it
            // is worse here than almost anywhere: the person is standing
            // in the Settings screen, where they may have half-finished
            // edits open on other tabs. Pressing this button committed all
            // of them, without ever pressing Save. That is the exact fault
            // #1175 was about, fixed and backed out twice.
            //
            // The catch used to say "reload anyway, the copy in memory
            // says setup is not done". That was backwards. Reloading
            // re-reads the settings from disk, so if the save had failed
            // the file would still say setup WAS done and the wizard would
            // not appear — the opposite of what the comment promised, and
            // the person would be left pressing a button that did nothing.
            // So a failure is now said out loud and nothing is reloaded.
            try {
              await setStoredPreference({ kind: 'setup_completed', completed: false });
            } catch (err) {
              console.error('Could not start the setup wizard again:', err);
              useUiStore
                .getState()
                .addToast(
                  'MeedyaDL could not start the setup again, because it could not save the change. Try again; if it keeps happening, restart MeedyaDL.',
                  'error'
                );
              return;
            }
            setupCompleted.set(false);
            window.location.reload();
          }}
        >
          Re-run Setup Wizard
        </Button>
      </SettingsSection>

      {/* ── Wrapper ── */}
      <SettingsSection
        title="Wrapper"
        description="Another way to sign in to Apple Music, using a helper program (the wrapper) that you run yourself."
        defaultOpen={false}
      >
        {!supportsWrapper && (
          <p className="text-xs text-content-tertiary bg-surface-secondary rounded-platform p-2">
            The wrapper runs directly on Linux computers (x86_64 or ARM64). On this computer you
            would run it in Docker, or on another computer, and enter its address below. See Help
            &gt; Wrapper for details.
          </p>
        )}

        <Toggle
          label="Use Wrapper"
          description="Sign in through a helper program (the wrapper) that you run yourself, instead of using browser cookies. It signs in with your Apple ID and can get Dolby Atmos and other protected formats more reliably. Most people should leave this off and use cookies."
          checked={useWrapper.value}
          onChange={useWrapper.set}
          helpTopic="wrapper"
        />

        {useWrapper.value && (
          <>
            <Toggle
              label="Auto-Retry without Wrapper"
              description="If a download still fails after all its retries, MeedyaDL queues it again without the wrapper, signing in with your browser cookies instead. With this off, you retry it yourself."
              checked={autoRetryWithoutWrapper.value}
              onChange={autoRetryWithoutWrapper.set}
            />
            {gamdlCaps.wrapper_v2 ? (
              // GAMDL ≥ 3.6 — wrapper-v2 single HTTP endpoint (#853).
              <>
                <Input
                  label="Wrapper URL"
                  description="The web address of your wrapper. Leave this blank to use the standard address for the wrapper that goes with your GAMDL version (shown in grey). Type your own if your wrapper runs on another computer or another port. See Help > Wrapper for the Docker setup walkthrough."
                  value={wrapperUrl.value}
                  onChange={(e) => wrapperUrl.set(e.target.value)}
                  placeholder={`Automatic: ${effectiveWrapperUrl('', gamdlCaps.wrapper_era)}`}
                />
                <WrapperVersionNote
                  era={gamdlCaps.wrapper_era}
                  requiredVersion={gamdlCaps.required_wrapper_version}
                  acceptsNewer1x={gamdlCaps.wrapper_accepts_newer_1x}
                />
                {shouldShowSecurityHint(wrapperUrlClass) && (
                  <WrapperUrlSecurityHint kind={wrapperUrlClass} era={gamdlCaps.wrapper_era} />
                )}
                {/* Interactive sign-in (#1029) -- wrapper-v2 only; wrapper-v1
                    has no equivalent HTTP login endpoint. */}
                <WrapperSignInSection era={gamdlCaps.wrapper_era} />
                {gamdlCaps.wrapper_decrypt_host_port && gamdlCaps.wrapper_era !== 'v2_session' && (
                  <WrapperDecryptField
                    stored={wrapperDecryptIp.value}
                    onChange={wrapperDecryptIp.set}
                    wrapperAddress={wrapperUrl.value}
                    wrapperAddressName="Wrapper URL"
                  />
                )}
              </>
            ) : (
              // GAMDL ≤ 3.5.x — wrapper-v1 three sockets.
              <>
                <Input
                  label="Wrapper Account URL"
                  description="The web address of your older wrapper (wrapper-v1). The standard one, http://127.0.0.1:30020, works if the wrapper runs on this computer with its usual settings. See Help > Wrapper for setup instructions."
                  value={wrapperAccountUrl.value}
                  onChange={(e) => wrapperAccountUrl.set(e.target.value)}
                />
                <Input
                  label="Wrapper m3u8 Address"
                  description="A second address your wrapper answers on, which the download tool asks for each track's audio location. The standard one is 127.0.0.1:20020. Only GAMDL 3.1 to 3.5 use it. (Technically: the host and port that serve the m3u8 playlist address.)"
                  value={wrapperM3u8Ip.value}
                  onChange={(e) => wrapperM3u8Ip.set(e.target.value)}
                  placeholder="127.0.0.1:20020"
                />
                <WrapperDecryptField
                  stored={wrapperDecryptIp.value}
                  onChange={wrapperDecryptIp.set}
                  wrapperAddress={wrapperAccountUrl.value}
                  wrapperAddressName="Wrapper Account URL"
                />
              </>
            )}
            <div className="flex items-center gap-2">
              <Button
                variant="secondary"
                size="sm"
                onClick={handleTestConnection}
                disabled={testState === 'testing' || !testAddress}
              >
                {testState === 'testing' ? 'Testing…' : 'Test Connection'}
              </Button>
              {/* Fix 13 (a11y audit): plain text after a button press,
                  with nothing announcing it to a screen reader. */}
              {testState === 'success' && testResult && (
                <span role="status" className="text-xs text-status-success-text">
                  Connected ({testResult.response_time_ms}ms)
                </span>
              )}
              {testState === 'unchecked' && testResult && (
                <span role="status" className="text-xs text-status-warning-text">
                  Answered ({testResult.response_time_ms}ms), but not checked.{' '}
                  {testResult.compatibility_message}
                </span>
              )}
              {testState === 'error' && (
                <span role="alert" className="text-xs text-status-error-text">
                  {testResult?.compatibility === 'incompatible'
                    ? `Answered, but this wrapper will not work. ${testResult.compatibility_message}`
                    : testResult?.error || 'Connection failed'}
                </span>
              )}
            </div>
          </>
        )}
      </SettingsSection>

      {/* ── Unlocking Method (#1189) ──
          Apple Music tracks are copy-protected, and the download engine
          has to unlock them before it can save a file. Until GAMDL 3.9
          there was exactly one way to do that (Widevine, built in, no
          setup). GAMDL 3.9 added a second way, PlayReady, which needs a
          device file the user supplies themselves. This section only
          exists to offer that second choice -- see `showDrmBackendSection`
          above for the two conditions that control whether it renders,
          and why it deliberately stays hidden while `gamdlCapsLoading`
          is still true (a section that appears and disappears on every
          Settings visit would read as a bug). */}
      {showDrmBackendSection && (
        <SettingsSection
          title="Unlocking Method"
          description="How the download engine unlocks Apple Music's copy-protected tracks. Most people should leave this alone."
          defaultOpen={false}
        >
          {/*
            The stale-setting note (case 2 of `showDrmBackendSection`'s
            two conditions above): PlayReady is selected, but the GAMDL
            that's currently installed doesn't understand it. This is
            the one case the task brief calls out by name -- a setting
            that's switched on but invisible is worse than one that's
            visible and explained, so rather than hiding the section we
            explain exactly what's happening instead.
          */}
          {drmBackendIsStale && (
            <div className="p-3 rounded-platform-lg bg-status-warning-bg border border-status-warning">
              <p className="text-xs text-status-warning-text">
                {gamdlCaps.gamdl_v4
                  ? 'PlayReady is selected, but MeedyaDL does not use PlayReady with GAMDL 4 yet. Downloads are using the built-in Widevine unlocking instead for now.'
                  : 'PlayReady is selected, but the installed GAMDL is older than the version that understands it (3.9). Downloads are using the built-in Widevine unlocking instead for now. Upgrade GAMDL in Settings > Tools to use PlayReady again.'}
              </p>
            </div>
          )}

          <Select
            label="Unlocking Method"
            description="Widevine needs no setup and is what MeedyaDL has always used. PlayReady is a newer alternative that only works once you supply your own device file below -- MeedyaDL cannot provide one."
            options={DRM_BACKEND_OPTIONS}
            value={drmBackend.value}
            onChange={(e) => drmBackend.set(e.target.value as DrmBackend)}
            helpTopic="settings"
          />

          {drmBackend.value === 'playready' && (
            <>
              <FilePickerButton
                label="PlayReady Device File"
                description="A .prd file identifies a specific device to Apple Music so it can unlock the track for it. MeedyaDL does not provide one and cannot get one for you -- you have to supply your own. One useful fact either way: a PlayReady device is one of only two ways to download 4K music videos (the built-in Widevine method alone cannot reach 4K)."
                value={prdPath.value || null}
                onChange={(path) => prdPath.set(path || '')}
                filters={[{ name: 'PlayReady Device File', extensions: ['prd'] }]}
                placeholder="No file selected"
              />
              <Button
                variant="ghost"
                size="sm"
                disabled={!prdPath.value}
                onClick={() => prdPath.set('')}
              >
                Reset
              </Button>

              {/*
                PlayReady is chosen but no device file has been picked
                yet. MeedyaDL deliberately does not refuse to queue a
                download over this -- it just keeps using the built-in
                Widevine method until a file is set, exactly as it did
                before this setting existed. This note exists so that
                behaviour is visible rather than a silent surprise.
              */}
              {!prdPath.value && !gamdlCaps.gamdl_v4 && (
                <div className="p-3 rounded-platform-lg bg-status-warning-bg border border-status-warning">
                  <p className="text-xs text-status-warning-text">
                    No PlayReady device file chosen yet. Downloads will keep using the built-in
                    Widevine unlocking until you choose one -- this will not stop a download from
                    starting.
                  </p>
                </div>
              )}
            </>
          )}
        </SettingsSection>
      )}

      {/* ── API Credentials ── */}
      <SettingsSection
        title="API Credentials"
        description="MusicKit, AcoustID, song.link, and developer tools."
        defaultOpen={false}
      >
        {/* MusicKit */}
        <div className="space-y-3">
          <div className="flex items-center gap-2">
            <h3 className="text-sm font-medium text-content-secondary">
              MusicKit (Apple Developer)
            </h3>
            <HelpButton topic="animated-artwork" />
          </div>
          <p className="text-xs text-content-tertiary">
            Required for animated artwork, API metadata enrichment, and music video companion
            downloads. Get your credentials from an{' '}
            <TextButton
              onClick={() =>
                openExternal('https://developer.apple.com/account/resources/authkeys/list')
              }
            >
              Apple Developer account
            </TextButton>
            .
          </p>
          <Input
            label="MusicKit Team ID"
            description="Your Apple Developer Team ID (10-character alphanumeric)"
            value={musickitTeamId.value ?? ''}
            placeholder="XXXXXXXXXX"
            onChange={(e) => musickitTeamId.set(e.target.value.toUpperCase() || null)}
          />
          <Input
            label="MusicKit Key ID"
            description="The Key ID for your MusicKit private key (10-character alphanumeric)"
            value={musickitKeyId.value ?? ''}
            placeholder="XXXXXXXXXX"
            onChange={(e) => musickitKeyId.set(e.target.value.toUpperCase() || null)}
          />
          <div className="space-y-2">
            <label
              htmlFor={musicKitPrivateKeyId}
              className="block text-sm font-medium text-content-primary"
            >
              MusicKit Private Key (.p8)
            </label>
            <p className="text-xs text-content-secondary">
              {keyStored
                ? `A private key is saved in ${keyPlace(keyStore.status, platform)}. Paste a new key below to replace it.`
                : `Paste the contents of your .p8 private key file. It is saved in ${keyPlace(keyStore.status, platform)}, not in settings files.`}
            </p>
            <textarea
              id={musicKitPrivateKeyId}
              value={keyInput}
              onChange={(e) => {
                setKeyInput(e.target.value);
                setKeyStatus('idle');
              }}
              placeholder="-----BEGIN PRIVATE KEY-----&#10;…&#10;-----END PRIVATE KEY-----"
              rows={4}
              className="w-full rounded-platform border border-border bg-surface-secondary px-3 py-2 text-xs font-mono text-content-primary placeholder:text-content-tertiary focus:outline-none focus:ring-1 focus:ring-accent resize-none"
            />
            <div className="flex items-center gap-2">
              <Button
                variant="secondary"
                size="sm"
                onClick={handleSaveKey}
                disabled={!keyInput.trim() || keyStatus === 'saving'}
              >
                {keyStatus === 'saving' ? 'Saving…' : 'Save key'}
              </Button>
              {/* Fix 13 (a11y audit): same as Test Connection above. */}
              {keyStatus === 'saved' && (
                <span role="status" className="text-xs text-status-success-text">
                  Saved in {keyPlace(keyStore.status, platform)}
                </span>
              )}
              {keyStored && keyStatus === 'idle' && (
                <span className="text-xs text-status-success-text">Key saved</span>
              )}
            </div>
            {keyStatus === 'error' && fileOffer === null && (
              <InlineError
                {...explainError('MeedyaDL could not save the key. Try again.', keySaveError)}
              />
            )}
            <NoKeyringDialog
              reason={fileOffer}
              busy={savingInFile}
              error={fileSaveError}
              onSaveInFile={handleSaveInFile}
              onCancel={() => setFileOffer(null)}
            />
          </div>
          <KeyStoreSettings status={keyStore.status} onChanged={handleKeysMoved} />
          <div className="flex items-start gap-2">
            <Button
              className="shrink-0"
              variant="secondary"
              size="sm"
              onClick={handleTestCredentials}
              disabled={
                validating ||
                !musickitTeamId.value?.trim() ||
                !musickitKeyId.value?.trim() ||
                !keyStored
              }
            >
              {validating ? 'Testing…' : 'Test Credentials'}
            </Button>
            {/* The check either succeeds (its result is the backend's own
                success sentence) or throws; a failure is shown as a plain
                message with the backend's reason under "Details". It used
                to print "Error: <backend text>" in the same place, told
                apart from success only by the word it began with. */}
            {validationResult && (
              <span role="status" className="text-xs leading-relaxed pt-1 text-status-success-text">
                {validationResult}
              </span>
            )}
            {validationError !== null && (
              <InlineError
                className="pt-1"
                {...explainError(
                  'Apple Music did not accept those MusicKit details. Check the Team ID, the Key ID and the saved key, then test again.',
                  validationError
                )}
              />
            )}
          </div>
        </div>

        <div className="border-t border-border" />

        {/* AcoustID */}
        <div className="space-y-3">
          <h3 className="text-sm font-medium text-content-secondary">AcoustID</h3>
          <Input
            label={hasBuiltInKey ? 'AcoustID API Key (Optional Override)' : 'AcoustID API Key'}
            description={
              hasBuiltInKey ? (
                <>
                  A built-in API key is included with this release. You can optionally override it
                  with your own key registered at{' '}
                  <TextButton
                    onClick={(e) => {
                      e.preventDefault();
                      openExternal('https://acoustid.org/new-application');
                    }}
                  >
                    acoustid.org/new-application
                  </TextButton>
                  . Leave blank to use the built-in key.
                </>
              ) : (
                <>
                  Register a free application API key at{' '}
                  <TextButton
                    onClick={(e) => {
                      e.preventDefault();
                      openExternal('https://acoustid.org/new-application');
                    }}
                  >
                    acoustid.org/new-application
                  </TextButton>
                  . Required for AcoustID lookups.
                </>
              )
            }
            value={acoustidApiKey.value ?? ''}
            placeholder={hasBuiltInKey ? 'Using built-in key' : 'Your AcoustID application API key'}
            onChange={(e) => acoustidApiKey.set(e.target.value)}
          />
        </div>

        <div className="border-t border-border" />

        {/* song.link (Odesli) */}
        <div className="space-y-3">
          <h3 className="text-sm font-medium text-content-secondary">song.link (Odesli)</h3>
          <Input
            label="song.link Access Key"
            description={
              <>
                Needed for &quot;Look up where else each album is available&quot; in Settings &gt;
                Metadata. Odesli closed free public access to song.link in 2026 and now grant keys
                by application through their{' '}
                <TextButton
                  onClick={(e) => {
                    e.preventDefault();
                    openExternal('https://odesli.co/help');
                  }}
                >
                  help pages
                </TextButton>
                . The key is kept in your settings file, left out of exported settings, and only
                ever sent to song.link.
              </>
            }
            value={odesliApiKey.value ?? ''}
            placeholder="Paste your song.link access key"
            onChange={(e) => odesliApiKey.set(e.target.value)}
          />
        </div>

        <div className="border-t border-border" />

        {/* API Field Audit */}
        <div>
          {/* The shared disclosure button sets aria-expanded and draws the
              same chevron as every other fold-out section (it used to be a
              hand-drawn triangle character, hidden from screen readers). */}
          <DisclosureButton
            open={auditExpanded}
            className="w-auto text-sm font-medium text-content-secondary mb-2"
            onClick={() => setAuditExpanded(!auditExpanded)}
          >
            API Field Audit
          </DisclosureButton>
          <p className="text-xs text-content-tertiary leading-relaxed mb-4">
            Developer tool: fetch an album from the Apple Music API and compare its fields against
            the shared tag list. Discovers new or unknown API fields.
          </p>

          {auditExpanded && (
            <div className="space-y-4">
              <div className="flex gap-2">
                <Input
                  label=""
                  // Fix 9 (a11y audit): `label=""` is intentional here
                  // (this compact field sits inline next to the Audit
                  // button, with no room for a visible label above it)
                  // but Input only ties a <label> to the field when
                  // `label` is truthy -- an empty one meant the field
                  // had no accessible name at all, just placeholder
                  // text that disappears once something is typed.
                  aria-label="Apple Music album URL to audit"
                  value={auditUrl}
                  placeholder="https://music.apple.com/us/album/…/1234567890"
                  onChange={(e) => setAuditUrl(e.target.value)}
                  className="flex-1"
                />
                <Button
                  variant="primary"
                  className="self-end"
                  onClick={handleAudit}
                  loading={auditLoading}
                  disabled={!auditUrl.trim() || !hasMusicKitCredentials}
                >
                  {auditLoading ? 'Auditing…' : 'Audit'}
                </Button>
              </div>
              {!hasMusicKitCredentials && (
                <p className="text-sm text-status-warning-text">
                  MusicKit credentials required. Configure Team ID and Key ID above.
                </p>
              )}
              {/* Fix 13 (a11y audit): plain text/results after a button
                  press, with nothing announcing them. */}
              {auditError && (
                <p role="alert" className="text-sm text-status-error-text">
                  {auditError}
                </p>
              )}
              {auditResult && (
                <div role="status" className="space-y-3 text-sm">
                  <div className="flex gap-4 flex-wrap">
                    <span className="text-content-primary font-medium">
                      {auditResult.album_name ?? auditResult.album_id}
                    </span>
                    <span className="text-content-tertiary">{auditResult.track_count} tracks</span>
                  </div>
                  <div className="flex gap-4 flex-wrap text-sm">
                    <span className="px-2 py-0.5 rounded-platform-sm bg-green-500/20 text-green-400">
                      {auditResult.known_fields.length} known
                    </span>
                    <span className="px-2 py-0.5 rounded-platform-sm bg-amber-500/20 text-amber-400">
                      {auditResult.unknown_fields.length} unknown
                    </span>
                    <span className="px-2 py-0.5 rounded-platform-sm bg-gray-500/20 text-gray-400">
                      {auditResult.missing_fields.length} missing
                    </span>
                  </div>
                  {auditResult.unknown_fields.length > 0 && (
                    <div>
                      <h3 className="text-sm font-medium text-amber-400 mb-1">
                        Unknown Fields (not in the tag list)
                      </h3>
                      <div className="max-h-48 overflow-y-auto bg-surface-secondary rounded-platform-sm p-2 space-y-1">
                        {auditResult.unknown_fields.map((field) => (
                          <div
                            key={`${field.scope}-${field.json_path}`}
                            className="text-xs font-mono text-content-secondary"
                          >
                            <span className="text-content-tertiary">[{field.scope}]</span>{' '}
                            {field.json_path}{' '}
                            <span className="text-content-tertiary">({field.value_type})</span>
                            {field.sample_value && (
                              <span className="text-content-tertiary ml-1">
                                ={' '}
                                {field.sample_value.length > 60
                                  ? `${field.sample_value.slice(0, 60)}…`
                                  : field.sample_value}
                              </span>
                            )}
                          </div>
                        ))}
                      </div>
                    </div>
                  )}
                  {auditResult.missing_fields.length > 0 && (
                    <div>
                      <h3 className="text-sm font-medium text-gray-400 mb-1">
                        Missing Fields (in the tag list but not in API response)
                      </h3>
                      <div className="text-xs font-mono text-content-tertiary">
                        {auditResult.missing_fields.join(', ')}
                      </div>
                    </div>
                  )}
                </div>
              )}
            </div>
          )}
        </div>
      </SettingsSection>

      {/* ── Developer Tools (hidden unless dev access is active) ──── */}
      {devAccessEnabled.value && <DevToolsSection />}
    </div>
  );
}

/**
 * Notification facts for Settings > Advanced > Diagnostics (#834, reworked #1431).
 *
 * Shows the SAVED notification switch and style (what the app acts on),
 * the platform, whether this is a development build (on macOS a
 * development build's notifications appear as Terminal's, governed by
 * Terminal's notification settings), and on Windows the identity
 * notifications are filed under.
 *
 * There used to be an "OS Permission" row. It always said "granted":
 * on desktop systems the notification plugin answers that without asking
 * the system, so the row could never explain a missing notification.
 */
function NotificationDiagnosticsRow() {
  const [diag, setDiag] = useState<NotificationDiagnostics | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    (async () => {
      try {
        setDiag(await getNotificationDiagnostics());
      } catch (e) {
        setError(rawError(e));
      }
    })();
  }, []);

  if (error) {
    return (
      <InlineError
        look="box"
        message="MeedyaDL could not read how its notifications are set up. Close Settings and open it again."
        details={error}
      />
    );
  }

  if (!diag) {
    return <div className="text-xs text-content-tertiary">Loading notification diagnostics…</div>;
  }

  // Pretty-format the style key. Falls back to the raw key for unknown
  // values so a future style does not render as a blank cell.
  const styleLabels: Record<string, string> = {
    in_app_only: 'In-app only',
    native_and_in_app: 'System and in-app',
    native_only: 'System only',
  };
  const styleLabel = styleLabels[diag.notification_style] ?? diag.notification_style;
  const platformLabels: Record<string, string> = {
    macos: 'macOS',
    windows: 'Windows',
    linux: 'Linux',
  };
  const platformLabel = platformLabels[diag.platform] ?? diag.platform;

  const platformForAdvice: Platform =
    diag.platform === 'macos' || diag.platform === 'windows' ? diag.platform : 'linux';
  const whereToLook = whereToLookForNotifications(platformForAdvice, diag.development_build);

  return (
    /* `border-border-default` was never a defined colour -- Tailwind's
       generated class for the `border.DEFAULT` token has no "-default"
       suffix, it is simply `border-border`. This box had no border. */
    <div className="p-3 rounded-platform-lg bg-surface-secondary border border-border">
      <p className="text-xs font-semibold text-content-primary mb-2">
        System notification diagnostics
      </p>
      <div className="grid grid-cols-2 gap-x-4 gap-y-1 text-xs">
        <span className="text-content-tertiary">System Notifications (saved)</span>
        <span className="text-content-primary">
          {diag.desktop_notifications_enabled ? 'On' : 'Off'}
        </span>
        <span className="text-content-tertiary">Notification Style (saved)</span>
        <span className="text-content-primary">{styleLabel}</span>
        <span className="text-content-tertiary">Platform</span>
        <span className="text-content-primary">{platformLabel}</span>
        <span className="text-content-tertiary">Development build</span>
        <span className="text-content-primary">{diag.development_build ? 'Yes' : 'No'}</span>
        {diag.platform === 'windows' && (
          <>
            <span className="text-content-tertiary">App identity</span>
            <span className="text-content-primary break-all">
              {diag.app_identity_in_use
                ? diag.app_identity
                : 'Not used: this copy runs from a build folder, so Windows lists its notifications under PowerShell'}
            </span>
          </>
        )}
      </div>
      <p className="text-xs text-content-tertiary mt-2">
        {whereToLook} Use <strong>Send Test Notification</strong> in Settings &gt; General &gt;
        Notifications to try it.
      </p>
    </div>
  );
}

const AUDIO_CHECK_OPTIONS = [
  { value: 'full', label: 'Full check: play the sound all the way through (recommended)' },
  { value: 'quick', label: 'Quick check: structure and length only' },
  { value: 'off', label: 'Off' },
];

const VIDEO_CHECK_OPTIONS = [
  { value: 'quick', label: 'Quick check: structure, tracks and length (recommended)' },
  { value: 'full', label: 'Full check: decode the whole picture (slow)' },
  { value: 'off', label: 'Off' },
];

const VIDEO_SOUND_CHECK_OPTIONS = [
  { value: 'full', label: 'Full check: play the sound all the way through (recommended)' },
  { value: 'quick', label: 'Quick check' },
  { value: 'off', label: 'Off' },
];

/** How deeply new files are checked after a download (#1508). */
function CheckingFilesSection() {
  const depths = useSettingsField('download_check_depths');
  const repair = useSettingsField('repair_damaged_downloads');
  const { audio, video, sound_in_video: soundInVideo } = depths.value;
  const lowered = audio !== 'full' || video === 'off' || soundInVideo !== 'full';
  const set = (part: keyof CheckDepths) => (e: { target: { value: string } }) =>
    depths.set({ ...depths.value, [part]: e.target.value as CheckDepth });

  return (
    <SettingsSection
      title="Checking Downloaded Files"
      description="After a download, MeedyaDL checks each new song and music video, and repairs a damaged one by itself. Anything below the recommended level counts as not fully checked."
    >
      <Toggle
        label="Repair Damaged Downloads Automatically"
        description="On: a song or music video that fails its check is downloaded again, checked, and put in the damaged file's place, even when Overwrite Existing Files is off. Off: it is kept as it is and listed in a warning."
        checked={repair.value}
        onChange={repair.set}
      />
      <Select
        label="Songs and Other Audio"
        options={AUDIO_CHECK_OPTIONS}
        value={audio}
        onChange={set('audio')}
      />
      <Select
        label="Music Video Pictures"
        options={VIDEO_CHECK_OPTIONS}
        value={video}
        onChange={set('video')}
      />
      <Select
        label="Sound in Music Videos"
        options={VIDEO_SOUND_CHECK_OPTIONS}
        value={soundInVideo}
        onChange={set('sound_in_video')}
      />
      {lowered && (
        <p className="text-xs text-status-warning-text" role="status">
          Below the recommended level: new files will be marked not fully checked.
        </p>
      )}
    </SettingsSection>
  );
}

/**
 * Output-directory integrity scan (#537 chunk B).
 *
 * Renders a "Run Integrity Scan" button + on-demand results panel.
 * Detects historic damage from pre-v1.6 broken builds:
 *   - Empty-tag filenames (`-.mp4`, `-.jpg`)
 *   - `[Unknown]/` folder segments
 *   - Zero-byte fixed-name covers (`FrontCover.mp4` etc.)
 *
 * Read-only — does NOT modify or remove anything. Users with
 * detected issues can use the listed paths to manually inspect /
 * delete affected files; a future commit lands the quarantine
 * action that moves them to `_quarantine_<DATE>/`.
 *
 * Lives in Settings → Advanced → Diagnostics because it's a
 * support-grade diagnostic — pre-v1.6 users may not even know
 * they have damaged files until they run this scan.
 */
function IntegrityScanSection() {
  const [report, setReport] = useState<IntegrityScanReport | null>(null);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const addToast = useUiStore((s) => s.addToast);

  const handleRun = async () => {
    setRunning(true);
    setError(null);
    setReport(null);
    try {
      const r = await runIntegrityScan();
      setReport(r);
      // Brief toast so the user notices a "no issues found" result
      // even if they navigate away from this panel — the result row
      // below is the persistent surface, the toast is just a nudge.
      if (r.issues.length === 0) {
        addToast(`Integrity scan: ${r.files_walked} file(s) walked, no issues found.`, 'success');
      } else {
        addToast(
          `Integrity scan found ${r.issues.length} issue(s). See Diagnostics for details.`,
          'warning'
        );
      }
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setError(msg);
      showError(
        'MeedyaDL could not finish checking your downloaded files. Try again; the details say what stopped it.',
        e
      );
    } finally {
      setRunning(false);
    }
  };

  return (
    /* `border-border-default` was never a defined colour -- Tailwind's
       generated class for the `border.DEFAULT` token has no "-default"
       suffix, it is simply `border-border`. This box had no border. */
    <div className="p-3 rounded-platform-lg bg-surface-secondary border border-border">
      <div className="flex items-center justify-between mb-2">
        <p className="text-xs font-semibold text-content-primary">Integrity Scan</p>
        <Button variant="secondary" size="sm" onClick={handleRun} disabled={running}>
          {running ? 'Scanning…' : 'Run Integrity Scan'}
        </Button>
      </div>
      <p className="text-xs text-content-tertiary mb-2">
        Looks through your output folder for damage left by older versions of MeedyaDL — empty-tag
        filenames (<code>-.mp4</code>),
        <code>[Unknown]/</code> folder segments, and zero-byte cover files.{' '}
        <strong>Read-only</strong>: it reports what it finds and changes nothing.
      </p>
      {error && (
        <InlineError
          message="MeedyaDL could not finish checking your downloaded files. Try again; the details say what stopped it."
          details={error}
          className="mb-2"
        />
      )}
      {report && (
        <div className="mt-2">
          <p className="text-xs text-content-tertiary mb-1">
            Scanned: <code>{report.scanned_path}</code> — {report.files_walked} file(s) walked.
          </p>
          {report.issues.length === 0 ? (
            <p className="text-xs text-status-success-text">
              ✓ No issues found — your library is clean.
            </p>
          ) : (
            <>
              <p className="text-xs font-semibold text-status-warning-text mb-1">
                {report.issues.length} issue(s) found:
              </p>
              <div className="max-h-48 overflow-y-auto border border-border rounded-platform-sm p-2 bg-surface-primary">
                {report.issues.map((issue, idx) => (
                  <div key={idx} className="text-xs font-mono text-content-primary py-0.5">
                    <span
                      className={
                        issue.kind === 'zero_byte_cover'
                          ? 'text-status-warning-text'
                          : 'text-status-error-text'
                      }
                    >
                      [{issue.kind === 'zero_byte_cover' ? 'zero-byte cover' : 'degenerate name'}]
                    </span>{' '}
                    {issue.path}
                  </div>
                ))}
              </div>
            </>
          )}
        </div>
      )}
    </div>
  );
}

/**
 * DevToolsSection -- Internal developer tools panel.
 *
 * Only rendered when `dev_access_enabled` is true (activated via Konami code).
 * Shows token status, web player token management, and a deactivate button.
 * The GAMDL log-level dropdown changes the page's copy of the settings
 * (through `useSettingsField`) and is written to disk when the person saves.
 * The Clear button removes the saved web player token straight
 * away, and Deactivate turns developer access off and saves that straight
 * away. The MusicKit fields are only read here.
 */
function DevToolsSection() {
  // Per-field bindings for the two MusicKit fields read by this
  // section.
  const musickitTeamId = useSettingsField('musickit_team_id');
  const musickitKeyId = useSettingsField('musickit_key_id');
  // GAMDL --log-level binding (#768). Lives in Dev Tools only; default
  // INFO matches GAMDL's compiled-in level so this is a no-op for
  // every user who never opens this panel.
  const gamdlLogLevel = useSettingsField('gamdl_log_level');
  // Deactivating writes only `dev_access_enabled = false` to disk, so only
  // that one field is updated here (`syncSaved`). Reloading every setting
  // from disk, as this used to do, threw away any unsaved change made
  // anywhere on the Settings screen (#1439).
  const syncSaved = useSettingsStore((s) => s.syncSaved);

  const [webplayerStatus, setWebplayerStatus] = useState<boolean | null>(null);

  // Check token status on mount. (A build-time embedded token used to be a
  // second tier checked here; it was removed on 2026-07-19, issue #1034 —
  // there is no longer anything to check.)
  useEffect(() => {
    hasWebplayerToken()
      .then(setWebplayerStatus)
      .catch(() => setWebplayerStatus(false));
  }, []);

  const hasUserCreds = !!musickitTeamId.value?.trim() && !!musickitKeyId.value?.trim();

  const handleClearWebplayerToken = async () => {
    // The backend refuses when it cannot tell that the key is gone, and says
    // why; the tick stays in that case.
    try {
      await clearWebplayerToken();
      setWebplayerStatus(false);
    } catch (err) {
      showBackendError('MeedyaDL could not remove the saved key. Try again.', err);
    }
  };

  const handleDeactivate = async () => {
    // A failure (the saved marker or the setting could not be changed) is
    // shown to the person, in the backend's own words when they are plain,
    // and the page's copy is left as it is (#1439).
    try {
      await deactivateDevAccess();
      syncSaved({ dev_access_enabled: false });
    } catch (err) {
      showBackendError(
        'MeedyaDL could not turn off developer access. Try again; if it keeps happening, restart MeedyaDL.',
        err
      );
    }
  };

  return (
    <SettingsSection
      title="Developer Tools"
      description="Checks and sign-in keys used when developing MeedyaDL."
    >
      <div className="space-y-4">
        {/* Token resolution hierarchy status */}
        <div>
          <h3 className="text-sm font-medium mb-2">MusicKit Token Resolution</h3>
          <div className="space-y-1 text-xs">
            <div className="flex items-center gap-2">
              <span className={hasUserCreds ? 'text-green-500' : 'text-gray-400'}>
                {hasUserCreds ? '\u2713' : '\u2717'}
              </span>
              <span>Priority 1: User credentials (Team ID + Key ID + .p8)</span>
            </div>
            <div className="flex items-center gap-2">
              <span className={webplayerStatus ? 'text-green-500' : 'text-gray-400'}>
                {webplayerStatus ? '\u2713' : '\u2717'}
              </span>
              <span>Priority 2: Web session token</span>
              {webplayerStatus && (
                <TextButton
                  tone="danger"
                  size="xs"
                  className="ml-2"
                  onClick={handleClearWebplayerToken}
                >
                  Clear
                </TextButton>
              )}
            </div>
          </div>
        </div>

        {/*
          GAMDL --log-level dropdown (#768). GAMDL accepts
          DEBUG / INFO / WARNING / ERROR on every release in our
          support window, so no version gate is needed. Flipping to
          DEBUG surfaces v3.5.2+ structlog diagnostics (e.g.
          `m3u8_master_url=...`) that are otherwise invisible to
          MeedyaDL because GAMDL's default level is INFO.

          Activity-log noise consideration: at DEBUG GAMDL emits
          ~10x more lines per track. Users debugging a specific
          issue will want this; everyone else should leave it on
          INFO. Hence its placement in Dev Tools rather than the
          user-facing Settings tabs.
        */}
        <div>
          <h3 className="text-sm font-medium mb-2">GAMDL log level</h3>
          <Select
            options={[
              { value: 'DEBUG', label: 'DEBUG — verbose (HTTP, decryption, m3u8 URLs)' },
              { value: 'INFO', label: 'INFO — recommended (track names, progress)' },
              { value: 'WARNING', label: 'WARNING — warnings + errors only' },
              { value: 'ERROR', label: 'ERROR — fatal errors only' },
            ]}
            value={gamdlLogLevel.value}
            onChange={(e) => gamdlLogLevel.set(e.target.value as LogLevel)}
            aria-label="GAMDL subprocess log level"
          />
          <p className="text-xs text-content-secondary mt-1">
            Emits <code>--log-level</code> to the gamdl subprocess. Default
            <code> INFO</code> matches gamdl's compiled-in default. Switch to
            <code> DEBUG</code> when filing upstream bug reports — it surfaces v3.5.2+ structlog
            lines (e.g. <code>m3u8_master_url=</code>) that are otherwise hidden, at the cost of
            ~10× more activity-log output per track.
          </p>
        </div>

        {/* Deactivate */}
        <Button variant="danger" size="xs" onClick={handleDeactivate}>
          Deactivate Developer Access
        </Button>
      </div>
    </SettingsSection>
  );
}

/**
 * Diagnostic bundle section (#572 Phase 1 MVP).
 *
 * Renders a "Generate Diagnostic Bundle" button. On click, captures
 * the last 200 activity-log entries + the component versions + the
 * user's free-text summary, composes a redacted Markdown bundle on
 * the backend, and opens a review modal where the user can:
 *
 *   - Read the full bundle before sharing it.
 *   - Copy the Markdown to clipboard for inclusion in an existing
 *     thread.
 *   - Click "Open GitHub Issue" to pop the system browser to a
 *     pre-filled new-issue form. User reviews + clicks GitHub's
 *     own Submit button — never auto-submitted from MeedyaDL.
 *
 * Privacy: the backend redacts credential fields, username paths,
 * and never reads file contents. The review modal is the user's
 * second-chance veto.
 */
function DiagnosticBundleSection() {
  const addToast = useUiStore((s) => s.addToast);
  const recentEntries = useActivityStore((s) => s.entries);
  const [summary, setSummary] = useState('');
  const [bundle, setBundle] = useState<DiagnosticBundle | null>(null);
  const [busy, setBusy] = useState(false);

  const handleGenerate = async () => {
    setBusy(true);
    try {
      // Pull the last 200 entries — caps bundle size at ~50 KB
      // typical, well below the GitHub issue body limit.
      const slice = recentEntries
        .slice(-200)
        .map((e) => `${e.timestamp} [${e.download_id}] [${e.stream}] ${e.line}`);
      const versions = await getComponentVersions().catch(() => []);
      const result = await buildDiagnosticBundle({
        activity_log_lines: slice,
        component_versions: versions.map((v) => ({
          name: v.name,
          version: v.version ?? 'unknown',
        })),
        user_summary: summary.trim() || null,
      });
      setBundle(result);
    } catch (e) {
      showError(
        'MeedyaDL could not put the diagnostic report together. Try again; if it keeps happening, restart MeedyaDL.',
        e
      );
    } finally {
      setBusy(false);
    }
  };

  const handleCopy = async () => {
    if (!bundle) return;
    try {
      await navigator.clipboard.writeText(bundle.markdown_body);
      addToast('Bundle copied to clipboard.', 'success');
    } catch (e) {
      showError(
        'MeedyaDL could not copy the report. Select the report text and copy it with Cmd/Ctrl+C instead.',
        e
      );
    }
  };

  const handleOpenIssue = async () => {
    if (!bundle) return;
    try {
      const { open } = await import('@tauri-apps/plugin-shell');
      await open(bundle.github_issue_url);
    } catch (e) {
      showError(
        'MeedyaDL could not open your web browser. Copy the report instead, and paste it into a new issue on GitHub yourself.',
        e
      );
    }
  };

  return (
    <div className="pt-2 border-t border-border-light mt-2">
      <h3 className="text-sm font-medium text-content-primary mb-1">Diagnostic Bundle</h3>
      <p className="text-xs text-content-secondary mb-2">
        Captures the last 200 activity-log entries, component versions, a redacted settings
        snapshot, and your output-directory tree into a Markdown bundle suitable for pasting into a
        GitHub issue. Credentials, file contents, and saved keys are never included. Username paths
        are redacted to <code>/Users/{'{user}'}</code>.
      </p>
      <Input
        value={summary}
        onChange={(e) => setSummary(e.target.value)}
        placeholder="Optional: short summary (e.g. 'MV download fails for AnneMarie album')"
        aria-label="Diagnostic bundle summary"
      />
      <div className="mt-2">
        <Button
          variant="secondary"
          size="sm"
          loading={busy}
          disabled={busy}
          onClick={handleGenerate}
        >
          Generate Diagnostic Bundle
        </Button>
      </div>

      {/* a11y audit Fix 2: same defect and same fix as the ToolsTab
          restore-snapshot dialog -- a hand-built `role="dialog"` div
          with no accessible name, no focus management, no Tab trap and
          no Escape. Moved onto the shared `<Modal>`. Its own header
          "X" close button and Escape handling replace the previous
          "Close" ghost button. The title's byte-count is derived once
          from `bundle` inside the JSX below rather than needing
          `bundle` to already be non-null at the call site, since
          `Modal`'s `title` prop must be computed before the open check. */}
      <Modal
        open={bundle !== null}
        onClose={() => setBundle(null)}
        title={
          bundle
            ? `Review diagnostic bundle (${Math.round(bundle.size_bytes / 1024)} KB)`
            : 'Review diagnostic bundle'
        }
        maxWidth="max-w-3xl"
      >
        {bundle && (
          <>
            <p className="text-xs text-content-secondary mb-3">
              Review the contents below before sharing. Click <strong>Open GitHub Issue</strong> to
              pop the new-issue form in your browser — MeedyaDL never auto-submits.
            </p>
            <pre className="text-xs bg-surface-elevated border border-border-light rounded-platform p-3 overflow-auto max-h-[55vh] whitespace-pre-wrap break-all">
              {bundle.markdown_body}
            </pre>
            <div className="flex justify-end gap-2 mt-3">
              <Button variant="ghost" size="sm" onClick={handleCopy}>
                Copy to clipboard
              </Button>
              <Button variant="primary" size="sm" onClick={handleOpenIssue}>
                Open GitHub Issue
              </Button>
            </div>
          </>
        )}
      </Modal>
    </div>
  );
}

/**
 * WrapperSignInSection -- "Sign in to wrapper" button + status line
 * for the wrapper-v2 layout (#1029).
 *
 * wrapper-v2 is a self-authenticating daemon: it runs Apple's own
 * sign-in flow and persists its own session, so MeedyaDL never
 * stores an Apple ID or password itself. This section surfaces a
 * lightweight "Signed in / Not signed in / Wrapper unreachable"
 * readout (queried via `wrapper_auth_status`) and opens
 * {@link WrapperSignInModal} for the interactive flow.
 *
 * The status is refreshed on mount and after every sign-in / sign-out
 * so the readout never goes stale without a manual page reload.
 */
function WrapperSignInSection({ era }: { era: GamdlCapabilities['wrapper_era'] }) {
  const addToast = useUiStore((s) => s.addToast);

  /** 'checking' while the initial/refresh probe is in flight. */
  const [status, setStatus] = useState<
    'checking' | 'authenticated' | 'not_signed_in' | 'unreachable' | 'busy' | 'awaiting_code'
  >('checking');
  const [modalOpen, setModalOpen] = useState(false);
  /** True when the box was opened to answer a sign-in that is already waiting. */
  const [codeOnly, setCodeOnly] = useState(false);
  const [signingOut, setSigningOut] = useState(false);

  /**
   * Re-queries `wrapper_auth_status`. The command REJECTS when the
   * daemon is unreachable (rather than resolving with a status
   * string), so that path is distinguished from every other
   * non-`authenticated` state via the catch branch.
   */
  const refreshStatus = useCallback(async () => {
    setStatus('checking');
    try {
      const state = await wrapperAuthStatus();
      setStatus(
        state === 'authenticated'
          ? 'authenticated'
          : state === 'busy'
            ? 'busy'
            : state === 'awaiting_code'
              ? 'awaiting_code'
              : 'not_signed_in'
      );
    } catch {
      setStatus('unreachable');
    }
  }, []);

  useEffect(() => {
    refreshStatus();
  }, [refreshStatus]);

  const handleSignOut = async () => {
    setSigningOut(true);
    try {
      await wrapperSignOut();
      // Only the newest wrapper is asked to restore its saved sign-in before
      // a download; older ones restore only when they restart.
      addToast(
        era === 'v2_session'
          ? 'Signed out of the wrapper. It keeps the sign-in it saved, so it may sign itself back in at the next download.'
          : 'Signed out of the wrapper.',
        'success'
      );
    } catch (err) {
      showError(
        'MeedyaDL could not sign out of the wrapper. Check that the wrapper is running, then try again.',
        err
      );
    } finally {
      setSigningOut(false);
      refreshStatus();
    }
  };

  const handleCancelWaiting = async () => {
    try {
      await wrapperCancel2fa();
    } catch (err) {
      showError(
        'MeedyaDL could not cancel the waiting sign-in. Check that the wrapper is running, then try again.',
        err
      );
    } finally {
      refreshStatus();
    }
  };

  const statusLabel =
    status === 'checking'
      ? 'Checking…'
      : status === 'authenticated'
        ? 'Signed in'
        : status === 'unreachable'
          ? 'Wrapper unreachable'
          : status === 'busy'
            ? 'Wrapper busy (a download may be using it)'
            : status === 'awaiting_code'
              ? 'Waiting for a verification code'
              : era === 'v2_session'
                ? 'Not signed in right now. If the wrapper saved a sign-in, it may use it at the next download.'
                : 'Not signed in';

  const statusClass =
    status === 'authenticated'
      ? 'text-status-success-text'
      : status === 'unreachable'
        ? 'text-status-error-text'
        : 'text-content-tertiary';

  return (
    <div className="flex items-center gap-2 flex-wrap">
      {status === 'awaiting_code' ? (
        <>
          <Button
            variant="secondary"
            size="sm"
            onClick={() => {
              setCodeOnly(true);
              setModalOpen(true);
            }}
          >
            Enter code
          </Button>
          <Button variant="ghost" size="sm" onClick={handleCancelWaiting}>
            Cancel sign-in
          </Button>
        </>
      ) : (
        <Button
          variant="secondary"
          size="sm"
          onClick={() => {
            setCodeOnly(false);
            setModalOpen(true);
          }}
        >
          Sign in to wrapper
        </Button>
      )}
      <span className={`text-xs ${statusClass}`}>{statusLabel}</span>
      {status === 'authenticated' && (
        <Button variant="ghost" size="sm" onClick={handleSignOut} disabled={signingOut}>
          {signingOut ? 'Signing out…' : 'Sign out'}
        </Button>
      )}
      <WrapperSignInModal
        era={era}
        open={modalOpen}
        startAtCode={codeOnly}
        onClose={(pendingCancel) => {
          setModalOpen(false);
          // Wait for a cancel that is on its way, so the status line is read
          // after the wrapper has stopped waiting, not before.
          void Promise.resolve(pendingCancel).finally(() => refreshStatus());
        }}
        onSignedIn={refreshStatus}
      />
    </div>
  );
}

/**
 * WrapperSignInModal -- interactive wrapper-v2 Apple ID sign-in dialog (#1029).
 *
 * Two-step flow mirroring Apple's own sign-in:
 *   1. Apple ID (email) + app-specific password -- submitted via
 *      `wrapper_sign_in`.
 *   2. If Apple demands two-factor authentication (`status ===
 *      'awaiting_2fa'`), a 6-digit code -- submitted via
 *      `wrapper_submit_2fa`.
 *
 * Credential hygiene: `password` and `code` live ONLY in this
 * component's local `useState` -- never written to `AppSettings`,
 * the Zustand store, or disk. `handleClose` clears every field
 * (including on success) so nothing survives a re-open.
 */
interface WrapperSignInModalProps {
  /** Controls visibility of the modal. */
  open: boolean;
  /** Open straight at the verification-code step (a sign-in is already waiting for its code). */
  startAtCode?: boolean;
  /** Which wrapper era is in use; only the newest one can cancel a waiting sign-in. */
  era: GamdlCapabilities['wrapper_era'];
  /**
   * Invoked when the modal should close (Cancel, Escape, backdrop, X, or success).
   * When closing also cancels a sign-in that is waiting for its code, the cancel
   * request is passed so the caller can refresh its status after it finishes.
   */
  onClose: (pendingCancel?: Promise<unknown>) => void;
  /** Invoked after a successful sign-in so the parent can refresh its status line. */
  onSignedIn: () => void;
}

/**
 * The sign-in dialog itself. Renders a `Modal` with either the Apple ID
 * form or the two-factor code form, depending on `step`. Calls `onSignedIn`
 * and then `onClose` after a successful sign-in; see the file-level comment
 * above for how credentials are kept out of storage.
 */
function WrapperSignInModal({
  open,
  startAtCode = false,
  era,
  onClose,
  onSignedIn,
}: WrapperSignInModalProps) {
  const addToast = useUiStore((s) => s.addToast);

  /** Which half of the two-step flow is showing. */
  const [step, setStep] = useState<'credentials' | 'awaiting_2fa'>('credentials');
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [code, setCode] = useState('');
  /** Instructional text shown on the 2FA step (echoes the daemon's `message`). */
  const [infoMessage, setInfoMessage] = useState<string | null>(null);
  /** Inline failure text -- from a `failed`/`error` result OR a thrown/rejected call. */
  const [errorMessage, setErrorMessage] = useState<{
    message: string;
    details: string | null;
  } | null>(null);
  /** True while a sign-in or 2FA request is in flight; disables the submit button. */
  const [submitting, setSubmitting] = useState(false);

  /** The step as of the latest render, for the unmount clean-up below. */
  const stepRef = useRef(step);
  stepRef.current = step;
  /**
   * True once the box was closed. A sign-in request that is still on its
   * way when the box closes can come back asking for a code nobody can
   * type any more; then the wrapper must be told to stop waiting.
   */
  const closedRef = useRef(false);
  useEffect(() => {
    if (open) {
      closedRef.current = false;
      if (startAtCode) {
        setStep('awaiting_2fa');
        setCode('');
        setInfoMessage('Enter the 6-digit verification code sent to your trusted device.');
      }
    }
  }, [open, startAtCode]);

  /** Leaving Settings while the wrapper waits for a code cancels the wait. */
  useEffect(() => {
    return () => {
      // A sign-in request still on its way when Settings is left would
      // otherwise come back asking for a code nobody can type.
      closedRef.current = true;
      if (stepRef.current === 'awaiting_2fa') {
        void wrapperCancel2fa().catch(() => undefined);
      }
    };
  }, []);

  /** Opens a URL in the system default browser (same pattern used elsewhere in this file). */
  const openExternal = useCallback(async (url: string) => {
    const { open: openShell } = await import('@tauri-apps/plugin-shell');
    await openShell(url);
  }, []);

  /**
   * Resets ALL local state -- crucially `password` and `code` -- and
   * notifies the parent to hide the modal. Used for every close path:
   * the header's X, Escape, backdrop click, the Cancel button, and a
   * successful sign-in.
   */
  const handleClose = useCallback(() => {
    // Closing while the wrapper waits for a code tells it to stop waiting
    // (newer wrapper only; older ones ignore it). Failure is not worth showing.
    const pendingCancel =
      step === 'awaiting_2fa' ? wrapperCancel2fa().catch(() => undefined) : undefined;
    closedRef.current = true;
    setStep('credentials');
    setUsername('');
    setPassword('');
    setCode('');
    setInfoMessage(null);
    setErrorMessage(null);
    setSubmitting(false);
    onClose(pendingCancel);
  }, [onClose, step]);

  /** Applies a `WrapperV2LoginResult` from either the sign-in or the 2FA step. */
  const handleResult = (result: WrapperV2LoginResult) => {
    if (result.status === 'authenticated') {
      addToast('Signed in to wrapper.', 'success');
      onSignedIn();
      handleClose();
      return;
    }
    if (result.status === 'awaiting_2fa') {
      if (closedRef.current) {
        // The box was closed while this request was on its way.
        void wrapperCancel2fa().catch(() => undefined);
        return;
      }
      setStep('awaiting_2fa');
      setCode('');
      setErrorMessage(null);
      setInfoMessage(
        result.message ?? 'Enter the 6-digit verification code sent to your trusted device.'
      );
      return;
    }
    // 'failed' | 'error' -- stay open, show the daemon's message inline
    // (its own words when they are a plain sentence; see explainError).
    setInfoMessage(null);
    setErrorMessage(
      result.message
        ? explainError(WRAPPER_SIGN_IN_FAILED, result.message)
        : {
            message:
              'Apple did not accept that sign-in. Check your Apple ID and password, then try again.',
            details: null,
          }
    );
  };

  const handleCredentialsSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!username.trim() || !password) return;
    closedRef.current = false;
    setSubmitting(true);
    setErrorMessage(null);
    try {
      const result = await wrapperSignIn(username.trim(), password);
      handleResult(result);
    } catch (err) {
      // Thrown/rejected call -- e.g. rate-limit Err(String) or the
      // daemon being unreachable. Shown inline: the backend's words when
      // they are a plain sentence, otherwise a plain message with the
      // technical text folded under "Details".
      setErrorMessage(explainError(WRAPPER_SIGN_IN_FAILED, err));
    } finally {
      setSubmitting(false);
    }
  };

  const handle2faSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!code.trim()) return;
    setSubmitting(true);
    setErrorMessage(null);
    try {
      const result = await wrapperSubmit2fa(code.trim());
      handleResult(result);
    } catch (err) {
      setErrorMessage(explainError(WRAPPER_SIGN_IN_FAILED, err));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Modal open={open} onClose={handleClose} title="Sign in to wrapper">
      {step === 'credentials' ? (
        <form className="space-y-3" onSubmit={handleCredentialsSubmit}>
          <p className="text-xs text-content-secondary">
            wrapper-v2 runs Apple&apos;s own sign-in flow. Your password is sent only to your
            locally-running wrapper daemon and is never saved by MeedyaDL.
          </p>
          <Input
            label="Apple ID"
            type="email"
            autoComplete="username"
            value={username}
            onChange={(e) => setUsername(e.target.value)}
            placeholder="Your Apple Account email address"
            required
          />
          <div>
            <Input
              label="App-Specific Password"
              type="password"
              autoComplete="off"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              placeholder="xxxx-xxxx-xxxx-xxxx"
              required
            />
            <p className="text-xs text-content-tertiary mt-1">
              An app-specific password is strongly recommended over your main Apple ID password.
              Create one at{' '}
              <TextButton onClick={() => openExternal('https://appleid.apple.com/account/manage')}>
                appleid.apple.com
              </TextButton>{' '}
              under Sign-In and Security &gt; App-Specific Passwords.
            </p>
          </div>
          {errorMessage && <InlineError {...errorMessage} />}
          <div className="flex justify-end gap-2 pt-1">
            <Button variant="ghost" size="sm" type="button" onClick={handleClose}>
              Cancel
            </Button>
            <Button
              variant="primary"
              size="sm"
              type="submit"
              loading={submitting}
              disabled={submitting || !username.trim() || !password}
            >
              Sign In
            </Button>
          </div>
        </form>
      ) : (
        <form className="space-y-3" onSubmit={handle2faSubmit}>
          <p className="text-xs text-content-secondary">
            {infoMessage ?? 'Enter the 6-digit verification code sent to your trusted device.'}
          </p>
          <Input
            label="Verification Code"
            type="text"
            inputMode="numeric"
            autoComplete="one-time-code"
            maxLength={6}
            value={code}
            onChange={(e) => setCode(e.target.value.replace(/\D/g, ''))}
            placeholder="123456"
            required
          />
          {era === 'v2_session' && (
            <p className="text-xs text-content-tertiary">
              Closing this box cancels the sign-in that is waiting for the code.
            </p>
          )}
          {errorMessage && <InlineError {...errorMessage} />}
          <div className="flex justify-end gap-2 pt-1">
            <Button variant="ghost" size="sm" type="button" onClick={handleClose}>
              Cancel
            </Button>
            <Button
              variant="primary"
              size="sm"
              type="submit"
              loading={submitting}
              disabled={submitting || code.trim().length !== 6}
            >
              Verify
            </Button>
          </div>
        </form>
      )}
    </Modal>
  );
}

/**
 * Says which wrapper versions go with the installed GAMDL, in plain words.
 * Shown for the newer wrapper (GAMDL 3.6 and later). GAMDL 3.8.2 to 4.1.1
 * check the version themselves and refuse any other; 4.1.2 and later take
 * any finished 1.x release; GAMDL 3.6 to 3.8.1 do not check, so the wording
 * there is only a recommendation. Renders nothing when the version is not
 * known yet.
 */
function WrapperVersionNote({
  era,
  requiredVersion,
  acceptsNewer1x,
}: {
  era: WrapperEraName | null;
  requiredVersion: string | null;
  acceptsNewer1x: boolean;
}) {
  if (!era || era === 'v1' || !requiredVersion) return null;
  let text = `Your GAMDL version works only with Wrapper v2 ${requiredVersion}. A wrapper with a different version will be refused.`;
  if (era === 'v2_http') {
    text = `Your GAMDL version is meant for Wrapper v2 ${requiredVersion}.`;
  } else if (acceptsNewer1x) {
    text = `Your GAMDL works with Wrapper v2 ${requiredVersion} or any newer 1.x release. Wrapper 2.0 and test releases will be refused.`;
  }
  return (
    <p className="text-xs text-content-tertiary" data-testid="wrapper-version-note">
      {text}
    </p>
  );
}

/**
 * Inline security hint shown below the Wrapper URL input when the
 * user has configured a non-loopback host (#891 follow-up).
 *
 * Wrapper-v2 has no network-layer authentication — any client that
 * can reach its HTTP port can use it for FairPlay decryption. The
 * hint's tone scales with the trust level of the configured host:
 *
 * - **`public`** — red error-ish styling. Pointing the wrapper at a
 *   public IP / a non-`.local` DNS name is almost always a misconfig
 *   (the user probably meant a LAN address).
 * - **`private`** / **`hostname`** — amber note. LAN deployment is a
 *   legitimate use case (Pi / NAS / home server) but the user should
 *   know there's no auth, so any LAN device can use their wrapper.
 *
 * Renders nothing for `loopback` and `invalid` — those cases are
 * handled by `shouldShowSecurityHint` returning `false`.
 */
function WrapperUrlSecurityHint({
  kind,
  era,
}: {
  kind: WrapperUrlClass;
  era?: WrapperEraName | null;
}) {
  const isPublic = kind === 'public';
  const wrapperClasses = isPublic
    ? 'mt-2 p-3 rounded-platform border border-status-error/40 bg-status-error/5 text-xs text-status-error-text'
    : 'mt-2 p-3 rounded-platform border border-status-warning/40 bg-status-warning/5 text-xs text-content-secondary';

  // Fix 7 (a11y audit): the leading glyph used to be baked straight
  // into the sentence string, so a screen reader read "warning" or
  // "information" out loud before every hint -- split out here so the
  // glyph can be marked aria-hidden while the words stay exactly as
  // visible.
  const leadIcon = isPublic ? '⚠' : 'ℹ';
  const leadText = isPublic
    ? 'This wrapper URL points at a public address.'
    : kind === 'private'
      ? 'Wrapper is on your LAN (private IP range).'
      : 'Wrapper URL uses a DNS name — could be LAN or internet.';

  const newWrapper = era === 'v2_session';
  const body = newWrapper
    ? isPublic
      ? 'Anyone who can reach this address can use the Apple Music account the wrapper is signed in to. Did you mean a LAN address (e.g. http://192.168.x.x)?'
      : 'Anyone who can reach this address can use the Apple Music account the wrapper is signed in to. This is fine on a trusted home network; be cautious on shared networks (coffee shop, dorm, work). See Help → Wrapper for mitigations.'
    : isPublic
      ? 'Wrapper-v2 has no network-layer authentication, so exposing it on a public IP makes your Apple Music account usable by anyone who can reach the URL. Did you mean a LAN address (e.g. http://192.168.x.x)?'
      : 'Wrapper-v2 has no network-layer authentication, so every device on the same network can use it for FairPlay decryption against your Apple Music account. This is fine on a trusted home network; be cautious on shared networks (coffee shop, dorm, work). See Help → Wrapper for mitigations.';

  return (
    <div className={wrapperClasses} role="note">
      <div className="font-medium mb-1">
        <span aria-hidden="true">{leadIcon}</span> {leadText}
      </div>
      <div>{body}</div>
    </div>
  );
}
