/**
 * Copyright (c) 2024-2026 MeedyaSuite
 * Licensed under the MIT License. See LICENSE file in the project root.
 *
 * @file The one question asked before GAMDL is installed without MeedyaDL's
 * file check (#1582, decision D-117).
 *
 * Every route that installs GAMDL (the setup wizard, Settings > Tools, the
 * Updates page and the update banner) goes through
 * {@link installGamdlWithConsent}, so none can skip the question.
 */

import { create } from 'zustand';

import type { GamdlInstallOutcome } from '@/types';

/** What the person is asked about. */
export type GamdlConsentQuestion = Extract<GamdlInstallOutcome, { status: 'needs_consent' }>;

interface GamdlConsentState {
  question: GamdlConsentQuestion | null;
  /** Shows the question; resolves `true` only if the person says yes. */
  ask: (question: GamdlConsentQuestion) => Promise<boolean>;
  /** The person's answer to the question on screen. */
  answer: (yes: boolean) => void;
}

let settle: ((yes: boolean) => void) | null = null;

export const useGamdlConsentStore = create<GamdlConsentState>((set) => ({
  question: null,
  ask: (question) =>
    new Promise<boolean>((resolve) => {
      // A second question while one is open leaves the first unanswered: no.
      settle?.(false);
      settle = resolve;
      set({ question });
    }),
  answer: (yes) => {
    const resolve = settle;
    settle = null;
    set({ question: null });
    resolve?.(yes);
  },
}));

/**
 * Runs an install, asking the person first when MeedyaDL cannot check the
 * files.
 *
 * @param install Starts the install. It is called with `false` first, and
 *   only after a yes again with `true` and the version that was asked about.
 * @returns The installed version, or `null` if the person kept what they had.
 */
export async function installGamdlWithConsent(
  install: (acceptUnchecked: boolean, version?: string) => Promise<GamdlInstallOutcome>
): Promise<string | null> {
  const first = await install(false);
  if (first.status === 'installed') return first.version;
  if (!(await useGamdlConsentStore.getState().ask(first))) return null;
  const second = await install(true, first.version);
  if (second.status !== 'installed') {
    throw new Error(second.reason);
  }
  return second.version;
}
