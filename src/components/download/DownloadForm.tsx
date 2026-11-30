// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file Download form component.
 *
 * Provides the URL input field with real-time Apple Music URL validation,
 * a content-type detection badge, and an "Add to Queue" button. An
 * expandable "Quality Overrides" panel allows users to override the
 * global audio codec and video resolution settings on a per-download basis.
 *
 * ## Data flow
 *
 * 1. User types (or pastes) a URL into the input field.
 * 2. `setUrlInput(url)` is called on every keystroke, which:
 *    a. Stores the raw URL string in `downloadStore.urlInput`.
 *    b. Runs `parseAppleMusicUrl(url)` (from `@/lib/url-parser.ts`) to
 *       validate the URL format and detect the content type (song, album,
 *       playlist, music-video, artist, or unknown).
 *    c. Updates `downloadStore.urlIsValid` and `downloadStore.urlContentType`.
 * 3. When the URL is valid, a coloured badge appears inside the input
 *    showing the detected content type with a matching Lucide icon.
 * 4. Clicking "Add to Queue" (or pressing Enter) calls
 *    `downloadStore.submitDownload()`, which:
 *    a. Sends the URL (and optional quality overrides) to the Rust backend
 *       via the `startDownload` Tauri command.
 *    b. Clears the input on success and shows a success toast.
 *    c. Shows an error toast on failure.
 *
 * ## Store connections
 *
 *  - {@link useDownloadStore} -- URL input state, validation state,
 *    override options, and the `submitDownload()` action.
 *  - {@link useSettingsStore} -- reads `defaultSongCodec` to
 *    display the current default in the quality overrides section.
 *  - {@link useUiStore}       -- `addToast()` for success/error notifications.
 *
 * ## URL validation
 *
 * Valid Apple Music URLs match the pattern:
 *   `https://music.apple.com/{storefront}/{type}/{name}/{id}`
 * where `{type}` is one of: song, album, playlist, music-video, artist.
 * The regex-based parser lives in `@/lib/url-parser.ts`.
 *
 * @see https://react.dev/reference/react/useState  -- local showOverrides state.
 * @see https://react.dev/learn/responding-to-events -- event handlers.
 * @see https://lucide.dev/icons/                    -- icons for content types.
 */

/**
 * React hooks used for local component state and side effects.
 * @see https://react.dev/reference/react/useState
 * @see https://react.dev/reference/react/useRef
 * @see https://react.dev/reference/react/useCallback
 * @see https://react.dev/reference/react/useMemo
 */
import { useEffect, useId, useState, useRef, useCallback, useMemo, type MouseEvent } from 'react';

/**
 * Lucide React icons used for content-type badges and UI controls.
 *
 * Content-type icon mapping:
 *  - `Music`      -> song         (@see https://lucide.dev/icons/music)
 *  - `Disc3`      -> album        (@see https://lucide.dev/icons/disc-3)
 *  - `ListMusic`  -> playlist     (@see https://lucide.dev/icons/list-music)
 *  - `Video`      -> music-video  (@see https://lucide.dev/icons/video)
 *  - `User`       -> artist       (@see https://lucide.dev/icons/user)
 *  - `Library`    -> library      (@see https://lucide.dev/icons/library)
 *  - `HelpCircle` -> unknown      (@see https://lucide.dev/icons/help-circle)
 *
 * UI controls:
 *  - `Plus` -> "Add to Queue" button icon
 */
import {
  Music,
  Disc3,
  ListMusic,
  Video,
  User,
  Library,
  HelpCircle,
  Plus,
  Layers,
  FileDown,
  FolderSearch,
  ListPlus,
  MoreVertical,
} from 'lucide-react';

/**
 * Zustand store hooks for reactive state management.
 * @see useDownloadStore in @/stores/downloadStore.ts  -- URL input & submission.
 * @see useSettingsStore in @/stores/settingsStore.ts  -- global quality defaults.
 * @see useUiStore in @/stores/uiStore.ts              -- toast notifications.
 */
import { useDownloadStore } from '@/stores/downloadStore';
import { useSettingsStore } from '@/stores/settingsStore';
import { offlineQueuedMessage, OFFLINE_TOAST_KEY } from '@/lib/offline-wording';
import { useUiStore } from '@/stores/uiStore';
/**
 * Remote feature-availability snapshot + its pure "is this service
 * available?" selector. Read imperatively via `getState()` inside the
 * submit handler (not subscribed) — this is a one-shot courtesy check at
 * click time, not something the form's rendering depends on.
 */
import { useFeatureFlagStore, selectServiceEnabled } from '@/stores/featureFlagStore';

/** i18n — the paused-service toast copy lives in `public/locales/*`. */
import { useTranslation } from 'react-i18next';

/** Reusable UI primitives from the common component library. */
import { Button, ContextMenu, DisclosureButton, Select, TextButton } from '@/components/common';
import type { AfterQueueAction } from '@/types';

/** Tauri IPC commands for pre-download checks (internet, cookies). */
import {
  checkCookiesBeforeDownload,
  checkInternetBeforeDownload,
  checkOutputPathBeforeDownload,
  checkRedownloadStatus,
  checkSpotifyDispatchAllowed,
  importManifest,
  setStoredPreference,
  getAfterQueueStatus,
} from '@/lib/tauri-commands';

/** Multi-service URL parser for multi-URL validation (#983: Apple Music + Spotify). */
import { classifyForSubmission, detectService, explainSubmissionCheck } from '@/lib/url-parser';
import { ServiceDownloadPreview } from './ServiceDownloadPreview';

/** Single-operation async lifecycle hook (audit v2 #2). */
import { useAsyncTask } from '@/hooks/useAsyncTask';

/**
 * Type imports for Apple Music content types and audio codecs.
 * @see AppleMusicContentType in @/types/index.ts -- 'song' | 'album' | ... | 'unknown'
 * @see SongCodec in @/types/index.ts             -- 'alac' | 'atmos' | 'ac3' | ...
 */
import type { AppleMusicContentType, SongCodec, VideoResolution } from '@/types';

/**
 * Human-readable label maps used to populate quality-override dropdowns.
 * @see SONG_CODEC_LABELS in @/types/index.ts        -- e.g., { alac: 'Lossless (ALAC)' }
 * @see VIDEO_RESOLUTION_LABELS in @/types/index.ts   -- e.g., { '2160p': '4K UHD (2160p)' }
 */
import { SONG_CODEC_LABELS, VIDEO_RESOLUTION_LABELS, MEDIA_SERVICE_LABELS } from '@/types';

/** Page header component for consistent page-level headings. */
import { PageHeader } from '@/components/layout';
import {
  ADD_FAILED_MANY,
  ADD_FAILED_ONE,
  FILE_NOT_READ,
  NOT_A_RECORD,
  rawError,
  RECORD_HAS_NO_LINKS,
  showBackendError,
  showError,
} from '@/lib/errorMessages';
import { addLinksToBox } from '@/lib/addLinks';

/**
 * Icon mapping for detected Apple Music content types.
 *
 * When the URL parser detects the content type from the URL path
 * (e.g., `/album/` -> 'album'), the corresponding Lucide icon component
 * is looked up from this record and rendered inside the content-type badge.
 *
 * Keyed by {@link AppleMusicContentType}; values are Lucide React
 * component constructors (typed as `typeof Music` for consistency).
 * @see https://lucide.dev/icons/  -- full Lucide icon reference.
 */
const CONTENT_TYPE_ICONS: Record<AppleMusicContentType, typeof Music> = {
  song: Music, // Single song URL
  album: Disc3, // Album URL
  playlist: ListMusic, // Playlist URL
  'music-video': Video, // Music video URL
  artist: User, // Artist page URL
  library: Library, // Personal library URL
  recording: Music, // Apple Music Classical recording (a specific performance of a work)
  unknown: HelpCircle, // Unrecognised or unparseable URL
};

