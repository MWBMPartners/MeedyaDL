// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file What the page does when something is opened from outside the app: a
 * `meedyadl://` link, or a file opened in the file manager.
 *
 * The desktop side (`handle_deep_link_urls` in `src-tauri/src/lib.rs`) reads
 * the file and sends one of two events. App.tsx listens for them and calls
 * these.
 */

import { addLinksToBox } from '@/lib/addLinks';
import { showError } from '@/lib/errorMessages';
import { useUiStore } from '@/stores/uiStore';

/** The `deep-link-download` event: one or more links, one per line. */
export interface OpenedLinks {
  url: string;
  codec: string | null;
}

/** The `file-open-failed` event: a plain message, and what went wrong. */
export interface FileOpenProblem {
  message: string;
  details: string | null;
}

/** Show the Download page with the links that were opened. */
export function showOpenedLinks({ url, codec }: OpenedLinks): void {
  useUiStore.getState().setPage('download');
  addLinksToBox(url.split('\n'), 'That file');
  const codecSuffix = codec ? ` (codec: ${codec})` : '';
  useUiStore.getState().addToast(`URL received from external link${codecSuffix}`, 'info');
}

/** Say why an opened file did nothing (it used to be written to the log only). */
export function showFileOpenProblem({ message, details }: FileOpenProblem): void {
  showError(message, details ?? undefined);
}
