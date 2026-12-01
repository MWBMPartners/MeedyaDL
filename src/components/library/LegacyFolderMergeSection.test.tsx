// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

/** @file The folder merge says what it left behind on purpose (#1298). */

import { act, fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { LegacyFolderMergeSection } from './LegacyFolderMergeSection';
import { useUiStore } from '@/stores/uiStore';

const pair = {
  parent: '/m',
  unsuffixed_path: '/m/Album',
  suffixed_path: '/m/Album [Explicit]',
  suffix: '[Explicit]',
  album_basename: 'Album',
};

vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn().mockResolvedValue('/m') }));
vi.mock('@/lib/tauri-commands', () => ({
  detectLegacyFolderPairs: vi.fn(async () => [pair]),
  previewLegacyFolderMerge: vi.fn(async () => ({
    pair,
    audio_count: 1,
    sidecar_count: 0,
    other_count: 0,
    temporary_count: 2,
    potential_collisions: [],
    will_merge_manifest: false,
  })),
  executeLegacyFolderMerge: vi.fn(async () => ({
    pair,
    audio_moved: 1,
    sidecars_moved: 0,
    other_moved: 0,
    temporary_files_left: 2,
    collisions_disambiguated: [],
    manifest_merged: false,
    source_folder_removed: false,
    warnings: [],
  })),
}));

describe('LegacyFolderMergeSection', () => {
  it('says before and after that unfinished subtitle files stay', async () => {
    useUiStore.setState({ toasts: [] });
    render(<LegacyFolderMergeSection />);
    const press = async (name: RegExp) => {
      await act(async () => {
        fireEvent.click(await screen.findByRole('button', { name }));
      });
    };
    await press(/scan for legacy folder pairs/i);
    await press(/preview merge/i);
    expect(
      await screen.findByText(/2 unfinished subtitle files will stay in the old folder/)
    ).toBeInTheDocument();
    await press(/merge folders/i);
    const merged = useUiStore.getState().toasts.find((t) => t.message.startsWith('Merged'));
    expect(merged?.type).toBe('success');
    expect(merged?.message).toContain('2 unfinished subtitle files stayed in the old folder');
  });
});
