// Copyright (c) 2024-2026 MeedyaSuite
/**
 * @file uiStore.ts -- UI State Management Store
 * @license MIT -- See LICENSE file in the project root.
 *
 * Manages transient (non-persisted) UI state for the application shell, including:
 *   - **Page navigation**: Tracks which page the user is viewing (download, queue,
 *     settings, help). Consumed by the `<Sidebar>` component for active-link
 *     highlighting and by `<MainContent>` for conditional page rendering.
 *   - **Sidebar collapse**: Controls whether the navigation sidebar is in its
 *     narrow (icon-only) mode. Consumed by `<Sidebar>` and `<AppLayout>`.
 *   - **Toast notifications**: A FIFO queue of ephemeral messages displayed by
 *     `<ToastContainer>` at the top of the viewport. Toasts auto-dismiss after
 *     a configurable duration.
 *   - **Setup wizard visibility**: Controls whether the first-run setup overlay
 *     is displayed, consumed by `<SetupWizard>` and `<App>`.
 *
 * This store is intentionally **not** persisted -- UI layout state resets on each
 * application launch, with one exception. The sidebar's collapsed state is read
 * from `sidebar_collapsed` in `settingsStore.ts` at startup and written back
 * whenever it changes, so it survives a restart (#1175). That write goes through
 * a command that changes only that one field on disk -- see the note on
 * `toggleSidebar()` below for why nothing here may save the whole settings
 * object.
 *
 * @see {@link https://zustand.docs.pmnd.rs/getting-started/introduction} -- Zustand overview
 * @see {@link https://zustand.docs.pmnd.rs/guides/updating-state} -- How `set()` merges state
 */

// Zustand `create` builds a React hook (`useUiStore`) backed by a single store instance.
// Components that call `useUiStore(selector)` will re-render only when the selected
// slice of state changes -- Zustand handles this via strict-equality comparison.
import { create } from 'zustand';

/**
 * Centralised toast-dismissal worker (#894).
 *
 * Pre-#894, `addToast` scheduled a `setTimeout` PER toast that
 * captured `id` + the `set` callback in a closure. Over a multi-hour
 * session with frequent toasts (e.g. clipboard-monitor URL detections
 * every 2s + download-progress event toasts), hundreds-to-thousands
 * of in-flight timers accumulated. Each closure retained a slice of
 * the React tree until the timer fired.
 *
 * The replacement is a single `setInterval` that polls every
 * `WORKER_TICK_MS` and removes any toast whose `expiresAt` deadline
 * has passed. The worker is started lazily on the first non-
 * persistent toast and stopped automatically when no non-persistent
 * toasts remain. No per-toast closures.
 *
 * Tick rate: 250 ms — fast enough that the user perceives auto-
 * dismiss as immediate, slow enough that idle CPU is unmeasurable.
 */
const WORKER_TICK_MS = 250;
let dismissalWorkerHandle: ReturnType<typeof setInterval> | null = null;

/**
 * When auto-dismiss was paused (the pointer is over the toasts, or one of
 * them has keyboard focus), or `null` while it is running (#1431). Nobody
 * should lose a message they are reading or about to press a button on.
 */
let dismissalPausedAt: number | null = null;

/**
 * Pause or resume auto-dismiss. On resume, every deadline moves on by the
 * time spent paused, so a toast gets back exactly the time it had left.
 */
export function setToastDismissalPaused(paused: boolean): void {
  if (paused) {
    if (dismissalPausedAt === null) dismissalPausedAt = Date.now();
    return;
  }
  if (dismissalPausedAt === null) return;
  const pausedAt = dismissalPausedAt;
  const now = Date.now();
  dismissalPausedAt = null;
  // Each toast gets back only the time it actually spent paused: a toast
  // that arrived during the pause started counting from its own arrival,
  // so it is extended from then, not from when the pause began.
  useUiStore.setState((state) => ({
    toasts: state.toasts.map((t) => {
      if (t.expiresAt == null) return t;
      const pausedFor = now - Math.max(pausedAt, t.createdAt ?? pausedAt);
      return pausedFor > 0 ? { ...t, expiresAt: t.expiresAt + pausedFor } : t;
    }),
  }));
}

