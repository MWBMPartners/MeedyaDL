// Copyright (c) 2024-2026 MeedyaSuite
/**
 * @file updateStore.ts -- Update Checking & Upgrade State Management Store
 * @license MIT -- See LICENSE file in the project root.
 *
 * Manages the lifecycle of checking for and applying updates to application
 * components (GAMDL, the desktop app itself, Python runtime, etc.).
 *
 *   **Auto-check flow** (on startup):
 *   1. `<App>` checks `settingsStore.settings.auto_check_updates`.
 *   2. If enabled, calls `checkForUpdates()` which invokes the Rust
 *      `check_all_updates` command.
 *   3. The backend queries PyPI (for GAMDL), GitHub Releases (for the app),
 *      and local version info to produce an `UpdateCheckResult`.
 *   4. The result contains a `components[]` array where each entry reports
 *      current version, latest version, whether an update is available,
 *      and whether it is compatible with the current setup.
 *
 *   **Manual check flow**:
 *   - User clicks "Check for Updates" in settings or the update banner.
 *   - Same as auto-check, but `dismissed` is cleared so all updates reappear.
 *
 *   **GAMDL upgrade flow**:
 *   1. User clicks "Upgrade GAMDL" on the update notification.
 *   2. `upgradeGamdl()` calls `commands.upgradeGamdl()` -> Rust `upgrade_gamdl`
 *      which runs `pip install --upgrade gamdl`.
 *   3. After upgrade, re-checks all components to refresh version info.
 *
 *   **Dismiss flow**:
 *   - User can dismiss individual component update notifications.
 *   - Dismissed component names are stored in `dismissed[]`.
 *   - `getActiveUpdates()` filters out dismissed updates.
 *   - Dismissals are cleared on the next fresh update check.
 *
 * Consumed by: `<UpdateBanner>`, `<SettingsPage>`, `<App>` (auto-check).
 *
 * @see {@link https://zustand.docs.pmnd.rs/guides/updating-state} -- Zustand state updates
 * @see {@link https://v2.tauri.app/develop/calling-rust/} -- Tauri IPC invoke()
 */

// Zustand store factory. Creates a React hook with automatic subscription management.
import { create } from 'zustand';

// Tauri event listener for receiving download progress events from the Rust backend.
// The `listen` function returns an `unlisten` cleanup function.
import { listen } from '@tauri-apps/api/event';

// ComponentUpdate    -- per-component update info: name, versions, update_available, is_compatible
// UpdateCheckResult  -- aggregated result: has_updates, components[], errors[], checked_at
import type { ComponentUpdate, UpdateCheckResult } from '@/types';

// Type-safe wrappers for Tauri IPC commands related to update management.
// `checkAllUpdates`                -> Rust `check_all_updates`
// `upgradeGamdl`                   -> Rust `upgrade_gamdl`
// `downloadAndInstallAppUpdate`    -> Rust `download_and_install_app_update`
import * as commands from '@/lib/tauri-commands';
import { installGamdlWithConsent } from '@/stores/gamdlConsentStore';

/**
 * The `ComponentUpdate.name` value the Rust backend uses for the MeedyaDL
 * app itself (see `parse_release_from_response()` /
 * `check_app_update()`'s early-return paths in
 * `src-tauri/src/services/update_checker.rs`).
 *
 * Every frontend call site that needs to pick the app's own entry out of
 * an `UpdateCheckResult.components[]` array MUST compare against this
 * constant rather than a hardcoded string literal. A prior mismatch
 * (comparing against the string `'app'`, which the backend never emits)
 * silently broke the first-run "app update available" gate in `App.tsx`
 * and the stable-release offer in `PrereleaseNoticeModal.tsx` — the
 * comparison always evaluated to false, so those code paths simply never
 * fired. Centralising the string here means a future rename only needs
 * to change one place.
 */
export const APP_COMPONENT_NAME = 'MeedyaDL';

/**
 * The names the backend gives GAMDL's and Python's update entries
 * (`update_checker.rs`: `name: "GAMDL"` and `name: "Python Runtime"`).
 * Named here for the same reason as {@link APP_COMPONENT_NAME}: a bare
 * piece of text compared against a backend name is what broke two
 * features before, silently, when the two drifted apart (#1216).
 */
