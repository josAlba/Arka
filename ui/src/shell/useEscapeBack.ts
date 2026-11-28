/** Escape as "← Volver" on the screens without a nav tab (detail views, Ajustes, Notificaciones). */
import { useEffect } from 'react';
import { goBack, type Route } from '@/app/router';
import { layerIsOpen } from '@/lib/useDismissOnOutside';

/** Whether the keyboard focus is in a field that uses Escape itself. */
export function typing(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return target.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName) || target.closest('.cm-editor') !== null;
}

/** Escape goes back (like "← Volver") when no field, menu or dialog has it. */
export function useEscapeBack(fallback: Route = 'schematic', enabled = true): void {
  useEffect(() => {
    if (!enabled) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return;
      if (typing(e.target) || layerIsOpen()) return;
      goBack(fallback);
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [fallback, enabled]);
}