/**
 * Starts the timer that removes toasts whose time is up. Does nothing if it
 * is already running; the timer stops itself once no toast can expire.
 */
function ensureDismissalWorker(): void {
  if (dismissalWorkerHandle !== null) return;
  dismissalWorkerHandle = setInterval(() => {
    // Paused while the person is reading (see setToastDismissalPaused).
    if (dismissalPausedAt !== null) return;
    // Read the store directly to avoid stale-closure issues. Filter
    // out any toast whose deadline has passed. If nothing remains
    // that the worker can act on, stop the worker.
    const now = Date.now();
    const store = useUiStore.getState();
    const before = store.toasts.length;
    const filtered = store.toasts.filter((t) => t.expiresAt == null || t.expiresAt > now);
    if (filtered.length !== before) {
      useUiStore.setState({ toasts: filtered });
    }
    // Stop the worker when no toast has a non-null expiresAt.
    const hasExpiring = useUiStore.getState().toasts.some((t) => t.expiresAt != null);
    if (!hasExpiring && dismissalWorkerHandle !== null) {
      clearInterval(dismissalWorkerHandle);
      dismissalWorkerHandle = null;
    }
  }, WORKER_TICK_MS);
}

/**
 * The title a page message gets as a system notification, when the caller
 * gives none. Plain, and says which app it is from.
 */
function defaultSystemTitle(type: ToastType): string {
  if (type === 'error') return 'MeedyaDL: something went wrong';
  if (type === 'warning') return 'MeedyaDL: warning';
  return 'MeedyaDL';
}

/**
 * Ask the backend whether this message should also become a system
 * notification (#1431). Never throws: a missing backend (a unit test, a
 * page opened outside the desktop app) or a failed call is treated as
 * "not sent", so the message stays in the app. A failure here is never
 * turned into another message -- that is how a failing system once could
 * set off error after error.
 */
function askBackendForSystemNotification(
  kind: NotifyKind,
  title: string,
  body: string
): Promise<NotifySystemAnswer | null> {
  try {
    return Promise.resolve(commands.notifySystem(kind, title, body)).catch(() => null);
  } catch {
    return Promise.resolve(null);
  }
}

/**
 * Test-only: stop the dismissal worker and clear the handle. Lets
 * unit tests start each test with a clean worker state.
 *
 * @internal
 */
export function __resetToastWorkerForTests(): void {
  dismissalPausedAt = null;
  if (dismissalWorkerHandle !== null) {
    clearInterval(dismissalWorkerHandle);
    dismissalWorkerHandle = null;
  }
}

/**
 * Ceiling on how many toasts this store will hold at once.
 *
 * The message-based dedup inside `addToast` only catches two toasts with
 * the EXACT SAME wording. It does nothing for a run of failures that each
 * name a different track, a different codec, or a different reason --
 * and that is the common case during a bad network stretch in the middle
 * of a big queue, where dozens of distinctly-worded toasts can appear in
 * a few minutes. Error and warning toasts also default to never
 * auto-dismissing (see the duration resolution inside `addToast`), so
 * without a ceiling nothing was ever removing them and the on-screen
 * list would grow for as long as the app stayed open.
 *
 * `featureFlagStore.ts`'s `MAX_FEATURE_NOTICES` caps a different list
 * for the identical reason -- an unbounded source feeding a list that
 * nothing else bounds. The number here is set higher than that one's 5,
 * because the two lists don't behave the same way on screen: feature
 * notices are full-width banners pinned across the top of the app, so 5
 * of those already crowds it, whereas toasts are small pills stacked in
 * a corner that most of them auto-dismiss out of on their own -- more
 * can be on screen at once before the stack stops being readable.
 *
 * When the cap is hit, the newest toast is kept and an older one is
 * dropped, not the other way round: the newest failure is the one that
 * still describes what is happening right now.
 *
 * WHICH older one: the oldest that would have gone away by itself anyway
 * (it has an auto-dismiss deadline). Only if every toast on screen is a
 * lasting one is the oldest lasting one dropped. This used to drop the
 * plain oldest, which could be a lasting error such as "nothing will
 * happen after the queue" or "this service is paused" -- messages that
 * stay precisely because the person has to act on them -- while a
 * "Copied" note that was about to vanish anyway survived (stand-in
 * review, 24 Sept 2026).
 */
