/**
 * Copyright (c) 2024-2026 MeedyaSuite
 * Licensed under the MIT License. See LICENSE file in the project root.
 *
 * @file src/App.tsx - Root application component for MeedyaDL
 *
 * This is the top-level React component rendered by main.tsx. It orchestrates
 * the entire application lifecycle from first paint to steady-state operation.
 *
 * Architecture overview:
 * - State management: Zustand stores (uiStore, settingsStore, dependencyStore,
 *   downloadStore, updateStore) provide global state without React Context overhead.
 *   Each store is accessed via selector hooks to minimize re-renders.
 *   @see {@link https://docs.pmnd.rs/zustand/getting-started/introduction} - Zustand docs
 *
 * - IPC bridge: The Tauri event system (`@tauri-apps/api/event`) delivers
 *   real-time events from the Rust backend (progress updates, download lifecycle).
 *   @see {@link https://v2.tauri.app/develop/calling-frontend/} - Tauri calling frontend
 *
 * - Routing: A lightweight page router based on `currentPage` state in uiStore,
 *   avoiding the need for react-router. Pages are swapped via a switch statement.
 *
 * Startup sequence (in order):
 * 1. Platform detection via usePlatform() hook (async, detects OS)
 * 2. Platform-specific CSS theme loaded dynamically
 * 3. Settings loaded from Rust backend via IPC
 * 4. Update check (unconditional, before setup wizard decision; bounded by
 *    an ~8s timeout so a slow/unreachable network can't delay first launch)
 * 5. Dependency checks run in parallel (Python, GAMDL, tools)
 * 6. If dependencies are missing and setup was never completed: either the
 *    setup wizard is shown directly, OR -- if a compatible app update is
 *    available -- the first-run update prompt is shown first, letting the
 *    user choose "Update now" (then relaunch into the wizard on the new
 *    version) or "Continue setup on this version" (shows the wizard
 *    immediately). Exactly one of the two always ends up on screen; a user
 *    is never left with neither.
 * 7. Periodic update timer and tray listener registered
 * 8. Event listeners registered for progress, download lifecycle, and tray
 *
 * @see {@link https://react.dev/reference/react/useEffect} - useEffect lifecycle
 * @see {@link https://react.dev/reference/react/useState} - useState hook
 * @see {@link https://v2.tauri.app/develop/calling-frontend/} - Tauri event system
 */

/**
 * React hooks for component lifecycle and local state.
 * - `useEffect`: runs side effects after render (event listeners, async init)
 * - `useState`: manages local component state (isReady flag)
 * @see {@link https://react.dev/reference/react/useEffect}
 * @see {@link https://react.dev/reference/react/useState}
 */
