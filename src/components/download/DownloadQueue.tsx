// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file Download queue page component.
 *
 * Displays all queued, active, completed, and failed downloads in a
 * scrollable list. Provides controls to cancel, retry, and clear items.
 *
 * ## Real-time progress updates
 *
 * Download progress is updated via two complementary mechanisms:
 *
 *  1. **Tauri event listeners** -- The app-level event setup (typically in
 *     `App.tsx` or a dedicated hook) listens for `gamdl://progress`,
 *     `gamdl://complete`, `gamdl://error`, and `gamdl://cancelled` events
 *     emitted by the Rust backend. These events call the corresponding
 *     handler methods on the download store (`handleProgressEvent`,
 *     `handleDownloadComplete`, etc.), which update `queueItems[]` in
 *     real-time and trigger re-renders of this component and its children.
 *
 *  2. **Polling fallback** -- A `setInterval` in this component's
 *     `useEffect` calls `refreshQueue()` every 3 seconds as a safety net.
 *     This catches any events that might have been missed (e.g., if the
 *     component mounted after an event was emitted) and keeps the UI
 *     consistent with the backend's ground truth.
 *
 * ## Store connections
 *
 *  - {@link useDownloadStore} -- reads `queueItems[]` and calls
 *    `refreshQueue()`, `cancelDownload()`, `retryDownload()`, and
 *    `clearFinished()`.
 *  - {@link useUiStore} -- `addToast()` for success/error feedback.
 *
 * @see https://react.dev/reference/react/useEffect   -- polling setup.
 * @see https://v2.tauri.app/develop/calling-rust/#events
 *      Tauri events documentation.
 * @see https://lucide.dev/icons/refresh-cw           -- refresh icon.
 * @see https://lucide.dev/icons/trash-2              -- clear icon.
 */

/**
 * React hooks:
 * - `useEffect`  -- polling interval on mount.
 * - `useMemo`    -- derived queue statistics (counts, overall progress).
 * @see https://react.dev/reference/react/useEffect
 * @see https://react.dev/reference/react/useMemo
 */
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

/**
 * Lucide icons for the page header action buttons.
 * - `RefreshCw` -- manual refresh button (@see https://lucide.dev/icons/refresh-cw)
 * - `Trash2`    -- "Clear Finished" button (@see https://lucide.dev/icons/trash-2)
 */
import {
  Download,
  MoreHorizontal,
  Pause,
  Play,
  RefreshCw,
  RotateCcw,
  Search,
  Square,
  Trash2,
  Upload,
  X,
} from 'lucide-react';

/**
 * Zustand store hooks.
 * @see useDownloadStore in @/stores/downloadStore.ts -- queue state & operations.
 * @see useUiStore in @/stores/uiStore.ts            -- toast notifications.
 */
import { useDownloadStore } from '@/stores/downloadStore';
import { useSettingsStore } from '@/stores/settingsStore';
import { useUiStore } from '@/stores/uiStore';
import { withErrorToast } from '@/lib/withErrorToast';
import { useConfirmation } from '@/lib/useConfirmation';
import {
  moveQueueItemToTop,
  moveQueueItemToBottom,
  moveQueueItemUp,
  moveQueueItemDown,
  retryFailedBulk,
  pauseQueue,
  resumeQueue,
  isQueuePaused,
  setStoredPreference,
} from '@/lib/tauri-commands';

/** Reusable UI components from the common library. */
import {
  Button,
  Checkbox,
  FilterChip,
  IconButton,
  Input,
  MenuButton,
  Modal,
  TextButton,
  getStatusLabel,
} from '@/components/common';

/** Page header component for consistent page-level headings. */
import { PageHeader } from '@/components/layout';

/**
 * Individual queue item row component.
 * @see QueueItem in ./QueueItem.tsx
 */
import { QueueListVirtualized } from './QueueListVirtualized';
import { formatPrimaryIdentifier } from './QueueItem';

/** Per-item snapshot type used by the Delete confirmation modal (#685). */
import type { DownloadState, QueueItemStatus } from '@/types';
import { MOVE_FAILED, RETRY_FAILED, showBackendError, showError } from '@/lib/errorMessages';

/**
 * Renders the download queue page showing all download items with their
 * current status, real-time progress, and available actions.
 *
 * Supports:
 *  - **Cancel** -- stops an active or queued download.
 *  - **Retry**  -- re-queues a failed or cancelled download.
 *  - **Clear Finished** -- removes all completed/failed/cancelled items.
 *  - **Refresh** -- manual queue refresh from the Rust backend.
 *
 * The page fills the full height of the content area (`h-full`) with
 * the PageHeader pinned at the top and a scrollable item list below.
 *
 * @see https://react.dev/reference/react/useEffect  -- polling setup
 * @see https://react.dev/learn/rendering-lists       -- .map() rendering
 */
