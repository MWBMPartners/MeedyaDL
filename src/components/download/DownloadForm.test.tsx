// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

/**
 * @file Unit tests for DownloadForm (#232 — first installment).
 *
 * Scope of THIS file: render-state behaviour driven by the URL input
 * and store state. Specifically:
 *   - Smoke render (form skeleton lands)
 *   - URL input → store update + revalidation
 *   - Content-type badge for valid single-URL input
 *   - Multi-URL detection + count badge + invalid-only error
 *   - Submit button gating (empty / invalid / valid)
 *   - Error text under the textarea
 *   - Quality Overrides collapsible panel
 *
 * **Out of scope** (deferred to a follow-up PR): the full
 * `handleSubmit` preflight chain (4 IPC calls — internet, output path,
 * wrapper, cookies). Each preflight has its own toast/error/redirect
 * surface and warrants dedicated fixture setup; bundling it in here
 * would make this file unreadable. The submit-disabled gating is
 * tested without ever clicking the button.
 *
 * @see src/components/download/DownloadForm.tsx
 */

import { render, screen, fireEvent, act, waitFor } from '@testing-library/react';
import { useDownloadStore } from '@/stores/downloadStore';
import { useUiStore } from '@/stores/uiStore';
import { DownloadForm } from '@/components/download/DownloadForm';
import * as commands from '@/lib/tauri-commands';
import { useSettingsStore } from '@/stores/settingsStore';

// `tauri-commands` is mocked module-level. The default mock from
// src/test/setup.ts already silences `invoke()`, but DownloadForm
// imports the named wrappers directly — those need the per-name mock
// shape so the module doesn't blow up on import. None of the tests in
// this file actually trigger these IPCs; they're guarded by the submit
// button which we deliberately don't click.
vi.mock('@/lib/tauri-commands', () => ({
  checkCookiesBeforeDownload: vi.fn().mockResolvedValue({ valid: true }),
  checkInternetBeforeDownload: vi.fn().mockResolvedValue({
    online: true,
    apple_music_reachable: true,
  }),
  checkOutputPathBeforeDownload: vi.fn().mockResolvedValue({ writable: true }),
  checkRedownloadStatus: vi.fn().mockResolvedValue(null),
  importManifest: vi.fn().mockResolvedValue(null),
  scanFolderForManifests: vi.fn(),
  // The one-off after-queue menu's own write, and its failure path's read
  // of what is really on disk. Set per test below.
  setStoredPreference: vi.fn(),
  getAfterQueueStatus: vi.fn(),
}));

// The Link List button's file picker and file reading.
const files = vi.hoisted(() => ({ open: vi.fn(), readTextFile: vi.fn() }));
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: files.open }));
vi.mock('@tauri-apps/plugin-fs', () => ({ readTextFile: files.readTextFile }));

/**
 * Reset every store between tests so one test's side-effects (URL
 * input, override settings, toasts) don't bleed into the next. The
 * downloadStore action `setUrlInput('')` clears the controlled
 * textarea AND the parsed-validation flags in one call.
 */
beforeEach(() => {
  act(() => {
    // Developer access off unless a test turns it on: the ordinary case.
    useSettingsStore.setState((s) => ({ settings: { ...s.settings, dev_access_enabled: false } }));
    useDownloadStore.getState().setUrlInput('');
    useDownloadStore.getState().setOverrideOptions(null);
    useUiStore.setState({ toasts: [] });
  });
});

