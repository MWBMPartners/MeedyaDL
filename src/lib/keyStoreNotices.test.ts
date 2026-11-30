// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file keyStoreNotices.test.ts -- messages about saved keys reach the screen.
 */

import { showKeyStoreNotices } from './keyStoreNotices';
import { takeKeyStoreNotices } from '@/lib/tauri-commands';
import { useUiStore } from '@/stores/uiStore';

vi.mock('@/lib/tauri-commands', () => ({
  takeKeyStoreNotices: vi.fn(),
  notifySystem: vi.fn().mockResolvedValue(false),
}));

describe('showKeyStoreNotices', () => {
  beforeEach(() => {
    useUiStore.setState({ toasts: [] });
  });

  it('shows each waiting message and keeps it on screen', async () => {
    vi.mocked(takeKeyStoreNotices).mockResolvedValueOnce(['Moved a key.', 'Choose a copy.']);
    await showKeyStoreNotices();
    expect(useUiStore.getState().toasts.map((t) => [t.message, t.type])).toEqual([
      ['Moved a key.', 'warning'],
      ['Choose a copy.', 'warning'],
    ]);
  });

  it('shows nothing when the backend cannot be asked', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    vi.mocked(takeKeyStoreNotices).mockRejectedValueOnce('no backend');
    await showKeyStoreNotices();
    expect(useUiStore.getState().toasts).toEqual([]);
  });
});
