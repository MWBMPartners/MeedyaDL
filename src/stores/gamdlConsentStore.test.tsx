/**
 * Copyright (c) 2024-2026 MeedyaSuite
 * Licensed under the MIT License. See LICENSE file in the project root.
 *
 * @file Installing GAMDL without the file check happens only after a yes.
 */

import { render, screen, fireEvent, waitFor, act } from '@testing-library/react';

import GamdlConsentDialog from '@/components/common/GamdlConsentDialog';
import { installGamdlWithConsent, useGamdlConsentStore } from '@/stores/gamdlConsentStore';
import type { GamdlInstallOutcome } from '@/types';

const ASK: GamdlInstallOutcome = {
  status: 'needs_consent',
  version: '9.9.9',
  reason: 'MeedyaDL has no checked list of files for GAMDL 9.9.9.',
  current: '3.9.1',
};

/** An install that asks until it is told the person agreed. */
function install() {
  return vi.fn(async (accept: boolean): Promise<GamdlInstallOutcome> =>
    accept ? { status: 'installed', version: '9.9.9' } : ASK
  );
}

beforeEach(() => {
  act(() => useGamdlConsentStore.getState().answer(false));
});

it('installs straight away, without asking, when the files can be checked', async () => {
  const run = vi.fn(async (): Promise<GamdlInstallOutcome> => ({
    status: 'installed',
    version: '3.9.1',
  }));
  await expect(installGamdlWithConsent(run)).resolves.toBe('3.9.1');
  expect(run).toHaveBeenCalledTimes(1);
  expect(useGamdlConsentStore.getState().question).toBeNull();
});

it('keeps the current GAMDL when that is chosen', async () => {
  render(<GamdlConsentDialog />);
  const run = install();
  const done = installGamdlWithConsent(run);
  fireEvent.click(await screen.findByRole('button', { name: 'Keep GAMDL 3.9.1' }));
  await expect(done).resolves.toBeNull();
  expect(run).toHaveBeenCalledTimes(1);
  expect(run).toHaveBeenCalledWith(false);
});

it('closing the question is the same as keeping', async () => {
  render(<GamdlConsentDialog />);
  const run = install();
  const done = installGamdlWithConsent(run);
  await screen.findByRole('dialog');
  fireEvent.keyDown(document, { key: 'Escape' });
  await expect(done).resolves.toBeNull();
  expect(run).toHaveBeenCalledTimes(1);
});

it('installs without the check only after a yes', async () => {
  render(<GamdlConsentDialog />);
  const run = install();
  const done = installGamdlWithConsent(run);
  expect(await screen.findByText(/Recommended: keep GAMDL 3.9.1/)).toBeInTheDocument();
  expect(run).toHaveBeenCalledTimes(1);
  fireEvent.click(screen.getByRole('button', { name: 'Install without the check' }));
  await expect(done).resolves.toBe('9.9.9');
  expect(run).toHaveBeenLastCalledWith(true, '9.9.9');
  await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
});