export const MAX_TOASTS = 8;

/**
 * How long to wait after the last sidebar click before writing the new
 * state to disk.
 *
 * Someone can click the arrow several times in a row, and each write is a
 * file read, a serialise, a temp-file write, a rename and a checksum.
 * Waiting a moment means a burst of clicks costs one write instead of one
 * write per click.
 *
 * 400 ms is long enough to swallow a burst and short enough that nobody
 * notices the wait.
 */
const SIDEBAR_SAVE_DEBOUNCE_MS = 400;

/** The pending sidebar write, or `null` when there is nothing waiting. */
let sidebarSaveTimer: ReturnType<typeof setTimeout> | null = null;

/**
 * Remember the sidebar's collapsed state, after a short pause.
 *
 * Two details here are the whole reason this is a named function with a
 * comment rather than three lines inside `toggleSidebar`:
 *
 * 1. **The value is captured, not re-read.** What gets written is the
 *    boolean handed to this function when the timer was set, not whatever
 *    some store happens to hold when the timer fires. Re-reading shared
 *    state at fire time is precisely what made an earlier attempt at this
 *    revert the person's own click: a save landing in the gap could put
 *    the old value back.
 *
 * 2. **Only this one field is sent.** The command on the other side takes
 *    a single boolean and changes a single field in the settings file.
 *    Nothing else can ride along. See `toggleSidebar` below for why that
 *    matters so much.
 *
 * Known and accepted: quitting the app within the pause loses that last
 * click. That is a much smaller harm than the alternative, and a
 * fire-and-forget call to the backend cannot be waited on during shutdown
 * anyway.
 */
function persistSidebarCollapsed(collapsed: boolean): void {
  if (sidebarSaveTimer !== null) clearTimeout(sidebarSaveTimer);
  sidebarSaveTimer = setTimeout(() => {
    sidebarSaveTimer = null;
    // Keep the settings store's copy in step with the file, so an open
    // Settings screen does not later write a stale value back over this.
    // This does not mark the settings as having unsaved edits -- see
    // `syncSidebarCollapsed` in settingsStore.ts.
    useSettingsStore.getState().syncSidebarCollapsed(collapsed);
    void commands.saveSidebarCollapsed(collapsed).catch((e: unknown) => {
      // Failing to remember a display preference is not worth
      // interrupting anyone over, so this is a console line and not a
      // toast. The sidebar is already in the right position on screen;
      // only the memory of it is lost.
      console.warn('[sidebar] could not save collapsed state:', e);
    });
  }, SIDEBAR_SAVE_DEBOUNCE_MS);
}

/**
 * Test-only: throw away any pending sidebar write so one test cannot
 * leak a timer into the next.
 *
 * @internal
 */
export function __resetSidebarSaveForTests(): void {
  if (sidebarSaveTimer !== null) clearTimeout(sidebarSaveTimer);
  sidebarSaveTimer = null;
}

// AppPage -- union literal type for sidebar navigation targets ('download' | 'queue' | ...)
// Toast    -- shape of an individual toast notification (id, message, type, duration)
// ToastType -- severity level union ('success' | 'error' | 'warning' | 'info')
import type { AppPage, NotifyKind, Toast, ToastOptions, ToastType } from '@/types';
import type { NotifySystemAnswer } from '@/lib/tauri-commands';
import { useSettingsStore } from '@/stores/settingsStore';
// Type-safe wrappers around the backend commands. Two are used here:
// `saveSidebarCollapsed`, which writes the single `sidebar_collapsed`
// field and nothing else, and `notifySystem`, which asks the backend's
// one notification rule whether a message also becomes a system
// notification (#1431).
import * as commands from '@/lib/tauri-commands';
// HelpTopicId -- the real set of `help/*.md` page ids. Imported as a
// type only (erased at compile time, so it adds no runtime dependency
// on the help feature) purely so `helpActiveTopic` and `navigateToHelp`
// can't be handed a page id that doesn't exist -- that used to compile
// fine as a plain string and just silently do nothing when clicked.
import type { HelpTopicId } from '@/components/help';

/**
 * Shape of the UI state slice and its actions.
 *
 * Zustand stores combine state fields and action methods in a single interface.
 * Actions are functions that call `set()` to produce the next state; they are
 * **not** reducers -- they run imperatively and can be async.
 *
 * @see {@link https://zustand.docs.pmnd.rs/guides/updating-state} -- `set()` merging semantics
 */