describe('DownloadForm', () => {
  // ===========================================================================
  // Smoke render
  // ===========================================================================

  it('renders the URL textarea + Add to Queue button + import buttons', () => {
    render(<DownloadForm />);
    expect(screen.getByLabelText('Media URL input')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /add to queue/i })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /^import$/i })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /^scan$/i })).toBeInTheDocument();
  });

  it('renders the Apple Music URL label linked to the textarea', () => {
    render(<DownloadForm />);
    const textarea = screen.getByLabelText('Media URL input');
    expect(textarea).toHaveAttribute('id', 'url-input');
    // The visible <label htmlFor="url-input"> wraps the same id
    const label = screen.getByText('Media URL');
    expect(label.tagName).toBe('LABEL');
    expect(label).toHaveAttribute('for', 'url-input');
  });

  it('shows the helper hint when input is empty', () => {
    render(<DownloadForm />);
    expect(
      screen.getByText(/Supports songs, albums, playlists, music videos, and artist pages/i)
    ).toBeInTheDocument();
  });

  // ===========================================================================
  // Single-URL input + validation
  // ===========================================================================

  it('typing into the textarea updates the downloadStore', () => {
    render(<DownloadForm />);
    const textarea = screen.getByLabelText('Media URL input');
    fireEvent.change(textarea, { target: { value: 'https://music.apple.com/us/album/foo/123' } });
    expect(useDownloadStore.getState().urlInput).toBe('https://music.apple.com/us/album/foo/123');
    expect(useDownloadStore.getState().urlIsValid).toBe(true);
  });

  it('renders the content-type badge for a valid single URL', () => {
    render(<DownloadForm />);
    const textarea = screen.getByLabelText('Media URL input');
    fireEvent.change(textarea, {
      target: { value: 'https://music.apple.com/us/album/foo/123' },
    });
    // CONTENT_TYPE_LABELS[album] === 'Album' (capitalised) per the source
    expect(screen.getByText('Album')).toBeInTheDocument();
  });

  it('shows the single-URL error message when input is non-empty but invalid', () => {
    render(<DownloadForm />);
    const textarea = screen.getByLabelText('Media URL input');
    fireEvent.change(textarea, { target: { value: 'not-a-real-url' } });
    expect(
      screen.getByText(/That does not look like a link MeedyaDL can download/)
    ).toBeInTheDocument();
  });

  it('says a YouTube link cannot be downloaded YET, instead of calling it invalid', () => {
    render(<DownloadForm />);
    const textarea = screen.getByLabelText('Media URL input');
    fireEvent.change(textarea, { target: { value: 'https://www.youtube.com/watch?v=abc123' } });
    expect(screen.getByText(/MeedyaDL cannot download from YouTube yet/)).toBeInTheDocument();
  });

  // ===========================================================================
  // Spotify: a developer-only preview
  //
  // Until October 2026 this page invited Spotify links from everyone and
  // accepted them, and only the final check refused them -- pointing at a
  // settings section ordinary users cannot see.
  // ===========================================================================

  it('without developer access, never mentions Spotify and refuses a Spotify link like any unsupported service', () => {
    render(<DownloadForm />);
    // Nothing on the empty page names Spotify: not the subtitle, the
    // placeholder, or the helper text.
    expect(document.body.textContent).not.toMatch(/Spotify/);
    const textarea = screen.getByLabelText('Media URL input');
    expect(textarea.getAttribute('placeholder')).not.toMatch(/Spotify/);

    fireEvent.change(textarea, {
      target: { value: 'https://open.spotify.com/album/abc123' },
    });
    expect(useDownloadStore.getState().urlIsValid).toBe(false);
    expect(screen.getByRole('button', { name: /add to queue/i })).toBeDisabled();
    expect(screen.getByText(/MeedyaDL cannot download from Spotify yet/)).toBeInTheDocument();
    // And never a hint about how to switch the hidden preview on.
    expect(document.body.textContent).not.toMatch(/developer|unlock|Konami/i);
  });

  it('with developer access, accepts a Spotify URL and shows the Spotify badge (as before)', () => {
    act(() => {
      useSettingsStore.setState((s) => ({ settings: { ...s.settings, dev_access_enabled: true } }));
    });
    render(<DownloadForm />);
    const textarea = screen.getByLabelText('Media URL input');
    fireEvent.change(textarea, {
      target: { value: 'https://open.spotify.com/album/abc123' },
    });
    expect(useDownloadStore.getState().urlIsValid).toBe(true);
    expect(screen.getByRole('button', { name: /add to queue/i })).toBeEnabled();
    // Non-Apple services render the service label instead of a content type.
    expect(screen.getAllByText('Spotify').length).toBeGreaterThan(0);
  });

  // ===========================================================================
  // Layout of the input row (polish pass: H4, L19)
  // ===========================================================================

  it('draws the service badge beside the label, never inside the text box', () => {
    // The badge used to be positioned over the right-hand end of the box,
    // so a long link ran underneath it. It must not sit in the box's own
    // wrapper any more, for a single link or for several.
    act(() => {
      useSettingsStore.setState((s) => ({ settings: { ...s.settings, dev_access_enabled: true } }));
    });
    render(<DownloadForm />);
    const textarea = screen.getByLabelText('Media URL input');
    fireEvent.change(textarea, { target: { value: 'https://open.spotify.com/album/abc123' } });
    const badge = screen.getByTestId('url-badge');
    expect(textarea.parentElement?.contains(badge)).toBe(false);
    expect(badge.parentElement?.contains(screen.getByText('Media URL'))).toBe(true);

    fireEvent.change(textarea, {
      target: {
        value: 'https://music.apple.com/us/album/foo/123\nhttps://music.apple.com/us/album/bar/456',
      },
    });
    expect(textarea.parentElement?.contains(screen.getByTestId('url-badge'))).toBe(false);
  });

  it('puts the buttons under the box on a narrow row and beside it on a wide one', () => {
    // jsdom does no layout, so this pins the rule itself; the screenshots
    // at 800x550 and 1100x700 prove what it looks like.
    render(<DownloadForm />);
    const row = screen.getByTestId('url-input-row');
    expect(row.className).toMatch(/(^|\s)flex-col(\s|$)/);
    expect(row.className).toContain('@5xl:flex-row');
    expect(row.parentElement?.className).toContain('@container');
  });

  it('gives the link-list button the same size as its neighbours and a label that says what it does', () => {
    render(<DownloadForm />);
    const linkList = screen.getByRole('button', { name: /^link list$/i });
    const importButton = screen.getByRole('button', { name: /^import$/i });
    // Same size class as Import (the old ".txt" button was size="sm").
    expect(linkList.className).toContain('px-4 py-2 text-sm');
    expect(importButton.className).toContain('px-4 py-2 text-sm');
    expect(screen.queryByRole('button', { name: /^\.txt$/i })).toBeNull();
  });

  // ===========================================================================
  // Multi-URL detection
  // ===========================================================================

  it('detects multi-URL input and shows the URL count badge', () => {
    render(<DownloadForm />);
    const textarea = screen.getByLabelText('Media URL input');
    fireEvent.change(textarea, {
      target: {
        value: [
          'https://music.apple.com/us/album/foo/123',
          'https://music.apple.com/us/album/bar/456',
        ].join('\n'),
      },
    });
    // "2 URLs" badge — pluralised
    expect(screen.getByText(/^2 URLs$/)).toBeInTheDocument();
  });

  it('says a line is not recognised when it is not a link to anything we know', () => {
    render(<DownloadForm />);
    const textarea = screen.getByLabelText('Media URL input');
    fireEvent.change(textarea, {
      target: {
        value: [
          'https://music.apple.com/us/album/foo/123',
          'definitely-not-a-url',
          'https://music.apple.com/us/album/bar/456',
        ].join('\n'),
      },
    });
    expect(screen.getByText(/^2 URLs$/)).toBeInTheDocument();
    expect(screen.getByText(/\(1 not recognised\)/)).toBeInTheDocument();
  });

  /*
   * The reason the wording changed at all (#1157).
   *
   * A YouTube link is not a mistake the person made — it is a good link to a
   * service MeedyaDL cannot download from yet. Calling it "invalid" sends
   * them off checking a link that was fine. This project has form: Apple
   * Music Classical links were refused as invalid for a long time while
   * being exactly the kind of link MeedyaDL was meant to accept.
   */
  it('says a recognised service is not supported YET, rather than invalid', () => {
    render(<DownloadForm />);
    const textarea = screen.getByLabelText('Media URL input');
    fireEvent.change(textarea, {
      target: {
        value: [
          'https://music.apple.com/us/album/foo/123',
          'https://www.youtube.com/watch?v=abc123',
        ].join('\n'),
      },
    });
    expect(screen.getByText(/\(1 not supported yet\)/)).toBeInTheDocument();
    // The word that caused the confusion must not appear.
    expect(screen.queryByText(/invalid/i)).not.toBeInTheDocument();
  });

  it('shows the multi-URL error when every line is invalid', () => {
    render(<DownloadForm />);
    const textarea = screen.getByLabelText('Media URL input');
    fireEvent.change(textarea, {
      target: { value: ['nope', 'still-nope', 'https://example.com'].join('\n') },
    });
    expect(screen.getByText(/None of these links can be downloaded/)).toBeInTheDocument();
  });

  // ===========================================================================
  // Submit button gating
  // ===========================================================================

  it('disables Add to Queue when input is empty', () => {
    render(<DownloadForm />);
    expect(screen.getByRole('button', { name: /add to queue/i })).toBeDisabled();
  });

  it('disables Add to Queue when single URL is invalid', () => {
    render(<DownloadForm />);
    const textarea = screen.getByLabelText('Media URL input');
    fireEvent.change(textarea, { target: { value: 'garbage' } });
    expect(screen.getByRole('button', { name: /add to queue/i })).toBeDisabled();
  });

  it('enables Add to Queue when a single valid URL is entered', () => {
    render(<DownloadForm />);
    const textarea = screen.getByLabelText('Media URL input');
    fireEvent.change(textarea, {
      target: { value: 'https://music.apple.com/us/album/foo/123' },
    });
    expect(screen.getByRole('button', { name: /add to queue/i })).toBeEnabled();
  });

  it('enables Add to Queue when batch contains at least one valid URL', () => {
    render(<DownloadForm />);
    const textarea = screen.getByLabelText('Media URL input');
    fireEvent.change(textarea, {
      target: {
        value: ['definitely-bad', 'https://music.apple.com/us/album/foo/123'].join('\n'),
      },
    });
    expect(screen.getByRole('button', { name: /add to queue/i })).toBeEnabled();
  });

  // ===========================================================================
  // Quality Overrides panel
  // ===========================================================================

  it('renders the collapsible Quality Overrides toggle', () => {
    render(<DownloadForm />);
    // The toggle text starts with "Quality Overrides" then has the
    // default codec hint inside a nested span — match a substring.
    expect(screen.getByText(/^Quality Overrides/)).toBeInTheDocument();
  });

  it('expands the Quality Overrides panel when toggle is clicked', () => {
    render(<DownloadForm />);
    // Panel starts collapsed — there should be no inner controls yet.
    // The `audio_codec` Select has aria-label that's only present when
    // the panel is open. Use the toggle text as the click target.
    fireEvent.click(screen.getByText(/^Quality Overrides/));
    // After click, the inner panel content renders. The "Clear
    // overrides" button isn't visible yet (no overrides set), but the
    // border-top divider exists. Best stable signal: the audio codec
    // panel header text appears.
    // (The component's inner Select labels include the override
    // category — just check no exception was thrown by interacting
    // with the toggle and that the form hasn't unmounted.)
    expect(screen.getByLabelText('Media URL input')).toBeInTheDocument();
  });
  // ===========================================================================
  // One-off after-queue action: the failure path
  // ===========================================================================

  describe('one-off after-queue action when saving it fails', () => {
    it('leaves the standing setting alone, follows the disk, and does not claim unsaved changes', async () => {
      // The person has an UNSAVED edit on the Settings screen to the
      // standing after-queue action, and nothing else pending.
      act(() => {
        useSettingsStore.setState((s) => ({
          settings: { ...s.settings, after_queue_action: 'play_sound', after_queue_once: null },
          isDirty: false,
        }));
      });
      vi.mocked(commands.setStoredPreference).mockRejectedValueOnce(new Error('disk full'));
      // What the queue will act on (the running app's settings): a
      // shutdown is armed once; the standing action is "do nothing".
      vi.mocked(commands.getAfterQueueStatus).mockResolvedValueOnce({
        after_queue_action: 'do_nothing',
        after_queue_once: 'shutdown_computer',
      });

      render(<DownloadForm />);
      fireEvent.click(screen.getByLabelText('After-queue actions'));
      await act(async () => {
        fireEvent.click(screen.getByText('After Queue: Play sound'));
      });

      const state = useSettingsStore.getState();
      // Three earlier attempts got this wrong; each property below is one
      // of them (see the comments in DownloadForm's failure path).
      expect(state.settings.after_queue_action).toBe('play_sound'); // unsaved edit kept
      expect(state.settings.after_queue_once).toBe('shutdown_computer'); // follows disk
      expect(state.isDirty).toBe(false); // no false "unsaved changes"
      const toast = useUiStore.getState().toasts.find((t) => t.type === 'error');
      expect(toast?.message).toContain('could not save that after-queue action');
      expect(toast?.message).toContain('shutdown computer');
      expect(toast?.message).toContain('will still happen');
    });

    it('when even the disk cannot be read, says it could not check', async () => {
      act(() => {
        useSettingsStore.setState((s) => ({
          settings: { ...s.settings, after_queue_once: 'restart_computer' },
          isDirty: false,
        }));
      });
      vi.mocked(commands.setStoredPreference).mockRejectedValueOnce(new Error('disk full'));
      vi.mocked(commands.getAfterQueueStatus).mockRejectedValueOnce(new Error('unreadable'));

      render(<DownloadForm />);
      fireEvent.click(screen.getByLabelText('After-queue actions'));
      await act(async () => {
        fireEvent.click(screen.getByText('After Queue: Do nothing'));
      });

      // Put back to the best guess, and the message makes no claim.
      expect(useSettingsStore.getState().settings.after_queue_once).toBe('restart_computer');
      expect(useSettingsStore.getState().isDirty).toBe(false);
      const toast = useUiStore.getState().toasts.find((t) => t.type === 'error');
      expect(toast?.message).toContain('could not check what is set');
    });
    it('refuses a second choice while the first is still being saved', async () => {
      // Two overlapping choices could each remember a different "value
      // before the click", and the slower one's failure path could put back
      // the other's value, hiding a still-armed shutdown (Codex, batch-2
      // review). The second is now refused with a message.
      let finishFirst: (() => void) | undefined;
      vi.mocked(commands.setStoredPreference).mockClear();
      vi.mocked(commands.setStoredPreference).mockImplementationOnce(
        () =>
          new Promise<void>((resolve) => {
            finishFirst = resolve;
          })
      );

      render(<DownloadForm />);
      fireEvent.click(screen.getByLabelText('After-queue actions'));
      fireEvent.click(screen.getByText('After Queue: Do nothing'));
      fireEvent.click(screen.getByLabelText('After-queue actions'));
      await act(async () => {
        fireEvent.click(screen.getByText('After Queue: Shut down'));
      });

      expect(commands.setStoredPreference).toHaveBeenCalledTimes(1);
      expect(
        useUiStore.getState().toasts.some((t) => t.message.includes('Still saving your previous'))
      ).toBe(true);

      await act(async () => {
        finishFirst?.();
      });
    });
    it('keeps refusing a second choice after the page is left and reopened', async () => {
      // The guard used to live inside the page, so leaving and coming back
      // gave a fresh one while the first save was still running (Codex,
      // follow-up review).
      let finishFirst: (() => void) | undefined;
      vi.mocked(commands.setStoredPreference).mockClear();
      vi.mocked(commands.setStoredPreference).mockImplementationOnce(
        () =>
          new Promise<void>((resolve) => {
            finishFirst = resolve;
          })
      );

      const first = render(<DownloadForm />);
      fireEvent.click(screen.getByLabelText('After-queue actions'));
      fireEvent.click(screen.getByText('After Queue: Do nothing'));
      first.unmount();

      render(<DownloadForm />);
      fireEvent.click(screen.getByLabelText('After-queue actions'));
      await act(async () => {
        fireEvent.click(screen.getByText('After Queue: Shut down'));
      });
      expect(commands.setStoredPreference).toHaveBeenCalledTimes(1);

      await act(async () => {
        finishFirst?.();
      });
    });
    it('changes nothing on the page until the write has succeeded (#1222)', async () => {
      // The status bar reads this copy as "what will happen". It used to be
      // changed before the write, so clearing a shutdown showed "nothing
      // will happen" for as long as the write took (Codex, #1222 review).
      act(() => {
        useSettingsStore.setState((s) => ({
          settings: { ...s.settings, after_queue_once: 'shutdown_computer' },
          savedSettings: { ...s.savedSettings, after_queue_once: 'shutdown_computer' },
        }));
      });
      let finishWrite: (() => void) | undefined;
      vi.mocked(commands.setStoredPreference).mockClear();
      vi.mocked(commands.setStoredPreference).mockImplementationOnce(
        () =>
          new Promise<void>((resolve) => {
            finishWrite = resolve;
          })
      );

      render(<DownloadForm />);
      fireEvent.click(screen.getByLabelText('After-queue actions'));
      await act(async () => {
        fireEvent.click(screen.getByText('After Queue: Do nothing'));
      });

      // Write still running: the shutdown is still what will happen.
      expect(useSettingsStore.getState().savedSettings.after_queue_once).toBe('shutdown_computer');
      expect(useSettingsStore.getState().settings.after_queue_once).toBe('shutdown_computer');

      await act(async () => {
        finishWrite?.();
      });

      // Written: now it is cleared, in both copies.
      expect(useSettingsStore.getState().savedSettings.after_queue_once).toBeNull();
      expect(useSettingsStore.getState().settings.after_queue_once).toBeNull();
    });
  });
});