export const GAMDL_COMPONENT_NAME = 'GAMDL';
export const PYTHON_COMPONENT_NAME = 'Python Runtime';

/**
 * Finds the app's own `ComponentUpdate` entry in a components array,
 * gated to a genuinely actionable state: the entry must be named
 * {@link APP_COMPONENT_NAME}, report `update_available`, and be
 * `is_compatible`. Shared by every call site that needs to answer
 * "is there an app update the user could install right now?" — the
 * first-run update gate in `App.tsx` being the primary consumer.
 *
 * Deliberately does NOT filter on `is_prerelease` — callers that care
 * about that additional axis (e.g. `PrereleaseNoticeModal`'s "offer a
 * stable release instead" banner) apply their own extra filter on top
 * of this base predicate.
 *
 * @param components - The `components[]` array from an `UpdateCheckResult`
 * @returns The app's `ComponentUpdate`, or `undefined` if no actionable
 *   app update is present
 */
export function findAppComponentUpdate(components: ComponentUpdate[]): ComponentUpdate | undefined {
  return components.find(
    (c) => c.name === APP_COMPONENT_NAME && c.update_available && c.is_compatible
  );
}

/**
 * Combined state + actions interface for the update store.
 *
 * State tracks:
 *   - The most recent check result (or `null` if never checked).
 *   - Loading flags for check and upgrade operations.
 *   - A list of dismissed component names (user chose to ignore the update).
 *
 * Actions include:
 *   - Async operations that call the Rust backend (check, upgrade).
 *   - Synchronous dismissal management.
 *   - Computed getters that derive filtered update lists.
 */
interface UpdateState {
  // ---------------------------------------------------------------------------
  // State fields
  // ---------------------------------------------------------------------------

  /**
   * The full result from the most recent update check.
   * Contains `components[]` with per-component version info, `has_updates`
   * aggregate flag, `checked_at` timestamp, and any `errors[]` encountered.
   * `null` if `checkForUpdates()` has never been called.
   */
  lastResult: UpdateCheckResult | null;

  /**
   * `true` while `checkForUpdates()` is awaiting the Rust backend response.
   * The `<UpdateBanner>` or settings page shows a spinner during this time.
   */
  isChecking: boolean;

  /**
   * `true` while `upgradeGamdl()` is running the pip upgrade command.
   * The upgrade button is disabled and shows a progress indicator.
   */
  isUpgrading: boolean;

  /**
   * Array of component `name` strings whose update notifications the user
   * has dismissed. Used by `getActiveUpdates()` to filter the displayed list.
   *
   * Cleared automatically when a new `checkForUpdates()` call completes,
   * ensuring that freshly-detected updates are always visible.
   *
   * Example: `['gamdl', 'app']` means updates for both GAMDL and the app
   * have been dismissed by the user.
   */
  dismissed: string[];

  /**
   * Error message from the last failed `checkForUpdates()` or `upgradeGamdl()`
   * operation. `null` when there is no error.
   */
  error: string | null;

  /**
   * `true` while `downloadAndInstallAppUpdate()` is downloading and installing
   * a MeedyaDL app update via the Tauri updater plugin. The Update Banner
   * shows a progress bar during this time.
   */
  isDownloadingUpdate: boolean;

  /**
   * Download progress as a percentage (0–100), or `null` if the total size
   * is unknown (indeterminate progress). Updated in real-time from Tauri
   * `app-update-progress` events emitted by the Rust backend during download.
   */
  downloadProgress: number | null;

  /**
   * `true` after a MeedyaDL app update has been downloaded and installed
   * successfully. The Update Banner shows a "Restart Now" button in this state.
   * The update takes effect after the application is relaunched.
   */
  updateInstalled: boolean;

  /**
   * Error message from the last failed `downloadAndInstallAppUpdate()` call.
   * `null` when the download hasn't been attempted or succeeded. Used by the
   * Update Banner and Updates Page to show the actual error and a manual
   * download fallback button.
   */
  downloadError: string | null;

  // ---------------------------------------------------------------------------
  // Async actions (communicate with Rust backend)
  // ---------------------------------------------------------------------------