interface UiState {
  // ---------------------------------------------------------------------------
  // State fields
  // ---------------------------------------------------------------------------

  /**
   * Currently active navigation page (e.g., 'download', 'queue', 'settings', 'help').
   * Read by `<Sidebar>` to highlight the active nav link and by `<MainContent>`
   * to conditionally render the corresponding page component.
   * Defaults to 'download' so the user lands on the download page on launch.
   */
  currentPage: AppPage;

  /**
   * Whether the sidebar is collapsed into narrow (icon-only) mode.
   * Toggled via the sidebar's collapse button. The `<AppLayout>` component
   * reads this to adjust its CSS grid column widths.
   */
  sidebarCollapsed: boolean;

  /**
   * Stack of active toast notifications, rendered by `<ToastContainer>`.
   * Each toast has a unique `id` (for removal), a `message`, a severity `type`,
   * and an optional `duration` (ms) after which it auto-dismisses.
   * New toasts are appended to the end; the UI renders them top-to-bottom.
   */
  toasts: Toast[];

  /**
   * Controls visibility of the first-run setup wizard overlay.
   * Set to `true` by `<App>` on initial launch when dependencies are missing,
   * and set to `false` when the user completes or dismisses the wizard.
   */
  showSetupWizard: boolean;

  /**
   * Controls visibility of the pre-release first-load notice modal.
   * Shown when a new unfinished build (alpha, beta, release candidate, or
   * anything before 1.0) is launched for the first
   * time. Dismissed by the user, after which the modal won't appear again
   * until the next version change.
   */
  showPrereleaseNotice: boolean;

  /** Whether the crash report opt-in prompt is shown (first launch only). */
  showCrashReportPrompt: boolean;

  /** Set the crash report prompt visibility. */
  setShowCrashReportPrompt: (show: boolean) => void;

  /**
   * Whether the first-run "an app update is available" prompt is shown.
   *
   * Flipped by `<App>`'s startup effect when BOTH `setup_completed` is
   * false AND a compatible app update is available. Supersedes the old
   * behaviour of silently skipping the setup wizard whenever an update
   * was pending -- that left first-run users on an old version stranded
   * with no dependencies installed and no visible path forward. The
   * prompt always resolves to exactly one of two destinations: the
   * in-app updater (`downloadAndInstallAppUpdate` + relaunch) or the
   * setup wizard (`showSetupWizard`) -- see `FirstRunUpdatePrompt.tsx`.
   */
  showFirstRunUpdatePrompt: boolean;

  /**
   * The release the first-run update prompt would install, captured at
   * the moment `<App>`'s startup effect detects it. `null` when the
   * prompt is hidden.
   */
  firstRunUpdatePromptInfo: { tagName: string; latestVersion: string | null } | null;

  /**
   * Show or hide the first-run update prompt. Pass `info` when showing it;
   * omitted (or the prompt being hidden) clears it.
   */
  setShowFirstRunUpdatePrompt: (
    show: boolean,
    info?: { tagName: string; latestVersion: string | null } | null
  ) => void;

  /**
   * Session-local flag set when the user explicitly chooses "Continue
   * setup on this version" from the first-run update prompt. Not
   * persisted -- it exists only to record, for the remainder of this
   * process's lifetime, that the user has already made this decision so
   * the prompt is never re-shown on top of the wizard it just opened.
   */
  firstRunUpdateDeferred: boolean;

  /** Set the first-run "continue on this version" deferred flag. */
  setFirstRunUpdateDeferred: (deferred: boolean) => void;

  /**
   * Whether the Spotify first-run consent modal is visible (M9-UI).
   * Flipped by `DownloadForm.runPreflightAndSubmit` when it detects
   * a Spotify URL and `spotify_consent_acknowledged` is still false.
   */
  showSpotifyConsent: boolean;

  /** Set the Spotify consent modal visibility. */
  setShowSpotifyConsent: (show: boolean) => void;

  /**
   * Callback the consent modal invokes on user-accept (M9-UI).
   * Captured at the point the modal opens so the form's submit flow
   * can resume after consent without rebuilding request state from
   * stale refs. Cleared on dismiss or after the callback fires.
   */
  pendingSpotifyConsentCallback: (() => Promise<void>) | null;

