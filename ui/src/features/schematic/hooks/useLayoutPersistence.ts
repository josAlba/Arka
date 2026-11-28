/**
 * Reads the personal layout of the current mode once (SDD §14.3 "Disposición personal") and
 * hands it to the store, which then owns it and writes it back (coalesced, 500 ms). The
 * first time, what the browser storage had before the personal layout is imported and removed.
 * Answers whether the layout is ready (the canvas waits for it: no jump from the automatic
 * layout to the saved one).
 */
import { useEffect } from 'react';
import type { SchematicDto } from '@/lib/contracts';
import { useUiPreferences } from '@/lib/ipc-ui-prefs';
import { LEGACY_KEYS, emptyLayoutPrefs, knownLayoutIds, layoutPrefsKey, legacyLayoutPrefs, parseLayoutPrefs } from '../model/personalLayout';
import { flushLayoutWrites, setKnownLayoutIds, useSchematicUi } from '../store';

function readLegacy(key: string): string | null {
  try {
    return globalThis.localStorage?.getItem(key) ?? null;
  } catch {
    return null;
  }
}

function forgetLegacy(): void {
  try {
    for (const key of Object.values(LEGACY_KEYS)) globalThis.localStorage?.removeItem(key);
  } catch {
    // storage unavailable: nothing to forget
  }
}

export function useLayoutPersistence(dto: SchematicDto | undefined): boolean {
  const mode = useSchematicUi((s) => s.layoutMode);
  const loaded = useSchematicUi((s) => s.layoutLoaded === mode);
  const hydrate = useSchematicUi((s) => s.hydrateLayout);
  const stored = useUiPreferences(layoutPrefsKey(mode), { enabled: !loaded });

  useEffect(() => {
    if (loaded || stored.isPending) return;
    const saved = stored.isSuccess ? parseLayoutPrefs(stored.data) : null;
    // One-time import of the browser storage (only Convergente existed then).
    const legacy = saved === null && mode === 'convergent' ? legacyLayoutPrefs(readLegacy) : null;
    hydrate(mode, saved ?? legacy ?? emptyLayoutPrefs());
    if (stored.isSuccess && mode === 'convergent') {
      // Written to the database (if there was anything), the old keys are not read again.
      if (legacy) useSchematicUi.getState().persistLayout();
      forgetLegacy();
    }
  }, [loaded, stored.isPending, stored.isSuccess, stored.data, mode, hydrate]);

  // Deleted servers, tasks, destinations and groups free their saved place.
  useEffect(() => {
    if (dto) setKnownLayoutIds(knownLayoutIds(dto));
  }, [dto]);

  // Leaving the page (or the app) writes what is pending.
  useEffect(() => {
    const onHide = () => {
      if (document.visibilityState === 'hidden') flushLayoutWrites();
    };
    window.addEventListener('pagehide', flushLayoutWrites);
    document.addEventListener('visibilitychange', onHide);
    return () => {
      window.removeEventListener('pagehide', flushLayoutWrites);
      document.removeEventListener('visibilitychange', onHide);
      flushLayoutWrites();
    };
  }, []);

  return loaded;
}