  /**
   * Check for updates to all registered components.
   *
   * IPC call: `commands.checkAllUpdates()` -> Rust `check_all_updates`
   * The Rust handler queries:
   *   - PyPI for the latest GAMDL version
   *   - GitHub Releases for the latest desktop app version
   *   - Local version info for the Python runtime
   *
   * On success: stores the result and clears previous dismissals so
   * newly-detected updates are visible to the user.
   * On failure: stores the error and re-throws.
   *
   * @returns The full `UpdateCheckResult` for the calling component to inspect
   * @throws If the backend check fails (e.g., network error)
   */
  checkForUpdates: () => Promise<UpdateCheckResult>;

  /**
   * Upgrade GAMDL to the latest compatible version.
   *
   * IPC call: `commands.upgradeGamdl()` -> Rust `upgrade_gamdl`
   * The Rust handler runs `pip install --upgrade gamdl` in the portable
   * Python environment.
   *
   * After the upgrade completes, automatically re-checks all components
   * to refresh version information in the UI.
   *
   * @param targetVersion - When provided, pin pip to install exactly this
   *   version (e.g. an above-ceiling "Untested" upgrade the user opted into
   *   via the amber badge). Omit for routine "Upgrade" clicks on tested
   *   updates — the bounded support-window spec is used in that case.
   *
   * @returns The newly-installed GAMDL version string
   * @throws If the pip upgrade fails
   */
  upgradeGamdl: (targetVersion?: string) => Promise<string | null>;

  /**
   * Download and install a MeedyaDL app update from a specific release tag.
   *
   * IPC call: `commands.downloadAndInstallAppUpdate(tag)` -> Rust `download_and_install_app_update`
   * The Rust handler uses the Tauri updater plugin to download a signed update
   * binary from GitHub Releases and apply it in-place.
   *
   * During download, listens for `app-update-progress` Tauri events to update
   * `downloadProgress` in real-time. On success, sets `updateInstalled = true`
   * so the UI can show a "Restart Now" button.
   *
   * @param tag - Git tag of the release to install (e.g., "v0.3.7")
   * @throws If the download, verification, or installation fails
   */
  downloadAndInstallAppUpdate: (tag: string) => Promise<void>;

  // ---------------------------------------------------------------------------
  // Synchronous actions (local state only)
  // ---------------------------------------------------------------------------

  /**
   * Dismiss an update notification for a specific component.
   * Adds the component name to the `dismissed` array. The update will
   * no longer appear in `getActiveUpdates()` until the next check.
   * @param componentName -- The component name (e.g., 'gamdl', 'app')
   */
  dismissUpdate: (componentName: string) => void;

  /**
   * Clear all dismissed update notifications.
   * Called internally by `checkForUpdates()` after a successful check,
   * or externally if the user wants to "un-dismiss" all updates.
   */
  clearDismissed: () => void;

  // ---------------------------------------------------------------------------
  // Computed getters (derive values from current state via `get()`)
  // ---------------------------------------------------------------------------

  /**
   * Returns an array of `ComponentUpdate` objects that:
   *   1. Have an available update (`update_available === true`).
   *   2. Are compatible with the current setup (`is_compatible === true`).
   *   3. Have NOT been dismissed by the user.
   *
   * This is the primary data source for the `<UpdateBanner>` component.
   *
   * @returns Filtered array of actionable updates (may be empty)
   */
  getActiveUpdates: () => ComponentUpdate[];

  /**
   * Convenience boolean: `true` if there is at least one active (non-dismissed,
   * compatible) update available. Used to conditionally render the update banner.
   *
   * @returns Whether there are any actionable updates
   */
  hasActiveUpdates: () => boolean;
}

/**
 * Zustand store hook for update checking and GAMDL upgrade state.
 *
 * Usage in components:
 *   const isChecking = useUpdateStore((s) => s.isChecking);
 *   const { checkForUpdates, upgradeGamdl } = useUpdateStore();
 *   const updates = useUpdateStore((s) => s.getActiveUpdates());
 *
 * The store creator receives `set` (for state updates) and `get` (for reading
 * current state in computed getters like `getActiveUpdates()`).
 *
 * @see {@link https://zustand.docs.pmnd.rs/guides/updating-state}
 */
