// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

/**
 * @file The GAMDL "Upgrade" button and the wrapper warning under it.
 *
 * Shared by the Updates page and the update banner so both behave the
 * same. When the backend sends a `wrapper_note` (the person uses the
 * wrapper and this update would move them to a GAMDL that needs a
 * different wrapper version), the button first asks for confirmation and
 * the note is shown in plain words. It is only a warning: the person can
 * still go ahead. Everyone else gets the plain button and sees nothing new.
 */

import { RefreshCw } from 'lucide-react';

import { Button } from '@/components/common/Button';
import { useConfirmation } from '@/lib/useConfirmation';
import type { ComponentUpdate } from '@/types';

/** Props for {@link GamdlUpgradeButton}. */
export interface GamdlUpgradeButtonProps {
  /** The GAMDL row from the last update check. */
  update: ComponentUpdate;
  /** True while an upgrade is running. */
  loading: boolean;
  /** Starts the upgrade; `target` is the exact version for an untested release, else null. */
  onUpgrade: (target: string | null) => void;
}

/** The warning text for a GAMDL row, or nothing when there is none. */
export function WrapperChangeNote({ update }: { update: ComponentUpdate }) {
  if (!update.wrapper_note) return null;
  return (
    <p className="text-xs text-status-warning-text mt-1" role="note">
      {update.wrapper_note}
    </p>
  );
}

/** The GAMDL upgrade button; asks first when the update changes which wrapper is needed. */
export function GamdlUpgradeButton({ update, loading, onUpgrade }: GamdlUpgradeButtonProps) {
  const target = update.is_untested ? update.latest_version : null;
  const confirm = useConfirmation({
    title: update.wrapper_note_uncertain
      ? 'This update may need a different Wrapper'
      : 'This update needs a different Wrapper',
    description: <p>{update.wrapper_note}</p>,
    confirmLabel: 'Upgrade anyway',
    onConfirm: () => onUpgrade(target),
  });

  return (
    <>
      <Button
        variant="primary"
        size="sm"
        icon={<RefreshCw size={12} />}
        loading={loading}
        disabled={update.no_compatible_wheel}
        title={
          update.no_compatible_wheel
            ? 'No compatible wheel published for this platform yet -- upgrade would fail'
            : undefined
        }
        onClick={update.wrapper_note ? confirm.open : () => onUpgrade(target)}
      >
        Upgrade
      </Button>
      {confirm.modal}
    </>
  );
}
