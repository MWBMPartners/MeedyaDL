// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file KeptFilesSection.tsx -- Settings > Advanced > "Keeping Replaced
 * Files" (#1448, D-146).
 *
 * One switch (off by default), the number of days, and the list of old
 * copies MeedyaDL has set aside, each with Put back and Delete now. Both
 * buttons are the person's own choices; nothing here deletes by itself.
 */

import { useCallback, useEffect, useState } from 'react';
import { useSettingsField } from '@/hooks/useSettingsField';
import { usePlatform } from '@/hooks/usePlatform';
import { Button, Input, InlineError, SettingsSection, Toggle } from '@/components/common';
import { useUiStore } from '@/stores/uiStore';
import { useConfirmation } from '@/lib/useConfirmation';
import { withErrorToast } from '@/lib/withErrorToast';
import {
  deleteKeptFileNow,
  listKeptFiles,
  putBackKeptFile,
  type KeptFile,
} from '@/lib/tauri-commands';

/** "5 Jan 2027" style date from seconds since 1970, in the person's language. */
function day(seconds: number): string {
  return new Date(seconds * 1000).toLocaleDateString();
}

/** The Keeping Replaced Files section of Settings > Advanced. */
export function KeptFilesSection() {
  // Windows calls it the Recycle Bin; the other systems call it the Trash.
  const { platform } = usePlatform();
  const bin = platform === 'windows' ? 'Recycle Bin' : 'Trash';
  const keep = useSettingsField('hold_replaced_files');
  const days = useSettingsField('hold_days');
  // What the person is typing; an empty or half-typed box never changes the saved number.
  const [daysText, setDaysText] = useState<string | null>(null);
  const [files, setFiles] = useState<KeptFile[] | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [toDelete, setToDelete] = useState<KeptFile | null>(null);

  const refresh = useCallback(async () => {
    try {
      setFiles(await listKeptFiles());
      setProblem(null);
    } catch (e) {
      setProblem(e instanceof Error ? e.message : String(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const confirmDelete = useConfirmation({
    title: 'Delete the old copy now?',
    description: toDelete
      ? `The old copy of "${toDelete.name}" will be deleted for good. The file now in your library is not touched.`
      : '',
    confirmLabel: 'Delete now',
    onConfirm: async () => {
      if (!toDelete) return;
      await withErrorToast(() => deleteKeptFileNow(toDelete.id), {
        successMsg: 'The old copy was deleted.',
        errorMsg:
          'MeedyaDL could not delete that old copy. Try again; the details say what stopped it.',
      });
      setToDelete(null);
      await refresh();
    },
  });

  const putBack = async (file: KeptFile) => {
    const back = await withErrorToast(() => putBackKeptFile(file.id), {
      errorMsg:
        'MeedyaDL could not put that file back. Try again; the details say what stopped it.',
    });
    if (back) {
      // The old name may have been taken since; then it comes back under a numbered name.
      const newName = back.split(/[\\/]/).pop() ?? file.name;
      const msg =
        newName === file.name
          ? `The old copy of "${file.name}" is back in its folder.`
          : `The old copy of "${file.name}" is back in its folder as "${newName}", because the original name was taken.`;
      useUiStore.getState().addToast(msg, 'success');
    }
    await refresh();
  };

  return (
    <SettingsSection
      title="Keeping Replaced Files"
      description="When MeedyaDL puts a better file in the place of one you already have (a bigger cover picture, or lyrics with word timing), it can keep the old one for a while instead of overwriting it."
    >
      <Toggle
        label="Keep the Old Copy of a File MeedyaDL Replaces"
        description={`Off: a replaced file is overwritten, as before. On: the old copy is set aside in a hidden folder (next to your music; or in MeedyaDL's own folder when your music is in a synced folder and MeedyaDL's folder is on the same drive), and goes to the ${bin} after the number of days below.`}
        checked={keep.value}
        onChange={keep.set}
      />
      <Input
        label="Days to Keep Them"
        description={`Any number, including 0 (the old copy goes to the ${bin} at the next start).`}
        type="number"
        min={0}
        max={3650}
        value={daysText ?? days.value}
        onChange={(e) => {
          const text = e.target.value;
          setDaysText(text);
          if (text.trim() === '') return;
          const n = Math.floor(Number(text));
          if (Number.isFinite(n) && n >= 0) days.set(Math.min(n, 3650));
        }}
        onBlur={() => setDaysText(null)}
      />
      {problem && (
        <InlineError
          message="MeedyaDL could not read the list of kept files."
          details={problem}
          className="mb-2"
        />
      )}
      {files && files.length === 0 && (
        <p className="text-xs text-content-tertiary">No old copies are being kept.</p>
      )}
      {files && files.length > 0 && (
        <ul className="space-y-2" aria-label="Old copies being kept">
          {files.map((f) => (
            <li
              key={f.id}
              className="p-3 rounded-platform-lg bg-surface-secondary border border-border"
            >
              <p className="text-xs font-semibold text-content-primary break-all">{f.name}</p>
              <p className="text-xs text-content-tertiary break-all">{f.folder}</p>
              <p className="text-xs text-content-tertiary">
                Set aside {day(f.kept_at)}; goes to the {bin} {day(f.goes_to_trash_at)}.
              </p>
              <div className="flex gap-2 mt-2">
                <Button variant="secondary" size="sm" onClick={() => void putBack(f)}>
                  Put back
                </Button>
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={() => {
                    setToDelete(f);
                    confirmDelete.open();
                  }}
                >
                  Delete now
                </Button>
              </div>
            </li>
          ))}
        </ul>
      )}
      {confirmDelete.modal}
    </SettingsSection>
  );
}
