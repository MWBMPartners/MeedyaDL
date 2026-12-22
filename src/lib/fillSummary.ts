// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.

/** @file Words for what "Fill gaps" did (#759 part B, D-142). */

import type { TFunction } from 'i18next';
import type { FillSummary } from '@/lib/tauri-commands';

/** The sentence and toast kind that tell the person what a fill did. */
export function describeFill(
  summary: FillSummary,
  t: TFunction
): { message: string; type: 'success' | 'info' | 'warning' } {
  if (summary.busy) {
    return { message: t('library.fillGaps.busy'), type: 'warning' };
  }
  const parts: string[] = [];
  const finished = summary.steps.filter(
    (s) => s.outcome === 'done' || s.outcome === 'nothing_available'
  ).length;
  const failed = summary.steps.length - finished;
  if (summary.steps.length === 0) {
    parts.push(t('library.fillGaps.nothing'));
  } else {
    parts.push(t('library.fillGaps.done', { count: finished }));
    if (failed > 0) {
      parts.push(t('library.fillGaps.someFailed', { count: failed }));
    }
  }
  if (summary.left_for_redownload.length > 0) {
    parts.push(
      t('library.fillGaps.needsRedownload', { list: summary.left_for_redownload.join(', ') })
    );
  }
  return {
    message: parts.join(' '),
    type: failed > 0 ? 'warning' : summary.steps.length === 0 ? 'info' : 'success',
  };
}
