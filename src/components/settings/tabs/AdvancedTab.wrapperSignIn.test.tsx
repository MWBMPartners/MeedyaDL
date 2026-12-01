/**
 * Copyright (c) 2024-2026 MeedyaSuite
 * Licensed under the MIT License. See LICENSE file in the project root.
 *
 * @file AdvancedTab.wrapperSignIn.test.tsx -- tests for the "Sign in to
 * wrapper" box in Settings > Advanced > Wrapper (newer wrapper, GAMDL 4.1+).
 *
 * Covers: the code box accepts digits only and needs exactly six before
 * Verify is enabled; closing the box while the wrapper waits for a code
 * cancels the wait; a sign-in request that comes back asking for a code
 * after the box was closed cancels the wait at once; leaving the page
 * while a code is awaited cancels it; and sign-out says that the wrapper
 * may sign itself back in only for the newest wrapper.
 *
 * @see src/components/settings/tabs/AdvancedTab.tsx
 */

import { render, screen, fireEvent, act } from '@testing-library/react';

import { AdvancedTab } from './AdvancedTab';
import { useSettingsStore } from '@/stores/settingsStore';
import { useUiStore } from '@/stores/uiStore';
import type { WrapperV2LoginResult } from '@/types';
import {
  getGamdlCapabilities,
  wrapperAuthStatus,
  wrapperSignIn,
  wrapperSubmit2fa,
  wrapperCancel2fa,
  wrapperSignOut,
  type GamdlCapabilities,
} from '@/lib/tauri-commands';

vi.mock('lucide-react', () => {
  const stub = (name: string) => (props: Record<string, unknown>) => (
    <span data-testid={`icon-${name}`} {...props} />
  );

  return {
    CheckCircle: stub('CheckCircle'),
    AlertCircle: stub('AlertCircle'),
    AlertTriangle: stub('AlertTriangle'),
    Info: stub('Info'),
    X: stub('X'),
    ArrowUpCircle: stub('ArrowUpCircle'),
    ExternalLink: stub('ExternalLink'),
    RefreshCw: stub('RefreshCw'),
    Download: stub('Download'),
    RotateCcw: stub('RotateCcw'),
    FolderOpen: stub('FolderOpen'),
    File: stub('File'),
    HelpCircle: stub('HelpCircle'),
    GripVertical: stub('GripVertical'),
    ArrowUp: stub('ArrowUp'),
    ArrowDown: stub('ArrowDown'),
    Trash2: stub('Trash2'),
    Bell: stub('Bell'),
    Plus: stub('Plus'),
    Pause: stub('Pause'),
    Play: stub('Play'),
    Upload: stub('Upload'),
    Clock: stub('Clock'),
    Loader2: stub('Loader2'),
    XCircle: stub('XCircle'),
    ShieldCheck: stub('ShieldCheck'),
    Shield: stub('Shield'),
    ShieldOff: stub('ShieldOff'),
    Headphones: stub('Headphones'),
    ChevronRight: stub('ChevronRight'),
  };
});

vi.mock('@/lib/tauri-commands', () => ({
  testWrapperConnection: vi.fn().mockResolvedValue({ reachable: false }),
  storeCredential: vi.fn().mockResolvedValue(undefined),
  getCredential: vi.fn().mockResolvedValue(null),
  getKeyStoreStatus: vi.fn().mockResolvedValue(null),
  switchKeyStore: vi.fn(),
  resolveKeyConflict: vi.fn(),
  validateMusicKitCredentialsWithInput: vi.fn().mockResolvedValue('OK'),
  hasEmbeddedMusicKitToken: vi.fn().mockResolvedValue(false),
  hasEmbeddedAcoustidKey: vi.fn().mockResolvedValue(false),
  auditApiFields: vi.fn().mockResolvedValue(null),
  listCrashReports: vi.fn().mockResolvedValue([]),
  deleteCrashReport: vi.fn().mockResolvedValue(undefined),
  deleteAllCrashReports: vi.fn().mockResolvedValue(undefined),
  getGithubIssueUrl: vi.fn().mockResolvedValue(''),
  getGamdlCapabilities: vi.fn(),
  wrapperAuthStatus: vi.fn(),
  wrapperSignIn: vi.fn(),
  wrapperSubmit2fa: vi.fn(),
  wrapperCancel2fa: vi.fn().mockResolvedValue(undefined),
  wrapperSignOut: vi.fn(),
}));

vi.mock('@tauri-apps/plugin-shell', () => ({
  open: vi.fn().mockResolvedValue(undefined),
}));

const ALL_CAPS_FALSE: GamdlCapabilities = {
  wrapper_v2: false,
  native_muxing: false,
  aac_web_codec_rename: false,
  music_video_remux_mode: false,
  wrapper_m3u8_ip: false,
  playlist_folder_template: false,
  native_codec_priority: false,
  ffmpeg_path: false,
  assets_api_unlocks_lossy_codecs: false,
  wrapper_decrypt_host_port: false,
  play_ready_drm: false,
  gamdl_v4: false,
  gamdl_four_saves_album_cover: false,
  wrapper_era: null,
  required_wrapper_version: null,
  wrapper_accepts_newer_1x: false,
};

