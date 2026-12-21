// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file Sends the two words used in the menu-bar progress figure to the
 * desktop app, in the language the person chose (#1603).
 *
 * The figure itself is built by the backend (`services/live_progress.rs`),
 * so it cannot read the language files. It is handed the words "left" and
 * "Paused" once at start-up and again whenever the language changes.
 */

import i18n from 'i18next';
import { setLiveProgressWords } from '@/lib/tauri-commands';

/** Sends the current words once. Never throws: outside the desktop app (a
 * test, a browser) there is nobody to tell. */
export function sendLiveProgressWords(): void {
  try {
    void Promise.resolve(
      setLiveProgressWords(i18n.t('liveProgress.left'), i18n.t('liveProgress.paused'))
    ).catch(() => {});
  } catch {
    /* not available outside the desktop app */
  }
}

/** Sends the words now and again after every language change. Returns the
 * function that stops it. */
export function keepLiveProgressWordsCurrent(): () => void {
  sendLiveProgressWords();
  i18n.on('languageChanged', sendLiveProgressWords);
  return () => i18n.off('languageChanged', sendLiveProgressWords);
}
