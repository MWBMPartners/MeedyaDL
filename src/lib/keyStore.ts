// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file keyStore.ts -- where saved keys are kept, as the page needs it.
 *
 * @see src/components/settings/tabs/KeyStorage.tsx -- what is shown
 */

import { useCallback, useEffect, useState } from 'react';

import { getKeyStoreStatus, type KeyStoreStatus } from '@/lib/tauri-commands';

/** True when there is no keyring a key could be saved in. */
export function hasNoKeyring(status: KeyStoreStatus | null): boolean {
  return (
    !!status?.supported &&
    status.store === 'keyring' &&
    (status.keyring === 'not_running' || status.keyring === 'no_default')
  );
}

/** The place keys are kept, in words that fit inside a sentence. */
export function keyPlace(status: KeyStoreStatus | null): string {
  if (!status?.supported) return "your computer's keychain";
  return status.store === 'file' ? "MeedyaDL's key file" : 'your keyring';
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
