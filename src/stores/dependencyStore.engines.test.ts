// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

/**
 * @file The setup wizard installs the Spotify engine only for developer access.
 *
 * Until October 2026 the wizard installed votify (the Spotify engine) for
 * everyone and told everyone it "powers Spotify downloads", although Spotify
 * is a developer-only preview that everyone else is refused.
 */

import { useDependencyStore } from './dependencyStore';
import { useGamdlConsentStore } from './gamdlConsentStore';
import { useSettingsStore } from './settingsStore';

const installGamdl = vi.fn().mockResolvedValue({ status: 'installed', version: '3.9.1' });
const checkGamdlStatus = vi
  .fn()
  .mockResolvedValue({ name: 'GAMDL', installed: true, version: '3.9.1' });
const installVotify = vi.fn().mockResolvedValue('1.0.0');

vi.mock('@/lib/tauri-commands', () => ({
  installGamdl: (...args: unknown[]) => installGamdl(...args),
  checkGamdlStatus: () => checkGamdlStatus(),
  installVotify: () => installVotify(),
}));

function setDeveloperAccess(on: boolean) {
  useSettingsStore.setState((s) => ({ settings: { ...s.settings, dev_access_enabled: on } }));
}

describe('installBundledEngines', () => {
  beforeEach(() => {
    installGamdl.mockClear();
    installVotify.mockClear();
  });

  it('installs GAMDL only, without developer access', async () => {
    setDeveloperAccess(false);
    await useDependencyStore.getState().installBundledEngines();
    expect(installGamdl).toHaveBeenCalledTimes(1);
    expect(installVotify).not.toHaveBeenCalled();
  });

  it('also installs votify with developer access', async () => {
    setDeveloperAccess(true);
    await useDependencyStore.getState().installBundledEngines();
    expect(installGamdl).toHaveBeenCalledTimes(1);
    expect(installVotify).toHaveBeenCalledTimes(1);
  });
});

describe('installing GAMDL after the person said yes', () => {
  beforeEach(() => installGamdl.mockClear());

  it('installs the version that was asked about', async () => {
    installGamdl.mockResolvedValueOnce({
      status: 'needs_consent',
      version: '3.9.1',
      reason: 'no list',
      current: null,
    });
    const run = useDependencyStore.getState().installGamdl();
    await vi.waitFor(() => expect(useGamdlConsentStore.getState().question).not.toBeNull());
    useGamdlConsentStore.getState().answer(true);
    await run;
    expect(installGamdl).toHaveBeenLastCalledWith(true, '3.9.1');
  });
});
