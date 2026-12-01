// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file devAccess.test.ts -- a refused passphrase is silent; a failed save
 * says why.
 */

import { turnOnDevAccess } from './devAccess';
import { activateDevAccess } from '@/lib/tauri-commands';
import { useSettingsStore } from '@/stores/settingsStore';
import { useUiStore } from '@/stores/uiStore';

vi.mock('@/lib/tauri-commands', () => ({
  activateDevAccess: vi.fn(),
  notifySystem: vi.fn().mockResolvedValue(false),
}));

describe('turnOnDevAccess', () => {
  const syncSaved = vi.fn();
  beforeEach(() => {
    syncSaved.mockReset();
    useSettingsStore.setState({ syncSaved });
    useUiStore.setState({ toasts: [] });
  });

  it('records an accepted passphrase', async () => {
    vi.mocked(activateDevAccess).mockResolvedValueOnce(true);
    await turnOnDevAccess('x');
    expect(syncSaved).toHaveBeenCalledWith({ dev_access_enabled: true });
  });

  it('says nothing about a refused passphrase', async () => {
    vi.mocked(activateDevAccess).mockResolvedValueOnce(false);
    await turnOnDevAccess('x');
    expect(syncSaved).not.toHaveBeenCalled();
    expect(useUiStore.getState().toasts).toEqual([]);
  });

  it('shows why an accepted passphrase could not be saved', async () => {
    const reason =
      'Developer access was not turned on. MeedyaDL could not save the developer tools marker ' +
      'because this computer has no desktop keyring it can use. Set one up, or choose to save ' +
      'keys in a file, in Settings > Advanced.';
    vi.mocked(activateDevAccess).mockRejectedValueOnce(reason);
    await turnOnDevAccess('x');
    expect(syncSaved).not.toHaveBeenCalled();
    expect(useUiStore.getState().toasts.map((t) => t.message)).toEqual([reason]);
  });
});