export function DownloadQueue() {
  // ---------------------------------------------------------------
  // Store selectors (Zustand)
  // ---------------------------------------------------------------

  /**
   * The complete array of queue items, each with a `state`, `progress`,
   * `speed`, `eta`, `error`, etc. This is the primary data source for
   * the entire queue UI.
   * @see QueueItemStatus in @/types/index.ts
   */
  const queueItems = useDownloadStore((s) => s.queueItems);

  /**
   * Fetches the latest queue state from the Rust backend via the
   * `getQueueStatus` Tauri command and replaces `queueItems` in the store.
   * Called on mount, every 3 seconds, and on manual refresh.
   */
  const refreshQueue = useDownloadStore((s) => s.refreshQueue);

  /**
   * Cancels an active or queued download by ID via the `cancelDownload`
   * Tauri command. The backend will emit a `gamdl://cancelled` event
   * which updates the item state to 'cancelled'.
   */
  const cancelDownload = useDownloadStore((s) => s.cancelDownload);

  /**
   * Retries a failed or cancelled download by ID via the `retryDownload`
   * Tauri command. The backend re-queues the download and the item
   * transitions back to 'queued' state.
   */
  const retryDownload = useDownloadStore((s) => s.retryDownload);

  /**
   * Retries a failed download with wrapper disabled, falling back to
   * cookie-based authentication. Only for downloads that used wrapper.
   */
  const retryWithoutWrapper = useDownloadStore((s) => s.retryWithoutWrapper);

  /**
   * Removes all finished items (complete, error, cancelled) from the
   * backend queue and returns the number of items removed.
   */
  const clearFinished = useDownloadStore((s) => s.clearFinished);

  /** Clear ALL non-active items from the queue. */
  const clearAll = useDownloadStore((s) => s.clearAll);

  /** Delete a single non-active item from the queue (#685). */
  const deleteItem = useDownloadStore((s) => s.deleteItem);

  /**
   * Exports the current queue to a `.meedyadl` file via a native save dialog.
   * Only non-terminal items (queued/active) are included in the export.
   */
  const exportQueue = useDownloadStore((s) => s.exportQueue);

  /**
   * Imports queue items from a `.meedyadl` file via a native file picker.
   * Imported items are enqueued and processing starts automatically.
   */
  const importQueue = useDownloadStore((s) => s.importQueue);

  /**
   * Manually triggers queue processing. Used when auto_start_queue is
   * disabled and the user clicks "Start Queue".
   */
  const processQueue = useDownloadStore((s) => s.processQueue);

  /** Shows a toast notification for action feedback. */
  const addToast = useUiStore((s) => s.addToast);

  /**
   * Confirmation modal target for per-item Delete (#685). Holds the
   * full queue item snapshot so the modal can render a meaningful label
   * (URL, current track) without re-querying the store. `null` means the
   * modal is closed. Per-item delete needs the full target snapshot in
   * its description so it stays as plain Modal state, not useConfirmation.
   */
  const [deleteTarget, setDeleteTarget] = useState<QueueItemStatus | null>(null);

  /**
   * Confirmation modal state for "Abort Queue" (#620). The destructive
   * nature of this action (cancels every active + queued item at once)
   * warrants a confirmation gate rather than a bare click.
   */
  const [showAbortConfirm, setShowAbortConfirm] = useState(false);

  /**
   * Aborts every active + queued download in one IPC call. The store's
   * `abortAll` surfaces its own summary toast; this wrapper dispatches
   * and closes the confirmation modal.
   */
  const abortAll = useDownloadStore((s) => s.abortAll);

  /**
   * Per-session snapshot of the "Don't ask again" checkbox state inside
   * the modal. When the user confirms with the box ticked, we flip
   * `abort_queue_confirm` off in settings so subsequent aborts fire
   * immediately from the button / keyboard shortcut (#620).
   */
  const [abortDontAskAgain, setAbortDontAskAgain] = useState(false);

  /**
   * Queue-level status announcer (a11y audit Fix 3).
   *
   * `StatusPill` used to be its own live region on every row -- up to
   * ~150 of them on screen at once, each announcing a bare word
   * ("Complete") with no idea which download it was about the moment
   * anyone read it back out of context. This replaces all of that with
   * ONE live region, owned by this page, that only speaks when an
   * item's `state` actually changes (not on every progress-percentage
   * tick, which fires far too often to read aloud) and says which
   * download it's about, e.g. "Taylor Swift — 1989: complete".
   *
   * `previousStatesRef` remembers the last announced state per item id
   * across renders without itself triggering a re-render. The effect
   * below runs after every `queueItems` update, diffs against that
   * map, and only touches the announcement text when something
   * actually changed -- multiple items finishing in the same poll tick
   * are joined into one sentence rather than firing multiple
   * back-to-back announcements.
   */
  const previousStatesRef = useRef<Map<string, DownloadState>>(new Map());
  const [queueAnnouncement, setQueueAnnouncement] = useState('');

  useEffect(() => {
    const previous = previousStatesRef.current;
    const changed: string[] = [];

    for (const item of queueItems) {
      const before = previous.get(item.id);
      if (before !== undefined && before !== item.state) {
        const hasWarnings = item.state === 'complete' && !!item.warnings?.length;
        const label = formatPrimaryIdentifier(item) || 'a download';
        changed.push(`${label}: ${getStatusLabel(item.state, hasWarnings)}`);
      }
    }

    // Rebuild the remembered state for every item currently in the
    // queue (and drop ids that are no longer present — a cleared or
    // deleted item shouldn't leave a stale entry behind forever).
    const next = new Map<string, DownloadState>();
    for (const item of queueItems) next.set(item.id, item.state);
    previousStatesRef.current = next;

    if (changed.length > 0) {
      setQueueAnnouncement(changed.join('; '));
    }
  }, [queueItems]);

  // ---------------------------------------------------------------
  // Search + filter (#462) and bulk-select (#463)
  // ---------------------------------------------------------------

  /**
   * Live search query. Matched case-insensitively against artist,
   * album, current track caption, and URL. Empty string disables
   * filtering. Pattern mirrors HistoryPage (#462).
   */
  const [searchQuery, setSearchQuery] = useState('');

  /**
   * Active status filter set (#462). Items whose `state` is in this
   * set are shown; empty set means "show everything" (default).
   */
  const [statusFilters, setStatusFilters] = useState<Set<DownloadState>>(new Set());

  /**
   * Set of queue-item ids currently selected for bulk actions
   * (#463). Maintained as Set for O(1) membership checks; never
   * mutated in place to keep React render correctness.
   */
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());

  /**
   * Non-destructive pause state for the queue scheduler (#889).
   * Populated by an `isQueuePaused()` IPC on mount and kept in sync
   * via the `queue-paused-changed` Tauri event. When `true`, the
   * scheduler refuses to pull new items from the `Queued` pool —
   * currently-running items still complete normally.
   */
  const [isPaused, setIsPaused] = useState<boolean>(false);

  // Adds or removes one state from the set of states the list is filtered by.
  const toggleStatusFilter = useCallback((state: DownloadState) => {
    setStatusFilters((prev) => {
      const next = new Set(prev);
      if (next.has(state)) next.delete(state);
      else next.add(state);
      return next;
    });
  }, []);

  // Ticks or unticks one row for bulk actions.
  const toggleSelected = useCallback((id: string) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }, []);

  // Unticks every row.
  const clearSelection = useCallback(() => setSelectedIds(new Set()), []);

  // Aborts every non-finished download. Saves "don't ask again" first if it was ticked.
  const handleAbortAll = useCallback(async () => {
    setShowAbortConfirm(false);
    if (abortDontAskAgain) {
      // Written to DISK before the abort starts.
      //
      // The comment here used to claim it was persisted, and it was
      // not: `updateSettings` only changes the copy of the settings
      // this page is holding, and nothing saved it. It was also
      // `await`ed, which did nothing, because that function is not
      // asynchronous. So "don't ask again" was forgotten at the next
      // launch — and sooner than that, since opening the Settings
      // screen re-reads the file and throws the page's copy away.
      // Saved by its own one-field write just below; not an unsaved edit.
      useSettingsStore.getState().syncSaved({ abort_queue_confirm: false });
      try {
        await setStoredPreference({ kind: 'abort_queue_confirm', confirm: false });
      } catch (err) {
        // Put the page's copy back, because nothing was saved.
        //
        // Without this, the tick box took effect for the rest of the
        // session even though it was never stored — so the message below
        // was false in the only way that matters: it said the question
        // would be asked again, while the page had already stopped
        // asking it. A reviewer caught that.
        //
        // Restoring means the message is true, and the person is asked
        // again rather than silently losing a confirmation they believe
        // they still have.
        useSettingsStore.getState().syncSaved({ abort_queue_confirm: true });
        console.error('Could not remember the abort confirmation choice:', err);
        addToast(
          'MeedyaDL could not remember that, so it will keep asking before an abort.',
          'error'
        );
      }
      setAbortDontAskAgain(false);
    }
    await abortAll();
  }, [abortAll, abortDontAskAgain, addToast]);

  /**
   * Entry point for the "Abort Queue" action. Honours the
   * `abort_queue_confirm` setting: shows the modal on `true` (the
   * default), fires directly on `false` (user has opted in to
   * single-click aborts).
   */
  const triggerAbort = useCallback(() => {
    // The saved value, not the Settings screen's unsaved edit (#1233).
    if (useSettingsStore.getState().savedSettings.abort_queue_confirm) {
      setShowAbortConfirm(true);
    } else {
      void abortAll();
    }
  }, [abortAll]);

  /**
   * Pause/Resume click handler (#889).
   *
   * Toggles the queue's scheduler-paused flag via the backend. The
   * local `isPaused` state isn't updated here — the backend emits a
   * `queue-paused-changed` event after the flip and our listener in
   * the mount effect picks that up. This keeps the source of truth
   * in the backend (where the actual pause check lives) and avoids a
   * brief flicker if the IPC fails.
   *
   * On failure, the catch surfaces a toast — common cause would be
   * the queue mutex being held for a long time, which is rare but
   * non-fatal.
   */
  const togglePause = useCallback(async () => {
    try {
      if (isPaused) {
        await resumeQueue();
        addToast('Queue resumed', 'info');
      } else {
        await pauseQueue();
        addToast('Queue paused — running items will complete', 'info');
      }
    } catch (err) {
      showError(
        `MeedyaDL could not ${isPaused ? 'resume' : 'pause'} the queue. Try again in a moment.`,
        err
      );
    }
  }, [isPaused, addToast]);

  // ---------------------------------------------------------------
  // Polling effect
  // ---------------------------------------------------------------

  /**
   * On mount: immediately refresh the queue, then set up a 3-second
   * polling interval as a fallback for any missed Tauri events.
   *
   * The cleanup function (`return () => clearInterval(...)`) stops the
   * interval when the component unmounts (e.g., user navigates away
   * from the Queue page), preventing memory leaks and unnecessary
   * backend calls.
   *
   * `refreshQueue` is listed as a dependency. Because it is a stable
   * function reference from Zustand (created once in the store), this
   * effect only runs once on mount.
   *
   * @see https://react.dev/reference/react/useEffect#connecting-to-an-external-system
   */
  useEffect(() => {
    refreshQueue();
    const interval = setInterval(refreshQueue, 3000);
    return () => clearInterval(interval);
  }, [refreshQueue]);

  /**
   * Sync the local `isPaused` state with the backend (#889).
   *
   * On mount: query the current state via `isQueuePaused()` so the
   * Pause/Resume button label is correct from the first render
   * (matters if the user paused then closed the app — pause survives
   * via in-memory state, restart starts fresh).
   *
   * On `queue-paused-changed` events: the backend emits this whenever
   * `pause_queue` or `resume_queue` flip the flag. We listen so the
   * UI updates in real-time without needing to round-trip through
   * `refreshQueue`.
   */
  useEffect(() => {
    let cancelled = false;
    isQueuePaused()
      .then((paused) => {
        if (!cancelled) setIsPaused(paused);
      })
      .catch(() => {
        // Best-effort; defaults to `false` (running) which is the safer fallback.
      });

    let unlisten: (() => void) | null = null;
    void import('@tauri-apps/api/event').then((mod) => {
      if (cancelled) return;
      void mod
        .listen<boolean>('queue-paused-changed', (event) => {
          setIsPaused(event.payload);
        })
        .then((un) => {
          if (cancelled) {
            un();
          } else {
            unlisten = un;
          }
        });
    });

    return () => {
      cancelled = true;
      if (unlisten) unlisten();
    };
  }, []);

  // ---------------------------------------------------------------
  // Event handlers (passed down to QueueItem children)
  // ---------------------------------------------------------------

  /**
   * Per-row handlers wrapped in `useCallback` so their identity stays
   * stable across renders (#689). Without this, the parent re-renders
   * (queue updates land at ~10×/sec via `queue-updated` events when
   * downloads are active) would create fresh function refs and defeat
   * the `React.memo` comparator we just added to QueueItem.
   *
   * Dependencies are intentionally limited to store-derived setters,
   * which Zustand returns as stable references for the lifetime of the
   * store — so `[]` deps would also work, but listing them explicitly
   * keeps the eslint-react-hooks rule happy without a disable comment.
   *
   * Each handler is a pure invoke-and-toast wrapper; any error path
   * lands in a toast, never escapes the function.
   */
  const handleCancel = useCallback(
    async (id: string) => {
      try {
        await cancelDownload(id);
        addToast('Download cancelled', 'info');
      } catch (err) {
        showBackendError(
          'MeedyaDL could not cancel that download. It may already have finished; choose Refresh in the More menu to see.',
          err
        );
      }
    },
    [cancelDownload, addToast]
  );

  // Re-queues one failed or cancelled item and shows the backend's reason if refused.
  const handleRetry = useCallback(
    async (id: string) => {
      try {
        const queued = await retryDownload(id);
        addToast(
          queued === false
            ? "Files checked again. Nothing was downloaded; see the item's warnings."
            : 'Download requeued',
          'info'
        );
      } catch (err) {
        // The backend says why a retry is refused (for example, every
        // track is already on disk) in a plain sentence; that is shown.
        showBackendError(RETRY_FAILED, err);
      }
    },
    [retryDownload, addToast]
  );

  // Re-queues one item with the wrapper switched off for that attempt.
  const handleRetryWithoutWrapper = useCallback(
    async (id: string) => {
      try {
        await retryWithoutWrapper(id);
        addToast('Download requeued without wrapper', 'info');
      } catch (err) {
        showBackendError(RETRY_FAILED, err);
      }
    },
    [retryWithoutWrapper, addToast]
  );

  /**
   * Queue reorder handlers (#782). Each calls the matching IPC, lets
   * the backend's `queue-updated` event refresh the store
   * automatically, and shows a toast only on hard failure (the IPC
   * never throws on no-op moves — those silently `return false`).
   *
   * No optimistic UI update needed: the backend persists the new
   * order to `queue.json` AND emits `queue-updated`, and the App-
   * level event listener calls `refreshQueue()` which pulls the
   * authoritative state from disk on the next tick. This keeps the
   * client always in sync with the persisted order, including
   * across an app restart.
   *
   * Wrapped in `useCallback` for the same memo-stability reason as
   * the per-row cancel/retry handlers above (#689). The IPC wrappers
   * themselves are module-level imports, so `[addToast]` is the only
   * real dep.
   */
  const handleMoveToTop = useCallback(async (id: string) => {
    try {
      await moveQueueItemToTop(id);
    } catch (err) {
      showError(MOVE_FAILED, err);
    }
  }, []);
  const handleMoveUp = useCallback(async (id: string) => {
    try {
      await moveQueueItemUp(id);
    } catch (err) {
      showError(MOVE_FAILED, err);
    }
  }, []);
  const handleMoveDown = useCallback(async (id: string) => {
    try {
      await moveQueueItemDown(id);
    } catch (err) {
      showError(MOVE_FAILED, err);
    }
  }, []);
  const handleMoveToBottom = useCallback(async (id: string) => {
    try {
      await moveQueueItemToBottom(id);
    } catch (err) {
      showError(MOVE_FAILED, err);
    }
  }, []);

  /**
   * Export the current queue to a `.meedyadl` file.
   *
   * The store's `exportQueue()` now lets a failure through instead of
   * swallowing it (see the comment on that action), so `withErrorToast`
   * -- which only shows an error toast when the wrapped call actually
   * REJECTS -- can no longer be handed a function that always resolves.
   * This also needs to tell apart three different things the backend
   * can say, not show every one of them as a red error:
   *   - the person closed the save dialog without picking anywhere to
   *     save -- not a mistake, so say nothing, same as any other Cancel;
   *   - the queue had nothing exportable in it -- also not a mistake,
   *     say so plainly instead of alarming them;
   *   - anything else (a real write failure, e.g. a full disk) -- show
   *     it as the error it actually is, with the backend's own reason.
   */
  const handleExport = async () => {
    try {
      const count = await exportQueue();
      addToast(`Exported ${count} item${count !== 1 ? 's' : ''}`, 'success');
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      if (msg === 'Export cancelled') return;
      if (msg === 'No items to export') {
        addToast('There is nothing in the queue to export yet', 'info');
        return;
      }
      showBackendError(
        'MeedyaDL could not save the queue file. Choose a folder you can save to, then try again.',
        e
      );
    }
  };

  /**
   * Import queue items from a `.meedyadl` file.
   *
   * Same reasoning as `handleExport` above: the store no longer hides
   * the backend's reason, so this tells "you cancelled the file picker"
   * apart from a real problem with the file, and shows the backend's
   * own message for the latter -- it already says plainly what was
   * wrong (a corrupt file, the wrong file version, nothing in it to
   * import).
   */
  const handleImport = async () => {
    try {
      const { count, refreshError } = await importQueue();
      addToast(`Imported ${count} item${count !== 1 ? 's' : ''}`, 'success');
      if (refreshError !== undefined) {
        // The import worked; only the list on screen is out of date.
        showBackendError(
          'The import finished, but MeedyaDL could not refresh the queue on screen. Choose Refresh in the More menu to see the new items.',
          refreshError,
          { type: 'warning' }
        );
      }
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      if (msg === 'Import cancelled') return;
      showBackendError(
        'MeedyaDL could not import that queue file. Check that it is a queue file saved by MeedyaDL (.meedyadl), then try again.',
        e
      );
    }
  };

  /**
   * Manually start processing the download queue.
   *
   * The store's `processQueue()` used to catch its own failure and log
   * it to the console only, so this always showed "Queue processing
   * started" even when the backend refused -- `withErrorToast` only
   * shows its success message when the wrapped call actually resolves,
   * so removing that silent catch (see the store) is what fixes it;
   * the error branch below now has a real rejection to report instead
   * of never firing at all.
   */
  const handleStartQueue = async () => {
    await withErrorToast(() => processQueue(), {
      successMsg: 'Queue processing started',
      successVariant: 'info',
      errorMsg: 'MeedyaDL could not start the queue. Try again in a moment.',
    });
  };

  /**
   * Clear all finished items (complete, error, cancelled) from the queue.
   *
   * `clearFinished()` used to catch its own failure and return 0, which
   * reads as "there was nothing to clear" rather than "this failed and
   * nothing was cleared". The `removed !== undefined` check below
   * already relied on `withErrorToast` returning `undefined` on a
   * genuine rejection, but that never happened while the store
   * swallowed the error first. Now that it doesn't, this works as
   * originally intended: a real failure shows the backend's reason and
   * skips the "Cleared N items" toast entirely.
   */
  const handleClearFinished = async () => {
    const removed = await withErrorToast(() => clearFinished(), {
      errorMsg: 'MeedyaDL could not clear the finished downloads. Try again in a moment.',
    });
    if (removed !== undefined) {
      addToast(`Cleared ${removed} item${removed !== 1 ? 's' : ''}`, 'info');
    }
  };

  /**
   * Clear ALL non-active items. The useConfirmation hook auto-closes
   * on resolve, so this just runs the action and surfaces the toast.
   *
   * Same fix as `handleClearFinished` above: `clearAll()` no longer
   * turns a real failure into a silent "0 items cleared", so a genuine
   * problem now shows the backend's own reason instead of a
   * misleadingly calm success toast.
   */
  const handleClearAllConfirmed = async () => {
    const removed = await withErrorToast(() => clearAll(), {
      errorMsg: 'MeedyaDL could not clear the queue. Try again in a moment.',
    });
    if (removed !== undefined) {
      addToast(`Cleared all ${removed} item${removed !== 1 ? 's' : ''}`, 'info');
    }
  };

  /**
   * Per-item Delete (#685). Opens the confirmation modal with the
   * targeted item — actual deletion happens in
   * `handleDeleteItemConfirmed` only after the user confirms.
   */
  const handleDeleteItem = useCallback((id: string) => {
    // Read the item via `useDownloadStore.getState()` instead of the
    // closed-over `queueItems` array (#689). Closing over `queueItems`
    // would force a fresh callback identity on every queue update
    // (~10×/sec for active downloads), defeating the React.memo
    // comparator on QueueItem. The getState read happens at click
    // time, so the lookup is still correct against current state.
    const target = useDownloadStore.getState().queueItems.find((i) => i.id === id);
    if (!target) return;
    setDeleteTarget(target);
  }, []);

  /**
   * Confirms the Delete action for the currently-targeted item. Errors
   * surface as a toast (e.g. backend race where the item became active
   * after the menu opened — Rust guard would reject).
   */
  const handleDeleteItemConfirmed = async () => {
    const target = deleteTarget;
    if (!target) return;
    setDeleteTarget(null);
    try {
      await deleteItem(target.id);
      addToast('Item removed from queue', 'info');
    } catch (e) {
      // The backend's refusal ("cannot remove an item that is
      // downloading") is a plain sentence and is shown as it is.
      showBackendError(
        'MeedyaDL could not remove that item. Choose Refresh in the More menu, then try again.',
        e
      );
    }
  };

  /**
   * Bulk retry: iterate every errored item and call the existing
   * retry IPC for each (#665). Each call goes through `retry_download`
   * which now consults the smart manifest planner (#667), so already-
   * downloaded tracks are skipped at the planner layer — bulk retry
   * of 12 items only re-fetches the actually-failed tracks across them.
   *
   * `Promise.allSettled` lets us count successes and failures
   * independently; one bad item shouldn't abort the whole batch.
   */
  const handleRetryAllFailedConfirmed = async () => {
    const failedItems = queueItems.filter((i) => i.state === 'error');
    if (failedItems.length === 0) {
      addToast('No failed downloads to retry', 'info');
      return;
    }

    // Instant UI feedback (#835). Pre-fix the user had no signal that
    // the click was even received — `Promise.allSettled` over N IPC
    // calls hung the UI for minutes on big batches. Show a toast
    // immediately so the user knows the work is in flight, then await
    // the bulk IPC.
    addToast(
      `Retrying ${failedItems.length} failed download${failedItems.length !== 1 ? 's' : ''}…`,
      'info'
    );

    // Single bulk IPC (#835). Replaces the N-parallel `retryDownload`
    // calls that each acquired the queue mutex 3 times, peeked the
    // smart-retry planner, removed history entries, persisted
    // queue.json, and kicked `process_queue` — every single one of
    // those steps now happens once for the whole batch.
    try {
      const report = await retryFailedBulk(failedItems.map((i) => i.id));
      if (report.skipped.length === 0) {
        addToast(
          `Re-queued ${report.retried} failed download${report.retried !== 1 ? 's' : ''}`,
          'success'
        );
      } else {
        // Two-line breakdown so the user can act on the skips. Skips
        // are usually "all tracks already on disk" (smart-retry) — a
        // success outcome dressed as a skip — so the warning tier is
        // appropriate, not error.
        const reasonSummary = report.skipped
          .slice(0, 3)
          .map((s) => s.reason)
          .filter((r, i, arr) => arr.indexOf(r) === i)
          .join('; ');
        const extra = report.skipped.length > 3 ? ` (and ${report.skipped.length - 3} more)` : '';
        addToast(
          `Re-queued ${report.retried} of ${report.requested}. ${report.skipped.length} skipped: ${reasonSummary}${extra}`,
          'warning'
        );
      }
    } catch (e) {
      showError('MeedyaDL could not retry the failed downloads. Try again in a moment.', e);
    }
  };

  // ---------------------------------------------------------------
  // Derived values
  // ---------------------------------------------------------------

  /**
   * Count of items eligible for the "Clear Finished" action: items in
   * 'complete', 'error', or 'cancelled' state. The button is only
   * shown when this count is greater than zero.
   */
  const finishedCount = queueItems.filter(
    (i) => i.state === 'complete' || i.state === 'cancelled'
  ).length;

  /**
   * Search + filter-applied view of the queue (#462). The list passed
   * down to QueueListVirtualized for rendering. Pure derived state —
   * never mutated; the source of truth is `queueItems` from the store.
   *
   * Filter rules:
   *   - When `statusFilters` is empty, all states match.
   *   - When `searchQuery` is empty, the substring filter is a no-op.
   *   - Substring match is case-insensitive against artist, album,
   *     current track caption, and the FIRST url (multi-url items are
   *     rare; covers the common case without iterating every entry).
   *
   * Selected ids that fall outside the filtered view are kept in the
   * Set but become invisible to the bulk-action buttons (count is
   * computed from `selectedVisibleIds` below). This matches user
   * expectation: hiding a row doesn't deselect it; clearing the
   * filter brings the selection back.
   */
  const filteredItems = useMemo(() => {
    const trimmed = searchQuery.trim().toLowerCase();
    if (!trimmed && statusFilters.size === 0) return queueItems;
    return queueItems.filter((item) => {
      if (statusFilters.size > 0 && !statusFilters.has(item.state)) return false;
      if (!trimmed) return true;
      const hay = [
        item.artist_name ?? '',
        item.album_name ?? '',
        item.current_track ?? '',
        item.urls?.[0] ?? '',
      ]
        .join(' ')
        .toLowerCase();
      return hay.includes(trimmed);
    });
  }, [queueItems, searchQuery, statusFilters]);

  /**
   * Subset of `selectedIds` that is currently visible in
   * `filteredItems`. Drives the bulk-action button count and ensures
   * actions never run on hidden rows. Empty when no rows selected or
   * all selected rows are filtered out.
   */
  const selectedVisibleIds = useMemo(() => {
    if (selectedIds.size === 0) return [] as string[];
    const visible = new Set(filteredItems.map((i) => i.id));
    return [...selectedIds].filter((id) => visible.has(id));
  }, [selectedIds, filteredItems]);

  /**
   * Bulk-action helpers (#463). Each loops over the currently visible
   * selected ids and calls the same per-item IPC the per-row buttons
   * use. Errors per item don't abort the loop (we want partial
   * success — a single network glitch shouldn't halt the rest). The
   * selection is cleared on success so the bulk-action bar collapses.
   */
  /**
   * One message for a bulk action: how many worked, and -- when some did
   * not -- how many, with the first failure's text under "Details".
   */
  const reportBulkResult = useCallback(
    (past: string, total: number, failures: unknown[], whyNot: string) => {
      const done = total - failures.length;
      const noun = (n: number) => `${n} item${n === 1 ? '' : 's'}`;
      if (failures.length === 0) {
        addToast(`${past} ${noun(total)}`, 'info');
      } else {
        showError(
          `${past} ${done} of ${noun(total)}; ${failures.length} ${whyNot}. Choose Refresh in the More menu to see where things stand.`,
          failures[0],
          { type: done > 0 ? 'warning' : 'error' }
        );
      }
    },
    [addToast]
  );

  // Cancels every ticked row that is waiting or running, then reports how many worked.
  const handleBulkCancel = useCallback(async () => {
    const targets = useDownloadStore
      .getState()
      .queueItems.filter(
        (i) =>
          selectedVisibleIds.includes(i.id) &&
          (i.state === 'queued' || i.state === 'downloading' || i.state === 'processing')
      );
    // Per-item failures do not stop the loop (one glitch should not halt
    // the rest), but they are counted: the message used to say "Cancelled N
    // items" whatever happened.
    const failures: unknown[] = [];
    for (const t of targets) {
      try {
        await cancelDownload(t.id);
      } catch (e) {
        failures.push(e);
      }
    }
    reportBulkResult(
      'Cancelled',
      targets.length,
      failures,
      'could not be cancelled — they may already have finished'
    );
    clearSelection();
  }, [cancelDownload, reportBulkResult, selectedVisibleIds, clearSelection]);

  // Retries every ticked row that failed or was cancelled, then reports how many worked.
  const handleBulkRetry = useCallback(async () => {
    const targets = useDownloadStore
      .getState()
      .queueItems.filter(
        (i) =>
          selectedVisibleIds.includes(i.id) &&
          (i.state === 'error' ||
            i.state === 'cancelled' ||
            (i.state === 'complete' && i.check_retry))
      );
    // Per-item failures do not stop the loop (one glitch should not halt
    // the rest), but they are counted: the message used to say "Retried N
    // items" whatever happened.
    const failures: unknown[] = [];
    // Items whose files were only checked again (#1508): not retried.
    let checked = 0;
    for (const t of targets) {
      try {
        if ((await retryDownload(t.id)) === false) checked += 1;
      } catch (e) {
        failures.push(e);
      }
    }
    if (checked === 0) {
      reportBulkResult('Retried', targets.length, failures, 'could not be retried');
    } else {
      const retried = targets.length - checked - failures.length;
      const summary = `Retried ${retried}; checked ${checked} again (nothing downloaded for those; see their warnings)`;
      if (failures.length === 0) {
        addToast(summary, 'info');
      } else {
        showError(`${summary}; ${failures.length} could not be retried.`, failures[0], {
          type: 'warning',
        });
      }
    }
    clearSelection();
  }, [retryDownload, reportBulkResult, addToast, selectedVisibleIds, clearSelection]);

  // Removes every ticked row that is not actively downloading, then reports how many worked.
  const handleBulkDelete = useCallback(async () => {
    // Bulk delete removes finished/queued/cancelled rows in one pass.
    // Active rows (downloading/processing) are protected — same rule
    // as the per-item Delete trash icon. Order doesn't matter because
    // deleteItem is independent per id.
    const targets = useDownloadStore
      .getState()
      .queueItems.filter(
        (i) =>
          selectedVisibleIds.includes(i.id) && i.state !== 'downloading' && i.state !== 'processing'
      );
    // Per-item failures do not stop the loop (one glitch should not halt
    // the rest), but they are counted: the message used to say "Removed N
    // items" whatever happened.
    const failures: unknown[] = [];
    const failedIds = new Set<string>();
    for (const t of targets) {
      try {
        await deleteItem(t.id);
      } catch (e) {
        failures.push(e);
        failedIds.add(t.id);
      }
    }
    reportBulkResult(
      'Removed',
      targets.length,
      failures,
      'could not be removed — items that are downloading cannot be removed'
    );
    // Keep the rows that were NOT removed selected, so the person can see
    // which ones they are and try again; everything else leaves the
    // selection (#1232).
    setSelectedIds((prev) => new Set([...prev].filter((id) => failedIds.has(id))));
  }, [deleteItem, reportBulkResult, selectedVisibleIds]);

  /**
   * Select all rows currently visible in `filteredItems`. Honours the
   * active search/filter so hidden rows aren't pulled in. Idempotent —
   * re-selecting is a no-op.
   */
  const selectAllVisible = useCallback(() => {
    setSelectedIds(new Set(filteredItems.map((i) => i.id)));
  }, [filteredItems]);

  /**
   * Count of failed items eligible for the "Retry All Failed" action
   * (#665). Only `error`-state items qualify; cancelled items were
   * stopped intentionally and shouldn't be auto-resumed by a bulk action.
   */
  const failedCount = queueItems.filter((i) => i.state === 'error').length;

  /**
   * Count of items eligible for export: non-terminal items that are
   * queued, downloading, or processing. The Export button is only
   * shown when this count is greater than zero.
   */
  const exportableCount = queueItems.filter(
    (i) => i.state === 'queued' || i.state === 'downloading' || i.state === 'processing'
  ).length;

  /**
   * Count of items waiting to be processed (in 'queued' state).
   * Used to conditionally show the "Start Queue" button.
   */
  const queuedCount = queueItems.filter((i) => i.state === 'queued').length;

  /**
   * Count of items currently being processed (downloading or processing).
   * The "Start Queue" button is shown when items are queued but none active.
   */
  const activeCount = queueItems.filter(
    (i) => i.state === 'downloading' || i.state === 'processing'
  ).length;

  /**
   * Aggregate queue statistics derived from the current queue items.
   * Computes per-state counts and an overall progress ratio (completed / total).
   * Only non-zero counts are included in the display segments array.
   *
   * Memoised to avoid recalculating on every render when the queue items
   * array reference has not changed.
   *
   * @see https://react.dev/reference/react/useMemo
   */
  const queueStats = useMemo(() => {
    const total = queueItems.length;
    const completed = queueItems.filter((i) => i.state === 'complete').length;
    const failed = queueItems.filter((i) => i.state === 'error').length;
    const active = queueItems.filter(
      (i) => i.state === 'downloading' || i.state === 'processing'
    ).length;
    const queued = queueItems.filter((i) => i.state === 'queued').length;

    /**
     * Overall progress percentage: ratio of completed items to total items.
     * Returns 0 when the queue is empty to avoid division by zero.
     */
    const overallProgress = total > 0 ? Math.round((completed / total) * 100) : 0;

    /**
     * Build an array of display segments, only including non-zero counts.
     * Each segment has a label and a Tailwind colour class matching the
     * state icon colours from QueueItem's STATE_CONFIG.
     */
    const segments: { label: string; colorClass: string }[] = [];
    if (active > 0)
      segments.push({ label: `${active} active`, colorClass: 'text-status-info-text' });
    if (queued > 0)
      segments.push({ label: `${queued} queued`, colorClass: 'text-content-tertiary' });
    if (completed > 0)
      segments.push({ label: `${completed} completed`, colorClass: 'text-status-success-text' });
    if (failed > 0)
      segments.push({ label: `${failed} failed`, colorClass: 'text-status-error-text' });

    return { total, completed, overallProgress, segments };
  }, [queueItems]);

  // ---------------------------------------------------------------
  // Confirmation modal hooks (audit v2 #3)
  // ---------------------------------------------------------------
  // Each `useConfirmation` returns { open, modal }: `open` wires to a
  // trigger button's onClick; `modal` renders once in the JSX. The
  // hook owns its own open/close state and auto-closes on a
  // successful onConfirm. Stays open if onConfirm throws so the user
  // can retry — onConfirm surfaces its own error toast.
  //
  // The Abort + per-item Delete modals stay as inline <Modal>s for now:
  // Abort has a "don't ask again" checkbox that mutates separate
  // settings state; Delete needs the full target snapshot in its
  // description. Both could migrate but are slightly off the happy path
  // of the hook.

  const retryAllConfirm = useConfirmation({
    title: 'Retry All Failed Downloads',
    description: (
      <>
        <p className="mb-4">
          This will re-queue {failedCount} failed download
          {failedCount !== 1 ? 's' : ''}. The smart retry path skips already-downloaded tracks via
          the manifest, so only the actually-failed tracks will be re-fetched.
        </p>
        <p>
          For wrapper-related failures, use the per-item &quot;Retry without Wrapper&quot; option
          instead.
        </p>
      </>
    ),
    confirmLabel: 'Retry All',
    onConfirm: handleRetryAllFailedConfirmed,
  });

  const bulkDeleteConfirm = useConfirmation({
    title: 'Remove Selected Items',
    description: (
      <>
        <p className="mb-4">
          This will remove {selectedVisibleIds.length} selected item
          {selectedVisibleIds.length === 1 ? '' : 's'} from the download queue. Items that are
          downloading or processing are not removed.
        </p>
        <p>This action cannot be undone.</p>
      </>
    ),
    confirmLabel: 'Remove',
    onConfirm: handleBulkDelete,
  });

  const clearAllConfirm = useConfirmation({
    title: 'Clear All Queue Items',
    description: (
      <>
        <p className="mb-4">
          This will remove all queued, completed, failed, and cancelled items from the download
          queue. Active downloads will not be interrupted.
        </p>
        <p>This action cannot be undone.</p>
      </>
    ),
    confirmLabel: 'Clear All',
    onConfirm: handleClearAllConfirmed,
  });

  // ---------------------------------------------------------------
  // Render
  // ---------------------------------------------------------------
  return (
    /**
     * Outer container: `flex flex-col h-full` ensures the PageHeader
     * stays pinned at the top and the queue list scrolls independently.
     */
    <div className="flex flex-col h-full">
      {/* Single shared live region for queue status changes (a11y audit
          Fix 3) -- see the `queueAnnouncement` effect above for why
          this replaces a `role="status"` on every individual row. */}
      <div role="status" aria-live="polite" className="sr-only">
        {queueAnnouncement}
      </div>

      {/*
       * Page header with dynamic subtitle showing the total item count.
       * The `actions` slot contains "Clear Finished" and "Refresh" buttons.
       * @see PageHeader in @/components/layout/PageHeader.tsx
       */}
      {/*
       * Page header: the item count, then the actions.
       *
       * Only the three actions that change what is running stay as
       * buttons: Start, Pause/Resume and Abort. Everything else is in the
       * "More" menu. There used to be up to nine buttons here; at the
       * smallest window (800x550) they pushed Clear All, Abort Queue and
       * Refresh off the right edge, "Retry All Failed (1)" broke onto
       * four lines, and at the default size every label broke in two
       * (polish audit H5). One-word labels keep the row on one line at
       * the minimum window; each button's tooltip says what it does in
       * full. PageHeader wraps the row under the title if it still does
       * not fit, so nothing can be pushed out of reach.
       */}
      <PageHeader
        title="Queue"
        subtitle={`${queueItems.length} item${queueItems.length !== 1 ? 's' : ''} in queue`}
        actions={
          <>
            {/*
             * Start -- shown when there are queued items waiting to be
             * processed and no downloads are currently active. Always
             * visible in manual mode; also shown in auto mode as a
             * fallback if processing stalled.
             */}
            {queuedCount > 0 && activeCount === 0 && (
              <Button
                variant="primary"
                size="sm"
                icon={<Play size={14} />}
                onClick={handleStartQueue}
                title="Start downloading the items waiting in the queue"
              >
                Start ({queuedCount})
              </Button>
            )}

            {/*
             * Pause / Resume (#889). Shown whenever there is at least one
             * item that the scheduler could potentially pick up (queued or
             * active). The non-destructive complement to Abort: running
             * items finish naturally, but nothing new starts. No
             * confirmation -- the action is reversible.
             */}
            {(activeCount > 0 || queuedCount > 0 || isPaused) && (
              <Button
                variant="ghost"
                size="sm"
                icon={isPaused ? <Play size={14} /> : <Pause size={14} />}
                onClick={() => void togglePause()}
                title={
                  isPaused
                    ? 'Resume the queue — waiting items start again as soon as there is room'
                    : 'Pause the queue — what is running finishes, but nothing new starts'
                }
              >
                {isPaused ? 'Resume' : 'Pause'}
              </Button>
            )}

            {/*
             * Abort (#620). Shown whenever there is at least one item in a
             * non-terminal state that could be stopped. Destructive-styled
             * and confirmation-gated -- a misclick here would cancel an
             * entire batch download.
             */}
            {(activeCount > 0 || queuedCount > 0) && (
              <Button
                variant="ghost"
                size="sm"
                icon={<Square size={14} />}
                onClick={triggerAbort}
                className="text-status-error-text hover:bg-status-error/10"
                title="Abort the queue: stop every active and waiting download now (Cmd/Ctrl+Shift+.)"
              >
                Abort
              </Button>
            )}

            {/*
             * Everything else. The menu always lists the same actions, in
             * the same order; one that cannot be used right now is shown
             * greyed out rather than removed, so people can learn where
             * things are.
             */}
            <MenuButton
              label="More"
              title="More queue actions"
              icon={<MoreHorizontal size={14} />}
              items={[
                {
                  label: 'Import a queue file…',
                  icon: <Download size={14} />,
                  onClick: () => void handleImport(),
                },
                {
                  label:
                    exportableCount > 0
                      ? `Export the queue (${exportableCount})`
                      : 'Export the queue',
                  icon: <Upload size={14} />,
                  onClick: () => void handleExport(),
                  disabled: exportableCount === 0,
                },
                {
                  label: failedCount > 0 ? `Retry all failed (${failedCount})` : 'Retry all failed',
                  icon: <RotateCcw size={14} />,
                  onClick: retryAllConfirm.open,
                  disabled: failedCount === 0,
                  separator: true,
                },
                {
                  label:
                    finishedCount > 0 ? `Clear completed (${finishedCount})` : 'Clear completed',
                  icon: <Trash2 size={14} />,
                  onClick: () => void handleClearFinished(),
                  disabled: finishedCount === 0,
                  separator: true,
                },
                {
                  label: 'Clear all…',
                  icon: <Trash2 size={14} />,
                  onClick: clearAllConfirm.open,
                  disabled: queueItems.length === 0,
                },
                {
                  label: 'Refresh',
                  icon: <RefreshCw size={14} />,
                  onClick: () => void refreshQueue(),
                  separator: true,
                },
              ]}
            />
          </>
        }
      />

      {/*
       * Search + status-filter bar (#462). Always rendered when the
       * queue has at least one item so users can find one specific
       * download without scrolling a 100-item list. Filter chips show
       * counts per state and toggle membership in `statusFilters`.
       */}
      {queueItems.length > 0 && (
        <div className="px-6 py-3 border-b border-border-light flex flex-col gap-2">
          {/* The shared Input (polish pass M17, L2): the magnifying glass
              was drawn behind a hand-made box and could not be seen. */}
          <Input
            type="text"
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            placeholder="Search by artist, album, track, or URL…"
            aria-label="Search queue"
            icon={<Search size={16} aria-hidden="true" />}
            suffix={
              searchQuery ? (
                <IconButton
                  size="sm"
                  icon={<X size={14} />}
                  label="Clear search"
                  onClick={() => setSearchQuery('')}
                />
              ) : undefined
            }
          />
          <div className="flex items-center gap-2 flex-wrap text-xs">
            <span className="text-content-tertiary">Filter:</span>
            {(
              [
                'downloading',
                'processing',
                'queued',
                'complete',
                'error',
                'cancelled',
              ] as DownloadState[]
            ).map((state) => {
              const active = statusFilters.has(state);
              const count = queueItems.filter((i) => i.state === state).length;
              if (count === 0 && !active) return null;
              return (
                // The shared FilterChip (also used on the Activity page).
                // The label uses the same words as the status pills on
                // each row ("Complete", "Cancelled"); it used to show the
                // program's own lowercase state names.
                <FilterChip key={state} pressed={active} onClick={() => toggleStatusFilter(state)}>
                  {getStatusLabel(state)} ({count})
                </FilterChip>
              );
            })}
            {(statusFilters.size > 0 || searchQuery) && (
              <TextButton
                size="xs"
                className="ml-1"
                onClick={() => {
                  setStatusFilters(new Set());
                  setSearchQuery('');
                }}
              >
                Reset
              </TextButton>
            )}
            {filteredItems.length !== queueItems.length && (
              <span className="text-content-tertiary ml-auto">
                Showing {filteredItems.length} of {queueItems.length}
              </span>
            )}
          </div>
        </div>
      )}

      {/*
       * Bulk-action bar (#463). Floats above the queue list while at
       * least one VISIBLE row is selected. Includes select-all and the
       * three bulk actions (Cancel / Retry / Remove) — the same per-item
       * actions looped over the selection. Selection that's filtered
       * out is kept but invisible to the action buttons.
       */}
      {queueItems.length > 0 && selectedVisibleIds.length > 0 && (
        <div className="px-6 py-2 border-b border-border-light bg-accent/10 flex items-center gap-3 text-sm">
          <span className="text-content-primary font-medium">
            {selectedVisibleIds.length} selected
          </span>
          {selectedVisibleIds.length < filteredItems.length && (
            <Button variant="ghost" size="sm" onClick={selectAllVisible}>
              Select all visible
            </Button>
          )}
          <Button variant="ghost" size="sm" onClick={clearSelection}>
            Clear
          </Button>
          <div className="flex-1" />
          <Button variant="ghost" size="sm" icon={<Square size={14} />} onClick={handleBulkCancel}>
            Cancel selected
          </Button>
          <Button
            variant="ghost"
            size="sm"
            icon={<RotateCcw size={14} />}
            onClick={handleBulkRetry}
          >
            Retry selected
          </Button>
          <Button
            variant="ghost"
            size="sm"
            icon={<Trash2 size={14} />}
            onClick={bulkDeleteConfirm.open}
          >
            Remove selected
          </Button>
        </div>
      )}

      {/*
       * Queue statistics bar -- shown when the queue has items.
       * Displays per-state counts (only non-zero) and an overall
       * progress bar showing the completed/total ratio.
       */}
      {queueItems.length > 0 && (
        <div className="px-4 py-2 border-b border-border-light bg-surface-secondary">
          {/*
           * Top row: per-state count segments separated by middot characters.
           * Each segment is coloured to match its state icon (e.g., blue for
           * active, green for completed) for visual consistency with QueueItem.
           */}
          <div className="flex items-center gap-1 text-xs">
            {queueStats.segments.map((seg, idx) => (
              <span key={seg.label} className="flex items-center gap-1">
                {idx > 0 && <span className="text-content-tertiary">&middot;</span>}
                <span className={seg.colorClass}>{seg.label}</span>
              </span>
            ))}
          </div>

          {/* Overall progress bar removed — now rendered globally
           * in MainLayout via GlobalProgressBar, visible on all pages. */}
        </div>
      )}

      <QueueListVirtualized
        queueItems={filteredItems}
        onCancel={handleCancel}
        onRetry={handleRetry}
        onRetryWithoutWrapper={handleRetryWithoutWrapper}
        onCopyUrl={() => addToast('Link copied to clipboard', 'success')}
        onDelete={handleDeleteItem}
        onMoveToTop={handleMoveToTop}
        onMoveUp={handleMoveUp}
        onMoveDown={handleMoveDown}
        onMoveToBottom={handleMoveToBottom}
        selectedIds={selectedIds}
        onToggleSelect={toggleSelected}
      />

      {/*
        Retry All Failed (#665) + Clear All confirmation modals — both
        owned by useConfirmation hooks declared above (audit v2 #3).
        The hooks render their own <Modal> here; the trigger buttons
        in the actions row call their `.open` methods.
      */}
      {retryAllConfirm.modal}
      {clearAllConfirm.modal}
      {bulkDeleteConfirm.modal}

      {/* Confirmation modal for per-item Delete (#685) */}
      <Modal
        open={deleteTarget !== null}
        onClose={() => setDeleteTarget(null)}
        title="Remove queue item"
      >
        <p className="text-sm text-content-secondary mb-4">
          Remove this item from the download queue? Already-downloaded files on disk are not deleted
          — only the queue entry.
        </p>
        {deleteTarget && (
          <p className="text-xs text-content-tertiary mb-6 break-all">
            {deleteTarget.current_track || deleteTarget.urls?.[0] || deleteTarget.id}
          </p>
        )}
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={() => setDeleteTarget(null)}>
            Cancel
          </Button>
          <Button variant="primary" onClick={handleDeleteItemConfirmed}>
            Remove
          </Button>
        </div>
      </Modal>

      {/* Confirmation modal for "Abort Queue" (#620) */}
      <Modal open={showAbortConfirm} onClose={() => setShowAbortConfirm(false)} title="Abort Queue">
        <p className="text-sm text-content-secondary mb-4">
          This will stop the current download <em>immediately</em> and cancel every item that is
          still queued or processing. Already-completed downloads are kept so you don&apos;t lose
          your history.
        </p>
        <p className="text-sm text-content-secondary mb-4">
          This action cannot be undone. Cancelled items can be retried individually from the queue.
        </p>
        <Checkbox
          className="mb-6"
          checked={abortDontAskAgain}
          onChange={setAbortDontAskAgain}
          label={
            <>
              Don&apos;t ask again — single-click abort from now on. You can turn this question back
              on in Settings &gt; General &gt; Preferences.
            </>
          }
        />
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={() => setShowAbortConfirm(false)}>
            Cancel
          </Button>
          <Button variant="primary" onClick={handleAbortAll}>
            Abort Queue
          </Button>
        </div>
      </Modal>
    </div>
  );
}