beforeEach(() => {
  useSettingsStore.setState({
    settings: {
      ...useSettingsStore.getState().settings,
      use_wrapper: true,
      wrapper_url: 'http://192.168.1.20:80',
    },
  });
  vi.mocked(getGamdlCapabilities).mockReset();
  vi.mocked(getGamdlCapabilities).mockResolvedValue({ ...ALL_CAPS_FALSE, wrapper_v2: true });
  vi.mocked(wrapperAuthStatus).mockReset();
  vi.mocked(wrapperAuthStatus).mockResolvedValue('logged_out');
  vi.mocked(wrapperSignIn).mockReset();
  vi.mocked(wrapperSubmit2fa).mockReset();
  vi.mocked(wrapperCancel2fa).mockClear();
  vi.mocked(wrapperSignOut).mockReset();
});

/** Renders the tab, opens the Wrapper section and the sign-in box. */
async function openSignInBox() {
  let view!: ReturnType<typeof render>;
  await act(async () => {
    view = render(<AdvancedTab />);
  });
  fireEvent.click(screen.getByText('Wrapper'));
  fireEvent.click(screen.getByText('Sign in to wrapper'));
  return view;
}

/** Fills in the Apple ID form and presses Sign In. */
async function submitCredentials() {
  fireEvent.change(screen.getByLabelText('Apple ID'), { target: { value: 'me@example.com' } });
  fireEvent.change(screen.getByLabelText('App-Specific Password'), {
    target: { value: 'abcd-efgh-ijkl-mnop' },
  });
  await act(async () => {
    fireEvent.click(screen.getByRole('button', { name: 'Sign In' }));
  });
}

const NEEDS_CODE: WrapperV2LoginResult = {
  status: 'awaiting_2fa',
  message: 'Apple needs a verification code.',
};

describe('Wrapper sign-in box -- verification code', () => {
  it('takes digits only and needs exactly six before Verify is enabled', async () => {
    await openSignInBox();
    vi.mocked(wrapperSignIn).mockResolvedValueOnce(NEEDS_CODE);
    await submitCredentials();

    const box = screen.getByLabelText('Verification Code') as HTMLInputElement;
    const verify = screen.getByRole('button', { name: 'Verify' });
    expect(verify).toBeDisabled();

    fireEvent.change(box, { target: { value: '12a-34' } });
    expect(box.value).toBe('1234');
    expect(verify).toBeDisabled();

    fireEvent.change(box, { target: { value: '123456' } });
    expect(verify).toBeEnabled();

    vi.mocked(wrapperSubmit2fa).mockResolvedValueOnce({ status: 'authenticated', message: null });
    await act(async () => {
      fireEvent.click(verify);
    });
    expect(wrapperSubmit2fa).toHaveBeenCalledWith('123456');
  });

  it('cancels the waiting sign-in when the box is closed at the code step', async () => {
    await openSignInBox();
    vi.mocked(wrapperSignIn).mockResolvedValueOnce(NEEDS_CODE);
    await submitCredentials();
    expect(wrapperCancel2fa).not.toHaveBeenCalled();

    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    });
    expect(wrapperCancel2fa).toHaveBeenCalledTimes(1);
  });

  it('does not cancel anything when the box is closed before a code was asked for', async () => {
    await openSignInBox();
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    });
    expect(wrapperCancel2fa).not.toHaveBeenCalled();
  });

  it('cancels at once when the code request arrives after the box was closed', async () => {
    await openSignInBox();
    let answer!: (r: WrapperV2LoginResult) => void;
    vi.mocked(wrapperSignIn).mockReturnValueOnce(
      new Promise((resolve) => {
        answer = resolve as typeof answer;
      }) as ReturnType<typeof wrapperSignIn>
    );
    await submitCredentials();

    // Close the box while the request is still on its way.
    await act(async () => {
      fireEvent.click(screen.getAllByRole('button', { name: 'Cancel' })[0]);
    });
    expect(wrapperCancel2fa).not.toHaveBeenCalled();

    await act(async () => {
      answer(NEEDS_CODE);
    });
    expect(wrapperCancel2fa).toHaveBeenCalledTimes(1);
  });

  it('cancels the waiting sign-in when the page is left at the code step', async () => {
    const view = await openSignInBox();
    vi.mocked(wrapperSignIn).mockResolvedValueOnce(NEEDS_CODE);
    await submitCredentials();
    expect(wrapperCancel2fa).not.toHaveBeenCalled();

    view.unmount();
    expect(wrapperCancel2fa).toHaveBeenCalledTimes(1);
  });
});

