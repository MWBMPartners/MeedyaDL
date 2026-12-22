// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

/**
 * @file Tests for the small progress panel's page (#1603 step B): caption and
 * values, no live region, Pause and Hide call the app, and there is no Abort.
 */

import { act, fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { makeQueueItem } from '@/testing/fixtures';
import { ProgressPanel, type PanelPayload } from './ProgressPanel';

const commands = vi.hoisted(() => ({
  getLiveProgress: vi.fn(),
  hideProgressPanel: vi.fn().mockResolvedValue(undefined),
  pauseQueue: vi.fn().mockResolvedValue(false),
  resumeQueue: vi.fn().mockResolvedValue(true),
  showMainWindow: vi.fn().mockResolvedValue(undefined),
  setLiveProgressWords: vi.fn().mockResolvedValue(undefined),
}));
vi.mock('@/lib/tauri-commands', () => commands);

let handler: ((e: { payload: PanelPayload }) => void) | null = null;
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (_name: string, cb: (e: { payload: PanelPayload }) => void) => {
    handler = cb;
    return () => {};
  }),
}));

vi.mock('@/hooks/usePlatform', () => ({ usePlatform: () => ({ platform: 'macos' }) }));
vi.mock('@/hooks/useTheme', () => ({ useTheme: () => {} }));
vi.mock('@/lib/platform-config', () => ({
  detectPlatform: () => 'apple_music',
  loadPlatformConfig: vi.fn().mockResolvedValue(undefined),
  subscribeToPlatformConfig: () => () => {},
}));
vi.mock('@/lib/PlatformIcon', () => ({ PlatformIcon: () => <span data-testid="icon" /> }));

const base: PanelPayload = {
  fresh: false,
  view: 'working',
  paused: false,
  percent: 42,
  left: 3,
  completed: 4,
  total: 7,
  item: makeQueueItem({
    state: 'downloading',
    speed: '2 MB/s',
    progress: 61,
    artist_name: 'Artist',
    album_name: 'Album',
    current_track: 'Song',
  }),
};

async function show(payload: PanelPayload) {
  render(<ProgressPanel />);
  await act(async () => {});
  await act(async () => {
    handler?.({ payload });
  });
}

describe('ProgressPanel', () => {
  beforeEach(() => {
    handler = null;
    vi.clearAllMocks();
    commands.getLiveProgress.mockResolvedValue(null);
  });

  it('shows the caption, the item percentage, the queue bar and "N of M"', async () => {
    await show(base);
    expect(screen.getByText(/Artist — Album — "Song"/)).toBeInTheDocument();
    expect(screen.getByText('61%')).toBeInTheDocument();
    expect(screen.getByText('4 of 7')).toBeInTheDocument();
    const bar = screen.getByRole('progressbar', { name: 'Overall progress' });
    expect(bar).toHaveAttribute('aria-valuenow', '42');
    expect(bar).toHaveAttribute('aria-valuetext', '42 percent, 3 left');
    expect(screen.getByRole('region', { name: 'Download progress' })).toBeInTheDocument();
  });

  it('has no live region and no Abort button', async () => {
    const { container } = render(<ProgressPanel />);
    await act(async () => {});
    await act(async () => handler?.({ payload: base }));
    expect(container.querySelector('[aria-live]')).toBeNull();
    expect(screen.queryByRole('button', { name: /abort/i })).toBeNull();
  });

  it('Pause pauses the queue, Resume resumes it', async () => {
    await show(base);
    fireEvent.click(screen.getByRole('button', { name: 'Pause' }));
    expect(commands.pauseQueue).toHaveBeenCalled();
    await act(async () => handler?.({ payload: { ...base, paused: true } }));
    fireEvent.click(screen.getByRole('button', { name: 'Resume' }));
    expect(commands.resumeQueue).toHaveBeenCalled();
  });

  it('Hide and Show MeedyaDL call the app', async () => {
    await show(base);
    fireEvent.click(screen.getByRole('button', { name: 'Hide' }));
    expect(commands.hideProgressPanel).toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Show MeedyaDL' }));
    expect(commands.showMainWindow).toHaveBeenCalled();
  });

  it('says Finished and drops the Pause button when the queue is done', async () => {
    await show({ ...base, view: 'finished', left: 0, percent: 100, completed: 7, item: null });
    expect(screen.getByText('Finished')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Pause' })).toBeNull();
  });
});
