// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

/**
 * @file "Fill gaps" buttons for the Library page (#759 part B, D-142).
 *
 * Fill gaps finishes the after-download steps an album is missing (lyrics
 * files, loudness and fingerprint tags, a missing cover picture) with no
 * download. Steps that need a download stay with Re-download, and the
 * message says so. The backend waits for downloads to finish first.
 */

import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Wand2 } from 'lucide-react';

import { Button } from '@/components/common';
import { fillEnrichmentGaps, type FillSummary } from '@/lib/tauri-commands';
import { describeFill } from '@/lib/fillSummary';
import { showBackendError } from '@/lib/errorMessages';
import { useUiStore } from '@/stores/uiStore';

/** One album's button. `onDone` runs after a fill so the row can be scanned again. */
export function FillGapsButton({
  albumDir,
  albumName,
  onDone,
}: {
  albumDir: string;
  albumName: string;
  onDone: (albumDir: string) => void;
}) {
  const { t } = useTranslation();
  const addToast = useUiStore((s) => s.addToast);
  const [busy, setBusy] = useState(false);

  const run = async () => {
    setBusy(true);
    try {
      const summary = await fillEnrichmentGaps(albumDir);
      const { message, type } = describeFill(summary, t);
      addToast(message, type);
      onDone(albumDir);
    } catch (err) {
      showBackendError(t('library.fillGaps.failed'), err);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Button
      variant="secondary"
      size="xs"
      icon={<Wand2 size={12} />}
      loading={busy}
      onClick={run}
      aria-label={t('library.fillGaps.buttonLabel', { album: albumName })}
    >
      {busy ? t('library.fillGaps.working') : t('library.fillGaps.button')}
    </Button>
  );
}

/** Fills every listed album one after another, then scans them again. */
export function FillAllGapsButton({
  albumDirs,
  onDone,
}: {
  albumDirs: string[];
  onDone: (albumDir: string) => void;
}) {
  const { t } = useTranslation();
  const addToast = useUiStore((s) => s.addToast);
  const [busy, setBusy] = useState(false);

  const run = async () => {
    setBusy(true);
    // One combined answer for every album: steps that failed are not counted
    // as finished, and the steps that need Re-download are listed once.
    const combined: FillSummary = {
      album_dir: '',
      steps: [],
      left_for_redownload: [],
      busy: false,
    };
    // Albums handled before the queue got busy; the rest are named in the
    // final message, so nobody thinks they were filled in too.
    let handled = 0;
    try {
      for (const dir of albumDirs) {
        const summary = await fillEnrichmentGaps(dir);
        if (summary.busy) {
          combined.busy = true;
          break;
        }
        handled += 1;
        combined.steps.push(...summary.steps);
        for (const item of summary.left_for_redownload) {
          if (!combined.left_for_redownload.includes(item)) combined.left_for_redownload.push(item);
        }
        onDone(dir);
      }
      if (combined.busy && handled > 0) {
        // Some albums were finished before downloads started again.
        const rest = albumDirs.length - handled;
        const { message } = describeFill({ ...combined, busy: false }, t);
        addToast(`${message} ${t('library.fillGaps.busyPartway', { count: rest })}`, 'warning');
      } else {
        const { message, type } = describeFill(combined, t);
        addToast(message, type);
      }
    } catch (err) {
      showBackendError(t('library.fillGaps.failed'), err);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Button
      variant="secondary"
      size="sm"
      icon={<Wand2 size={14} />}
      loading={busy}
      disabled={albumDirs.length === 0}
      onClick={run}
    >
      {busy ? t('library.fillGaps.working') : t('library.fillGaps.buttonAll')}
    </Button>
  );
}
