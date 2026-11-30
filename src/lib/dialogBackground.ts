// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
/**
 * @file Making everything behind an open dialog unavailable (#1220).
 *
 * `aria-modal` alone does not stop a screen reader's reading cursor, and the
 * message stack sits above the dialog's backdrop, so its buttons could still
 * be clicked. The `inert` attribute takes an element and everything in it out
 * of reach of the pointer, the keyboard and screen readers.
 *
 * Dialogs are drawn where they sit in the page, not moved to its end, so
 * "everything else" is: at each level from the dialog up to `<body>`, every
 * sibling of the element on the way. An element marked `data-stays-live` is
 * left alone, and so is the path down to it: the hidden message announcers
 * use it, because an error raised while a dialog is open must still be read
 * out.
 *
 * See: https://developer.mozilla.org/en-US/docs/Web/HTML/Reference/Global_attributes/inert
 */

/** Put on an element that must stay available while a dialog is open. */
export const STAYS_LIVE_ATTRIBUTE = 'data-stays-live';

/**
 * Mark everything outside `dialog` inert, and keep it so while elements are
 * added around it.
 *
 * @param dialog The open dialog's outermost element (its backdrop).
 * @returns Undoes exactly the marks this call made.
 */
export function makeBackgroundInert(dialog: HTMLElement): () => void {
  const marked = new Set<Element>();

  // Mark one element, or only the parts of it that hold nothing to be kept.
  const mark = (el: Element) => {
    if (el.hasAttribute(STAYS_LIVE_ATTRIBUTE)) return;
    if (el.querySelector(`[${STAYS_LIVE_ATTRIBUTE}]`)) {
      Array.from(el.children).forEach(mark);
      return;
    }
    // Something already inert belongs to whoever marked it.
    if (el.hasAttribute('inert')) return;
    el.setAttribute('inert', '');
    marked.add(el);
  };

  // The elements from the dialog up to the page body.
  const path: Element[] = [];
  for (let el: Element = dialog; el.parentElement && el !== document.body; el = el.parentElement) {
    path.push(el);
  }
  const markSiblings = () => {
    for (const el of path) {
      Array.from(el.parentElement?.children ?? [])
        .filter((sibling) => sibling !== el)
        .forEach(mark);
    }
  };
  markSiblings();

  // An update banner or a menu can appear beside the dialog's path while it
  // is open. Only those direct children are watched, so a busy page behind
  // the dialog costs nothing.
  const observer = new MutationObserver(markSiblings);
  for (const el of path) {
    if (el.parentElement) observer.observe(el.parentElement, { childList: true });
  }

  return () => {
    observer.disconnect();
    marked.forEach((el) => el.removeAttribute('inert'));
    marked.clear();
  };
}
