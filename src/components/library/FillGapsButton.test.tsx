// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

/** @file The Fill gaps buttons call the backend and say what happened (#759 part B). */

import { act, fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi, beforeEach } from 'vitest';
import { FillAllGapsButton, FillGapsButton } from './FillGapsButton';
import { describeFill } from '@/lib/fillSummary';
import { useUiStore } from '@/stores/uiStore';
import i18n from '@/lib/i18n';

const fill = vi.hoisted(() => vi.fn());
vi.mock('@/lib/tauri-commands', () => ({ fillEnrichmentGaps: fill }));

const done = (over = {}) => ({
  album_dir: '/m/A',
  steps: [{ key: 'enhanced_lrc', label: 'Enhanced LRC', outcome: 'done', files: 3 }],
  left_for_redownload: [],
  busy: false,
  ...over,
});

beforeEach(() => {
  fill.mockReset();
  useUiStore.setState({ toasts: [] });
});

describe('describeFill', () => {
  const t = i18n.t.bind(i18n);
  it('says how many steps finished', () => {
    expect(describeFill(done(), t)).toMatchObject({ type: 'success' });
    expect(describeFill(done(), t).message).toContain('1 missing step');
  });
  it('points to Re-download for steps that need a download', () => {
    const r = describeFill(done({ left_for_redownload: ['Music video companions'] }), t);
    expect(r.message).toContain('Re-download');
    expect(r.message).toContain('Music video companions');
  });
  it('says nothing was changed when the queue was busy', () => {
    const r = describeFill(done({ busy: true, steps: [] }), t);
    expect(r.type).toBe('warning');
    expect(r.message).toContain('nothing was changed');
  });
  it('warns, and invites another press, when some steps failed', () => {
    const r = describeFill(
      done({
        steps: [
          { key: 'a', label: 'A', outcome: 'done', files: 1 },
          { key: 'b', label: 'B', outcome: 'failed', files: 0 },
        ],
      }),
      t
    );
    expect(r.type).toBe('warning');
    expect(r.message).toContain('1 missing step');
    expect(r.message).toContain('again');
  });
  it('is informational when nothing could be filled', () => {
    expect(describeFill(done({ steps: [] }), t).type).toBe('info');
  });
});

describe('FillGapsButton', () => {
  it('fills the album, tells the person, and asks for a rescan', async () => {
    fill.mockResolvedValue(done());
    const onDone = vi.fn();
    render(<FillGapsButton albumDir="/m/A" albumName="A" onDone={onDone} />);
    await act(async () => {
      fireEvent.click(screen.getByRole('button'));
    });
    expect(fill).toHaveBeenCalledWith('/m/A');
    expect(onDone).toHaveBeenCalledWith('/m/A');
    expect(useUiStore.getState().toasts.length).toBe(1);
  });

  it('shows an error toast and does not rescan when the fill fails', async () => {
    fill.mockRejectedValue(new Error('boom'));
    const onDone = vi.fn();
    render(<FillGapsButton albumDir="/m/A" albumName="A" onDone={onDone} />);
    await act(async () => {
      fireEvent.click(screen.getByRole('button'));
    });
    expect(onDone).not.toHaveBeenCalled();
    expect(useUiStore.getState().toasts[0]?.type).toBe('error');
  });
});

describe('FillAllGapsButton (failures)', () => {
  it('does not count failed steps as finished and still lists Re-download items', async () => {
    fill.mockResolvedValue(
      done({
        steps: [
          { key: 'a', label: 'A', outcome: 'done', files: 1 },
          { key: 'b', label: 'B', outcome: 'failed', files: 0 },
        ],
        left_for_redownload: ['Music video companions'],
      })
    );
    render(<FillAllGapsButton albumDirs={['/m/A', '/m/B']} onDone={vi.fn()} />);
    await act(async () => {
      fireEvent.click(screen.getByRole('button'));
    });
    const toast = useUiStore.getState().toasts[0];
    expect(toast?.type).toBe('warning');
    expect(toast?.message).toContain('2 missing steps');
    expect(toast?.message).toContain('Music video companions');
  });
});

describe('the one-album button name', () => {
  it('contains the visible text', () => {
    fill.mockResolvedValue(done());
    render(<FillGapsButton albumDir="/m/A" albumName="A" onDone={vi.fn()} />);
    expect(screen.getByRole('button', { name: /Fill gaps/ })).toBeInTheDocument();
  });
});

describe('FillAllGapsButton', () => {
  it('is disabled with no albums and fills each album in turn', async () => {
    const { rerender } = render(<FillAllGapsButton albumDirs={[]} onDone={vi.fn()} />);
    expect(screen.getByRole('button')).toBeDisabled();
    fill.mockResolvedValue(done());
    const onDone = vi.fn();
    rerender(<FillAllGapsButton albumDirs={['/m/A', '/m/B']} onDone={onDone} />);
    await act(async () => {
      fireEvent.click(screen.getByRole('button'));
    });
    expect(fill.mock.calls.map((c) => c[0])).toEqual(['/m/A', '/m/B']);
    expect(onDone).toHaveBeenCalledTimes(2);
  });

  it('stops when the queue stays busy', async () => {
    fill.mockResolvedValue(done({ busy: true, steps: [] }));
    const onDone = vi.fn();
    render(<FillAllGapsButton albumDirs={['/m/A', '/m/B']} onDone={onDone} />);
    await act(async () => {
      fireEvent.click(screen.getByRole('button'));
    });
    expect(fill).toHaveBeenCalledTimes(1);
    expect(onDone).not.toHaveBeenCalled();
  });

  it('says how many albums were left when the queue gets busy part way', async () => {
    fill.mockResolvedValueOnce(done()).mockResolvedValueOnce(done({ busy: true, steps: [] }));
    render(<FillAllGapsButton albumDirs={['/m/A', '/m/B', '/m/C']} onDone={vi.fn()} />);
    await act(async () => {
      fireEvent.click(screen.getByRole('button'));
    });
    const text = useUiStore
      .getState()
      .toasts.map((x) => x.message)
      .join(' ');
    expect(text).toContain('1 missing step');
    expect(text).toContain('2 albums were not filled in');
  });
});
