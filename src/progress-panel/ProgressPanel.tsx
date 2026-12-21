// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file ProgressPanel.tsx -- the small progress panel's page (#1603 step B).
 *
 * Shows only what the backend sends (`live-progress`): the running item's
 * icon, caption and percentage, a thin bar for the whole queue, and
 * "3 of 7". The caption and the item percentage come from the same helpers
 * the main window's progress strip uses, so the wording never differs.
 *
 * Three buttons: Pause or Resume, Show MeedyaDL, Hide. There is no Abort
 * (Abort stays in the main window and the tray, where it asks first).
 *
 * Accessibility: a labelled region with a progress bar that has a value
 * text. Deliberately NO live region: the main window already announces
 * changes, and a chattering always-on-top window would be worse. The panel
 * cannot take keyboard focus, so every action is also in the main window
 * and the tray.
 */

import { listen } from '@tauri-apps/api/event';
import { Eye, EyeOff, Pause, Play } from 'lucide-react';
import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { IconButton } from '@/components/common';
import { usePlatform } from '@/hooks/usePlatform';
import { useTheme } from '@/hooks/useTheme';
import { formatActiveItemCaption } from '@/lib/progress-caption';
import { computeItemProgress } from '@/lib/progress-percent';
import {
  detectPlatform,
  loadPlatformConfig,
  subscribeToPlatformConfig,
} from '@/lib/platform-config';
import { PlatformIcon } from '@/lib/PlatformIcon';
import {
  getLiveProgress,
  hideProgressPanel,
  pauseQueue,
  resumeQueue,
  showMainWindow,
} from '@/lib/tauri-commands';
import { changeUiLanguage, systemLanguageOrEnglish } from '@/lib/i18n';
import { keepLiveProgressWordsCurrent } from '@/lib/liveProgressWords';
import { useSettingsStore } from '@/stores/settingsStore';
import type { QueueItemStatus } from '@/types';

/** What the backend sends (`PanelPayload` in `live_progress_panel.rs`). */
export interface PanelPayload {
  fresh: boolean;
  view: 'working' | 'finished';
  paused: boolean;
  percent: number;
  left: number;
  completed: number;
  total: number;
  item: QueueItemStatus | null;
}

/** Whether the person asked the system for less movement. */
function prefersReducedMotion(): boolean {
  return (
    typeof window.matchMedia === 'function' &&
    window.matchMedia('(prefers-reduced-motion: reduce)').matches
  );
}

/** The small progress panel. */
export function ProgressPanel() {
  const { t } = useTranslation();
  usePlatform();
  useTheme();
  const loadSettings = useSettingsStore((s) => s.loadSettings);
  const uiLanguage = useSettingsStore((s) => s.settings.ui_language);
  const [payload, setPayload] = useState<PanelPayload | null>(null);
  const [, setConfigTick] = useState(0);

  // Settings (theme, language, accessibility) once, then again whenever the
  // panel is freshly shown. The backend's two words follow the language.
  useEffect(() => {
    void loadSettings();
  }, [loadSettings]);

  // The panel follows the language chosen in Settings, like the main window.
  useEffect(() => {
    void changeUiLanguage(uiLanguage || systemLanguageOrEnglish()).catch(() => {});
  }, [uiLanguage]);

  useEffect(() => {
    void loadPlatformConfig();
    return subscribeToPlatformConfig(() => setConfigTick((n) => n + 1));
  }, []);

  useEffect(() => {
    let live = true;
    const stopWords = keepLiveProgressWordsCurrent();
    void Promise.resolve(getLiveProgress())
      .then((first) => {
        if (live && first) setPayload(first as PanelPayload);
      })
      .catch(() => {});
    const unlisten = listen<PanelPayload>('live-progress', (event) => {
      setPayload(event.payload);
      if (event.payload.fresh) void loadSettings();
    });
    return () => {
      live = false;
      stopWords();
      void unlisten.then((fn) => fn());
    };
  }, [loadSettings]);

  if (!payload) return <div role="region" aria-label={t('liveProgress.panelRegion')} />;

  const finished = payload.view === 'finished';
  const item = payload.item;
  const itemPercent = computeItemProgress(item);
  const caption = finished
    ? t('liveProgress.panelFinished')
    : item
      ? formatActiveItemCaption(item)
      : payload.paused
        ? t('liveProgress.paused')
        : t('liveProgress.panelWaiting');
  const platform = detectPlatform(item?.urls);
  const reduced = prefersReducedMotion();

  const togglePause = () => {
    void (payload.paused ? resumeQueue() : pauseQueue()).catch(() => {});
  };

  return (
    <div
      role="region"
      aria-label={t('liveProgress.panelRegion')}
      data-tauri-drag-region
      className="flex h-screen w-screen flex-col justify-center gap-1.5 border border-border-light bg-surface-secondary px-3 text-content-primary"
    >
      <div data-tauri-drag-region className="flex items-center gap-2">
        <PlatformIcon platform={platform} />
        <span
          className="min-w-0 flex-1 truncate text-xs text-content-secondary"
          title={caption}
          data-tauri-drag-region
        >
          {caption}
        </span>
        {!finished && itemPercent !== null && (
          <span className="text-xs tabular-nums text-content-secondary">
            {Math.round(itemPercent)}%
          </span>
        )}
      </div>

      <div
        role="progressbar"
        aria-label={t('liveProgress.panelRegion')}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={payload.percent}
        aria-valuetext={t('liveProgress.panelValueText', {
          percent: payload.percent,
          left: payload.left,
        })}
        className="h-1 w-full overflow-hidden rounded-full bg-surface-elevated"
      >
        <div
          className={`h-full bg-accent ${reduced ? '' : 'transition-[width] duration-300'}`}
          style={{ width: `${payload.percent}%` }}
        />
      </div>

      <div data-tauri-drag-region className="flex items-center gap-1">
        <span className="flex-1 text-2xs tabular-nums text-content-tertiary" data-tauri-drag-region>
          {t('liveProgress.panelOf', { done: payload.completed, total: payload.total })}
        </span>
        {!finished && (
          <IconButton
            size="sm"
            className="min-h-6 min-w-6"
            icon={payload.paused ? <Play size={14} /> : <Pause size={14} />}
            label={payload.paused ? t('liveProgress.panelResume') : t('liveProgress.panelPause')}
            onClick={togglePause}
          />
        )}
        <IconButton
          size="sm"
          className="min-h-6 min-w-6"
          icon={<Eye size={14} />}
          label={t('liveProgress.panelShowApp')}
          onClick={() => void showMainWindow().catch(() => {})}
        />
        <IconButton
          size="sm"
          className="min-h-6 min-w-6"
          icon={<EyeOff size={14} />}
          label={t('liveProgress.panelHide')}
          onClick={() => void hideProgressPanel().catch(() => {})}
        />
      </div>
    </div>
  );
}
