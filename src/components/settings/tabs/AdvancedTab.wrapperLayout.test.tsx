/**
 * Copyright (c) 2024-2026 MeedyaSuite
 * Licensed under the MIT License. See LICENSE file in the project root.
 *
 * @file AdvancedTab.wrapperLayout.test.tsx -- which fields Settings >
 * Advanced > Wrapper shows for each wrapper era of the installed GAMDL.
 *
 * Covers: the original three-address layout (GAMDL 3.0 to 3.5.x); the
 * newer single address with no decryption field (3.6 to 3.8.1); the
 * decryption field on 3.8.2 to 4.0.x; and, for GAMDL 4.1 and newer, a
 * single address with the automatic address in grey, no decryption field
 * even if the capability flag were wrong, a line naming the wrapper
 * version, and Test Connection working with an empty box (#1459).
 *
 * @see src/components/settings/tabs/AdvancedTab.tsx
 */

import { render, screen, fireEvent, act } from '@testing-library/react';

import { AdvancedTab } from './AdvancedTab';
import { useSettingsStore } from '@/stores/settingsStore';
import {
  getGamdlCapabilities,
  testWrapperConnection,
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
  wrapperAuthStatus: vi.fn().mockResolvedValue('logged_out'),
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

const ERAS: Record<string, Partial<GamdlCapabilities>> = {
  v1: { wrapper_v2: false, wrapper_era: 'v1', required_wrapper_version: null },
  v2_http: { wrapper_v2: true, wrapper_era: 'v2_http', required_wrapper_version: '0.0.1' },
  v2_socket: {
    wrapper_v2: true,
    wrapper_era: 'v2_socket',
    wrapper_decrypt_host_port: true,
    required_wrapper_version: '0.0.2',
  },
  v2_session: { wrapper_v2: true, wrapper_era: 'v2_session', required_wrapper_version: '1.0.0' },
};

beforeEach(() => {
  useSettingsStore.setState({
    settings: {
      ...useSettingsStore.getState().settings,
      use_wrapper: true,
      wrapper_url: '',
      wrapper_account_url: 'http://127.0.0.1:30020',
    },
  });
  vi.mocked(testWrapperConnection).mockClear();
});

async function openWrapperSection(caps: Partial<GamdlCapabilities>) {
  vi.mocked(getGamdlCapabilities).mockReset();
  vi.mocked(getGamdlCapabilities).mockResolvedValue({ ...ALL_CAPS_FALSE, ...caps });
  await act(async () => {
    render(<AdvancedTab />);
  });
  fireEvent.click(screen.getByText('Wrapper'));
}

describe('Wrapper section layout by GAMDL wrapper era', () => {
  it('GAMDL 3.0 to 3.5.x: the three original addresses, no version line', async () => {
    await openWrapperSection(ERAS.v1);
    expect(screen.getByLabelText('Wrapper Account URL')).toBeInTheDocument();
    expect(screen.getByLabelText('Wrapper m3u8 Address')).toBeInTheDocument();
    expect(screen.getByLabelText('Wrapper Decryption Address')).toBeInTheDocument();
    expect(screen.queryByLabelText('Wrapper URL')).toBeNull();
    expect(screen.queryByTestId('wrapper-version-note')).toBeNull();
  });

  it('GAMDL 3.6 to 3.8.1: one address, no decryption field', async () => {
    await openWrapperSection(ERAS.v2_http);
    const box = screen.getByLabelText('Wrapper URL') as HTMLInputElement;
    expect(box.placeholder).toBe('Automatic: http://127.0.0.1');
    expect(screen.queryByLabelText('Wrapper Decryption Address')).toBeNull();
    expect(screen.queryByLabelText('Wrapper Account URL')).toBeNull();
    expect(screen.getByTestId('wrapper-version-note').textContent).toContain('0.0.1');
  });

  it('GAMDL 3.8.2 to 4.0.x: one address plus the decryption field', async () => {
    await openWrapperSection(ERAS.v2_socket);
    const box = screen.getByLabelText('Wrapper URL') as HTMLInputElement;
    expect(box.placeholder).toBe('Automatic: http://127.0.0.1');
    expect(screen.getByLabelText('Wrapper Decryption Address')).toBeInTheDocument();
    expect(screen.getByTestId('wrapper-version-note').textContent).toContain(
      'works only with Wrapper v2 0.0.2'
    );
  });

  it('GAMDL 4.1.0 and 4.1.1: one address on port 8080, no decryption field, names Wrapper v2 1.0.0', async () => {
    await openWrapperSection(ERAS.v2_session);
    const box = screen.getByLabelText('Wrapper URL') as HTMLInputElement;
    expect(box.placeholder).toBe('Automatic: http://127.0.0.1:8080');
    expect(screen.queryByLabelText('Wrapper Decryption Address')).toBeNull();
    expect(screen.getByTestId('wrapper-version-note').textContent).toContain(
      'works only with Wrapper v2 1.0.0'
    );
  });

  it('GAMDL 4.1.2 and newer: says newer 1.x wrappers work too', async () => {
    await openWrapperSection({ ...ERAS.v2_session, wrapper_accepts_newer_1x: true });
    const note = screen.getByTestId('wrapper-version-note').textContent;
    expect(note).toBe(
      'Your GAMDL works with Wrapper v2 1.0.0 or any newer 1.x release. Wrapper 2.0 and test releases will be refused.'
    );
    expect(note).not.toContain('only');
  });

  it('GAMDL 4.1 and newer: still no decryption field if the flag says otherwise', async () => {
    await openWrapperSection({ ...ERAS.v2_session, wrapper_decrypt_host_port: true });
    expect(screen.queryByLabelText('Wrapper Decryption Address')).toBeNull();
  });

  it('Test Connection works with an empty box and tries the automatic address', async () => {
    await openWrapperSection(ERAS.v2_session);
    const button = screen.getByRole('button', { name: 'Test Connection' });
    expect(button).toBeEnabled();
    await act(async () => {
      fireEvent.click(button);
    });
    expect(testWrapperConnection).toHaveBeenCalledWith('http://127.0.0.1:8080');
  });

  it('a typed address is the one that is tested', async () => {
    useSettingsStore.setState({
      settings: { ...useSettingsStore.getState().settings, wrapper_url: 'http://192.168.1.9:80' },
    });
    await openWrapperSection(ERAS.v2_session);
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Test Connection' }));
    });
    expect(testWrapperConnection).toHaveBeenCalledWith('http://192.168.1.9:80');
  });
});