export const useUpdateStore = create<UpdateState>((set, get) => ({
  // -------------------------------------------------------------------------
  // Initial state -- no results, nothing in progress
  // -------------------------------------------------------------------------
  lastResult: null, // No check result until first checkForUpdates() call
  isChecking: false, // No check in progress
  isUpgrading: false, // No upgrade in progress
  dismissed: [], // No dismissed update notifications
  error: null, // No error
  isDownloadingUpdate: false, // No app update download in progress
  downloadProgress: null, // No download progress
  updateInstalled: false, // No app update pending restart
  downloadError: null, // No download error

  // -------------------------------------------------------------------------
  // Async actions
  // -------------------------------------------------------------------------

  /**
   * Check for updates to all registered components.
   *
   * IPC call: `commands.checkAllUpdates()` -> Rust `check_all_updates`
   *
   * The `dismissed` array is cleared on a successful check so that
   * freshly-detected updates are always shown to the user, even if they
   * previously dismissed the same component. This ensures the user is
   * aware of new versions without needing to manually "un-dismiss".
   */
  checkForUpdates: async () => {
    // Signal check in progress and clear stale errors.
    set({ isChecking: true, error: null });
    try {
      // Invoke the Rust command that queries PyPI, GitHub Releases, etc.
      const result = await commands.checkAllUpdates();
      // Store the result and clear previous dismissals atomically.
      // Clearing dismissals ensures newly-detected updates are visible.
      set({ lastResult: result, isChecking: false, dismissed: [] });
      return result;
    } catch (e) {
      // Normalize error to string and store for UI display.
      const message = e instanceof Error ? e.message : String(e);
      set({ error: message, isChecking: false });
      // Re-throw so the calling component can show a toast or take action.
      throw new Error(message, { cause: e });
    }
  },

  /**
   * Upgrade GAMDL to the latest compatible version via pip.
   *
   * IPC call: `commands.upgradeGamdl()` -> Rust `upgrade_gamdl`
   *
   * After the pip upgrade completes, a full update check is performed
   * to refresh all component version information. This ensures the UI
   * immediately reflects the new GAMDL version and removes the update
   * notification for GAMDL (since `update_available` will now be `false`).
   */
  upgradeGamdl: async (targetVersion?: string) => {
    // Signal upgrade in progress and clear stale errors.
    set({ isUpgrading: true, error: null });
    let installed: string | null;
    try {
      // Run `pip install --upgrade gamdl` (or `gamdl=={target}` when an
      // explicit-version target was requested — the Updates page passes
      // the latest PyPI version when upgrading to an above-ceiling
      // "Untested" release so pip lands on the version the banner
      // actually advertised).
      // `null`: asked, and the person kept what they had.
      installed = await installGamdlWithConsent((yes, version) =>
        commands.upgradeGamdl(yes ? version : targetVersion, yes)
      );
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      set({ error: message, isUpgrading: false });
      throw new Error(message, { cause: e });
    }
    if (installed === null) {
      set({ isUpgrading: false });
      return null;
    }
    const version = installed;

    // Post-upgrade refresh runs in its own try block so a refresh
    // failure can't masquerade as an upgrade failure. The classic
    // mode of regression here was the `check_all_updates` IPC's 1/min
    // rate limiter rejecting the refresh when the user clicks
    // "Upgrade" within 60s of the startup update check — pip had
    // already finished, but the action's outer try/catch surfaced the
    // rate-limit error in the toast and the activity log only showed
    // the successful upgrade, leaving users to wonder which one to
    // trust. The refresh is best-effort cosmetic state; the next
    // periodic check will catch up regardless.
    try {
      const result = await commands.checkAllUpdates();
      set({ lastResult: result, isUpgrading: false });
    } catch (e) {
      // Log to console for diagnostics but don't block the success
      // path. Patch `lastResult` locally so the GAMDL banner / row
      // reflects the new version even when the refresh was rejected
      // (typically rate limiter, occasionally network) — without this,
      // a successful upgrade keeps showing the "v3.0 → v3.3" badge
      // until the next periodic refresh ~6h later.
      console.warn('Post-upgrade refresh failed (upgrade itself succeeded):', e);
      const previous = get().lastResult;
      if (previous) {
        const patched = {
          ...previous,
          components: previous.components.map((c) =>
            c.name === GAMDL_COMPONENT_NAME
              ? { ...c, current_version: version, update_available: false, is_untested: false }
              : c
          ),
        };
        set({ lastResult: patched, isUpgrading: false });
      } else {
        set({ isUpgrading: false });
      }
    }
    return version;
  },

  /**
   * Download and install a MeedyaDL app update using the Tauri updater plugin.
   *
   * Sets up a Tauri event listener for `app-update-progress` events before
   * invoking the Rust command, so download progress is tracked in real-time.
   * The listener is cleaned up after the download completes (or fails).
   *
   * Progress events from Rust contain `chunk_length` (bytes in this chunk)
   * and `content_length` (total download size from Content-Length header).
   * Bytes are accumulated locally to compute a 0–100 percentage.
   */
  downloadAndInstallAppUpdate: async (tag) => {
    set({ isDownloadingUpdate: true, downloadProgress: 0, error: null, downloadError: null });

    // Accumulated download bytes for progress calculation
    let downloadedBytes = 0;

    // Listen for progress events from the Rust backend during download.
    // The Tauri updater emits these via `app.emit("app-update-progress", ...)`.
    const unlisten = await listen<{
      event: string;
      chunk_length?: number;
      content_length?: number;
    }>('app-update-progress', (event) => {
      const { payload } = event;
      if (payload.event === 'progress') {
        downloadedBytes += payload.chunk_length ?? 0;
        const total = payload.content_length ?? 0;
        // Calculate percentage, or null if total is unknown (indeterminate)
        const progress =
          total > 0 ? Math.min(100, Math.round((downloadedBytes / total) * 100)) : null;
        set({ downloadProgress: progress });
      } else if (payload.event === 'finished') {
        set({ downloadProgress: 100 });
      }
    });

    try {
      await commands.downloadAndInstallAppUpdate(tag);
      set({ isDownloadingUpdate: false, updateInstalled: true });
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      set({
        error: message,
        isDownloadingUpdate: false,
        downloadProgress: null,
        downloadError: message,
      });
      throw new Error(message, { cause: e });
    } finally {
      // Always clean up the event listener
      unlisten();
    }
  },

  // -------------------------------------------------------------------------
  // Synchronous actions
  // -------------------------------------------------------------------------

  /**
   * Dismiss an update notification for a specific component.
   * Appends the component name to the `dismissed` array using an immutable
   * spread pattern. The `getActiveUpdates()` getter will exclude it.
   */
  dismissUpdate: (componentName) =>
    set((state) => ({
      dismissed: [...state.dismissed, componentName],
    })),

  /** Reset the dismissed list, making all available updates visible again. */
  clearDismissed: () => set({ dismissed: [] }),

  // -------------------------------------------------------------------------
  // Computed getters -- derive filtered data from current state
  // -------------------------------------------------------------------------

  /**
   * Filter the last check result to only include actionable updates:
   *   - `update_available` must be `true` (a newer version exists)
   *   - `is_compatible` must be `true` (the update works with current setup)
   *   - The component must NOT be in the `dismissed` list
   *
   * Returns an empty array if no check has been performed yet (`lastResult` is null).
   *
   * Uses `get()` for synchronous access to the latest state.
   * `dismissed.includes()` is O(n) but the list is always tiny (< 10 items).
   */
  getActiveUpdates: () => {
    const { lastResult, dismissed } = get();
    // Guard: no results yet means no active updates.
    if (!lastResult) return [];
    return lastResult.components.filter(
      (c) =>
        c.update_available && // A newer version exists on PyPI/GitHub
        c.is_compatible && // The update is safe to install
        !dismissed.includes(c.name) // The user hasn't dismissed this notification
    );
  },

  /**
   * Convenience boolean derived from `getActiveUpdates()`.
   * Returns `true` if at least one actionable update exists.
   * Used to conditionally render the `<UpdateBanner>` component.
   */
  hasActiveUpdates: () => {
    return get().getActiveUpdates().length > 0;
  },
}));
