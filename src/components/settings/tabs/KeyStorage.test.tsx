/**
 * Copyright (c) 2024-2026 MeedyaSuite
 * Licensed under the MIT License. See LICENSE file in the project root.
 *
 * @file KeyStorage.test.tsx -- saving a key on Linux: the question asked when
 * there is no keyring, what a locked keyring shows, where a key is said to
 * be, and the "Where keys are saved" block.
 *
 * @see src/components/settings/tabs/KeyStorage.tsx
 * @see src/components/settings/tabs/AdvancedTab.tsx -- saving the key
 */

import { render, screen, fireEvent, act } from '@testing-library/react';

import { AdvancedTab } from './AdvancedTab';
import { KeyStoreSettings } from './KeyStorage';
import {
  getCredential,
  getKeyStoreStatus,
  resolveKeyConflict,
  storeCredential,
  switchKeyStore,
  type KeyStoreStatus,
} from '@/lib/tauri-commands';

vi.mock('lucide-react', async (importOriginal) => await importOriginal());

vi.mock('@/lib/tauri-commands', () => ({
  testWrapperConnection: vi.fn(),
  storeCredential: vi.fn(),
  getCredential: vi.fn(),
  getKeyStoreStatus: vi.fn(),
  switchKeyStore: vi.fn(),
  resolveKeyConflict: vi.fn(),
  validateMusicKitCredentialsWithInput: vi.fn(),
  hasEmbeddedMusicKitToken: vi.fn().mockResolvedValue(false),
  hasEmbeddedAcoustidKey: vi.fn().mockResolvedValue(false),
  auditApiFields: vi.fn(),
  listCrashReports: vi.fn().mockResolvedValue([]),
  deleteCrashReport: vi.fn(),
  deleteAllCrashReports: vi.fn(),
  getGithubIssueUrl: vi.fn(),
  getGamdlCapabilities: vi.fn().mockRejectedValue('not needed here'),
  hasWebplayerToken: vi.fn().mockResolvedValue(false),
  clearWebplayerToken: vi.fn(),
  deactivateDevAccess: vi.fn(),
}));

vi.mock('@tauri-apps/plugin-shell', () => ({ open: vi.fn() }));

const LINUX: KeyStoreStatus = {
  supported: true,
  store: 'keyring',
  keep_file: false,
  keyring: 'ready',
  keyring_has: [],
  stray_key_file: false,
  old_keys_waiting: false,
  conflicts: [],
  key_file_path: '/home/someone/saved-keys.json',
};

const MOVED = {
  store: 'file' as const,
  moved: [],
  conflicts: [],
  left_in_keyring: false,
  left_behind: [],
};

const MUSIC = { account: 'musickit_private_key', label: 'your MusicKit private key' };

/** Opens Settings > Advanced and presses "Save key" with something typed. */
async function saveAKey() {
  await act(async () => {
    render(<AdvancedTab />);
  });
  fireEvent.click(screen.getByText('API Credentials'));
  fireEvent.change(screen.getByLabelText('MusicKit Private Key (.p8)'), {
    target: { value: 'not a real key' },
  });
  await act(async () => {
    fireEvent.click(screen.getByRole('button', { name: 'Save key' }));
  });
}

beforeEach(() => {
  vi.mocked(getCredential).mockReset().mockResolvedValue(null);
  vi.mocked(storeCredential).mockReset().mockResolvedValue(undefined);
  vi.mocked(getKeyStoreStatus).mockReset().mockResolvedValue(LINUX);
  vi.mocked(switchKeyStore).mockReset().mockResolvedValue(MOVED);
  vi.mocked(resolveKeyConflict).mockReset().mockResolvedValue(MOVED);
});

