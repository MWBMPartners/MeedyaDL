// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file KeyStorage.tsx -- where MeedyaDL keeps saved keys (a choice on Linux).
 *
 * Linux computers with no desktop keyring can keep keys in a file in
 * MeedyaDL's own folder instead. This file holds what Settings > Advanced
 * shows about that: the "Where keys are saved" block and the question asked
 * when a save finds no keyring. On macOS and Windows the backend answers
 * `supported: false` and neither is shown.
 *
 * @see src-tauri/src/services/key_store/mod.rs -- the rules
 */

import { useState } from 'react';

import { Button, InlineError, Modal, TextButton } from '@/components/common';
import { explainError } from '@/lib/errorMessages';
import type { FileOfferReason } from '@/lib/keyStore';
import { useConfirmation } from '@/lib/useConfirmation';
import {
  resolveKeyConflict,
  switchKeyStore,
  type KeyMoveReport,
  type KeyStoreStatus,
} from '@/lib/tauri-commands';
import { useUiStore } from '@/stores/uiStore';

/** What the key file does and does not protect, asked before it is used. */
const FILE_WARNING =
  "You can save keys in a file in MeedyaDL's own folder instead. Only your user account can " +
  "open the file, but it isn't locked with a password: programs you run, and backups of your " +
  'home folder, can read it.';

/** Added where choosing the file may leave keys behind in the keyring. */
const LEFT_BEHIND_WARNING =
  'If your keyring does not answer, keys in it that cannot be read stay there.';

/** What the question says for each reason it is asked. */
const OFFER_WORDS: Record<FileOfferReason, { title: string; cause: string; instead: string }> = {
  not_running: {
    title: 'No keyring to save the key in',
    cause: "This computer has no desktop keyring running, so MeedyaDL can't save keys there.",
    instead:
      'To use a keyring instead, install and start one (GNOME Keyring or KWallet), create a ' +
      'default keyring in its app, then save the key again.',
  },
  no_default: {
    title: 'No default keyring to save the key in',
    cause: "Your desktop keyring has no default keyring set up, so MeedyaDL can't save keys there.",
    instead:
      'To use the keyring instead, open its app, create a default keyring, then save the key ' +
      'again.',
  },
  not_answering: {
    title: 'Your keyring is not answering',
    cause: "Your keyring did not answer, so MeedyaDL couldn't save the key there.",
    instead: 'To keep using the keyring, restart it (or your computer), then save the key again.',
  },
};

/** Props for {@link NoKeyringDialog}. */
interface NoKeyringDialogProps {
  /** Why the file is offered; null keeps the question closed. */
  reason: FileOfferReason | null;
  /** True while the file is being set up and the key saved. */
  busy: boolean;
  /** What went wrong if saving in the file failed. */
  error: unknown;
  onSaveInFile: () => void;
  onCancel: () => void;
}

/** Asked when saving a key finds no keyring to save it in. */
export function NoKeyringDialog({
  reason,
  busy,
  error,
  onSaveInFile,
  onCancel,
}: NoKeyringDialogProps) {
  const navigateToHelp = useUiStore((s) => s.navigateToHelp);
  if (reason === null) return null;
  const words = OFFER_WORDS[reason];
  return (
    <Modal open onClose={onCancel} title={words.title}>
      <div className="space-y-3 text-sm text-content-secondary">
        <p>
          {words.cause} {FILE_WARNING}
        </p>
        {reason === 'not_answering' && <p>{LEFT_BEHIND_WARNING}</p>}
        <p>
          {words.instead}{' '}
          <TextButton onClick={() => navigateToHelp('troubleshooting')}>
            How to set up a keyring
          </TextButton>
        </p>
        {error !== null && (
          <InlineError {...explainError('MeedyaDL could not save the key in a file.', error)} />
        )}
        <div className="flex justify-end gap-2">
          <Button variant="secondary" size="sm" onClick={onCancel} disabled={busy}>
            Cancel
          </Button>
          <Button variant="primary" size="sm" onClick={onSaveInFile} disabled={busy}>
            {busy ? 'Saving…' : 'Save in a file'}
          </Button>
        </div>
      </div>
    </Modal>
  );
}

/** What a finished move needs to tell the person, if anything. */
function moveNotes(report: KeyMoveReport): string[] {
  const notes: string[] = [];
  if (report.conflicts.length > 0) {
    notes.push('Nothing was moved yet. Choose which copy to keep below.');
  }
  if (report.left_in_keyring) {
    notes.push('Keys that could not be read from the keyring stay there.');
  }
  if (report.left_behind.length > 0) {
    const names = report.left_behind.map((k) => k.label).join(', ');
    notes.push(`The old copy could not be removed for: ${names}.`);
  }
  return notes;
}

/** Props for {@link KeyStoreSettings}. */
interface KeyStoreSettingsProps {
  status: KeyStoreStatus | null;
  /** Called after anything is moved or chosen. */
  onChanged: () => void;
}