describe('Test Connection says whether the wrapper suits GAMDL (#1468)', () => {
  async function pressTest(
    compatibility: 'compatible' | 'incompatible' | 'unchecked',
    message: string | null
  ) {
    vi.mocked(testWrapperConnection).mockResolvedValueOnce({
      reachable: true,
      status_code: 404,
      response_time_ms: 42,
      error: null,
      compatibility,
      compatibility_message: message,
    });
    await openWrapperSection(ERAS.v2_session);
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Test Connection' }));
    });
  }

  it('shows Connected only for a wrapper that suits', async () => {
    await pressTest('compatible', null);
    expect(screen.getByText('Connected (42ms)')).toBeInTheDocument();
  });

  it('shows a failure, with the reason, for a wrapper that does not suit', async () => {
    await pressTest('incompatible', 'The wrapper is too old.');
    expect(screen.getByText(/this wrapper will not work/).textContent).toBe(
      'Answered, but this wrapper will not work. The wrapper is too old.'
    );
    expect(screen.queryByText(/Connected \(/)).toBeNull();
  });

  it('does not claim success when it could not check', async () => {
    await pressTest('unchecked', 'No version was reported.');
    expect(screen.getByText(/Answered \(42ms\), but not checked/)).toHaveTextContent(
      'No version was reported.'
    );
    expect(screen.queryByText(/Connected \(/)).toBeNull();
  });
});
