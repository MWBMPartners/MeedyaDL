// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file The one way links read from a file reach the Download page's link box.
 *
 * Links arrive from a file by several routes: a file dropped on the window,
 * the Import, Link List and Scan buttons, and a file or link opened from
 * outside the app. The limit on how many one file may add used to be written
 * on the drop route alone, so the others had none (#1220). Every route goes
 * through `addLinksToBox`, so a new one gets the limit by using it.
 *
 * Text a person types or pastes into the box is not covered: they can see
 * what they are putting there.
 */

import { useDownloadStore } from '@/stores/downloadStore';
import { useUiStore } from '@/stores/uiStore';

/**
 * The most links one file can add at once. Thousands of lines in the box
 * would freeze the page while it drew them, with nothing to say why.
 */
export const MAX_LINKS_AT_ONCE = 500;

/**
 * Put links read from a file into the link box, one per line, replacing
 * what is there. Only the first {@link MAX_LINKS_AT_ONCE} are used, and a
 * warning says so when there were more.
 *
 * @param links The links, in file order.
 * @param from How the warning names where they came from, as the start of a
 *   sentence: "That text file".
 * @param successMessage Said when every link fitted; given the number added.
 *   Left out when the caller says something itself.
 * @returns How many were added, and whether any were left out.
 */
export function addLinksToBox(
  links: string[],
  from: string,
  successMessage?: (added: number) => string
): { added: number; truncated: boolean } {
  const used = links.slice(0, MAX_LINKS_AT_ONCE);
  const truncated = links.length > used.length;
  useDownloadStore.getState().setUrlInput(used.join('\n'));
  const { addToast } = useUiStore.getState();
  if (truncated) {
    addToast(
      `${from} has ${links.length} links; only the first ${MAX_LINKS_AT_ONCE} were added, the most that can be added at once.`,
      'warning'
    );
  } else if (successMessage) {
    addToast(successMessage(used.length), 'success');
  }
  return { added: used.length, truncated };
}
