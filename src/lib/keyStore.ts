// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file keyStore.ts -- where saved keys are kept, as the page needs it.
 *
 * @see src/components/settings/tabs/KeyStorage.tsx -- what is shown
 */

import { useCallback, useEffect, useState } from 'react';

import type { Platform } from '@/hooks/usePlatform';
import { getKeyStoreStatus, type KeyStoreStatus } from '@/lib/tauri-commands';

/** Why the key file is offered after a save fails. */
export type FileOfferReason = 'not_running' | 'no_default' | 'not_answering';

/**
 * Why saving in a file should be offered, or null if it should not: only when
 * the keyring is chosen and is missing or not answering. A locked keyring is
 * never a reason.
 */
export function fileOfferReason(status: KeyStoreStatus | null): FileOfferReason | null {
  if (!status?.supported || status.store !== 'keyring') return null;
  switch (status.keyring) {
    case 'not_running':
    case 'no_default':
    case 'not_answering':
      return status.keyring;
    default:
      return null;
  }
}

/**
 * The place keys are kept, in words that fit inside a sentence. `platform`
 * names the system's own store where there is no choice.
 */
export function keyPlace(status: KeyStoreStatus | null, platform: Platform): string {
  if (status?.supported) {
    return status.store === 'file' ? "MeedyaDL's key file" : 'your keyring';
  }
  if (platform === 'windows') return 'Windows Credential Manager';
  if (platform === 'macos') return "your computer's keychain";
  return "your computer's secure store";
}

/**
 * Loads where keys are kept. `refresh` asks again and returns the answer, or
 * null if the backend cannot say.
 */
export function useKeyStoreStatus() {
  const [status, setStatus] = useState<KeyStoreStatus | null>(null);

  const refresh = useCallback(async (): Promise<KeyStoreStatus | null> => {
    try {
      const next = await getKeyStoreStatus();
      setStatus(next);
      return next;
    } catch {
      setStatus(null);
      return null;
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  return { status, refresh };
}