  /** Set the pending consent callback. */
  setPendingSpotifyConsentCallback: (cb: (() => Promise<void>) | null) => void;

  /**
   * Whether the macOS self-relocation offer modal is visible (#1057).
   * Flipped by `<App>`'s startup effect after `checkAppRelocation()`
   * reports the current install is eligible and
   * `settings.relocation_declined` is still false.
   */
  showAppRelocationPrompt: boolean;

  /**
   * The proposed destination path shown in the relocation modal (e.g.
   * `/Applications/MeedyaSuite/MeedyaDL.app`). Cleared whenever the
   * modal is hidden.
   */
  appRelocationDestination: string | null;

  /**
   * Show or hide the relocation offer modal. Pass `destination` when
   * showing it; omitted (or the modal being hidden) clears it.
   */
  setShowAppRelocationPrompt: (show: boolean, destination?: string | null) => void;

  /**
   * When set, the Help page should auto-navigate to this topic ID on mount.
   * Used by the `<HelpButton>` component for contextual deep-linking from
   * settings fields to their corresponding help documentation.
   * Reset to `null` after the HelpViewer consumes it.
   */
  helpActiveTopic: HelpTopicId | null;

  /**
   * Whether the global Keyboard Shortcuts help dialog (#465) is
   * currently visible. Flipped by the Cmd/Ctrl+Shift+? handler in
   * `useKeyboardShortcuts.ts` and consumed by `ShortcutsHelpDialog`
   * which is mounted in MainLayout so it can appear over any page.
   */
  shortcutsHelpOpen: boolean;

  // ---------------------------------------------------------------------------
  // Actions -- each calls `set()` to produce the next immutable state snapshot
  // ---------------------------------------------------------------------------

  /**
   * Navigate to a different page. Replaces `currentPage` with the given value.
   * Called by `<Sidebar>` nav-link click handlers.
   * @param page -- The page to navigate to (one of AppPage union members)
   */
  setPage: (page: AppPage) => void;

  /**
   * Toggle the sidebar between expanded and collapsed modes, and remember
   * the answer so it is still that way next launch.
   * Called by the sidebar's chevron toggle button.
   */
  toggleSidebar: () => void;

  /**
   * Explicitly set sidebar collapsed state (rather than toggling).
   * Used on startup to restore the user's saved preference from `settingsStore`.
   * @param collapsed -- `true` for icon-only mode, `false` for full sidebar
   */
  setSidebarCollapsed: (collapsed: boolean) => void;

  /**
   * Show or hide the first-run setup wizard overlay.
   * @param show -- `true` to display the wizard, `false` to dismiss it
   */
  setShowSetupWizard: (show: boolean) => void;

  /**
   * Show or hide the pre-release first-load notice modal.
   * @param show -- `true` to display the notice, `false` to dismiss it
   */
  setShowPrereleaseNotice: (show: boolean) => void;

  /**
   * Navigate to the Help page and auto-select a specific topic.
   * Sets both `currentPage` to 'help' and `helpActiveTopic` to the given ID.
   * Called by `<HelpButton>` components embedded in settings fields.
   * @param topic -- Help topic ID (e.g. 'cookie-management', 'audio-codecs')
   */
  navigateToHelp: (topic: HelpTopicId) => void;

  /**
   * Clear the help topic deep-link after it has been consumed by HelpViewer.
   * Prevents stale topic selections on subsequent visits to the Help page.
   */
  clearHelpActiveTopic: () => void;

  /** Open or close the global Keyboard Shortcuts help dialog (#465). */
  setShortcutsHelpOpen: (open: boolean) => void;

