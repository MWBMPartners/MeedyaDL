// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

/**
 * @file Tests for Settings > Advanced > Keeping Replaced Files (#1448): off
 * by default, the list is read from the backend, and Put back / Delete now
 * go to the backend only when the person presses them (delete asks first).
 */

import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { useUiStore } from '@/stores/uiStore';
import { useSettingsStore } from '@/stores/settingsStore';
import { KeptFilesSection } from './KeptFilesSection';

const api = vi.hoisted(() => ({
  listKeptFiles: vi.fn(),
  putBackKeptFile: vi.fn(),
  deleteKeptFileNow: vi.fn(),
}));
vi.mock('@/lib/tauri-commands', () => api);
const os = vi.hoisted(() => ({ platform: 'macos' as 'macos' | 'windows' | 'linux' }));
vi.mock('@/hooks/usePlatform', () => ({ usePlatform: () => ({ platform: os.platform }) }));

const file = {
  id: 'a1',
  name: 'Cover.jpg',
  folder: '/Music/Artist/Album',
  kept_at: 1_800_000_000,
  goes_to_trash_at: 1_802_592_000,
};

describe('KeptFilesSection', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    api.listKeptFiles.mockResolvedValue([file]);
    api.putBackKeptFile.mockResolvedValue('/Music/Artist/Album/Cover (2).jpg');
    api.deleteKeptFileNow.mockResolvedValue(undefined);
  });

  it('starts switched off and lists what is kept', async () => {
    render(<KeptFilesSection />);
    expect(useSettingsStore.getState().settings.hold_replaced_files).toBe(false);
    expect(useSettingsStore.getState().settings.hold_days).toBe(30);
    expect(await screen.findByText('Cover.jpg')).toBeTruthy();
  });

  it('calls the bin the Recycle Bin on Windows and the Trash elsewhere', async () => {
    os.platform = 'windows';
    const { unmount } = render(<KeptFilesSection />);
    expect(await screen.findAllByText(/goes to the Recycle Bin/)).toBeTruthy();
    unmount();
    os.platform = 'macos';
    render(<KeptFilesSection />);
    expect(await screen.findAllByText(/goes to the Trash/)).toBeTruthy();
  });

  it('says so when nothing is kept', async () => {
    api.listKeptFiles.mockResolvedValue([]);
    render(<KeptFilesSection />);
    expect(await screen.findByText('No old copies are being kept.')).toBeTruthy();
  });

  it('puts a file back only when asked', async () => {
    render(<KeptFilesSection />);
    fireEvent.click(await screen.findByRole('button', { name: 'Put back' }));
    await waitFor(() => expect(api.putBackKeptFile).toHaveBeenCalledWith('a1'));
    expect(api.deleteKeptFileNow).not.toHaveBeenCalled();
  });

  it('does not change the days to 0 when the box is emptied', async () => {
    render(<KeptFilesSection />);
    const box = (await screen.findByLabelText('Days to Keep Them')) as HTMLInputElement;
    fireEvent.change(box, { target: { value: '' } });
    expect(useSettingsStore.getState().settings.hold_days).toBe(30);
    fireEvent.change(box, { target: { value: '12' } });
    expect(useSettingsStore.getState().settings.hold_days).toBe(12);
  });

  it('says so when a file comes back under a numbered name', async () => {
    render(<KeptFilesSection />);
    fireEvent.click(await screen.findByRole('button', { name: 'Put back' }));
    await waitFor(() => expect(api.putBackKeptFile).toHaveBeenCalled());
    await waitFor(() =>
      expect(
        useUiStore.getState().toasts.some((t) => t.message.includes('as "Cover (2).jpg"'))
      ).toBe(true)
    );
  });

  it('asks before deleting, and does nothing if the person cancels', async () => {
    render(<KeptFilesSection />);
    fireEvent.click(await screen.findByRole('button', { name: 'Delete now' }));
    expect(await screen.findByText('Delete the old copy now?')).toBeTruthy();
    expect(api.deleteKeptFileNow).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(api.deleteKeptFileNow).not.toHaveBeenCalled();
  });
});
