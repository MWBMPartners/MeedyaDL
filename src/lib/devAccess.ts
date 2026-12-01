// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file devAccess.ts -- turning developer access on from the passphrase prompt.
 */

import { showBackendError } from '@/lib/errorMessages';
import { activateDevAccess } from '@/lib/tauri-commands';
import { useSettingsStore } from '@/stores/settingsStore';

/**
 * Sends the passphrase for checking.
 *
 * A refused passphrase says nothing, on purpose. An accepted one that could
 * not be saved (for example, Linux with no keyring) shows the backend's plain
 * reason, so that it does not look like a wrong passphrase.
 */
export async function turnOnDevAccess(passphrase: string): Promise<void> {
  try {
    if (await activateDevAccess(passphrase)) {
      // Activation writes only `dev_access_enabled = true`, so only that
      // field is updated here. Reloading every setting from disk would throw
      // away unsaved changes on the Settings screen (#1439).
      useSettingsStore.getState().syncSaved({ dev_access_enabled: true });
    }
  } catch (err) {
    showBackendError('MeedyaDL could not turn on developer access.', err);
  }
}
