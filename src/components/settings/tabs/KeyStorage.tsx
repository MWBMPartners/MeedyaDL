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
import { hasNoKeyring } from '@/lib/keyStore';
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

/** Props for {@link NoKeyringDialog}. */
interface NoKeyringDialogProps {
  open: boolean;
  /** True while the file is being set up and the key saved. */
  busy: boolean;
  /** What went wrong if saving in the file failed. */
  error: unknown;
  onSaveInFile: () => void;
  onCancel: () => void;
}

/** Asked when saving a key finds no keyring to save it in. */
export function NoKeyringDialog({
  open,
  busy,
  error,
  onSaveInFile,
  onCancel,
}: NoKeyringDialogProps) {
  const navigateToHelp = useUiStore((s) => s.navigateToHelp);
  return (
    <Modal open={open} onClose={onCancel} title="No keyring to save the key in">
      <div className="space-y-3 text-sm text-content-secondary">
        <p>
          This computer has no desktop keyring running, so MeedyaDL can&apos;t save keys there.{' '}
          {FILE_WARNING}
        </p>
        <p>
          To use a keyring instead, install and start one (GNOME Keyring or KWallet), create a
          default keyring in its app, then save the key again.{' '}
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
    notes.push("Keys saved in a keyring that isn't running stay there.");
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

  const confirmFile = useConfirmation({
    title: 'Use a file instead',
    description: <p className="text-sm text-content-secondary">{FILE_WARNING}</p>,
    confirmLabel: 'Save in a file',
    onConfirm: () => run(() => switchKeyStore('file')),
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
      {hasNoKeyring(status) && (
        <p className="text-xs text-status-warning-text">
          No desktop keyring is available, so keys cannot be saved there.
        </p>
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