/**
 * Human-readable labels for each content type, displayed in the
 * content-type badge that appears inside the URL input when the URL
 * is valid. E.g., a valid album URL shows a badge reading "Album".
 */
const CONTENT_TYPE_LABELS: Record<AppleMusicContentType, string> = {
  song: 'Song',
  album: 'Album',
  playlist: 'Playlist',
  'music-video': 'Music Video',
  artist: 'Artist',
  library: 'Library',
  recording: 'Classical Recording',
  unknown: 'Unknown',
};

/**
 * One after-queue choice at a time, for the whole app.
 *
 * Two overlapping choices could each remember a different "value before
 * the click", and the slower one's failure path could put back the OTHER's
 * value -- hiding a still-armed shutdown (Codex, batch-2 review). A second
 * choice made while the first is still being saved is refused.
 *
 * Kept OUTSIDE the component on purpose: inside it, leaving the Download
 * page and coming back gave the new page a fresh guard while the old
 * request was still running (Codex, follow-up review).
 */
const afterQueueChoiceBusy = { value: false };

/**
 * Renders the download page with URL input, content-type detection,
 * optional per-download quality overrides, and the "Add to Queue" action.
 *
 * This is the primary entry point for initiating downloads. Users paste
 * an Apple Music URL, optionally adjust quality settings, and click
 * "Add to Queue" to send the request to the Rust backend.
 *
 * ## Sections
 *
 * 1. **Page header** -- "Download" title + description.
 * 2. **URL input** -- text field with real-time validation and a
 *    content-type badge overlay.
 * 3. **Quality overrides** -- collapsible panel with audio codec and
 *    video resolution dropdowns. When collapsed, global defaults from
 *    {@link useSettingsStore} are used.
 *
 * @see https://react.dev/learn/responding-to-events  -- onClick / onKeyDown
 * @see https://react.dev/reference/react/useState     -- showOverrides toggle
 */