describe('Wrapper sign-in box -- a sign-in already waiting for its code', () => {
  it('offers Enter code and Cancel sign-in, and cancel ends the wait', async () => {
    vi.mocked(wrapperAuthStatus).mockResolvedValue('awaiting_code');
    await act(async () => {
      render(<AdvancedTab />);
    });
    fireEvent.click(screen.getByText('Wrapper'));
    expect(await screen.findByText('Waiting for a verification code')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Sign in to wrapper' })).toBeNull();

    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Cancel sign-in' }));
    });
    expect(wrapperCancel2fa).toHaveBeenCalledTimes(1);
  });

  it('Enter code opens the box straight at the code step', async () => {
    vi.mocked(wrapperAuthStatus).mockResolvedValue('awaiting_code');
    await act(async () => {
      render(<AdvancedTab />);
    });
    fireEvent.click(screen.getByText('Wrapper'));
    fireEvent.click(await screen.findByRole('button', { name: 'Enter code' }));
    const box = (await screen.findByLabelText('Verification Code')) as HTMLInputElement;
    fireEvent.change(box, { target: { value: '654321' } });
    vi.mocked(wrapperSubmit2fa).mockResolvedValueOnce({ status: 'authenticated', message: null });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Verify' }));
    });
    expect(wrapperSubmit2fa).toHaveBeenCalledWith('654321');
  });

  it('cancels a code request that arrives after Settings was left', async () => {
    const view = await openSignInBox();
    let answer!: (r: WrapperV2LoginResult) => void;
    vi.mocked(wrapperSignIn).mockReturnValueOnce(
      new Promise((resolve) => {
        answer = resolve as typeof answer;
      }) as ReturnType<typeof wrapperSignIn>
    );
    await submitCredentials();
    view.unmount();
    expect(wrapperCancel2fa).not.toHaveBeenCalled();
    await act(async () => {
      answer(NEEDS_CODE);
    });
    expect(wrapperCancel2fa).toHaveBeenCalledTimes(1);
  });
});

describe('Wrapper sign-in box -- closing note', () => {
  const NOTE = /Closing this box cancels the sign-in/;

  it('shows the note only at the code step, and only with the newest wrapper', async () => {
    vi.mocked(getGamdlCapabilities).mockResolvedValue({
      ...ALL_CAPS_FALSE,
      wrapper_v2: true,
      wrapper_era: 'v2_session',
    });
    await openSignInBox();
    expect(screen.queryByText(NOTE)).toBeNull();
    vi.mocked(wrapperSignIn).mockResolvedValueOnce(NEEDS_CODE);
    await submitCredentials();
    expect(screen.getByText(NOTE)).toBeInTheDocument();
  });

  it('never shows the note with an older wrapper', async () => {
    vi.mocked(getGamdlCapabilities).mockResolvedValue({
      ...ALL_CAPS_FALSE,
      wrapper_v2: true,
      wrapper_era: 'v2_socket',
    });
    await openSignInBox();
    vi.mocked(wrapperSignIn).mockResolvedValueOnce(NEEDS_CODE);
    await submitCredentials();
    expect(screen.queryByText(NOTE)).toBeNull();
  });
});

/** Signs out with the given wrapper era and returns the messages shown. */
async function signOutWith(era: GamdlCapabilities['wrapper_era']) {
  useUiStore.setState({ toasts: [] });
  vi.mocked(getGamdlCapabilities).mockResolvedValue({
    ...ALL_CAPS_FALSE,
    wrapper_v2: true,
    wrapper_era: era,
  });
  vi.mocked(wrapperAuthStatus).mockResolvedValue('authenticated');
  vi.mocked(wrapperSignOut).mockResolvedValueOnce(undefined);
  await act(async () => {
    render(<AdvancedTab />);
  });
  fireEvent.click(screen.getByText('Wrapper'));
  const signOut = await screen.findByRole('button', { name: 'Sign out' });
  vi.mocked(wrapperAuthStatus).mockResolvedValue('logged_out');
  await act(async () => {
    fireEvent.click(signOut);
  });
  return useUiStore.getState().toasts.map((t) => t.message);
}

describe('Wrapper sign-out', () => {
  it('says the newest wrapper keeps its saved sign-in and may use it again', async () => {
    const toasts = await signOutWith('v2_session');
    expect(toasts.some((m) => /keeps the sign-in it saved/.test(m))).toBe(true);
    expect(
      screen.getByText(
        'Not signed in right now. If the wrapper saved a sign-in, it may use it at the next download.'
      )
    ).toBeInTheDocument();
  });

  it.each(['v2_http', 'v2_socket'] as const)(
    'uses plain wording with an older wrapper (%s)',
    async (era) => {
      const toasts = await signOutWith(era);
      expect(toasts).toContain('Signed out of the wrapper.');
      expect(toasts.some((m) => /sign itself back in/.test(m))).toBe(false);
      expect(screen.getByText('Not signed in')).toBeInTheDocument();
      expect(screen.queryByText(/next download/)).toBeNull();
    }
  );
});