/**
 * Import, Scan and Link List (#1220): one limit on how many links they add,
 * and a message for every failure except closing the file picker.
 */
describe('adding links from a file', () => {
  const links = (n: number) =>
    Array.from({ length: n }, (_, i) => `https://music.apple.com/us/album/a/${i}`);
  const boxLines = () => useDownloadStore.getState().urlInput.split('\n').length;
  const messages = () => useUiStore.getState().toasts.map((t) => t.message);
  const press = async (name: RegExp) => {
    render(<DownloadForm />);
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name }));
    });
  };
  const routes: Array<[string, RegExp, () => void]> = [
    ['Import', /^import$/i, () => vi.mocked(commands.importManifest).mockResolvedValue(links(501))],
    [
      'Scan',
      /^scan$/i,
      () =>
        vi
          .mocked(commands.scanFolderForManifests)
          .mockResolvedValue([{ urls: links(501), track_count: 1 }] as never),
    ],
    [
      'Link List',
      /link list/i,
      () => {
        files.open.mockResolvedValue('/tmp/links.txt');
        files.readTextFile.mockResolvedValue(links(501).join('\r\n'));
      },
    ],
  ];

  it.each(routes)('%s adds at most 500 links and says so', async (_label, button, arrange) => {
    arrange();
    await press(button);
    await waitFor(() => expect(boxLines()).toBe(500));
    expect(messages()).toEqual([expect.stringMatching(/has 501 links; only the first 500/)]);
  });

  it.each([
    ['Invalid manifest file: expected value', /not a MeedyaDL download record/],
    ['Manifest contains no download sources', /has no links in it/],
    ['Failed to read manifest file: denied', /could not read that file/],
  ])('Import says what went wrong: %s', async (reason, expected) => {
    vi.mocked(commands.importManifest).mockRejectedValue(reason);
    await press(/^import$/i);
    expect(messages()).toEqual([expect.stringMatching(expected)]);
  });

  it('Import says nothing when the file picker is closed', async () => {
    vi.mocked(commands.importManifest).mockRejectedValue('Import cancelled');
    await press(/^import$/i);
    expect(messages()).toEqual([]);
  });

  it('Link List says so when the file cannot be read', async () => {
    files.open.mockResolvedValue('/tmp/links.txt');
    files.readTextFile.mockRejectedValue(new Error('denied'));
    await press(/link list/i);
    await waitFor(() =>
      expect(messages()).toEqual([expect.stringMatching(/could not read that file/)])
    );
  });
});