export function DownloadForm() {
  /** Translation function for the paused-service toast copy. */
  const { t } = useTranslation();

  // ---------------------------------------------------------------
  // Store selectors (Zustand)
  // ---------------------------------------------------------------
  // Each selector subscribes to a single slice of download store
  // state to minimise unnecessary re-renders.

  /** The current text in the URL input field. */
  const urlInput = useDownloadStore((s) => s.urlInput);
  /**
   * Whether `urlInput` is a syntactically valid Apple Music URL.
   * Set automatically by `setUrlInput()` via `parseAppleMusicUrl()`.
   * @see parseAppleMusicUrl in @/lib/url-parser.ts
   */
  const urlIsValid = useDownloadStore((s) => s.urlIsValid);
  /**
   * Detected content type string (e.g., 'album', 'song', 'playlist').
   * Used to look up the icon and label for the in-input badge.
   */
  const urlContentType = useDownloadStore((s) => s.urlContentType);
  /** True while the `submitDownload()` promise is pending (disables button). */
  const isSubmitting = useDownloadStore((s) => s.isSubmitting);
  /**
   * Updates `urlInput`, re-validates, and re-detects content type.
   * Called on every keystroke in the URL input (`onChange`).
   * Internally calls `parseAppleMusicUrl()` from `@/lib/url-parser.ts`.
   */
  const setUrlInput = useDownloadStore((s) => s.setUrlInput);
  /**
   * Submits the current URL (+ optional overrides) to the Rust backend
   * via the `startDownload` Tauri command. Returns a Promise that
   * resolves with the download ID on success.
   * @see downloadStore.submitDownload in @/stores/downloadStore.ts
   */
  const submitDownload = useDownloadStore((s) => s.submitDownload);
  /**
   * Submits multiple URLs as individual downloads to the Rust backend.
   * Used when the user pastes multiple Apple Music URLs (one per line).
   * @see downloadStore.submitBatchDownload in @/stores/downloadStore.ts
   */
  const submitBatchDownload = useDownloadStore((s) => s.submitBatchDownload);
  /**
   * Per-download quality overrides (or `null` to use global defaults).
   * Contains optional fields like `song_codec` and `music_video_resolution`.
   * @see GamdlOptions in @/types/index.ts
   */
  const overrideOptions = useDownloadStore((s) => s.overrideOptions);
  /** Sets (or clears) per-download quality overrides. */
  const setOverrideOptions = useDownloadStore((s) => s.setOverrideOptions);
  /**
   * Narrow Zustand selectors for the two settings fields actually used by
   * this component. Subscribing to the full `settings` object would cause
   * DownloadForm to re-render on ANY setting change (language, lyrics,
   * output dir, etc.), which is wasteful and risks re-render loops.
   * @see debugging.md -- "Key Zustand Lesson" on selector anti-patterns
   */
  const defaultSongCodec = useSettingsStore((s) => s.settings.default_song_codec);
  const smartRedownloadDetection = useSettingsStore((s) => s.settings.smart_redownload_detection);
  // Needed to word the offline message truthfully: someone who has switched
  // automatic starting off must be told to press Start Queue, not told it
  // will happen on its own (#1156).
  const autoStartQueue = useSettingsStore((s) => s.settings.auto_start_queue);
  /**
   * Spotify is a developer-only preview: it is offered, accepted and named
   * on this page only when developer access is on. Everyone else is never
   * invited to paste a Spotify link, and one pasted anyway is answered like
   * any other service MeedyaDL cannot download from yet. (Before October
   * 2026 this page invited Spotify links from everyone, accepted them, and
   * only the last check refused them -- pointing at a settings section
   * ordinary users cannot see.)
   */
  const spotifyEnabled = useSettingsStore((s) => s.settings.dev_access_enabled === true);
  const submission = useMemo(() => ({ spotify: spotifyEnabled }), [spotifyEnabled]);

  /** Re-check whatever is typed when developer access changes, so the
   * Add to Queue button and the message below follow it straight away. */
  useEffect(() => {
    const store = useDownloadStore.getState();
    store.setUrlInput(store.urlInput);
  }, [spotifyEnabled]);
  /** Shows a toast notification (success/error) after submission. */
  const addToast = useUiStore((s) => s.addToast);

  // ---------------------------------------------------------------
  // Local component state
  // ---------------------------------------------------------------

  /**
   * Controls visibility of the quality override panel.
   * `false` by default -- the panel starts collapsed.
   * @see https://react.dev/reference/react/useState
   */
  const [showOverrides, setShowOverrides] = useState(false);

  /**
   * Cookie validation error message shown when cookies are expired or
   * missing. Set by `handleSubmit()` before attempting to queue a download.
   * Cleared on the next successful check or when the URL input changes.
   */
  const [cookieError, setCookieError] = useState<string | null>(null);

  /**
   * Id shared between the URL textarea's `aria-describedby` and whichever
   * one of the three help/error paragraphs below is actually rendered
   * (a11y audit Fix 8). Before this, `aria-describedby="url-input-help"`
   * pointed at an id that no element in this file ever had -- so the
   * link was silent for every screen reader user, always.
   */
  const urlHelpId = useId();

  // `submitTask` wraps the full preflight + submit flow via
  // useAsyncTask (audit v2 #2). `submitTask.isRunning` replaces the
  // hand-rolled `isChecking` boolean; `submitTask.run()` handles the
  // try/finally toggle internally. The lambda captures
  // `runPreflightAndSubmit` lazily so the hoisting order doesn't
  // matter (the const is in the TDZ at hook-call time but
  // initialised by the time the user clicks Submit).
  const submitTask = useAsyncTask(() => runPreflightAndSubmit());
  const isChecking = submitTask.isRunning;

  /** Navigation to the Settings page (for the "Go to Settings" link). */
  const setPage = useUiStore((s) => s.setPage);

  /**
   * Ref for the textarea element, used for auto-resize.
   * The textarea dynamically adjusts its height to fit content.
   */
  const textareaRef = useRef<HTMLTextAreaElement>(null);

  /**
   * Auto-resize the textarea to fit its content.
   * Resets height to 'auto' first to correctly measure scrollHeight,
   * then sets height to the actual content height, clamped to a maximum
   * of 200px to avoid the textarea consuming too much vertical space.
   */
  const autoResizeTextarea = useCallback(() => {
    const textarea = textareaRef.current;
    if (textarea) {
      textarea.style.height = 'auto';
      const maxHeight = 200;
      const newHeight = Math.min(textarea.scrollHeight, maxHeight);
      textarea.style.height = `${newHeight}px`;
      // Switch to scrollable overflow when content exceeds max height
      textarea.style.overflowY = textarea.scrollHeight > maxHeight ? 'auto' : 'hidden';
    }
  }, []);

  /**
   * Parse the URL input into individual lines, filtering out empty lines.
   * Memoised to avoid re-computing on every render when urlInput hasn't changed.
   * Returns an array of trimmed, non-empty lines from the input.
   */
  const parsedLines = useMemo(() => {
    return urlInput
      .split('\n')
      .map((line) => line.trim())
      .filter((line) => line.length > 0);
  }, [urlInput]);

  /**
   * Detect whether the input contains multiple URLs (multi-line mode).
   * A single line is handled by the existing single-URL flow.
   */
  const isMultiUrl = parsedLines.length > 1;

  /**
   * For multi-URL mode: validate each line individually and collect
   * the valid URLs, invalid count, and content type summary.
   * Memoised to avoid re-parsing on every render.
   */
  const multiUrlInfo = useMemo(() => {
    if (!isMultiUrl) return null;

    const validUrls: string[] = [];
    // Counted separately, because they are different situations and used to
    // be reported as one (#1157). A YouTube link is not a mistake the person
    // made — it is a good link to a service MeedyaDL cannot download from
    // yet. Calling it "invalid" sends them off checking a link that was fine.
    let notYetSupportedCount = 0;
    let unrecognisedCount = 0;
    // Which services were seen, so the message can name them rather than
    // saying "some links". A Set because pasting forty YouTube links should
    // say "YouTube" once.
    const notYetSupportedServices = new Set<string>();

    for (const line of parsedLines) {
      const check = classifyForSubmission(line, submission);
      if (check.kind === 'supported') {
        validUrls.push(check.url);
      } else if (check.kind === 'not-yet-supported') {
        notYetSupportedCount++;
        notYetSupportedServices.add(MEDIA_SERVICE_LABELS[check.service]);
      } else {
        unrecognisedCount++;
      }
    }

    return {
      validUrls,
      notYetSupportedCount,
      unrecognisedCount,
      notYetSupportedServices: [...notYetSupportedServices].sort(),
      // Kept so existing call sites that only care "how many were skipped"
      // keep working without each having to add the two numbers itself.
      invalidCount: notYetSupportedCount + unrecognisedCount,
      totalLines: parsedLines.length,
    };
  }, [isMultiUrl, parsedLines, submission]);

  /**
   * Determine whether the submit button should be enabled.
   * - Single URL mode: uses the store's `urlIsValid` flag.
   * - Multi-URL mode: requires at least one valid URL in the batch.
   */
  const canSubmit = isMultiUrl ? (multiUrlInfo?.validUrls.length ?? 0) > 0 : urlIsValid;

  // ---------------------------------------------------------------
  // Event handlers
  // ---------------------------------------------------------------

  /**
   * Handles the "Add to Queue" action.
   *
   * Before queuing, runs two pre-download checks via the Rust backend:
   *  1. Internet connectivity — if offline, the download is still queued
   *     but auto-start is skipped so it waits until connectivity returns.
   *  2. Cookie validity — blocks if cookies are expired, missing, or invalid
   *     (only checked when online, since cookies are moot without internet).
   *
   * Calls `submitDownload()` which:
   *  1. Validates the URL (throws if invalid).
   *  2. Calls the Rust `startDownload` command via Tauri IPC.
   *  3. Clears the input and resets overrides on success.
   *
   * Shows a success toast on success, a warning toast when offline, or an
   * error toast on failure.
   */
  const handleSubmit = () => {
    void submitTask.run();
  };

  /** Internal: run preflight checks then submit. Separated so setIsChecking wraps the full flow. */
  const runPreflightAndSubmit = async () => {
    // Build the URL batch about to be queued once, up front — used both for
    // the internet preflight's service-aware Tier 2 probe (A1) below and
    // for the Spotify dispatch-gate preview further down.
    const urlsToSubmit: string[] =
      isMultiUrl && multiUrlInfo
        ? multiUrlInfo.validUrls
        : urlInput.trim()
          ? [urlInput.trim()]
          : [];

    // Remote feature-availability check — FIRST, because it is a synchronous
    // read of an already-resolved in-memory snapshot (no IPC, no network), so
    // it is by far the cheapest of the preflight checks and there is no point
    // probing the internet or the output path for a service that is paused.
    //
    // Courtesy only — start_download re-checks authoritatively. Deep links,
    // the clipboard monitor and queue import all reach the backend gate
    // without passing through this form.
    {
      const snapshot = useFeatureFlagStore.getState().data;
      const blocked = new Map<string, string>();
      for (const url of urlsToSubmit) {
        const service = detectService(url);
        if (!service) continue;
        const flagKey = `service-${service}`;
        if (!selectServiceEnabled(snapshot, flagKey)) {
          blocked.set(flagKey, MEDIA_SERVICE_LABELS[service]);
        }
      }
      if (blocked.size > 0) {
        for (const [flagKey, serviceLabel] of blocked) {
          // Persistent (duration 0) and keyed, so the same pause can't stack
          // up one toast per click, and so it can be dismissed
          // programmatically the moment the service comes back (see the
          // subscription in App.tsx Effect 4c).
          addToast(
            t('featureFlags.servicePaused', { service: serviceLabel }),
            'error',
            0,
            `feature-paused-${flagKey}`
          );
        }
        return;
      }
    }

    // Check internet connectivity — if offline, we still queue the download
    // but skip auto-start so it waits until the user retries or connectivity
    // returns and a future download triggers queue processing. The backend's
    // Tier 2 probe targets the API of the service detected from
    // `urlsToSubmit` (e.g. Spotify URLs probe Spotify instead of Apple Music).
    let isOffline = false;
    try {
      const internetCheck = await checkInternetBeforeDownload(urlsToSubmit);
      if (!internetCheck.ready) {
        isOffline = true;
      }
    } catch {
      // If the check itself fails (e.g., IPC error), assume online and proceed.
    }

    // Check output path writability — catches disconnected cloud mounts,
    // full disks, and permission issues before queuing. This is a blocking
    // check: there's no point queuing a download that will definitely fail
    // because the output directory is unreachable.
    try {
      const outputCheck = await checkOutputPathBeforeDownload();
      if (!outputCheck.ready) {
        // The backend's message names the real cause (a disconnected
        // drive, a full disk); the fallback says what to do.
        addToast(
          outputCheck.message ??
            'MeedyaDL cannot save to your download folder. Choose another in Settings > General > Output, then try again.',
          'error'
        );
        return;
      }
    } catch {
      // If the check fails (e.g., IPC error), proceed —
      // the queue pre-flight will catch it later.
    }

    // M9-UI: Spotify dispatch gate preview. When the submit batch
    // contains any Spotify URL, ask the backend whether the dispatch
    // would be allowed. The four-outcome gate maps to specific UX
    // responses — the consent modal is the most common, but a
    // dev-access-not-enabled outcome routes the user to the
    // Settings > Advanced > Developer Tools page instead.
    //
    // Placed between output-path and cookies checks per the M9-UI
    // verdict — cookies are an Apple-Music concern and a Spotify-only
    // batch shouldn't trip the cookie check at all (though for mixed
    // batches we still want to run cookies for the Apple Music side).
    // `urlsToSubmit` was already built at the top of this function for
    // the internet preflight (A1) — reused here rather than rebuilt.
    const hasSpotify = urlsToSubmit.some(
      (u) => u.includes('open.spotify.com') || u.startsWith('spotify:')
    );
    if (hasSpotify) {
      try {
        const gate = await checkSpotifyDispatchAllowed();
        switch (gate.kind) {
          case 'allowed':
            break; // Proceed to the rest of preflight.
          case 'consent_required': {
            // Park the rest of preflight + submit on the modal's
            // accept callback. Re-invoking runPreflightAndSubmit
            // ensures we rebuild request state from current store
            // values (rather than risking stale captures).
            useUiStore.getState().setPendingSpotifyConsentCallback(async () => {
              await runPreflightAndSubmit();
            });
            useUiStore.getState().setShowSpotifyConsent(true);
            return;
          }
          case 'dev_access_required':
            // Only reachable if developer access was switched off between
            // pasting and pressing Add to Queue. Answered like any other
            // service MeedyaDL cannot download from yet -- this used to tell
            // everyone to "unlock" Spotify in a section only developers see.
            addToast(
              explainSubmissionCheck({ kind: 'not-yet-supported', url: '', service: 'spotify' }) ??
                'MeedyaDL cannot download from Spotify yet.',
              'warning'
            );
            return;
          case 'missing_spotify_dll':
            addToast(
              'Spotify desktop session needs the Spotify DLL — set the path in Settings > Services > Spotify.',
              'warning'
            );
            return;
          case 'missing_wvd':
            addToast(
              'Spotify web session needs a Widevine .wvd file — set the path in Settings > Services > Spotify.',
              'warning'
            );
            return;
          case 'daily_cap_reached':
            addToast(
              `Spotify daily cap reached (${gate.count} / ${gate.cap}). Counter resets at local midnight.`,
              'warning'
            );
            return;
        }
      } catch {
        // IPC failure — let the backend's start_download enforcement
        // handle it. The dispatch gate is also checked there.
      }
    }

    // Check cookie readiness before queuing (catches mid-session expiry).
    // Skipped when offline — cookies are moot without internet, and the
    // download won't start until connectivity returns anyway. Also
    // skipped when the batch has no Apple Music URL — cookies are an
    // Apple-Music-only concern (#983); a Spotify-only batch has no
    // reason to trip Apple Music cookie validation.
    const hasAppleMusic = urlsToSubmit.some((u) => detectService(u) === 'apple-music');
    if (!isOffline && hasAppleMusic) {
      try {
        const cookieCheck = await checkCookiesBeforeDownload();
        if (!cookieCheck.ready) {
          setCookieError(cookieCheck.message ?? 'Cookies are not valid for downloading.');
          return;
        }
        setCookieError(null);
      } catch {
        // If the check itself fails (e.g., IPC error), proceed anyway —
        // the download will fail later with a more specific error.
        setCookieError(null);
      }
    }

    // Smart re-download detection (#263): check if this URL was previously
    // downloaded and inform the user. Non-blocking — download proceeds regardless.
    if (
      smartRedownloadDetection &&
      !isMultiUrl &&
      urlInput.trim() &&
      detectService(urlInput.trim()) === 'apple-music'
    ) {
      try {
        const redownloadInfo = await checkRedownloadStatus(urlInput.trim());
        if (redownloadInfo) {
          const downloadDate = new Date(redownloadInfo.downloaded_at).toLocaleDateString();
          const label = redownloadInfo.title ?? redownloadInfo.album ?? 'This album';
          addToast(
            `${label} was previously downloaded on ${downloadDate}. Downloading again.`,
            'info'
          );
        }
      } catch {
        // Non-critical — proceed with download if check fails
      }
    }

    // Branch: multi-URL batch submission vs single-URL submission
    if (isMultiUrl && multiUrlInfo && multiUrlInfo.validUrls.length > 0) {
      // --- Multi-URL batch mode ---
      try {
        const result = await submitBatchDownload(multiUrlInfo.validUrls, isOffline);

        // Show duplicate warnings (batched into a single toast if multiple).
        // Uses `'info'` (auto-dismisses) rather than `'warning'` (persistent) — the
        // download is still queued and no user action is required (#657).
        if (result.duplicateWarnings.length > 0) {
          addToast(
            result.duplicateWarnings.length === 1
              ? result.duplicateWarnings[0]
              : `${result.duplicateWarnings.length} duplicate URLs detected in queue`,
            'info'
          );
        }

        // Build summary toast message
        const parts: string[] = [];
        if (result.queued > 0) {
          parts.push(`${result.queued} download${result.queued !== 1 ? 's' : ''} added to queue`);
        }
        if (result.failed > 0) {
          // The store now puts every link that did not make it in back in
          // the box, so say where they are.
          parts.push(`${result.failed} not added — left in the box`);
        }
        // Two separate sentences, because they are two different situations
        // and lumping them together as "invalid" was misleading (#1157).
        if (multiUrlInfo.notYetSupportedCount > 0) {
          const services = multiUrlInfo.notYetSupportedServices.join(' and ');
          const n = multiUrlInfo.notYetSupportedCount;
          parts.push(`${n} ${services} link${n !== 1 ? 's' : ''} skipped — not supported yet`);
        }
        if (multiUrlInfo.unrecognisedCount > 0) {
          const n = multiUrlInfo.unrecognisedCount;
          parts.push(`${n} line${n !== 1 ? 's' : ''} skipped — not a link MeedyaDL recognises`);
        }

        const summaryMsg = parts.join(', ');

        if (isOffline) {
          // Keyed so the connection watcher can take it away when the
          // internet returns, and so pasting twice does not leave two
          // identical messages on screen (#1156).
          addToast(
            offlineQueuedMessage(summaryMsg, autoStartQueue),
            'warning',
            undefined,
            OFFLINE_TOAST_KEY
          );
        } else if (result.failed > 0 || multiUrlInfo.invalidCount > 0) {
          addToast(summaryMsg, 'warning');
        } else {
          addToast(summaryMsg, 'success');
        }

        // Reset textarea height after clearing input
        if (textareaRef.current) {
          textareaRef.current.style.height = 'auto';
        }
      } catch (err) {
        showBackendError(ADD_FAILED_MANY, err);
      }
    } else {
      // --- Single-URL mode (existing flow) ---
      try {
        const result = await submitDownload(isOffline);

        // Show duplicate URL warning if the backend detected a match.
        // This is non-blocking — the download is still queued, so the toast
        // uses `'info'` (auto-dismisses) rather than `'warning'` (persistent) (#657).
        if (result.duplicate_warning) {
          addToast(result.duplicate_warning, 'info');
        }

        if (isOffline) {
          addToast(
            offlineQueuedMessage('Download queued', autoStartQueue),
            'warning',
            undefined,
            OFFLINE_TOAST_KEY
          );
        } else {
          addToast('Download added to queue', 'success');
        }

        // Reset textarea height after clearing input
        if (textareaRef.current) {
          textareaRef.current.style.height = 'auto';
        }
      } catch (err) {
        showBackendError(ADD_FAILED_ONE, err);
      }
    }
  };

  /**
   * Handles keyboard events in the URL textarea.
   *
   * - **Enter** (without Shift): submits the form if valid and not submitting.
   *   `preventDefault()` stops the newline from being inserted.
   * - **Shift+Enter**: inserts a newline (default textarea behaviour) for
   *   multi-URL entry. No special handling needed.
   *
   * @see https://react.dev/learn/responding-to-events
   */
  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'Enter' && !e.shiftKey && canSubmit && !isSubmitting && !isChecking) {
      e.preventDefault();
      handleSubmit();
    }
  };

  /**
   * Handles the "Import Manifest" action.
   *
   * Opens a native file picker filtered to `.meedyadl` files, parses
   * the manifest, and populates the URL textarea with the source URLs
   * (one per line for batch queueing).
   */
  const handleImportManifest = async () => {
    try {
      const urls = await importManifest();
      if (urls.length > 0) {
        addLinksToBox(
          urls,
          'That download record',
          (n) => `Imported ${n} URL${n !== 1 ? 's' : ''} from manifest`
        );
      }
    } catch (error) {
      // Only closing the file picker is silent. Every other failure used to
      // be treated the same way, so a damaged file did nothing (#1220).
      const reason = rawError(error);
      // The two fixed answers of `import_manifest` in commands/gamdl.rs.
      if (reason === 'Import cancelled') return;
      if (reason === 'Manifest contains no download sources') {
        showError(RECORD_HAS_NO_LINKS);
      } else if (reason.startsWith('Invalid manifest file')) {
        showError(NOT_A_RECORD, error);
      } else {
        showError(FILE_NOT_READ, error);
      }
    }
  };

  /**
   * Scan a folder for manifest files and populate the URL input (#456).
   * Opens a native folder picker, recursively scans for manifest.meedyadl
   * files, and populates the textarea with discovered URLs.
   */
  const handleScanFolder = async () => {
    try {
      const { scanFolderForManifests } = await import('@/lib/tauri-commands');
      const manifests = await scanFolderForManifests();
      if (manifests.length === 0) {
        addToast('No manifest files found in the selected folder', 'info');
        return;
      }
      // Collect all unique URLs from all manifests
      const allUrls = [...new Set(manifests.flatMap((m) => m.urls))];
      const albumCount = manifests.length;
      const trackTotal = manifests.reduce((sum, m) => sum + m.track_count, 0);
      addLinksToBox(
        allUrls,
        'The download records in that folder',
        () =>
          `Found ${albumCount} album${albumCount !== 1 ? 's' : ''} (${trackTotal} tracks, ${allUrls.length} URLs) — review and submit to re-download`
      );
    } catch (error) {
      const errorMessage = error instanceof Error ? error.message : String(error);
      if (errorMessage === 'Folder selection cancelled') {
        // User cancelled the dialog — silently ignore
        return;
      }
      showError(
        'MeedyaDL could not look through that folder. Check that it still exists and you can open it, then try again.',
        error
      );
    }
  };

  /**
   * Import URLs from a .txt file (one URL per line).
   * Lines starting with # are treated as comments and skipped.
   * Each valid URL is added to the input textarea.
   */
  const handleImportTxtFile = async () => {
    try {
      const { open } = await import('@tauri-apps/plugin-dialog');
      const { readTextFile } = await import('@tauri-apps/plugin-fs');
      const selected = await open({
        multiple: false,
        filters: [{ name: 'Text Files', extensions: ['txt'] }],
      });
      if (!selected) return; // User cancelled
      const filePath = String(selected);
      const content = await readTextFile(filePath);
      const lines = content
        .split('\n')
        .map((l: string) => l.trim())
        .filter((l: string) => l.length > 0 && !l.startsWith('#'));
      if (lines.length > 0) {
        addLinksToBox(
          lines,
          'That text file',
          (n) => `Loaded ${n} URL${n !== 1 ? 's' : ''} from file`
        );
      } else {
        addToast(
          'That file has no links in it. Put one Apple Music link on each line, then try again.',
          'warning'
        );
      }
    } catch (error) {
      // Closing the picker returns nothing above, so anything thrown here is
      // a real failure (#1220).
      showError(FILE_NOT_READ, error);
    }
  };

  // ---------------------------------------------------------------
  // Derived values
  // ---------------------------------------------------------------

  /**
   * Cast the raw content type string to the `AppleMusicContentType` union
   * so it can be used as a lookup key in the icon/label records.
   */
  const contentType = urlContentType as AppleMusicContentType;

  /**
   * Resolve the Lucide icon component for the detected content type.
   * Falls back to `HelpCircle` if the type is not in the map (defensive).
   */
  const ContentIcon = CONTENT_TYPE_ICONS[contentType] || HelpCircle;

  /**
   * Transform the `SONG_CODEC_LABELS` record into an array of
   * `{ value, label }` objects suitable for the `<Select>` component.
   * Each entry maps a `SongCodec` value to its human-readable label
   * (e.g., 'alac' -> 'Lossless (ALAC)').
   */
  const codecOptions = Object.entries(SONG_CODEC_LABELS).map(([value, label]) => ({
    value,
    label,
  }));

  /**
   * Transform the `VIDEO_RESOLUTION_LABELS` record into an array of
   * `{ value, label }` objects for the video resolution `<Select>`.
   * (e.g., '2160p' -> '4K UHD (2160p)').
   */
  const resolutionOptions = Object.entries(VIDEO_RESOLUTION_LABELS).map(([value, label]) => ({
    value,
    label,
  }));

  // ---------------------------------------------------------------
  // Context Menu: After-Queue Actions (one-shot)
  // ---------------------------------------------------------------
  const [contextMenu, setContextMenu] = useState<{ x: number; y: number } | null>(null);

  /**
   * Opens the same after-queue-action menu from a visible button
   * (a11y audit Fix 1) — right-clicking blank space in the form was
   * the only way to set a one-off after-queue action, which a
   * keyboard-only person cannot do.
   */
  const handleAfterQueueOverflowClick = useCallback((e: MouseEvent<HTMLButtonElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    setContextMenu({ x: rect.left, y: rect.bottom });
  }, []);

  // Right-click on blank space opens the after-queue menu; form fields keep the system menu.
  const handleContextMenu = useCallback((e: MouseEvent) => {
    // Allow the native context menu (paste/cut/copy) on form elements —
    // only show the After-Queue menu on blank space.
    const target = e.target as HTMLElement;
    const tag = target.tagName;
    if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return;
    // Also allow native menu on contentEditable elements
    if (target.isContentEditable) return;
    e.preventDefault();
    setContextMenu({ x: e.clientX, y: e.clientY });
  }, []);

  // Menu choice for the one-off after-queue action. A second choice made while the
  // first is still being saved is turned away with a message.
  const setAfterQueueOnce = useCallback(async (action: AfterQueueAction) => {
    if (afterQueueChoiceBusy.value) {
      setContextMenu(null);
      useUiStore
        .getState()
        .addToast(
          'Still saving your previous after-queue choice -- try again in a moment.',
          'info'
        );
      return;
    }
    afterQueueChoiceBusy.value = true;
    try {
      await setAfterQueueOnceNow(action);
    } finally {
      afterQueueChoiceBusy.value = false;
    }
  }, []);

  // Saves the one-off after-queue action and updates the page only if the save worked.
  const setAfterQueueOnceNow = useCallback(async (action: AfterQueueAction) => {
    const stored = action === 'do_nothing' ? null : action;
    const { syncAfterQueueOnce, settings } = useSettingsStore.getState();

    // What this page believed was set before the click. This menu writes
    // the one-off straight to disk, and the backend tells the page when it
    // uses it up, so this copy USUALLY matches the disk — it is the best
    // knowledge available if the disk itself cannot be read in the failure
    // path below. It is a best guess, not a certainty. (This comment used
    // to say the copy tracks the disk outright; a stand-in review, 24 Sept
    // 2026, found ways it could differ.)
    const previous = settings.after_queue_once ?? null;

    // Sent to the BACKEND, because the part of the app that ACTS on this
    // never sees this page: it reads the running app's settings, which
    // this one-field write updates (on disk, and in the running app).
    //
    // It used to be set in memory only. So the status bar said the
    // action was armed, the toast below said so too, and nothing ever
    // happened: somebody could set "shut down when the queue finishes",
    // walk away, and come back to a machine still running. The careful
    // backend written to do it had never once been reached with a value
    // set.
    const label = action === 'do_nothing' ? 'cleared' : action.replace(/_/g, ' ');
    setContextMenu(null);
    try {
      await setStoredPreference({ kind: 'after_queue_once', action: stored });
      // The page's copy follows only AFTER the write succeeds. It used to
      // be set first, while the write was still running. Since #1222 the
      // status bar reads this copy as "what will happen", so clearing a
      // shutdown showed "nothing will happen" for as long as the write
      // took, even if it then failed with the shutdown still armed -- the
      // dangerous direction, however briefly (Codex, #1222 review).
      //
      // `syncAfterQueueOnce`, not `updateSettings`: the latter armed the
      // Settings screen's "Save Changes" button although nothing on that
      // screen had changed.
      syncAfterQueueOnce(stored);
      useUiStore.getState().addToast(`After queue (once): ${label}`, 'info');
    } catch {
      // Nothing was written, so the running app still holds whatever it
      // held before. Both the page's copy and the message are worked out
      // from what the QUEUE will act on (getAfterQueueStatus), not from this
      // page, because the page's copy is exactly the thing that is not
      // trustworthy here. (This used to read the settings FILE, which the
      // queue does not act on, and which reads as the defaults when
      // damaged -- Codex, batch-2 review.)
      //
      // Three attempts got to this. The first cleared the page's copy
      // and said "nothing will happen when the queue finishes" — which
      // told somebody CLEARING a shutdown that it was off while the
      // machine still had it armed. The second read the standing setting
      // from this page, and a reviewer pointed out that copy can hold an
      // unsaved edit from the Settings screen, so the same wrong
      // reassurance came back by another route.
      //
      // Both were wrong in the dangerous direction: saying the computer
      // will stay on shortly before it shuts down. So this asks what is
      // actually stored, and when it cannot be read it says so rather
      // than making a claim. "Check this yourself" is recoverable.
      const readable = (a: string) => `“${a.replace(/_/g, ' ')}”`;

      let stillArmed: string;
      try {
        // What the QUEUE will act on -- the running app's settings, not the
        // file. Reading the file here said "nothing will happen" when the
        // file was damaged (it then reads as the defaults) while a shutdown
        // was still armed in the running app (Codex, batch-2 review).
        const willHappen = await getAfterQueueStatus();
        const oneOff = willHappen.after_queue_once ?? null;
        const standing = willHappen.after_queue_action;

        // Put the page back in step with the disk — the ONE-OFF only.
        //
        // The standing setting is deliberately left alone, and that is a
        // correction of something attempted here a moment ago. Writing
        // it back would have fixed the status bar in one case, and would
        // have done so by silently throwing away an unsaved edit the
        // person had made on the Settings screen and not yet saved.
        //
        // That is the exact fault this whole batch of work exists to
        // fix: one part of the app committing, or discarding, edits the
        // person never chose to commit (#1175). Doing it here, in a
        // failure handler on a different screen, would have been a
        // particularly quiet version of it.
        //
        // So the message below tells the truth from the disk, and the
        // person's unsaved edit stays theirs. What the status bar shows
        // for the standing setting while an edit is pending was a
        // separate question about the whole Settings screen, and not one
        // to answer by overwriting. It has since been answered (#1222):
        // the status bar shows the SAVED value, with a note when an
        // unsaved edit differs.
        useSettingsStore.getState().syncAfterQueueOnce(oneOff);

        if (oneOff) {
          stillArmed = `${readable(oneOff)} is still set from before, and will still happen.`;
        } else if (standing && standing !== 'do_nothing') {
          stillArmed = `Your usual after-queue setting, ${readable(standing)}, still applies.`;
        } else {
          stillArmed = 'Nothing will happen when the queue finishes.';
        }
      } catch {
        // The disk could not be read either. Keep the one-off as this page
        // believed it was before the click.
        //
        // Since the page's copy now changes only after a successful write
        // (see above), it already holds `previous` here, so this line
        // changes nothing today. It stays as a guard: when the copy used
        // to change first, leaving it meant the status bar showed no
        // after-queue action at all while one was still armed -- the
        // quietest possible way to be wrong, and a reviewer caught it.
        // This is not certainly right, but it is the best knowledge there
        // is, and the message says plainly that it could not be checked.
        useSettingsStore.getState().syncAfterQueueOnce(previous);
        stillArmed =
          'MeedyaDL could not check what is set, so please check your after-queue setting before leaving your computer.';
      }

      useUiStore
        .getState()
        .addToast(`MeedyaDL could not save that after-queue action. ${stillArmed}`, 'error');
    }
  }, []);

  const afterQueueMenuItems = [
    { label: 'After Queue: Do nothing', onClick: () => setAfterQueueOnce('do_nothing') },
    {
      label: 'After Queue: Open output folder',
      onClick: () => setAfterQueueOnce('open_output_folder'),
    },
    { label: 'After Queue: Play sound', onClick: () => setAfterQueueOnce('play_sound') },
    {
      label: 'After Queue: Close MeedyaDL',
      onClick: () => setAfterQueueOnce('close_meedyadl'),
      separator: true,
    },
    {
      label: 'After Queue: Restart computer',
      onClick: () => setAfterQueueOnce('restart_computer'),
      separator: true,
    },
    {
      label: 'After Queue: Hibernate / Sleep',
      onClick: () => setAfterQueueOnce('hibernate_computer'),
    },
    { label: 'After Queue: Shut down', onClick: () => setAfterQueueOnce('shutdown_computer') },
  ];

  // ---------------------------------------------------------------
  // Render
  // ---------------------------------------------------------------
  return (
    <div onContextMenu={handleContextMenu}>
      {/*
       * Page header: "Download" title with a brief description.
       * Uses the shared PageHeader component for consistent styling.
       * @see PageHeader in @/components/layout/PageHeader.tsx
       */}
      <PageHeader
        title="Download"
        subtitle={
          spotifyEnabled
            ? 'Enter an Apple Music or Spotify URL to download music or videos'
            : 'Enter an Apple Music URL to download music or videos'
        }
      />

      {/*
       * Form body -- fills available width responsively.
       * `space-y-6` (24px) separates the URL input section from the
       * quality overrides section.
       */}
      <div className="p-6 space-y-6">
        {/* =========================================================
         * Section 1: URL Input
         * =========================================================
         * Contains the text input, content-type badge, "Add to Queue"
         * button, and validation feedback text.
         */}
        <div className="space-y-2">
          {/*
           * Label row: the accessible <label> (linked to the input via
           * `htmlFor`) on the left, and the "what did you paste" badge on
           * the right.
           *
           * The badge used to be drawn INSIDE the text box, absolutely
           * positioned over its right-hand end, so a long link (or a
           * second line) ran underneath it and the badge covered what the
           * person was typing. Up here it can never cover the typing area,
           * whatever the box's width or height.
           */}
          <div className="flex items-center justify-between gap-2 min-h-[1.25rem]">
            <label htmlFor="url-input" className="block text-sm font-medium text-content-primary">
              Media URL
            </label>
            {/*
             * Content-type badge.
             *
             * Single-URL mode: shows the detected content type icon +
             * label (e.g., "Album") when `urlIsValid` is true.
             *
             * Multi-URL mode: shows a count badge (e.g., "3 URLs")
             * with the valid/invalid breakdown.
             *
             * `rounded-full` makes it pill-shaped.
             * `bg-accent-light text-accent` uses the accent colour
             * at a light tint for the background.
             */}
            {isMultiUrl && multiUrlInfo && multiUrlInfo.validUrls.length > 0 && (
              <div
                data-testid="url-badge"
                className="flex items-center gap-1 px-2 py-0.5 rounded-full bg-accent-light text-accent text-xs font-medium"
              >
                <Layers size={12} />
                {multiUrlInfo.validUrls.length} URL{multiUrlInfo.validUrls.length !== 1 ? 's' : ''}
                {/*
                  Says which of the two it is, rather than calling both
                  "invalid" (#1157). A recognised service that we cannot
                  download from yet is not the user getting it wrong.
                */}
                {multiUrlInfo.notYetSupportedCount > 0 && (
                  <span className="text-status-warning-text ml-1">
                    ({multiUrlInfo.notYetSupportedCount} not supported yet)
                  </span>
                )}
                {multiUrlInfo.unrecognisedCount > 0 && (
                  <span className="text-status-warning-text ml-1">
                    ({multiUrlInfo.unrecognisedCount} not recognised)
                  </span>
                )}
              </div>
            )}
            {!isMultiUrl &&
              urlIsValid &&
              (() => {
                // #983: non-Apple services (currently just Spotify) have no
                // Apple Music content type — fall back to the service name
                // with a generic Music icon instead of "Unknown".
                const singleService = detectService(urlInput.trim());
                const isNonApple = singleService !== null && singleService !== 'apple-music';
                const BadgeIcon = isNonApple ? Music : ContentIcon;
                const badgeLabel = isNonApple
                  ? MEDIA_SERVICE_LABELS[singleService]
                  : CONTENT_TYPE_LABELS[contentType];
                return (
                  <div
                    data-testid="url-badge"
                    className="flex items-center gap-1 px-2 py-0.5 rounded-full bg-accent-light text-accent text-xs font-medium"
                  >
                    <BadgeIcon size={12} />
                    {badgeLabel}
                  </div>
                );
              })()}
          </div>

          {/*
           * Input row: the text box, then the buttons.
           *
           * The row measures ITS OWN width (`@container`), not the
           * window's, because the sidebar can be collapsed: the space
           * the box gets depends on both. Below 64rem (1024px) of
           * content width the box takes the whole width and the buttons
           * move to a row of their own underneath (wrapping if they must);
           * from 64rem up they sit beside the box.
           *
           * Why 64rem: the five buttons need about 540px, and the box
           * needs about 450px to show its longest placeholder on one
           * line. Side by side at the default 1100px window (about 830px
           * of content), the box was left with under 300px, so its
           * placeholder wrapped and the second line was cut in half; at
           * the 800px minimum window it was about 50px wide and showed
           * only "Past". Tried and rejected: wrapping the whole row
           * (`flex-wrap` alone) -- the box then shrinks to its minimum
           * before anything wraps, which is the same fault.
           */}
          {/* Toasts never cover this row (the box, Add to Queue, Import,
              Link List and Scan): the toast stack starts below it. See
              KEEP_CLEAR_ATTRIBUTE in ToastContainer. */}
          <div className="@container" data-toasts-keep-clear="">
            <div
              data-testid="url-input-row"
              className="flex flex-col gap-2 @5xl:flex-row @5xl:items-start"
            >
              {/*
               * URL text input. Takes the full width when the buttons are
               * underneath it, and the remaining width when they are beside it.
               */}
              <div className="w-full @5xl:flex-1 @5xl:min-w-0">
                {/*
                 * Controlled textarea bound to `downloadStore.urlInput`.
                 *
                 * Supports both single-URL and multi-URL (one per line) input.
                 * Auto-resizes vertically to fit content, capped at 200px.
                 *
                 * onChange: calls `setUrlInput()` which validates the URL
                 *   in real-time via `parseAppleMusicUrl()` from
                 *   `@/lib/url-parser.ts`. Also triggers auto-resize.
                 * onKeyDown: Enter submits (Shift+Enter inserts newline).
                 *
                 * Border colour changes based on validation state:
                 *  - Red (`border-status-error`) when input is non-empty
                 *    but neither single-URL nor multi-URL is valid.
                 *  - Default (`border-border`) otherwise, with accent
                 *    colour on focus (`focus:border-accent`).
                 *
                 * @see https://react.dev/reference/react-dom/components/textarea
                 */}
                <textarea
                  ref={textareaRef}
                  id="url-input"
                  aria-label="Media URL input"
                  aria-describedby={urlHelpId}
                  aria-invalid={Boolean(urlInput && !canSubmit)}
                  value={urlInput}
                  onChange={(e) => {
                    setUrlInput(e.target.value);
                    // Clear cookie error when URL changes (user is retrying)
                    if (cookieError) setCookieError(null);
                    // Auto-resize textarea to fit content after React updates the value
                    requestAnimationFrame(autoResizeTextarea);
                  }}
                  onKeyDown={handleKeyDown}
                  placeholder={
                    spotifyEnabled
                      ? 'Paste one or more Apple Music or Spotify URLs (one per line)'
                      : 'Paste one or more Apple Music URLs (one per line)'
                  }
                  rows={1}
                  className={`
                  w-full px-3 py-2 text-sm rounded-platform border
                  bg-surface-secondary text-content-primary
                  placeholder-content-tertiary
                  transition-colors resize-none overflow-hidden
                  focus:ring-1 focus:ring-accent
                  ${urlInput && !canSubmit ? 'border-status-error focus:border-status-error' : 'border-border focus:border-accent'}
                `}
                  style={{ minHeight: '38px' }}
                />
              </div>

              {/*
               * The buttons, as one group: beside the box on a wide row,
               * on their own row (wrapping if they must) on a narrow one.
               * `whitespace-nowrap` keeps each label on one line -- a
               * button whose label breaks in two looks broken.
               */}
              <div className="flex flex-wrap items-start gap-2 whitespace-nowrap">
                {/*
                 * "Add to Queue" button.
                 *
                 * Disabled when the URL is invalid (`!urlIsValid`).
                 * Shows a loading spinner when `isSubmitting` is true.
                 * The Plus icon prefixes the button label.
                 *
                 * @see Button component in @/components/common
                 */}
                <Button
                  variant="primary"
                  icon={<Plus size={16} />}
                  loading={isSubmitting || isChecking}
                  disabled={!canSubmit || isChecking}
                  onClick={handleSubmit}
                >
                  Add to Queue
                </Button>
                <Button
                  variant="secondary"
                  icon={<FileDown size={16} />}
                  onClick={handleImportManifest}
                  title="Import a MeedyaDL download record (.meedyadl file)"
                >
                  Import
                </Button>
                {/*
                 * Adds every link in a plain text file. This used to be a
                 * smaller button labelled just ".txt" -- shorter than its
                 * neighbours, with a label that said what kind of file it
                 * wanted but not what it did. Same size and shape as Import
                 * and Scan now, with an icon and a label that says it.
                 */}
                <Button
                  variant="secondary"
                  icon={<ListPlus size={16} />}
                  onClick={handleImportTxtFile}
                  title="Add every link in a text file (.txt, one link per line)"
                >
                  Link List
                </Button>
                <Button
                  variant="secondary"
                  icon={<FolderSearch size={16} />}
                  onClick={handleScanFolder}
                  title="Scan a folder for MeedyaDL download records to download again"
                >
                  Scan
                </Button>
                {/* Icon-only, so the compact padding keeps it from pushing the
                row onto a second line at the minimum window; `self-stretch`
                gives it the same height as the labelled buttons beside it. */}
                <Button
                  variant="ghost"
                  size="sm"
                  className="self-stretch"
                  icon={<MoreVertical size={16} />}
                  onClick={handleAfterQueueOverflowClick}
                  title="Set a one-off action to run after the queue finishes"
                  aria-label="After-queue actions"
                />
              </div>
            </div>
          </div>

          {/*
           * Validation feedback messages (mutually exclusive):
           *  - Red error text when the input has text but URL is invalid.
           *  - Grey helper text when the input is empty (shows supported types).
           */}
          {/* The single-link message says what really happened: a service
              MeedyaDL cannot download from yet (YouTube, BBC iPlayer, and
              Spotify without developer access) is told so, rather than
              being called invalid. */}
          {urlInput && !canSubmit && !isMultiUrl && (
            <p id={urlHelpId} role="alert" className="text-xs text-status-error-text">
              {explainSubmissionCheck(classifyForSubmission(urlInput, submission), submission) ??
                'That link cannot be downloaded.'}
            </p>
          )}
          {urlInput && !canSubmit && isMultiUrl && (
            <p id={urlHelpId} role="alert" className="text-xs text-status-error-text">
              None of these links can be downloaded.{' '}
              {spotifyEnabled
                ? 'MeedyaDL supports Apple Music and Spotify links.'
                : 'MeedyaDL supports Apple Music links.'}
            </p>
          )}
          {!urlInput && (
            <p id={urlHelpId} className="text-xs text-content-tertiary">
              Supports songs, albums, playlists, music videos, and artist pages.
              {spotifyEnabled && ' Spotify links (open.spotify.com) are also accepted.'} Paste
              multiple URLs (one per line) to queue them all.
            </p>
          )}

          {/* Per-service "what gets downloaded" preview card (#911-9).
           * Rendered once the URL parses to a recognised service. Lists
           * the artifacts the current settings will produce for the
           * pasted URL — audio codec, lyrics formats, animated artwork,
           * companions, MV relations, etc. — so the user can see ahead
           * of time what's about to land on disk before hitting "Add to
           * Queue."
           *
           * Hidden when the URL is invalid, empty, or multi-URL with no
           * primary URL (preview against the first valid URL when in
           * batch mode). Anti-pattern 3: this card is the approved
           * alternative to auto-opening the service Settings tab on
           * paste. */}
          {urlInput &&
            urlIsValid &&
            (() => {
              const primaryUrl = isMultiUrl ? (multiUrlInfo?.validUrls[0] ?? '') : urlInput.trim();
              const detected = detectService(primaryUrl);
              return detected ? (
                <ServiceDownloadPreview service={detected} urls={[primaryUrl]} />
              ) : null;
            })()}

          {/* Cookie validation warning -- shown when cookies are expired,
              missing, or invalid. Blocks downloads until cookies are fixed. */}
          {cookieError && (
            // role="alert" (a11y audit Fix 13): this text appears after a
            // button press with nothing to announce it otherwise -- a
            // screen reader user would only find out cookies had expired
            // by stumbling onto this box, not by anything telling them.
            <div
              role="alert"
              className="flex items-start gap-2 p-3 rounded-platform bg-status-warning/10 border border-status-warning/30"
            >
              <span className="text-status-warning-text text-sm mt-0.5">&#9888;</span>
              <div className="flex-1 text-xs text-content-primary">
                <p>{cookieError}</p>
                <TextButton className="mt-1 block" onClick={() => setPage('settings')}>
                  Go to Settings
                </TextButton>
              </div>
            </div>
          )}
        </div>

        {/* =========================================================
         * Section 2: Quality Overrides (collapsible)
         * =========================================================
         * Allows users to override the global audio codec and video
         * resolution for this specific download. When set, the
         * overrides are passed as `GamdlOptions` to the backend.
         * When null, global defaults from settingsStore are used.
         */}
        <div className="rounded-platform border border-border-light">
          {/*
           * Collapsible header -- clicking toggles `showOverrides`.
           * Displays the current global default codec in parentheses
           * so users know what they would override.
           */}
          {/* The app's one expand control (polish pass L3): chevron before
              the title, turning down when open. It used to be an up/down
              arrow at the far right. */}
          <DisclosureButton
            open={showOverrides}
            onClick={() => setShowOverrides(!showOverrides)}
            className="px-4 py-3 text-sm text-content-secondary hover:text-content-primary"
          >
            Quality Overrides{' '}
            {/* "·", not brackets: codec labels such as "Lossless (ALAC)
                (Experimental)" carry their own, and this used to read
                "(default: Lossless (ALAC) (Experimental))". */}
            <span className="text-content-tertiary">
              · default: {SONG_CODEC_LABELS[defaultSongCodec]}
            </span>
          </DisclosureButton>

          {/*
           * Expandable override panel -- only rendered when `showOverrides`
           * is true (conditional rendering). Contains:
           *  - Audio codec Select dropdown
           *  - Video resolution Select dropdown
           *  - "Clear overrides" button (shown only when overrides are set)
           */}
          {showOverrides && (
            <div className="px-4 pb-4 space-y-4 border-t border-border-light pt-4">
              {/*
               * Audio codec override dropdown.
               *
               * Populated from `SONG_CODEC_LABELS` (e.g., 'alac' -> 'Lossless (ALAC)').
               * Selecting an option updates `downloadStore.overrideOptions.song_codec`.
               * Selecting the empty/placeholder option ("Use default") clears
               * the override by setting `overrideOptions` to `null`.
               *
               * @see Select component in @/components/common
               */}
              <Select
                label="Audio Codec"
                description="Override the default audio codec for this download"
                options={codecOptions}
                value={overrideOptions?.song_codec || ''}
                onChange={(e) => {
                  const codec = e.target.value as SongCodec;
                  setOverrideOptions(codec ? { ...overrideOptions, song_codec: codec } : null);
                }}
                placeholder="Use default"
              />

              {/*
               * Video resolution override dropdown.
               *
               * Populated from `VIDEO_RESOLUTION_LABELS` (e.g., '2160p' -> '4K UHD (2160p)').
               * Works identically to the audio codec dropdown above.
               * The resolution value is cast to the `VideoResolution` type
               * via `as VideoResolution`.
               */}
              <Select
                label="Video Resolution"
                description="The highest resolution to accept for this download. This is a ceiling, not a request — you get the closest quality at or below it, so this can never make a video unavailable."
                options={resolutionOptions}
                value={overrideOptions?.music_video_resolution || ''}
                onChange={(e) => {
                  const res = e.target.value;
                  setOverrideOptions(
                    res
                      ? {
                          ...overrideOptions,
                          music_video_resolution: res as VideoResolution,
                        }
                      : null
                  );
                }}
                placeholder="Use default"
              />

              {/*
               * "Clear overrides" button.
               * Only shown when `overrideOptions` is non-null (i.e., at
               * least one override is set). Resets overrides to `null`,
               * meaning global defaults will be used for the next download.
               */}
              {overrideOptions && (
                <Button variant="ghost" size="sm" onClick={() => setOverrideOptions(null)}>
                  Clear overrides
                </Button>
              )}
            </div>
          )}
        </div>
      </div>

      {/* After-queue one-shot context menu (right-click) */}
      {contextMenu && (
        <ContextMenu
          items={afterQueueMenuItems}
          x={contextMenu.x}
          y={contextMenu.y}
          onClose={() => setContextMenu(null)}
        />
      )}
    </div>
  );
}
