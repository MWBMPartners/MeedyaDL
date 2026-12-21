// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

/**
 * @file Settings > Tools asks before installing a GAMDL version that the
 * person's wrapper may not suit (#1465, #1467, decision D-004).
 *
 * @see src/components/settings/tabs/ToolsTab.tsx
 */

import { render, screen, fireEvent, waitFor, within, act } from '@testing-library/react';

import { ToolsTab } from './ToolsTab';
import { useDependencyStore } from '@/stores/dependencyStore';
import { getGamdlWrapperNote, installGamdlVersion } from '@/lib/tauri-commands';

vi.mock('@/lib/tauri-commands', () => ({
  installGamdlVersion: vi.fn(),
  gamdlInstalledWithoutCheck: vi.fn().mockResolvedValue(false),
  getGamdlWrapperNote: vi.fn(),
  getGamdlCapabilities: vi.fn(() => new Promise(() => {})),
  getGamdlSupportWindow: vi.fn().mockResolvedValue({
    minimum: '3.0',
    maximum_tested: '3.9.1',
    recommended: '3.9.1',
  }),
  createBackup: vi.fn(),
  listBackups: vi.fn().mockResolvedValue([]),
  restoreFromBackup: vi.fn(),
  deleteBackup: vi.fn(),
}));

const NOTE = 'GAMDL 3.9.1 needs Wrapper v2 0.0.2.';

beforeEach(() => {
  act(() => {
    useDependencyStore.setState({
      python: null,
      gamdl: {
        name: 'GAMDL',
        required: true,
        installed: true,
        version: '4.1.1',
        path: null,
        source: null,
        classification: null,
        known_bad_message: null,
      },
      tools: [],
      isChecking: false,
      isInstalling: false,
      installingName: null,
      error: null,
      checkAll: vi.fn().mockResolvedValue(undefined),
    });
  });
  vi.mocked(getGamdlWrapperNote).mockReset().mockResolvedValue(NOTE);
  vi.mocked(installGamdlVersion)
    .mockReset()
    .mockResolvedValue({ status: 'installed', version: '3.9.1' });
});

/** Renders the tab and waits for GAMDL Version Management to load. */
async function openVersions() {
  render(<ToolsTab />);
  await screen.findByRole('button', { name: /install recommended/i });
}

/** Presses "Install recommended". */
function pressRecommended() {
  fireEvent.click(screen.getByRole('button', { name: /install recommended/i }));
}

/** Types a version and presses its Install button. */
function installTyped(version: string) {
  fireEvent.change(screen.getByLabelText('Advanced: install specific version'), {
    target: { value: version },
  });
  fireEvent.click(screen.getByRole('button', { name: /^Install$/ }));
}

describe('ToolsTab -- wrapper warning before a GAMDL install', () => {
  it.each([
    ['Install recommended', pressRecommended, '3.9.1'],
    ['a typed version', () => installTyped(' 4.0.2 '), '4.0.2'],
  ])('%s warns and installs only after a yes', async (_name, press, version) => {
    await openVersions();
    press();
    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByText(NOTE)).toBeInTheDocument();
    expect(getGamdlWrapperNote).toHaveBeenCalledWith(version);
    expect(installGamdlVersion).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: 'Install anyway' }));
    await waitFor(() => expect(installGamdlVersion).toHaveBeenCalledWith(version, false));
  });

  it('Cancel installs nothing and frees the buttons', async () => {
    await openVersions();
    pressRecommended();
    const dialog = await screen.findByRole('dialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));
    await waitFor(() =>
      expect(screen.getByRole('button', { name: /install recommended/i })).toBeEnabled()
    );
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(installGamdlVersion).not.toHaveBeenCalled();
  });

  it('installs straight away when there is nothing to warn about', async () => {
    vi.mocked(getGamdlWrapperNote).mockResolvedValue(null);
    await openVersions();
    pressRecommended();
    await waitFor(() => expect(installGamdlVersion).toHaveBeenCalledWith('3.9.1', false));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('asks, and says so, when the check itself fails', async () => {
    vi.mocked(getGamdlWrapperNote).mockRejectedValue('no');
    await openVersions();
    pressRecommended();
    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByText(/could not check/i)).toBeInTheDocument();
    expect(installGamdlVersion).not.toHaveBeenCalled();
  });
});

describe('ToolsTab -- a GAMDL too new for this MeedyaDL', () => {
  it('offers to put the recommended version back, and asks first', async () => {
    vi.mocked(getGamdlWrapperNote).mockResolvedValue(null);
    act(() => {
      useDependencyStore.setState({
        gamdl: {
          name: 'GAMDL',
          required: true,
          installed: true,
          version: '5.0.0',
          path: null,
          source: null,
          classification: null,
          known_bad_message: null,
        },
      });
    });
    render(<ToolsTab />);
    const button = await screen.findByRole('button', { name: /put back gamdl v3\.9\.1/i });
    fireEvent.click(button);
    const dialog = await screen.findByRole('dialog');
    expect(installGamdlVersion).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: 'Put back' }));
    await waitFor(() => expect(installGamdlVersion).toHaveBeenCalledWith('3.9.1', false));
  });
});
