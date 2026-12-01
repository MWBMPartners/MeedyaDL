// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

/** @file The one limit on links added from a file (#1220). */

import { beforeEach, describe, expect, it } from 'vitest';
import { addLinksToBox, MAX_LINKS_AT_ONCE } from './addLinks';
import { showFileOpenProblem, showOpenedLinks } from './openedFromOutside';
import { useDownloadStore } from '@/stores/downloadStore';
import { useUiStore } from '@/stores/uiStore';

const links = (n: number) =>
  Array.from({ length: n }, (_, i) => `https://music.apple.com/us/album/a/${i}`);
const box = () => useDownloadStore.getState().urlInput.split('\n');
const toasts = () => useUiStore.getState().toasts;

beforeEach(() => {
  useDownloadStore.getState().setUrlInput('');
  useUiStore.setState({ currentPage: 'settings', toasts: [] });
});

describe('addLinksToBox', () => {
  it('adds a list at the limit whole', () => {
    expect(MAX_LINKS_AT_ONCE).toBe(500);
    addLinksToBox(links(500), 'That text file', (n) => `Loaded ${n}`);
    expect(box()).toHaveLength(500);
    expect(toasts().map((t) => t.message)).toEqual(['Loaded 500']);
  });

  it('keeps the first 500 of a longer list and says so instead of success', () => {
    const result = addLinksToBox(links(501), 'That text file', (n) => `Loaded ${n}`);
    expect(result).toEqual({ added: 500, truncated: true });
    expect(box()).toEqual(links(500));
    expect(toasts()).toHaveLength(1);
    expect(toasts()[0].type).toBe('warning');
    expect(toasts()[0].message).toContain('That text file has 501 links');
  });
});

describe('links and files opened from outside the app', () => {
  it('limits the links of an opened file', () => {
    showOpenedLinks({ url: links(502).join('\n'), codec: null });
    expect(box()).toHaveLength(500);
    expect(useUiStore.getState().currentPage).toBe('download');
    expect(toasts().some((t) => t.type === 'warning' && /502 links/.test(t.message))).toBe(true);
  });

  it('shows why an opened file was not used', () => {
    showFileOpenProblem({ message: 'Not a record.', details: 'Invalid manifest file: x' });
    expect(toasts()).toEqual([
      expect.objectContaining({
        type: 'error',
        message: 'Not a record.',
        details: 'Invalid manifest file: x',
      }),
    ]);
  });
});
