/**
 * Copyright (c) 2024-2026 MeedyaSuite
 * Licensed under the MIT License. See LICENSE file in the project root.
 *
 * @file Asks before GAMDL is installed without MeedyaDL's file check (#1582).
 * Keeping what is installed is the recommended answer, and closing the
 * dialog means the same.
 */

import { useGamdlConsentStore } from '@/stores/gamdlConsentStore';

import { Button } from './Button';
import { Modal } from './Modal';

export default function GamdlConsentDialog() {
  const question = useGamdlConsentStore((s) => s.question);
  const answer = useGamdlConsentStore((s) => s.answer);

  if (!question) return null;
  const { version, reason, current } = question;

  return (
    <Modal open onClose={() => answer(false)} title={`Install GAMDL ${version} without a check?`}>
      <div className="text-sm text-content-secondary mb-6 space-y-3">
        <p>{reason}</p>
        <p>MeedyaDL can install it the usual way, without that check.</p>
        <p>
          {current
            ? `Recommended: keep GAMDL ${current}.`
            : 'Recommended: do not install it. You can come back to this later.'}
        </p>
      </div>
      <div className="flex justify-end gap-2">
        <Button variant="ghost" onClick={() => answer(true)}>
          Install without the check
        </Button>
        <Button variant="primary" onClick={() => answer(false)}>
          {current ? `Keep GAMDL ${current}` : 'Do not install'}
        </Button>
      </div>
    </Modal>
  );
}