  /**
   * Create and display a new toast notification.
   * Generates a unique ID, appends the toast to the stack, and schedules
   * auto-removal after `duration` ms (default 5000). Permanent toasts can
   * be created by passing `duration = 0`.
   *
   * **Deduplication**: If a toast with the same `message` is already on screen,
   * the new toast is silently dropped. If a `key` is provided and a toast with
   * the same key exists, the old one is replaced with the new one.
   *
   * @param message  -- Human-readable notification text
   * @param type     -- Severity level ('success' | 'error' | 'warning' | 'info')
   * @param duration -- Auto-dismiss delay in ms; 0 means persistent (default: 5000)
   * @param key      -- Optional deduplication key (e.g. 'preflight:Wrapper')
   * @param action   -- Optional action button (label + onClick callback)
   * @param details  -- Optional technical text, folded under "Details"
   *                    below the message. Use `showError` in
   *                    lib/errorMessages.ts rather than passing it by hand.
   * @param options  -- What the message is about, for the notification
   *                    rule (#1431): `kind` (for example `clipboard_link`),
   *                    and the system notification's own title or text.
   */
  addToast: (
    message: string,
    type: ToastType,
    duration?: number,
    key?: string,
    action?: { label: string; onClick: () => void },
    /** Technical text folded under "Details" (see lib/errorMessages.ts). */
    details?: string,
    options?: ToastOptions
  ) => void;

  /**
   * Remove a specific toast from the stack by its unique ID.
   * Called by the toast's dismiss button or by the auto-dismiss timer.
   * @param id -- The unique toast identifier (generated by `addToast`)
   */
  removeToast: (id: string) => void;

  /**
   * Remove all toasts with a given key from the stack.
   * Used to dismiss category-specific toasts when their condition resolves
   * (e.g., remove wrapper warnings when the wrapper becomes reachable).
   * @param key -- The category key to match (e.g. 'preflight:Wrapper')
   */
  removeToastsByKey: (key: string) => void;
}

/**
 * Zustand store hook for transient UI state.
 *
 * Usage in components:
 *   const page = useUiStore((s) => s.currentPage);  // subscribe to one field
 *   const { addToast } = useUiStore();               // destructure actions
 *
 * `create<UiState>` returns a React hook that triggers re-renders only when
 * the selected slice of state changes (shallow equality by default).
 *
 * The `set` callback provided by Zustand performs a **shallow merge** -- only
 * the keys you return are overwritten; all other state fields are preserved.
 * @see {@link https://zustand.docs.pmnd.rs/guides/updating-state}
 */