describe('saving a key', () => {
  it.each(['not_running', 'no_default'] as const)(
    'offers the file when there is no keyring (%s)',
    async (keyring) => {
      vi.mocked(getKeyStoreStatus).mockResolvedValue({ ...LINUX, keyring });
      vi.mocked(storeCredential).mockRejectedValueOnce('No keyring.');
      await saveAKey();

      expect(screen.getByRole('dialog')).toHaveTextContent('No keyring to save the key in');
      expect(screen.getByRole('dialog')).toHaveTextContent("isn't locked with a password");
      expect(screen.getByRole('button', { name: 'How to set up a keyring' })).toBeInTheDocument();

      await act(async () => {
        fireEvent.click(screen.getByRole('button', { name: 'Save in a file' }));
      });
      expect(switchKeyStore).toHaveBeenCalledWith('file');
      expect(storeCredential).toHaveBeenLastCalledWith('musickit_private_key', 'not a real key');
      expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    }
  );

  it('saves nothing in a file when the person cancels', async () => {
    vi.mocked(getKeyStoreStatus).mockResolvedValue({ ...LINUX, keyring: 'not_running' });
    vi.mocked(storeCredential).mockRejectedValueOnce('MeedyaDL could not save it.');
    await saveAKey();
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    });
    expect(switchKeyStore).not.toHaveBeenCalled();
    expect(storeCredential).toHaveBeenCalledTimes(1);
    expect(screen.getByText('MeedyaDL could not save it.')).toBeInTheDocument();
  });

  it('only asks for a locked keyring to be unlocked', async () => {
    const unlock = 'MeedyaDL could not save the key because your keyring is locked. Unlock it.';
    vi.mocked(getKeyStoreStatus).mockResolvedValue({ ...LINUX, keyring: 'locked' });
    vi.mocked(storeCredential).mockRejectedValueOnce(unlock);
    await saveAKey();

    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Save in a file' })).not.toBeInTheDocument();
    expect(screen.getByText(unlock)).toBeInTheDocument();
  });

  it.each([
    [LINUX, 'Saved in your keyring'],
    [{ ...LINUX, store: 'file' as const }, "Saved in MeedyaDL's key file"],
    [{ ...LINUX, supported: false }, "Saved in your computer's keychain"],
  ])('says where the key was saved', async (status, words) => {
    vi.mocked(getKeyStoreStatus).mockResolvedValue(status);
    await saveAKey();
    expect(screen.getByText(words)).toBeInTheDocument();
  });
});

describe('Where keys are saved', () => {
  it('is not shown where there is no choice', () => {
    const { container } = render(
      <KeyStoreSettings status={{ ...LINUX, supported: false }} onChanged={() => {}} />
    );
    expect(container).toBeEmptyDOMElement();
  });

  it('asks before moving the keys into a file', async () => {
    const onChanged = vi.fn();
    render(<KeyStoreSettings status={LINUX} onChanged={onChanged} />);
    fireEvent.click(screen.getByRole('button', { name: 'Use a file instead' }));
    expect(switchKeyStore).not.toHaveBeenCalled();
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Save in a file' }));
    });
    expect(switchKeyStore).toHaveBeenCalledWith('file');
    expect(onChanged).toHaveBeenCalled();
  });

  it('moves keys back and says what stayed behind', async () => {
    vi.mocked(switchKeyStore).mockResolvedValue({
      ...MOVED,
      store: 'keyring',
      left_behind: [MUSIC],
    });
    render(
      <KeyStoreSettings status={{ ...LINUX, store: 'file', keep_file: true }} onChanged={vi.fn()} />
    );
    expect(screen.getByText(/keeps using it until you move the keys/)).toBeInTheDocument();
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Move keys into the keyring' }));
    });
    expect(switchKeyStore).toHaveBeenCalledWith('keyring');
    expect(screen.getByText(/old copy could not be removed/)).toBeInTheDocument();
  });

  it('says keys will move by themselves when the file was not a deliberate choice', () => {
    render(
      <KeyStoreSettings
        status={{ ...LINUX, store: 'file', keyring: 'not_running' }}
        onChanged={vi.fn()}
      />
    );
    expect(screen.getByText(/finds an unlocked keyring, it moves/)).toBeInTheDocument();
  });

  it.each([
    ['Keep the keyring copy', 'keyring'],
    ['Keep the file copy', 'file'],
  ])('lets the person choose: %s', async (button, keep) => {
    render(
      <KeyStoreSettings
        status={{ ...LINUX, store: 'file', conflicts: [MUSIC] }}
        onChanged={vi.fn()}
      />
    );
    expect(screen.getByText(/different copies of your MusicKit private key/)).toBeInTheDocument();
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: button }));
    });
    expect(resolveKeyConflict).toHaveBeenCalledWith('musickit_private_key', keep);
  });

  it('shows why a move failed', async () => {
    const reason = 'MeedyaDL could not move your keys. Nothing was changed.';
    vi.mocked(switchKeyStore).mockRejectedValue(reason);
    render(<KeyStoreSettings status={{ ...LINUX, store: 'file' }} onChanged={vi.fn()} />);
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Move keys into the keyring' }));
    });
    expect(screen.getByRole('alert')).toHaveTextContent(reason);
  });
});
