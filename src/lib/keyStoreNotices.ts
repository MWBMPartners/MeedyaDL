// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file keyStoreNotices.ts -- shows the backend's messages about saved keys.
 *
 * The backend keeps each message until the page asks for it, because some
 * happen while the app is still starting, before the page is listening. The
 * page asks once when it starts and again on every `key-store-notice` event.
 */

import { takeKeyStoreNotices } from '@/lib/tauri-commands';
import { useUiStore } from '@/stores/uiStore';

/**
 * Fetches the waiting messages and shows each one. They are shown as
 * warnings so that they stay on screen until the person dismisses them.
 * A failure is only logged: the activity log is where the backend records
 * what it did.
 */
export async function showKeyStoreNotices(): Promise<void> {
  try {
    for (const message of await takeKeyStoreNotices()) {
      useUiStore.getState().addToast(message, 'warning');
    }
  } catch (err) {
    console.warn('Could not fetch messages about saved keys:', err);
  }
}