export const useUiStore = create<UiState>((set, get) => ({
  // -------------------------------------------------------------------------
  // Initial state values
  // -------------------------------------------------------------------------
  currentPage: 'download', // Start on the Download page by default
  sidebarCollapsed: false, // Sidebar starts fully expanded; overridden by settings on startup
  toasts: [], // No active notifications on launch
  showSetupWizard: false, // Setup wizard hidden until <App> decides to show it
  showPrereleaseNotice: false, // Pre-release notice hidden until version change detected
  showCrashReportPrompt: false, // Crash report opt-in prompt (first launch only)
  showFirstRunUpdatePrompt: false, // First-run "app update available" prompt hidden until <App> decides to show it
  firstRunUpdatePromptInfo: null, // No pending release info until the prompt is shown
  firstRunUpdateDeferred: false, // User hasn't chosen "Continue setup on this version" yet
  showSpotifyConsent: false, // M9-UI: Spotify first-run consent modal
  pendingSpotifyConsentCallback: null, // M9-UI: callback to invoke on consent accept
  showAppRelocationPrompt: false, // #1057: macOS self-relocation offer modal
  appRelocationDestination: null, // #1057: proposed /Applications/MeedyaSuite destination
  helpActiveTopic: null, // No deep-link target until a HelpButton is clicked
  shortcutsHelpOpen: false, // Shortcuts help dialog closed until Cmd/Ctrl+Shift+? opens it (#465)

  // -------------------------------------------------------------------------
  // Actions
  // -------------------------------------------------------------------------

  /**
   * Replace the active page. Uses the object-shorthand form of `set()` which
   * shallow-merges the returned object into the current state.
   */
  setPage: (page) => set({ currentPage: page }),

  /**
   * Toggle sidebar collapse, and remember the new position on disk.
   *
   * Uses the **updater-function** form of `set()` (`set((prev) => next)`)
   * to derive the new value from the previous state, avoiding
   * stale-closure issues.
   *
   * The one thing that must never come back here: this may not save the
   * whole settings object. The Settings screen is explicit-save -- editing
   * a field there only changes memory, and nothing reaches disk until the
   * person clicks "Save Changes". The sidebar's collapse button, though,
   * is on every screen including that one. Two earlier attempts at
   * remembering the sidebar wrote all of the settings from memory, so a
   * single click on the arrow committed whatever half-finished or
   * just-reset edits happened to be sitting there, discarding work the
   * person never chose to save. That is why the write goes through
   * `persistSidebarCollapsed` above, into a command that changes one
   * field, and why the settings store no longer offers any way to
   * auto-save everything (#1175).
   *
   * @see {@link https://zustand.docs.pmnd.rs/guides/updating-state#using-updater-function}
   */
  toggleSidebar: () =>
    set((state) => {
      const next = !state.sidebarCollapsed;
      persistSidebarCollapsed(next);
      return { sidebarCollapsed: next };
    }),

  /**
   * Directly set sidebar collapsed state. Called on app startup from the
   * persisted `sidebar_collapsed` setting loaded by `settingsStore`.
   *
   * This one deliberately does not write anything back. Its only caller is
   * startup, applying a value that has just been read from disk -- writing
   * it straight back out would be a pointless round trip.
   */
  setSidebarCollapsed: (collapsed) => set({ sidebarCollapsed: collapsed }),

  /** Show or hide the setup wizard modal overlay. */
  setShowSetupWizard: (show) => set({ showSetupWizard: show }),

  /** Show or hide the pre-release first-load notice modal. */
  setShowPrereleaseNotice: (show) => set({ showPrereleaseNotice: show }),
  setShowCrashReportPrompt: (show: boolean) => set({ showCrashReportPrompt: show }),

  /** Show or hide the first-run update prompt, capturing the target release when shown. */
  setShowFirstRunUpdatePrompt: (show, info = null) =>
    set({
      showFirstRunUpdatePrompt: show,
      firstRunUpdatePromptInfo: show ? info : null,
    }),

  /** Record (or clear) the user's "continue setup on this version" choice. */
  setFirstRunUpdateDeferred: (deferred) => set({ firstRunUpdateDeferred: deferred }),

  /** Show or hide the macOS self-relocation offer modal (#1057). */
  setShowAppRelocationPrompt: (show, destination = null) =>
    set({
      showAppRelocationPrompt: show,
      appRelocationDestination: show ? destination : null,
    }),
  setShowSpotifyConsent: (show: boolean) => set({ showSpotifyConsent: show }),
  setPendingSpotifyConsentCallback: (cb: (() => Promise<void>) | null) =>
    set({ pendingSpotifyConsentCallback: cb }),

  /**
   * Navigate to the Help page and deep-link to a specific topic.
   * Sets both the page and the topic in a single state update.
   */
  navigateToHelp: (topic) => set({ currentPage: 'help', helpActiveTopic: topic }),

  /** Clear the help deep-link topic after HelpViewer has consumed it. */
  clearHelpActiveTopic: () => set({ helpActiveTopic: null }),

  setShortcutsHelpOpen: (open) => set({ shortcutsHelpOpen: open }),

  /**
   * Create a new toast notification with a unique ID and optional auto-dismiss,
   * and -- when the backend's one notification rule says so -- a system
   * notification too (#1431).
   *
   * **Deduplication rules:**
   * 1. If a toast with the exact same `message` already exists → skip (no duplicate).
   * 2. If a `key` is provided and a toast with that key exists → replace the old one.
   *
   * **System notifications (#1431).** This store never talks to the
   * notification plugin. It asks the backend (`notifySystem`), which reads
   * the SAVED settings (not this page's unsaved edits), checks whether the
   * person is looking at MeedyaDL, applies the one rule in
   * `services/notification_service.rs`, and sends the system notification
   * itself. Until #1431 every one of the app's ~217 messages was also sent
   * to the system from here, whatever the window was doing.
   *
   * **"System only" style.** The in-app copy is shown straight away and
   * removed again only when ALL of these hold: the backend sent it to the
   * system and says the page need not keep it, and the message is a plain
   * information/success one with no button, no details, no key, and an
   * auto-dismiss time. Anything else a system notification cannot carry,
   * or must stay until dismissed, stays in the app.
   */
  addToast: (message, type, duration?, key?, action?, details?, options?) => {
    // The SAVED settings: an edit nobody saved changes nothing (#1233).
    const { savedSettings } = useSettingsStore.getState();

    // Resolve duration: use explicit value if provided, otherwise read from settings.
    // Error and warning toasts are persistent (0 = no auto-dismiss) unless explicitly timed.
    // (Auto-dismiss governs in-app messages only, so it is read here, in
    // the page, and applies whatever the notification switches say.)
    if (duration === undefined) {
      if (type === 'error' || type === 'warning') {
        duration = 0; // Persistent — requires manual dismissal
      } else {
        duration = (savedSettings.notification_auto_dismiss_seconds ?? 5) * 1000;
      }
    }

    // #993: is this exact message already on screen? Then it has already
    // been offered to the system once, and is not offered again.
    const isDuplicateInApp = get().toasts.some((t) => t.message === message);

    // Generate a collision-resistant unique ID for this toast.
    const id = `toast-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;

    // Compute the absolute auto-dismiss deadline. `null` means
    // "never auto-dismiss" — error and warning toasts default to
    // duration 0 (persistent) per the resolution above.
    // #894: the deadline is stored on the toast itself + a single
    // centralised worker polls it; no per-toast setTimeout closures.
    const expiresAt = duration > 0 ? Date.now() + duration : null;

    set((state) => {
      // Dedup: skip if a toast with the same message is already on screen.
      if (state.toasts.some((t) => t.message === message)) {
        return state;
      }

      // If a key is provided, remove any existing toast with the same key
      // (replacement behaviour — only one toast per key at a time).
      const filtered = key ? state.toasts.filter((t) => t.key !== key) : state.toasts;

      const withNewToast = [
        ...filtered,
        { id, message, type, duration, expiresAt, createdAt: Date.now(), key, action, details },
      ];

      // Enforce the MAX_TOASTS ceiling (see the comment on that constant
      // for why, and for which toast goes). Toasts are always appended to
      // the end of the array above, so the oldest is at index 0. The one
      // just added (the last) is never dropped.
      const toasts = [...withNewToast];
      while (toasts.length > MAX_TOASTS) {
        const oldestPassing = toasts.findIndex(
          (t, i) => i < toasts.length - 1 && t.expiresAt !== null
        );
        toasts.splice(oldestPassing === -1 ? 0 : oldestPassing, 1);
      }

      return { toasts };
    });

    // Kick the centralised dismissal worker if this toast has a
    // deadline. The worker is a no-op until a non-persistent toast
    // exists; once started it stops itself when none remain.
    if (expiresAt !== null) {
      ensureDismissalWorker();
    }

    if (options?.system === false || isDuplicateInApp) return;

    // Things a system notification cannot carry, or that must stay until
    // the person dismisses them: these keep their in-app copy whatever
    // the style (rule C of #1431).
    const mustStayInApp =
      action !== undefined ||
      details !== undefined ||
      key !== undefined ||
      duration === 0 ||
      type === 'error' ||
      type === 'warning';

    const kind: NotifyKind = options?.kind ?? (type === 'error' ? 'error' : 'general');
    void askBackendForSystemNotification(
      kind,
      options?.systemTitle ?? defaultSystemTitle(type),
      options?.systemBody ?? message
    ).then((answer) => {
      if (!answer || !answer.sent) return;
      if (options?.keepUntilDismissedIfSent) {
        // The system notification sends the person here to find this
        // message, so it must not have gone by the time they arrive.
        set((state) => ({
          toasts: state.toasts.map((t) =>
            t.id === id ? { ...t, duration: 0, expiresAt: null } : t
          ),
        }));
        return;
      }
      if (!answer.in_app && !mustStayInApp) {
        // "System only", and the system has it: take the in-app copy away.
        set((state) => ({ toasts: state.toasts.filter((t) => t.id !== id) }));
      }
    });
  },

  /**
   * Remove a specific toast by its unique ID. Produces a new array with
   * the target toast filtered out (immutable update pattern).
   */
  removeToast: (id) =>
    set((state) => ({
      toasts: state.toasts.filter((t) => t.id !== id),
    })),

  /**
   * Remove all toasts matching a given key. Used to dismiss toasts when
   * the condition that caused them resolves (e.g., wrapper becomes reachable).
   */
  removeToastsByKey: (key) =>
    set((state) => ({
      toasts: state.toasts.filter((t) => t.key !== key),
    })),
}));