/** The "Where keys are saved" block. Shows nothing except on Linux. */
export function KeyStoreSettings({ status, onChanged }: KeyStoreSettingsProps) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [notes, setNotes] = useState<string[]>([]);

  const run = async (move: () => Promise<KeyMoveReport>) => {
    setBusy(true);
    setError(null);
    setNotes([]);
    try {
      setNotes(moveNotes(await move()));
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
      onChanged();
    }
  };

  // A locked keyring is only ever unlocked, never left behind.
  const mayLeaveKeys = status?.keyring !== 'locked';

  const confirmFile = useConfirmation({
    title: 'Use a file instead',
    description: (
      <div className="space-y-2 text-sm text-content-secondary">
        <p>{FILE_WARNING}</p>
        {mayLeaveKeys && <p>{LEFT_BEHIND_WARNING}</p>}
      </div>
    ),
    confirmLabel: 'Save in a file',
    onConfirm: () => run(() => switchKeyStore('file', mayLeaveKeys)),
  });

  if (!status?.supported) return null;

  const inFile = status.store === 'file';
  const names = (keys: KeyStoreStatus['keyring_has']) => keys.map((k) => k.label).join(', ');

  return (
    <div className="space-y-2">
      <h3 className="text-sm font-medium text-content-secondary">Where keys are saved</h3>
      <p className="text-xs text-content-secondary">
        {inFile
          ? `In MeedyaDL's key file (${status.key_file_path}). Only your user account can open it, but it isn't locked with a password.`
          : "In your desktop's keyring."}
      </p>
      {inFile && (
        <p className="text-xs text-content-tertiary">
          {status.keep_file
            ? 'You chose the file, so MeedyaDL keeps using it until you move the keys yourself.'
            : 'When MeedyaDL starts and finds an unlocked keyring, it moves your keys into it.'}
        </p>
      )}
      {!inFile && status.keyring === 'not_running' && (
        <p className="text-xs text-status-warning-text">
          No desktop keyring is running, so keys cannot be saved there.
        </p>
      )}
      {!inFile && status.keyring === 'no_default' && (
        <p className="text-xs text-status-warning-text">
          Your desktop keyring has no default keyring set up, so keys cannot be saved there.
        </p>
      )}
      {!inFile && status.keyring === 'not_answering' && (
        <p className="text-xs text-status-warning-text">Your keyring is not answering.</p>
      )}
      {!inFile && status.keyring === 'locked' && (
        <p className="text-xs text-status-warning-text">
          Your keyring is locked. Unlock it to read or save keys.
        </p>
      )}
      {status.old_keys_waiting && (
        <p className="text-xs text-status-warning-text">
          Keys saved by an earlier version of MeedyaDL are waiting to be moved, and are lost when
          your computer restarts. Set up a keyring, or choose to use a file.
        </p>
      )}
      {inFile && status.keyring_has.length > 0 && (
        <p className="text-xs text-content-tertiary">
          Your keyring also has a copy of: {names(status.keyring_has)}. MeedyaDL is using the key
          file.
        </p>
      )}
      {status.stray_key_file && (
        <p className="text-xs text-status-warning-text">
          A key file with saved keys is still in MeedyaDL&apos;s folder. MeedyaDL is not using it.
          Choose Move keys into the keyring to bring them across.
        </p>
      )}
      {status.conflicts.map((key) => (
        <div key={key.account} className="space-y-1">
          <p className="text-xs text-status-warning-text">
            The keyring and the key file hold different copies of {key.label}. Which do you want to
            keep? The other copy is replaced.
          </p>
          <div className="flex gap-2">
            <Button
              variant="secondary"
              size="sm"
              disabled={busy}
              onClick={() => run(() => resolveKeyConflict(key.account, 'keyring'))}
            >
              Keep the keyring copy
            </Button>
            <Button
              variant="secondary"
              size="sm"
              disabled={busy}
              onClick={() => run(() => resolveKeyConflict(key.account, 'file'))}
            >
              Keep the file copy
            </Button>
          </div>
        </div>
      ))}
      <div className="flex gap-2">
        {!inFile && (
          <Button variant="secondary" size="sm" disabled={busy} onClick={confirmFile.open}>
            Use a file instead
          </Button>
        )}
        {(inFile || status.stray_key_file) && (
          <Button
            variant="secondary"
            size="sm"
            disabled={busy}
            onClick={() => run(() => switchKeyStore('keyring'))}
          >
            Move keys into the keyring
          </Button>
        )}
      </div>
      {notes.map((note) => (
        <p key={note} role="status" className="text-xs text-content-secondary">
          {note}
        </p>
      ))}
      {error !== null && (
        <InlineError {...explainError('MeedyaDL could not move your keys.', error)} />
      )}
      {confirmFile.modal}
    </div>
  );
}
