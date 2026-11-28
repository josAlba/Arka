/**
 * Collapses something (an expanded row) when the user clicks outside it or presses Escape.
 *
 * What belongs to it never collapses it: its own menus and dialogs live in portals, so while any
 * menu, dialog or popover is open the outside click (or the Escape that closes that layer) is left
 * to that layer; and the toasts are never "outside" (their buttons act on the row, e.g. "Deshacer").
 */
import { useEffect, useRef } from 'react';

/** Layers rendered in portals that, while open, own the pointer and the Escape key. */
const OPEN_LAYERS = [
  '[role="dialog"]',
  '[role="alertdialog"]',
  '[role="menu"]',
  '[role="listbox"]',
  '[data-radix-popper-content-wrapper]',
].join(', ');

/** Elements that are never "outside" (the toasts). */
const NEVER_OUTSIDE = '[data-toaster]';

export function layerIsOpen(doc: Document = document): boolean {
  return doc.querySelector(OPEN_LAYERS) !== null;
}

export function useDismissOnOutside(active: boolean, isInside: (target: Element) => boolean, onDismiss: () => void): void {
  // The latest callbacks, without re-subscribing on every render.
  const inside = useRef(isInside);
  const dismiss = useRef(onDismiss);
  useEffect(() => {
    inside.current = isInside;
    dismiss.current = onDismiss;
  });

  useEffect(() => {
    if (!active) return;
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target;
      if (!(target instanceof Element)) return;
      if (inside.current(target) || target.closest(NEVER_OUTSIDE) || layerIsOpen()) return;
      dismiss.current();
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented || layerIsOpen()) return;
      dismiss.current();
    };
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [active]);
}