import { lazy, Suspense, useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';

/**
 * Tauri app info API for retrieving the current app version at runtime.
 * Used to detect unfinished builds (alpha, beta, release candidate, or
 * anything before 1.0 — the backend's `is_unfinished_build`) for the
 * first-load notice.
 * @see {@link https://v2.tauri.app/reference/javascript/api/namespaceapp/}
 */
import { getLaunchVersionInfo } from '@/lib/tauri-commands';

/**
 * Tauri event listener API for receiving events emitted from the Rust backend.
 * `listen<T>(event, handler)` returns an unlisten function for cleanup.
 * Used here to receive: gamdl-output, download-complete, download-error,
 * download-cancelled, download-queued, and tray-check-updates events.
 * @see {@link https://v2.tauri.app/reference/javascript/api/namespacevent/} - Tauri event API
 */
import { listen } from '@tauri-apps/api/event';

/* ─── Hooks ──────────────────────────────────────────────────────────── */

/**
 * Custom hook for runtime OS detection (macOS / Windows / Linux).
 * Returns the platform identifier and loading state, enabling the App
 * component to defer rendering until the correct theme CSS is loaded.
 * @see ./hooks/usePlatform.ts for implementation details
 */
import { usePlatform } from './hooks/usePlatform';

/**
 * Custom hook for dark/light/auto theme override management.
 * Syncs the `theme_override` setting to CSS classes on <html>, enabling
 * manual override of the OS color scheme preference.
 * @see ./hooks/useTheme.ts for implementation details
 */
import { useTheme } from './hooks/useTheme';

/**
 * Custom hook for global keyboard shortcuts (Cmd/Ctrl+D, Cmd/Ctrl+,,
 * Cmd/Ctrl+J, Cmd/Ctrl+Enter). Registers a single window-level keydown
 * listener with cleanup on unmount.
 * @see ./hooks/useKeyboardShortcuts.ts for shortcut definitions
 */
import { useKeyboardShortcuts } from './hooks/useKeyboardShortcuts';
import { useKonamiCode } from './hooks/useKonamiCode';
/** Sets the page title AND the native window title (see Fix 14 below). */
import { setWindowTitle } from './lib/windowTitle';
import { useClipboardMonitor } from './hooks/useClipboardMonitor';
import { activateDevAccess, checkAppRelocation } from './lib/tauri-commands';

/* ─── Zustand Stores ─────────────────────────────────────────────────── */
/*
 * Each store is a Zustand slice providing global state and actions.
 * Selectors `(s) => s.property` are used to subscribe to specific slices
 * of state, preventing unnecessary re-renders when unrelated state changes.
 * @see {@link https://docs.pmnd.rs/zustand/guides/prevent-rerenders-with-use-shallow}
 */

/** UI state: current page, sidebar collapse, setup wizard visibility */
import { useUiStore } from './stores/uiStore';

/** Persistent settings: loaded from and saved to the Rust backend */
import { useSettingsStore } from './stores/settingsStore';

/** Dependency status: tracks Python, GAMDL, and tool installation states */
import { useDependencyStore } from './stores/dependencyStore';

/** Download queue: manages queue items, progress events, and lifecycle */
import { useDownloadStore } from './stores/downloadStore';

/** Update checker: polls for new versions of app components */
import { useUpdateStore, findAppComponentUpdate } from './stores/updateStore';

/** Activity log: accumulates raw subprocess output lines */
import { useActivityStore } from './stores/activityStore';

/**
 * Remote feature-flag snapshot: powers `<FeatureNoticeBanner>` (rendered
 * in MainLayout below the update banner). Refreshed at startup and on the
 * same periodic timer as the update check (see Effect 2 and Effect 4
 * below) -- never a second independent timer. Failures are silently
 * absorbed by the store itself; see `src/stores/featureFlagStore.ts`.
 */
import { useFeatureFlagStore, selectServiceEnabled } from './stores/featureFlagStore';

/* ─── Layout ─────────────────────────────────────────────────────────── */

/**
 * MainLayout provides the persistent chrome: sidebar navigation,
 * status bar, and content area. All page components render inside it.
 * @see ./components/layout/ for layout component implementations
 */
import { MainLayout } from './components/layout';
import { PageLoading } from './components/layout/PageLoading';

/* ─── Page Components ────────────────────────────────────────────────── */

/**
 * DownloadForm: URL input and option configuration for new downloads.
 * DownloadQueue: Real-time view of all queued/active/completed downloads.
 */
import { DownloadForm, DownloadQueue, HistoryPage, ActivityLog } from './components/download';

/*
 * Help, Updates and Settings are loaded the first time they are opened,
 * not at start-up (polish pass M12). Help carries every help page's text
 * (about 350 kB) and, with Updates, the Markdown and HTML libraries
 * (about 320 kB) that nothing else uses; Settings is the largest set of
 * screens after those (about 150 kB). Loading them up front made
 * MeedyaDL's start-up script 1.46 MB -- nearly three times the size Vite
 * warns about -- and every launch paid for it, although most launches
 * never open any of them. `PageLoading` fills the short wait the first
 * time one is opened.
 *
 * Each import names the component's own file, not its folder's index:
 * the indexes are imported elsewhere for types only, and pointing a lazy
 * import at an index would only work while nothing else imports a value
 * from it.
 */
const UpdatesPage = lazy(() =>
  import('./components/updates/UpdatesPage').then((m) => ({ default: m.UpdatesPage }))
);

/**
 * LibraryScanPage (Phase 5 / #717): scan an existing on-disk music library
 * via the existing `scan_folder_for_manifests` IPC, then offer to re-download
 * gaps (missing tracks, format upgrades, content updates from Apple Music).
 */
import { LibraryScanPage } from './components/library/LibraryScanPage';

/** SettingsPage: Full application settings editor with save/reset (loaded when first opened). */
const SettingsPage = lazy(() =>
  import('./components/settings/SettingsPage').then((m) => ({ default: m.SettingsPage }))
);

/** HelpViewer: In-app help documentation and FAQ (loaded when first opened). */
const HelpViewer = lazy(() =>
  import('./components/help/HelpViewer').then((m) => ({ default: m.HelpViewer }))
);

/**
 * SetupWizard: Multi-step guided setup shown on first run or when
 * required dependencies (Python, GAMDL) are missing.
 * @see ./components/setup/ for wizard step implementations
 */
import { SetupWizard } from './components/setup';

/* ─── Common Components ──────────────────────────────────────────────── */

/** LoadingSpinner: Animated spinner shown during async loading states */
import { LoadingSpinner } from './components/common';

/**
 * PrereleaseNoticeModal: First-load notice shown on each new pre-release
 * version launch. Warns about instability and offers stable release install.
 * @see ./components/common/PrereleaseNoticeModal.tsx
 */
import { Modal } from './components/common/Modal';
import PrereleaseNoticeModal from './components/common/PrereleaseNoticeModal';
import CrashReportOptInModal from './components/common/CrashReportOptInModal';
import SpotifyConsentModal from './components/common/SpotifyConsentModal';
/**
 * AppRelocationModal: macOS "tidy into /Applications/MeedyaSuite" offer
 * (#1057). Shown at most once, gated on `relocation_declined`.
 * @see ./components/common/AppRelocationModal.tsx
 */
import AppRelocationModal from './components/common/AppRelocationModal';
/**
 * FirstRunUpdatePrompt: first-run "an app update is available" prompt.
 * Takes precedence over the setup wizard on a fresh install/launch when a
 * compatible app update is available, offering "Update now" or "Continue
 * setup on this version" -- always resolving to one of the two.
 * @see ./components/common/FirstRunUpdatePrompt.tsx
 */
import FirstRunUpdatePrompt from './components/common/FirstRunUpdatePrompt';

/* ─── Styles ─────────────────────────────────────────────────────────── */

/**
 * Base theme CSS: defines CSS custom properties (--color-*, --spacing-*, etc.)
 * shared across all platform themes. Platform-specific themes (macos.css,
 * windows.css, linux.css) are loaded dynamically in the platform useEffect.
 */
import './styles/themes/base.css';

/**
 * High-contrast accessibility theme: overrides base/platform tokens with
 * maximum-contrast values when the `high-contrast` class is present on <html>.
 * Must be imported after base.css so its selectors can override the defaults.
 */
import './styles/themes/a11y-high-contrast.css';

/**
 * Colour vision deficiency (CVD) accessible theme: overrides status colour
 * tokens with CVD-friendly palettes when a `cvd-*` class is present on <html>.
 * Must be imported after base.css so its selectors can override the defaults.
 */
import './styles/themes/a11y-colour-blind.css';

/* ─── i18n ──────────────────────────────────────────────────────────── */

/**
 * Internationalization setup using i18next.
 * `initI18n` initializes the translation system with OS language detection.
 * Must be called before any component uses `useTranslation()`.
 * `changeUiLanguage` switches to a specific language, fetching its
 * translation file first if needed -- see that function's own comment in
 * `lib/i18n.ts` for why calling i18next's own `changeLanguage()` directly
 * on an unfetched language used to leave the screen silently in English.
 * @see ./lib/i18n.ts for configuration details
 */
import { initI18n, changeUiLanguage, systemLanguageOrEnglish } from './lib/i18n';

/* ─── Types ──────────────────────────────────────────────────────────── */

/**
 * GamdlProgress: TypeScript interface for the `gamdl-output` event payload.
 * Contains a download_id and a discriminated union GamdlOutputEvent.
 * Mirrors the Rust struct `GamdlProgress` serialized via serde.
 * @see ./types/index.ts for the full type definition
 */
import type { GamdlProgress, ActivityLogEntry, ComponentUpdate } from './types';
import { showBackendError, showError } from '@/lib/errorMessages';
import { showAppNotification, type AppNotificationEvent } from '@/lib/appNotifications';
import { showKeyStoreNotices } from '@/lib/keyStoreNotices';

/**
 * The root component that serves as the entry point for the application UI.
 *
 * On mount, it:
 * 1. Detects the current platform (macOS/Windows/Linux)
 * 2. Loads the appropriate platform theme CSS
 * 3. Loads settings from the backend
 * 4. Checks if dependencies are installed (Python, GAMDL)
 * 5. Shows the setup wizard if dependencies are missing and setup was never
 *    completed -- unless a compatible app update is available, in which case
 *    the first-run update prompt is shown first so the user can choose
 *    between updating immediately or continuing setup on the current version
 * 6. Auto-checks for updates if enabled in settings
 * 7. Listens for GAMDL progress events from the backend
 * 8. Listens for system tray events (update check trigger)
 */
function App() {
  /*
   * ─── Platform Detection ────────────────────────────────────────────
   * usePlatform() asynchronously detects the OS via Tauri's OS plugin.
   * `platform` is 'macos' | 'windows' | 'linux'; `platformLoading` is
   * true until detection completes. We block rendering until this resolves
   * so that the correct theme CSS is loaded before any UI paints.
   * @see ./hooks/usePlatform.ts
   */
  const { platform, isLoading: platformLoading } = usePlatform();

  /*
   * ─── Theme Override ─────────────────────────────────────────────────
   * useTheme() reads the `theme_override` setting from the settings store
   * and applies the appropriate CSS class ('theme-dark' or 'theme-light')
   * to the <html> element. When set to null (auto), no class is applied
   * and the OS media query controls dark/light mode.
   * @see ./hooks/useTheme.ts
   */
  useTheme();

  /*
   * ─── Keyboard Shortcuts ────────────────────────────────────────────
   * Registers global keyboard shortcuts (Cmd/Ctrl+D, Cmd/Ctrl+,,
   * Cmd/Ctrl+J, Cmd/Ctrl+Enter) via a single window-level keydown listener.
   * Shortcuts are suppressed when focus is in form elements to avoid
   * interfering with text editing. Cleanup is automatic on unmount.
   * @see ./hooks/useKeyboardShortcuts.ts
   */
  useKeyboardShortcuts();

  /*
   * ─── Developer Access (Konami Code) ────────────────────────────────
   * Hidden gesture: ↑↑↓↓←→←→BA triggers a passphrase prompt.
   * On correct passphrase, developer features are unlocked.
   */
  const [showDevPrompt, setShowDevPrompt] = useState(false);
  const [devPassphrase, setDevPassphrase] = useState('');
  // Opening the developer-access passphrase prompt when the key sequence is entered.
  const handleKonami = useCallback(() => setShowDevPrompt(true), []);
  useKonamiCode(handleKonami);

  // Sends the typed passphrase for checking, closes the prompt and, on success,
  // records `dev_access_enabled` in the page's copy of the settings.
  const handleDevSubmit = useCallback(async () => {
    // Do not even ask when nothing has been typed (#1162). The backend refuses
    // an empty passphrase too, but sending one would burn one of the five
    // attempts allowed per minute for no reason.
    if (devPassphrase.trim().length === 0) return;
    const ok = await activateDevAccess(devPassphrase);
    setShowDevPrompt(false);
    setDevPassphrase('');
    if (ok) {
      // Activation writes only `dev_access_enabled = true`, so only that
      // field is updated here. Reloading every setting from disk would throw
      // away unsaved changes on the Settings screen (#1439).
      useSettingsStore.getState().syncSaved({ dev_access_enabled: true });
    }
  }, [devPassphrase]);

  /*
   * ─── Local State ───────────────────────────────────────────────────
   * `isReady` gates the entire UI. It becomes `true` only after:
   * 1. Platform detection completes
   * 2. Platform-specific theme CSS is dynamically imported
   * This prevents a flash of unstyled content (FOUC).
   * @see {@link https://react.dev/reference/react/useState}
   */
  const [isReady, setIsReady] = useState(false);

  /*
   * ─── UI Store Selectors ────────────────────────────────────────────
   * Zustand selector pattern: `useStore((s) => s.field)` subscribes only
   * to that specific field, so this component only re-renders when
   * `currentPage` or `showSetupWizard` changes -- not on any UI store update.
   * @see {@link https://docs.pmnd.rs/zustand/guides/prevent-rerenders-with-use-shallow}
   */
  /** The currently active navigation page (drives the page router below) */
  const currentPage = useUiStore((s) => s.currentPage);
  /** Translation function -- used below to build the per-page document title. */
  const { t } = useTranslation();

  /**
   * Fix 14 (a11y audit): nothing updated the OS window/tab title when
   * the in-app page changed, so every page showed the same title --
   * someone switching between MeedyaDL and another app via the OS
   * window switcher, or reading it from a screen reader's window list,
   * had no way to tell Download apart from Settings without switching
   * to the app and looking. Reuses the same `nav.<page>` translation
   * keys the sidebar already uses, so the wording always matches.
   *
   * It goes through `setWindowTitle()`, which also sets the NATIVE window
   * title: Tauri does not copy `document.title` onto the window, so until
   * October 2026 this only ever changed a title nobody outside the page
   * could see, and the window switcher kept saying "MeedyaDL".
   */
  useEffect(() => {
    const pageLabel = t(`nav.${currentPage}`);
    // "MeedyaDL" is written literally, not looked up as `t('app.name')`
    // -- this project's rule is that the product name is never routed
    // through translation (see index.html's <title>, and
    // check_i18n.py's UNUSED_KEY_EXCEPTIONS entry for `app.name`,
    // which documents the same rule for that key specifically).
    setWindowTitle(`${pageLabel} — MeedyaDL`);
  }, [currentPage, t]);
  /** Whether the setup wizard overlay is visible (first-run or missing deps) */
  const showSetupWizard = useUiStore((s) => s.showSetupWizard);
  /** Whether the first-run "app update available" prompt is visible (takes precedence over the wizard) */
  const showFirstRunUpdatePrompt = useUiStore((s) => s.showFirstRunUpdatePrompt);
  /** Action to show/hide the setup wizard */
  const setShowSetupWizard = useUiStore((s) => s.setShowSetupWizard);

  /*
   * ─── Settings Store Selectors ──────────────────────────────────────
   * `loadSettings` triggers an IPC call to the Rust backend to fetch
   * persisted settings from disk (JSON file in the app data directory).
   * `sidebarCollapsed` is the only reactive setting App.tsx needs --
   * subscribing to the entire `settings` object would cause App (and
   * its entire subtree) to re-render on any settings change.
   * @see ./stores/settingsStore.ts
   */
  const loadSettings = useSettingsStore((s) => s.loadSettings);
  const sidebarCollapsedSetting = useSettingsStore((s) => s.settings.sidebar_collapsed);
  /**
   * The chosen UI language, read reactively so Effect 3b below re-runs
   * the moment it changes -- whether that's settings loading for the
   * first time at startup, or someone picking a different language from
   * the Settings > General dropdown while the app is already open. Empty
   * string means "no explicit choice; follow the OS/browser language",
   * which `initI18n()` already handles in Effect 2 above.
   */
  const uiLanguageSetting = useSettingsStore((s) => s.settings.ui_language);

  /*
   * ─── Dependency Store Selectors ────────────────────────────────────
   * `checkAll` runs parallel IPC calls to check Python, GAMDL, and tool
   * installation status. The dependency readiness check is done imperatively
   * via `useDependencyStore.getState()` inside Effect 2, rather than via
   * reactive subscriptions, because App only needs to check this once at
   * startup. The setup wizard visibility is controlled by `showSetupWizard`.
   * @see ./stores/dependencyStore.ts
   */
  const checkAll = useDependencyStore((s) => s.checkAll);

  /*
   * ─── Update Store Selector ─────────────────────────────────────────
   * `checkForUpdates` triggers an IPC call to check all component versions
   * against their latest available versions (PyPI for GAMDL, GitHub for app).
   * @see ./stores/updateStore.ts
   */
  const checkForUpdates = useUpdateStore((s) => s.checkForUpdates);

  /*
   * ─── Download Store Selectors ──────────────────────────────────────
   * These handlers process real-time events from the Rust backend:
   * - handleProgressEvent: updates progress bars, track info, speed/ETA
   * - handleDownloadComplete: marks a queue item as 'complete'
   * - handleDownloadError: marks a queue item as 'error' with message
   * - handleDownloadCancelled: marks a queue item as 'cancelled'
   * - refreshQueue: re-fetches the full queue status from the backend
   * @see ./stores/downloadStore.ts
   */
  const handleProgressEvent = useDownloadStore((s) => s.handleProgressEvent);
  const handleDownloadComplete = useDownloadStore((s) => s.handleDownloadComplete);
  const handleDownloadError = useDownloadStore((s) => s.handleDownloadError);
  const handleDownloadCancelled = useDownloadStore((s) => s.handleDownloadCancelled);
  const refreshQueue = useDownloadStore((s) => s.refreshQueue);

  /*
   * ─── Clipboard Monitor ─────────────────────────────────────────────
   *
   * Polls the system clipboard for supported URLs (e.g., Apple Music)
   * and shows an actionable toast when one is detected. Controlled by
   * the `clipboard_monitoring` setting (default: enabled).
   *
   * @see ./hooks/useClipboardMonitor.ts
   */
  useClipboardMonitor(isReady);

  /*
   * ─── Effect 1: Platform Theme Application ──────────────────────────
   *
   * Once platform detection completes, this effect:
   * 1. Adds a CSS class `platform-{macos|windows|linux}` to the <html> element,
   *    enabling platform-conditional CSS selectors throughout the app
   *    (e.g., `.platform-macos .sidebar { ... }`)
   * 2. Dynamically imports the platform-specific CSS theme file using
   *    Vite's code-splitting (`import()` expression). This ensures only
   *    the relevant theme CSS is downloaded, not all three.
   * 3. Sets `isReady = true` to unblock the rest of the UI
   *
   * Dependencies: [platform, platformLoading] -- re-runs if platform changes
   * (practically runs once since platform is detected once on startup).
   *
   * @see {@link https://react.dev/reference/react/useEffect} - useEffect docs
   * @see {@link https://vite.dev/guide/features.html#dynamic-import} - Vite dynamic imports
   */
  useEffect(() => {
    if (!platformLoading && platform) {
      /* Add the platform class to <html> for CSS targeting */
      document.documentElement.classList.add(`platform-${platform}`);

      /*
       * Dynamically import the platform-specific theme CSS.
       * Vite splits these into separate chunks so only the needed theme loads.
       * The import() call is fire-and-forget; CSS is applied as a side effect
       * once the module is evaluated by the browser.
       */
      switch (platform) {
        case 'macos':
          import('./styles/themes/macos.css');
          break;
        case 'windows':
          import('./styles/themes/windows.css');
          break;
        default:
          /* Linux, FreeBSD, and other Unix-like platforms use the Linux theme */
          import('./styles/themes/linux.css');
          break;
      }

      /* Mark the app as ready -- this unblocks the loading screen below */
      setIsReady(true);
    }
  }, [platform, platformLoading]);

  /*
   * ─── Effect 2: Application Initialization ──────────────────────────
   *
   * Runs once `isReady` becomes true (i.e., after the platform theme loads).
   * This is the core startup sequence:
   *
   * 1. `loadSettings()` -- IPC call to Rust `get_settings` command.
   *    Returns persisted AppSettings or defaults if first run.
   *    Populates the settingsStore so all components have access.
   *
   * 2. `checkAll()` -- IPC calls to check Python, GAMDL, and tool status.
   *    Runs checks in parallel for faster startup.
   *
   * 3. `isReady_deps()` -- derived check: returns false if any required
   *    dependency is missing. If false, the setup wizard is shown.
   *
   * The async IIFE pattern (`const initialize = async () => { ... }; initialize()`)
   * is used because useEffect callbacks cannot be async directly.
   *
   * Dependencies: stable references from Zustand stores (won't cause re-runs).
   *
   * @see {@link https://react.dev/reference/react/useEffect#fetching-data-with-effects}
   */
  useEffect(() => {
    /* Gate: don't initialize until platform theme is loaded */
    if (!isReady) return;

    // Start-up sequence: translations, settings, then everything that needs them.
    const initialize = async () => {
      /* Step 0: Finish starting the translation system. English was set up
       * in main.tsx before the first render; this fetches the system's
       * language when MeedyaDL has a translation for it. */
      await initI18n();

      /* Step 1: Load settings from the Rust backend via IPC (get_settings command) */
      await loadSettings();

      /* Step 1.5 used to live here: reading `ui_language` out of the
       * just-loaded settings and calling `i18next.changeLanguage()` on
       * it directly. That call was moved into its own reactive effect
       * below (search this file for "uiLanguageSetting"), for two
       * reasons: it now goes through `changeUiLanguage()`, which fetches
       * the chosen language's translation file first -- calling
       * `changeLanguage()` on a language nobody had fetched is exactly
       * why picking a new language used to need two restarts before it
       * actually showed up (see that function's comment in lib/i18n.ts)
       * -- and a reactive effect also picks up a language switch made
       * *while the app is already running*, from Settings > General,
       * with no restart needed at all. A one-off read here, like this
       * used to be, could only ever catch the language at startup. */

      /* Step 2: Check for app updates BEFORE dependency checks.
       * On first launch the installed version may already be outdated, so we
       * check for updates early. If a compatible app update is available and
       * setup was never completed, Step 4 below shows the first-run update
       * prompt instead of jumping straight to the wizard, letting the user
       * choose to update first or continue setup on the current version. The
       * check is unconditional (ignores the auto_check_updates setting)
       * because first-launch users haven't configured anything yet.
       *
       * Bounded by an ~8s timeout via Promise.race: on a network that drops
       * packets rather than refusing the connection, an unbounded await here
       * would delay the entire startup sequence (and therefore the setup
       * wizard) by however long the underlying HTTP client takes to give up.
       * A late-arriving result after the timeout still reaches the user
       * normally via the update banner in the main UI (checkForUpdates()
       * itself isn't cancelled -- only this startup gate stops waiting on
       * it). Failures (network unavailable, timeout) are non-fatal; the
       * flow proceeds as if no update were available. */
      let appComponent: ComponentUpdate | undefined;
      try {
        const STARTUP_UPDATE_CHECK_TIMEOUT_MS = 8000;
        const updateResult = await Promise.race([
          checkForUpdates(),
          new Promise<null>((resolve) => {
            setTimeout(() => resolve(null), STARTUP_UPDATE_CHECK_TIMEOUT_MS);
          }),
        ]);
        if (updateResult) {
          appComponent = findAppComponentUpdate(updateResult.components);
        } else {
          console.info(
            '[startup] Update check did not complete within 8s — proceeding to dependency ' +
              'checks/setup wizard without waiting. A late result will still surface via the ' +
              'update banner once it arrives.'
          );
        }
      } catch {
        /* Non-fatal: network may be unavailable on first launch */
      }

      /* Step 2b: Feature-flag snapshot refresh (non-blocking).
       *
       * Fires a network refresh of the remote feature-flag snapshot at
       * startup, mirroring the update check immediately above --
       * imperative getState() read, in-flight guard -- but deliberately
       * NOT awaited or timeout-raced: unlike the update check, nothing
       * downstream (the setup-wizard decision, dependency checks) depends
       * on this resolving first, so there's no reason to hold up startup
       * for it. `useFeatureFlagStore`'s `load()` never rejects -- IPC /
       * network / rate-limit failures are absorbed internally and simply
       * leave the last-known-good snapshot in place (see the
       * silent-fetch-failure invariant documented on that store and on
       * `FeatureNoticeBanner`) -- so there is nothing to catch here. */
      if (!useFeatureFlagStore.getState().isLoading) {
        useFeatureFlagStore.getState().load();
      }

      /* Step 3: Check all dependency statuses in parallel via IPC */
      await checkAll();

      /*
       * Step 4: Decide between the setup wizard and the first-run update
       * prompt when dependencies are missing AND setup has never been
       * completed.
       *
       * If the user has completed setup before (`setup_completed: true`),
       * skip both overlays even if some deps are missing — they may have been
       * intentionally removed, or the app was updated and detection is
       * temporarily broken. The user can always re-run the wizard from Settings.
       *
       * We read the latest state imperatively via getState() rather than
       * using the reactive selectors, because at this point the async
       * `checkAll()` has just completed and we need the freshest snapshot.
       *
       * When a first-run wizard IS needed, a compatible app update changes
       * which overlay appears first: the first-run update prompt (Step 4a)
       * takes precedence over the wizard so the user can choose to update
       * immediately (which relaunches into the wizard on the new version)
       * or continue setup on the current version. Exactly one of the two
       * is shown here — never neither, never both stacked. This deliberately
       * does NOT consult `UpdateCheckResult.has_updates`: that aggregate
       * flag also goes true whenever GAMDL is simply "not installed yet"
       * (the normal state of a fresh install), which would suppress the
       * wizard on essentially every first launch. `appComponent` from
       * Step 2 already narrows this to the app's own update specifically.
       */
      const depState = useDependencyStore.getState();
      const settingsState = useSettingsStore.getState();
      const requiredToolsReady =
        depState.tools.length > 0 &&
        depState.tools.filter((t) => t.required).every((t) => t.installed);
      const depsReady = !!(
        depState.python?.installed &&
        depState.gamdl?.installed &&
        requiredToolsReady
      );
      const needsFirstRunWizard = !depsReady && !settingsState.settings.setup_completed;
      if (needsFirstRunWizard) {
        if (appComponent?.tag_name) {
          // Step 4a: first-run update prompt takes precedence over the wizard.
          useUiStore.getState().setShowFirstRunUpdatePrompt(true, {
            tagName: appComponent.tag_name,
            latestVersion: appComponent.latest_version,
          });
        } else {
          setShowSetupWizard(true);
        }
      }

      /*
       * Step 5: Pre-release first-load notice.
       *
       * On the first launch of a new unfinished build (alpha, beta, release
       * candidate, or anything before 1.0), show a
       * modal informing the user about the pre-release status, potential
       * bugs, and verbose logging behaviour. The version change is detected
       * by comparing the current app version against `last_seen_version`
       * (which the Rust backend updates in load_settings_at_startup()).
       *
       * The notice is suppressed if the setup wizard or the first-run update
       * prompt is shown (to avoid modal stacking) — it will appear on the
       * next launch after setup.
       */
      try {
        // Both of these now come from the backend, and both used to be
        // worked out here — wrongly.
        //
        // "Is this an unfinished build?" was written out again in this
        // file, and the page's copy said only "does the version start
        // with 0." That was complete while the app was pre-1.0 and wrong
        // every day since, so this notice had not appeared on a single
        // alpha, beta or release candidate since 1.0 shipped (#216).
        //
        // "Has the version changed since last time?" was read from the
        // stored last-seen version — which startup overwrites with the
        // CURRENT version before this page ever loads. So the two were
        // always equal, this was always false, and the screen had never
        // appeared once (#387). The backend keeps the real previous
        // version in memory for the run and hands it over here.
        //
        // A reviewer pointed out the command existed but nothing called
        // it, which left both faults exactly as they were.
        const launch = await getLaunchVersionInfo();
        const isPrerelease = launch.isUnfinishedBuild;
        const versionChanged = launch.isFirstLaunchAfterUpgrade;
        const uiStateForNotice = useUiStore.getState();

        if (
          isPrerelease &&
          versionChanged &&
          !uiStateForNotice.showSetupWizard &&
          !uiStateForNotice.showFirstRunUpdatePrompt
        ) {
          useUiStore.getState().setShowPrereleaseNotice(true);
        }

        // Show crash report opt-in prompt on first launch (after setup wizard).
        //
        // Not while the pre-release notice is showing: the two could open
        // together on the first launch of a new pre-release, and Escape
        // meant for the notice also closed this question — recording "no"
        // for good, unseen (stand-in review, 24 Sept 2026). Held back, it
        // is simply asked at the next launch: `crash_report_prompt_shown`
        // is only set once the question has really been answered.
        if (
          !settingsState.settings.crash_report_prompt_shown &&
          settingsState.settings.setup_completed &&
          !uiStateForNotice.showSetupWizard &&
          !uiStateForNotice.showFirstRunUpdatePrompt &&
          !useUiStore.getState().showPrereleaseNotice
        ) {
          useUiStore.getState().setShowCrashReportPrompt(true);
        }
      } catch {
        /* Non-fatal: version check failure shouldn't block app startup */
      }

      /*
       * Step 6: macOS self-relocation offer (#1057).
       *
       * Runs AFTER settings have loaded (Step 1 above), so
       * `relocation_declined` reflects the user's persisted choice. On
       * macOS, if MeedyaDL is running from a bare /Applications install
       * (not yet consolidated into /Applications/MeedyaSuite) and the
       * user hasn't already said "Not now", offer to move it in.
       * Suppressed while the setup wizard or another first-launch modal
       * is about to show, to avoid stacking overlays on top of each
       * other. Also suppressed while an app update is pending a restart
       * or actively downloading -- relocation relaunches the app in
       * place, and doing that with an update still in flight would cost
       * the user a second restart without either updating or completing
       * setup. Failures are non-fatal — the offer is entirely optional.
       */
      try {
        const offer = await checkAppRelocation();
        const uiState = useUiStore.getState();
        const updateState = useUpdateStore.getState();
        if (
          offer.eligible &&
          offer.destination &&
          !settingsState.settings.relocation_declined &&
          !uiState.showSetupWizard &&
          !uiState.showPrereleaseNotice &&
          !uiState.showCrashReportPrompt &&
          !uiState.showFirstRunUpdatePrompt &&
          !updateState.isDownloadingUpdate &&
          !updateState.updateInstalled
        ) {
          uiState.setShowAppRelocationPrompt(true, offer.destination);
        }
      } catch {
        /* Non-fatal: relocation offer is optional and macOS-only */
      }

      /*
       * There used to be a notification "permission preflight" here
       * (#658). It is gone (#1431): on desktop systems the notification
       * plugin always answers "granted" without asking anyone, so it never
       * did anything. Whether notifications are allowed is the operating
       * system's own setting; Settings > General > Notifications has a
       * test button and says where to look.
       */
    };

    initialize().catch((err) => {
      console.error('App initialization failed:', err);
      showError(
        'MeedyaDL did not finish starting up, so some features may not work. Quit and reopen MeedyaDL; if this keeps happening, report it from Settings > Advanced > Error Reporting.',
        err
      );
    });
  }, [isReady, loadSettings, checkAll, checkForUpdates, setShowSetupWizard]);

  /*
   * ─── Effect 3: Sync Sidebar State from Settings ────────────────────
   *
   * After settings load, copy the remembered sidebar position out of the
   * settings and into the UI store. This uses `useUiStore.getState()` to
   * reach the store imperatively (outside the React render cycle), which
   * is a valid Zustand pattern for one-off state synchronization.
   *
   * Both answers are applied. This used to be wrapped in
   * `if (sidebarCollapsedSetting)`, so a remembered "expanded" did
   * nothing at all -- it only ever looked right because "expanded" also
   * happens to be the UI store's own starting value. Now that the setting
   * is written back whenever the sidebar is toggled (#1175), "expanded"
   * is a real choice someone made and has to be honoured like any other.
   *
   * Dependency: [sidebarCollapsedSetting] -- re-runs when the setting changes.
   *
   * @see {@link https://docs.pmnd.rs/zustand/guides/practice-with-no-store-actions}
   */
  useEffect(() => {
    useUiStore.getState().setSidebarCollapsed(sidebarCollapsedSetting);
  }, [sidebarCollapsedSetting]);

  /*
   * ─── Effect 3b: Apply the UI Language, Live ────────────────────────
   *
   * Re-applies `ui_language` every time it changes: once at startup,
   * right after Effect 2 loads settings for the first time, and again
   * immediately if the user picks a different language from Settings >
   * General while the app is already running.
   *
   * That second case used to not work at all. `ui_language` was only
   * ever read once, inside Effect 2's one-shot startup sequence, so
   * choosing a different language while MeedyaDL was open did nothing
   * until it was closed and reopened -- and even then, the FIRST restart
   * silently kept showing English (see `changeUiLanguage()` in
   * lib/i18n.ts for exactly why). This effect fixes both problems at
   * once: reacting to the setting like this means a language switch
   * applies straight away, with no restart needed at all, and
   * `changeUiLanguage()` fetches the chosen language's file before
   * switching to it, so even the very first time this runs -- at
   * startup -- it works without a second restart.
   *
   * An empty string means "Auto": follow the system's language. That has
   * to be applied too, not skipped. Skipping it meant choosing "Auto"
   * after "Deutsch" left the app in German (stand-in review, 24 Sept 2026).
   *
   * A language file that cannot be loaded is reported, not swallowed:
   * the screen staying in English with no word of why was the failure.
   *
   * Dependency: [uiLanguageSetting] -- re-runs whenever the setting
   * changes, the same pattern Effect 3 above uses for the sidebar.
   */
  useEffect(() => {
    // "Auto" (empty) means the system language when MeedyaDL has it, else
    // English — never a language that has no file.
    const target = uiLanguageSetting || systemLanguageOrEnglish();
    changeUiLanguage(target).catch((err: unknown) => {
      // changeUiLanguage's own message is a plain sentence; anything else
      // (an unexpected failure) gets the fallback, details folded away.
      showBackendError(
        'MeedyaDL could not change the language, so it has not changed. Restart MeedyaDL and choose it again.',
        err,
        { type: 'warning', key: 'ui-language' }
      );
    });
  }, [uiLanguageSetting]);

  /*
   * ─── Effect 4: Auto-Update Check and Tray Listener ─────────────────
   *
   * Two responsibilities:
   *
   * A) Auto-check for updates on startup:
   *    Reads `auto_check_updates` from settings imperatively (getState())
   *    to avoid subscribing to the full settings object. If enabled,
   *    fires `checkForUpdates()` which calls the Rust `check_all_updates`
   *    command. Failures are silently caught -- update checking is non-critical.
   *
   * B) System tray "Check for Updates" listener:
   *    The Rust backend emits a `tray-check-updates` event when the user
   *    clicks the "Check for Updates" item in the OS system tray context menu.
   *    This listener triggers the same update check flow.
   *    @see {@link https://v2.tauri.app/develop/calling-frontend/} - Tauri events
   *
   * Cleanup: The returned function unsubscribes the tray event listener
   * to prevent memory leaks if the component unmounts.
   *
   * Dependencies: [isReady, checkForUpdates]
   */
  useEffect(() => {
    /* Gate: wait until the app is fully initialized */
    if (!isReady) return;

    /*
     * Read update settings imperatively from the store snapshot.
     * Using getState() avoids adding `settings` to the dependency array,
     * which would cause this effect to re-run whenever any setting changes.
     */
    const { auto_check_updates: autoCheck, update_check_interval_hours: intervalHours } =
      useSettingsStore.getState().settings;

    /* Startup check is now handled in Effect 2 (before setup wizard decision),
     * so we skip it here to avoid a redundant duplicate check. Effect 2 runs
     * the check unconditionally (even for first-launch users who haven't
     * configured auto_check_updates yet). This Effect only handles the
     * periodic timer and tray listener. */

    /*
     * Periodic check timer. When enabled, checks for updates every N hours
     * while the app is running. The isChecking guard prevents overlapping
     * checks if the user manually triggers one during the interval.
     * Changes to interval setting take effect on app restart.
     */
    let intervalId: ReturnType<typeof setInterval> | undefined;
    if (autoCheck && intervalHours > 0) {
      const intervalMs = intervalHours * 60 * 60 * 1000;
      intervalId = setInterval(() => {
        const { isChecking } = useUpdateStore.getState();
        if (!isChecking) {
          checkForUpdates().catch(() => {});
        }

        /* Piggyback the feature-flag snapshot refresh onto this SAME
         * timer tick -- deliberately not a second setInterval. Same
         * imperative getState() + in-flight guard shape as the update
         * check immediately above. `load()` never rejects (see
         * featureFlagStore.ts), so there's nothing to catch. */
        if (!useFeatureFlagStore.getState().isLoading) {
          useFeatureFlagStore.getState().load();
        }
      }, intervalMs);
    }

    /*
     * Register a listener for the 'tray-check-updates' Tauri event.
     * The `listen()` call is async, so we store the unlisten function
     * in a closure variable for cleanup.
     */
    let unlistenTray: (() => void) | undefined;
    // Listens for the tray menu's "check for updates" choice. Tauri events:
    // https://v2.tauri.app/develop/calling-frontend/#event-system
    const setupTrayListener = async () => {
      try {
        unlistenTray = await listen('tray-check-updates', () => {
          checkForUpdates().catch(() => {});
        });
      } catch {
        /* Tauri API unavailable (running in browser dev mode) */
      }
    };
    setupTrayListener();

    /* Cleanup: unsubscribe from tray events and periodic timer on unmount */
    return () => {
      unlistenTray?.();
      if (intervalId) clearInterval(intervalId);
    };
  }, [isReady, checkForUpdates]);

  /*
   * ─── Effect 4a2: the one-off after-queue action has been used ─────────
   *
   * The backend clears `after_queue_once` ("shut down / hibernate / … once,
   * when the queue finishes") on disk after using it, then sends this
   * event. Without it, this page's copy kept the old value: the status bar
   * showed a finished action as still armed, and a later Save used to
   * write it back so it fired again, unasked. Save no longer does that (the
   * backend keeps the disk value), but the screen should still tell the
   * truth.
   */
  useEffect(() => {
    if (!isReady) return;

    let unlistenOnce: (() => void) | undefined;
    // Subscribes to the backend's "one-off after-queue action was used up" event.
    const setup = async () => {
      try {
        unlistenOnce = await listen('after-queue-once-used', () => {
          // Not `updateSettings`: that marks the Settings screen as having
          // unsaved changes, and this is not a change the person made.
          useSettingsStore.getState().syncAfterQueueOnce(null);
        });
      } catch {
        /* Tauri API unavailable */
      }
    };
    setup();

    return () => unlistenOnce?.();
  }, [isReady]);

  /*
   * ─── Effect 4b: macOS About Menu → Help > About ────────────────────
   *
   * Listens for the 'navigate-help-about' event emitted by the custom
   * macOS app menu when the user clicks "About MeedyaDL". Navigates to
   * the in-app Help > About page instead of showing the default macOS
   * About dialog.
   */
  useEffect(() => {
    if (!isReady) return;

    let unlistenAbout: (() => void) | undefined;
    // Subscribes to the tray/menu request to open the Help "About" page.
    const setup = async () => {
      try {
        unlistenAbout = await listen('navigate-help-about', () => {
          useUiStore.getState().navigateToHelp('about');
        });
      } catch {
        /* Tauri API unavailable */
      }
    };
    setup();

    return () => unlistenAbout?.();
  }, [isReady]);

  /*
   * ─── Effect 4c: Clear paused-service toasts when a service returns ──
   *
   * `DownloadForm` raises a persistent, keyed error toast
   * (`feature-paused-service-<id>`) when the user tries to queue a URL for
   * a service the feature-availability snapshot says is paused. Persistent
   * toasts don't auto-dismiss, so when a later refresh flips that service
   * back on we clear the toast programmatically — the same
   * raise-then-clear-by-key shape as the `preflight-warning` /
   * `preflight-cleared` pair in Effect 3.
   *
   * Subscribes to the store rather than listening for a Tauri event: the
   * flag snapshot arrives through the existing periodic `load()` (Effect 4),
   * and deliberately does NOT emit an event of its own — the Err(String)
   * channel plus the keyed toast is the entire surfacing mechanism.
   *
   * Reads ONLY `data.verdicts` (via `selectServiceEnabled`); `data.meta` is
   * diagnostics and must never drive anything on screen.
   */
  useEffect(() => {
    if (!isReady) return;

    return useFeatureFlagStore.subscribe((state, prevState) => {
      if (state.data === prevState.data) return;
      /* Iterate the PREVIOUS snapshot's keys: those are the only ones that
       * could have been paused, and it also covers the case where the new
       * payload drops the key entirely (a dropped key reads as enabled by
       * the missing-key rule, so the toast must still clear). */
      for (const flagKey of Object.keys(prevState.data.verdicts)) {
        if (!flagKey.startsWith('service-')) continue;
        if (
          selectServiceEnabled(state.data, flagKey) &&
          !selectServiceEnabled(prevState.data, flagKey)
        ) {
          useUiStore.getState().removeToastsByKey(`feature-paused-${flagKey}`);
        }
      }
    });
  }, [isReady]);

  /*
   * ─── Effect 5: GAMDL Progress Event Listener ──────────────────────
   *
   * Subscribes to the `gamdl-output` Tauri event, which the Rust backend
   * emits whenever the GAMDL subprocess (Python process) writes to stdout/stderr.
   *
   * Event payload type: `GamdlProgress` (see src/types/index.ts)
   * - download_id: unique ID linking this event to a queue item
   * - event: discriminated union (track_info | download_progress |
   *   processing_step | error | complete | unknown)
   *
   * The `listen<T>()` generic parameter provides type safety for the payload.
   * `event.payload` is automatically deserialized from the Rust struct by
   * Tauri's serde-based serialization bridge.
   *
   * The async pattern with a stored unlisten function handles the fact that
   * `listen()` returns a Promise, but useEffect cleanup must be synchronous.
   *
   * @see {@link https://v2.tauri.app/develop/calling-frontend/#listening-to-events}
   * @see {@link https://v2.tauri.app/reference/javascript/api/namespacevent/}
   */
  useEffect(() => {
    /** Stores the unlisten function returned by `listen()` for cleanup */
    let unlisten: (() => void) | undefined;

    // Subscribes to download progress events from the backend.
    const setupListener = async () => {
      try {
        /* Subscribe to gamdl-output events with typed payload */
        unlisten = await listen<GamdlProgress>('gamdl-output', (event) => {
          /* Delegate to the download store to update queue item state.
           * Wrapped in try/catch because event handler errors are NOT caught
           * by React's ErrorBoundary (they run outside the render cycle). */
          try {
            handleProgressEvent(event.payload);
          } catch (err) {
            console.error('Error in gamdl-output handler:', err);
          }
        });
      } catch {
        /* Tauri API unavailable (running in browser dev mode) */
      }
    };

    setupListener();
    /* Cleanup: unsubscribe when component unmounts or handler changes */
    return () => unlisten?.();
  }, [handleProgressEvent]);

  /*
   * ─── Effect 6: Download Lifecycle Event Listeners ──────────────────
   *
   * Subscribes to four Tauri events that track the lifecycle of each
   * download queue item. These are emitted by the Rust download queue
   * manager when a download transitions between states.
   *
   * Events handled:
   *
   * 1. `download-complete` (payload: string = download_id)
   *    Fired when GAMDL finishes downloading all tracks for a queue item.
   *    Updates the item state to 'complete' and refreshes the queue.
   *
   * 2. `download-error` (payload: { download_id: string, error: string })
   *    Fired when GAMDL exits with an error or the process crashes.
   *    Updates the item state to 'error' with the error message.
   *
   * 3. `download-cancelled` (payload: string = download_id)
   *    Fired when the user cancels a download via the queue UI.
   *    Updates the item state to 'cancelled'.
   *
   * 4. `download-queued` (no typed payload)
   *    Fired when a new download is added or an existing one is retried.
   *    Triggers a full queue refresh to pick up the new item.
   *
   * All four listeners are registered together and cleaned up together
   * to ensure consistent state.
   *
   * @see {@link https://v2.tauri.app/develop/calling-frontend/#listening-to-events}
   */
  useEffect(() => {
    /** Unlisten functions for each event -- all cleaned up on unmount */
    let unlistenComplete: (() => void) | undefined;
    let unlistenError: (() => void) | undefined;
    let unlistenCancelled: (() => void) | undefined;
    let unlistenQueued: (() => void) | undefined;
    let unlistenQueueUpdated: (() => void) | undefined;
    let unlistenPreflight: (() => void) | undefined;
    let unlistenPreflightCleared: (() => void) | undefined;
    let unlistenConnectivityRestored: (() => void) | undefined;
    let unlistenAppNotification: (() => void) | undefined;

    // Subscribes to the download lifecycle events (complete, error, cancel and so on)
    // and the notification events that go with them.
    const setupListeners = async () => {
      try {
        /* 1. Download completed successfully.
         * All lifecycle handlers are wrapped in try/catch because event handler
         * errors run outside React's render cycle and won't be caught by the
         * ErrorBoundary. Without this, a single handler crash would silently
         * break download status updates for the rest of the session. */
        unlistenComplete = await listen<string>('download-complete', (event) => {
          try {
            handleDownloadComplete(event.payload);
            refreshQueue();
          } catch (err) {
            console.error('Error in download-complete handler:', err);
          }
        });

        /* 2. Download failed with an error */
        unlistenError = await listen<{ download_id: string; error: string }>(
          'download-error',
          (event) => {
            try {
              handleDownloadError(event.payload.download_id, event.payload.error);
              refreshQueue();
            } catch (err) {
              console.error('Error in download-error handler:', err);
            }
          }
        );

        /* 2b. A message the backend owns (#1431): a download finished or
         * failed, the queue finished, the computer is about to shut down.
         * The backend has already decided, by the one notification rule,
         * whether to send a system notification; `show_in_app` says
         * whether to show it here too. `system: false` because the
         * backend has already done that half. */
        unlistenAppNotification = await listen<AppNotificationEvent>(
          'app-notification',
          (event) => {
            try {
              showAppNotification(event.payload);
            } catch (err) {
              console.error('Error in app-notification handler:', err);
            }
          }
        );

        /* 3. Download was cancelled by the user */
        unlistenCancelled = await listen<string>('download-cancelled', (event) => {
          try {
            handleDownloadCancelled(event.payload);
          } catch (err) {
            console.error('Error in download-cancelled handler:', err);
          }
        });

        /* 4. New download queued or existing one retried */
        unlistenQueued = await listen('download-queued', () => {
          try {
            refreshQueue();
          } catch (err) {
            console.error('Error in download-queued handler:', err);
          }
        });

        /* 4a. Generic queue state change — fires whenever the backend
         * mutates a queue item (currently: processing_label updates at
         * each enrichment stage). Without this listener, backend label
         * changes during enrichment stay invisible until download-complete
         * fires, and the progress bar keeps showing "DOWNLOADING..." for
         * the entire enrichment phase (#574). The emit is debounced on the
         * backend by the rate of stage transitions (typically <15 per
         * download) so no throttling needed client-side. */
        unlistenQueueUpdated = await listen('queue-updated', () => {
          try {
            refreshQueue();
          } catch (err) {
            console.error('Error in queue-updated handler:', err);
          }
        });

        /* 5. Pre-flight health check warnings.
         * Emitted by the Rust backend before queue processing begins when
         * issues are detected (no internet, expired cookies, wrapper down).
         * Displayed as persistent yellow toasts (duration = 0) so the user
         * sees them and can dismiss after reading.
         *
         * Each toast is keyed by check type (e.g., 'preflight:Wrapper') so that:
         * - Duplicate warnings for the same check are deduplicated.
         * - When the condition resolves, the toast can be dismissed by key
         *   via the 'preflight-cleared' event. */
        unlistenPreflight = await listen<{ check: string; message: string }>(
          'preflight-warning',
          (event) => {
            try {
              const key = `preflight:${event.payload.check}`;
              useUiStore.getState().addToast(event.payload.message, 'warning', 0, key);
            } catch (err) {
              console.error('Error in preflight-warning handler:', err);
            }
          }
        );

        /* 6. Pre-flight check cleared — a previously-failing check now passes.
         * Emitted by the Rust backend when a health check that previously warned
         * now succeeds. Removes the corresponding persistent toast so the user
         * isn't left with stale warnings. */
        unlistenPreflightCleared = await listen<{ check: string }>('preflight-cleared', (event) => {
          try {
            const key = `preflight:${event.payload.check}`;
            useUiStore.getState().removeToastsByKey(key);
          } catch (err) {
            console.error('Error in preflight-cleared handler:', err);
          }
        });

        /* 7. The internet came back while downloads were waiting for it (#1156).
         *
         * Queue something with no connection and the app says it will start
         * when the internet returns. Something now actually watches for that,
         * and this is how the user finds out it happened.
         *
         * Two cases. Normally the queue has just been started, so this is good
         * news and the message can fade on its own. If the user has switched
         * automatic starting off, nothing has begun and the message has to
         * wait for them — so it stays until dismissed and carries a button to
         * start the queue.
         *
         * Either way the original "no internet" warning is taken away first,
         * so the user is not left reading two contradictory messages. */
        unlistenConnectivityRestored = await listen<{
          queue_started: boolean;
          waiting: number;
        }>('connectivity-restored', (event) => {
          try {
            const ui = useUiStore.getState();
            ui.removeToastsByKey('preflight:internet');
            const { queue_started: started, waiting } = event.payload;
            const plural = waiting === 1 ? '' : 's';
            if (started) {
              ui.addToast(
                `Back online — starting ${waiting} waiting download${plural}.`,
                'success'
              );
            } else {
              ui.addToast(
                `Back online — ${waiting} download${plural} waiting. Press Start on the Queue page to begin.`,
                'warning'
              );
            }
          } catch (err) {
            console.error('Error in connectivity-restored handler:', err);
          }
        });
      } catch {
        /* Tauri API unavailable (running in browser dev mode) */
      }
    };

    setupListeners();

    /*
     * Cleanup: unsubscribe all four listeners.
     * The optional chaining (?.) handles the case where listen() hasn't
     * resolved yet when the component unmounts.
     */
    return () => {
      unlistenComplete?.();
      unlistenError?.();
      unlistenCancelled?.();
      unlistenQueued?.();
      unlistenQueueUpdated?.();
      unlistenPreflight?.();
      unlistenPreflightCleared?.();
      unlistenConnectivityRestored?.();
      unlistenAppNotification?.();
    };
  }, [refreshQueue, handleDownloadComplete, handleDownloadError, handleDownloadCancelled]);

  /*
   * ─── Effect 6b: Deep Link URL Handler ──────────────────────────────
   *
   * Listens for the 'deep-link-download' event emitted by the Rust backend
   * when a `meedyadl://download?url=...` URL is opened by an external tool,
   * bookmarklet, or browser extension.
   *
   * On receiving the event:
   * 1. Navigates to the Download page
   * 2. Pre-fills the URL input with the received Apple Music URL
   * 3. Shows a toast notification confirming the URL was received
   * 4. Optionally stores the codec parameter for use in quality overrides
   *
   * @see setup_deep_link_handler() in lib.rs for the Rust-side handler
   * @see https://v2.tauri.app/plugin/deep-linking/ -- Tauri deep link plugin
   */
  useEffect(() => {
    if (!isReady) return;

    let unlistenDeepLink: (() => void) | undefined;
    // Subscribes to links opened through the `meedyadl://` address scheme.
    const setup = async () => {
      try {
        unlistenDeepLink = await listen<{ url: string; codec: string | null }>(
          'deep-link-download',
          (event) => {
            try {
              const { url, codec } = event.payload;

              // Navigate to the Download page
              useUiStore.getState().setPage('download');

              // Pre-fill the URL input via the download store
              useDownloadStore.getState().setUrlInput(url);

              // Show a toast confirming the URL was received
              const codecSuffix = codec ? ` (codec: ${codec})` : '';
              useUiStore
                .getState()
                .addToast(`URL received from external link${codecSuffix}`, 'info');
              // A console.debug line used to repeat the full address here.
              // It was removed: the toast above already tells the person,
              // and writing whole addresses to the console only spreads
              // them further (the polish check refuses console.debug/log).
            } catch (err) {
              console.error('Error in deep-link-download handler:', err);
            }
          }
        );
      } catch {
        /* Tauri API unavailable */
      }
    };
    setup();

    return () => unlistenDeepLink?.();
  }, [isReady]);

  /*
   * ─── Effect 7: Activity Log Event Listener ─────────────────────────
   *
   * Subscribes to the "activity-log" Tauri event which carries every raw
   * stdout/stderr line from GAMDL subprocesses. Lines are accumulated in
   * the activityStore regardless of which page is currently displayed,
   * so no output is lost when navigating away from the Activity page.
   *
   * Uses getState().addEntry instead of a selector to avoid re-registering
   * the listener on every store update.
   */
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    const { addEntries } = useActivityStore.getState();

    // RAF-batched accumulator: collect incoming events and flush them
    // in a single addEntries() call per animation frame. This collapses
    // hundreds of per-line Zustand updates into ~60/s, dramatically
    // reducing GC pressure and React re-renders.
    let buffer: ActivityLogEntry[] = [];
    let rafId: number | null = null;

    // Hands the buffered log lines to the store in one update, once per animation frame.
    const flush = () => {
      rafId = null;
      if (buffer.length > 0) {
        const batch = buffer;
        buffer = [];
        addEntries(batch);
      }
    };

    // Subscribes to `activity-log` events; lines are buffered, then flushed by `flush`.
    const setup = async () => {
      try {
        unlisten = await listen<ActivityLogEntry>('activity-log', (event) => {
          buffer.push(event.payload);
          if (rafId === null) {
            rafId = requestAnimationFrame(flush);
          }
        });
      } catch {
        /* Tauri API unavailable in test/browser environment */
      }
    };

    setup();
    return () => {
      unlisten?.();
      if (rafId !== null) cancelAnimationFrame(rafId);
      // Flush remaining buffered entries on cleanup
      if (buffer.length > 0) {
        useActivityStore.getState().addEntries(buffer);
        buffer = [];
      }
    };
  }, []);

  /*
   * Messages about saved keys (for example, that they were moved into the
   * keyring at start-up). Some happen before the page is listening, so the
   * backend keeps them: fetch once now and again on each event. This sits
   * after the activity-log listener above, so that the log line the backend
   * writes while handing a message over is received.
   */
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    const setup = async () => {
      try {
        unlisten = await listen('key-store-notice', () => {
          void showKeyStoreNotices();
        });
        await showKeyStoreNotices();
      } catch {
        /* Tauri API unavailable in test/browser environment */
      }
    };
    setup();
    return () => unlisten?.();
  }, []);

  /*
   * ─── Render: Loading State ─────────────────────────────────────────
   * While platform detection is in progress, show a centered loading spinner.
   * This prevents FOUC (flash of unstyled content) by blocking rendering
   * until the correct platform theme CSS has been loaded.
   */
  if (!isReady) {
    return (
      <div className="flex items-center justify-center h-screen bg-surface-primary">
        <LoadingSpinner size="lg" label="Loading MeedyaDL…" />
      </div>
    );
  }

  /*
   * ─── Render: First-Run Update Prompt ────────────────────────────────
   * Takes precedence over the setup wizard when both would otherwise be
   * eligible (see Step 4 in the initialization effect). Rendered as a
   * full-screen early return, matching the setup wizard's own pattern,
   * so no other overlay can stack on top of it. Resolves to either the
   * updater (relaunches into the wizard on the new version) or the
   * setup wizard on the current version -- it never leaves the user on
   * this screen with no way forward.
   * @see ./components/common/FirstRunUpdatePrompt.tsx
   */
  if (showFirstRunUpdatePrompt) {
    return <FirstRunUpdatePrompt />;
  }

  /*
   * ─── Render: Setup Wizard ──────────────────────────────────────────
   * If required dependencies (Python, GAMDL) are missing, render the
   * full-screen setup wizard instead of the main application.
   * The wizard guides the user through installation and returns here
   * once all dependencies are satisfied (setShowSetupWizard(false)).
   * @see ./components/setup/SetupWizard.tsx
   */
  if (showSetupWizard) {
    return <SetupWizard />;
  }

  /*
   * ─── Render Helper: Page Router ────────────────────────────────────
   * A lightweight client-side router that maps the `currentPage` string
   * from uiStore to the corresponding page component. This avoids the
   * overhead of react-router for a simple single-level navigation model.
   *
   * Navigation is driven by sidebar clicks which call
   * `useUiStore.getState().setCurrentPage(page)`.
   *
   * The `AppPage` type (see src/types/index.ts) constrains valid page values.
   */
  const renderPage = () => {
    switch (currentPage) {
      case 'download':
        return <DownloadForm />; // URL input form and download options
      case 'queue':
        return <DownloadQueue />; // Real-time download queue with progress
      case 'library':
        return <LibraryScanPage />; // Phase 5 (#717): scan existing on-disk library for re-download gaps
      case 'history':
        return <HistoryPage />; // Persistent download history
      case 'activity':
        return <ActivityLog />; // Live subprocess output log
      case 'updates':
        return <UpdatesPage />; // Update details with release notes (loaded on demand)
      case 'settings':
        return <SettingsPage />; // Full settings editor (loaded on demand)
      case 'help':
        return <HelpViewer />; // In-app help documentation (loaded on demand)
      default:
        return <DownloadForm />; // Fallback to download form
    }
  };

  /*
   * ─── Render: Main Application ──────────────────────────────────────
   * The main UI consists of:
   * - MainLayout: provides sidebar navigation, update banner, and status bar chrome
   * - renderPage(): the currently active page component
   *
   * MainLayout uses children composition, so the content area is flexible.
   * The UpdateBanner is rendered by MainLayout above the scrollable content
   * area so it remains visible regardless of page scroll position.
   * @see ./components/layout/MainLayout.tsx
   */
  return (
    <>
      <MainLayout>
        {/* Help, Updates and Settings arrive on demand (see their lazy
            imports); the page's own header and a spinner fill the wait.
            Keyed by page so moving to another page never shows the
            previous page's fallback. */}
        <Suspense key={currentPage} fallback={<PageLoading title={t(`nav.${currentPage}`)} />}>
          {renderPage()}
        </Suspense>
      </MainLayout>
      {/* Pre-release first-load notice — rendered as an overlay on top of the
       * main application. Uses the Modal component so it doesn't block the UI
       * and can be dismissed independently. */}
      <PrereleaseNoticeModal />
      <CrashReportOptInModal />
      {/* M9-UI: Spotify first-run consent modal. Triggered from
          DownloadForm.runPreflightAndSubmit when the user submits a
          batch containing a Spotify URL and
          spotify_consent_acknowledged is still false. */}
      <SpotifyConsentModal />
      {/* macOS "tidy into /Applications/MeedyaSuite" offer (#1057) */}
      <AppRelocationModal />
      {/* Developer access passphrase prompt (triggered by Konami code) */}
      <Modal
        open={showDevPrompt}
        onClose={() => {
          setShowDevPrompt(false);
          setDevPassphrase('');
        }}
        title="Developer Access"
        maxWidth="max-w-sm"
      >
        <form
          onSubmit={(e) => {
            e.preventDefault();
            handleDevSubmit();
          }}
        >
          <input
            type="password"
            className="w-full rounded-platform-sm border border-gray-300 px-3 py-2 text-sm dark:border-gray-600 dark:bg-gray-700 dark:text-white"
            placeholder="Passphrase"
            // Fix 9 (a11y audit): placeholder text is not a label -- it
            // disappears the moment something is typed, and was never
            // announced as this field's name in the first place.
            aria-label="Developer access passphrase"
            value={devPassphrase}
            onChange={(e) => setDevPassphrase(e.target.value)}
            autoFocus
          />
          {/*
            Disabled while the box is empty (#1162).

            This is the visible half of a fix whose real work happens in the
            backend. Until now an empty box would unlock developer access in
            every shipped build, because a build with no configured passphrase
            fell back to accepting the hash of an empty string. The backend now
            refuses both, so this button no longer needs to guard anything — but
            offering an action that cannot possibly succeed is its own small
            dishonesty, so it is greyed out until something is typed.
          */}
          <button
            type="submit"
            disabled={devPassphrase.trim().length === 0}
            className="mt-3 w-full rounded-platform-sm bg-blue-600 px-4 py-2 text-sm font-medium text-white hover:bg-blue-700 disabled:cursor-not-allowed disabled:opacity-50 disabled:hover:bg-blue-600"
          >
            Activate
          </button>
        </form>
      </Modal>
    </>
  );
}

export default App;
