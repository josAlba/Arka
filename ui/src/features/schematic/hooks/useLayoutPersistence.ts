/**
 * Reads the chosen mode and the personal layout of both modes once (SDD §14.3 "Disposición
 * personal") and hands them to the store, which then owns it and writes it back (coalesced, 500 ms). The
 * first time, what the browser storage had before the personal layout is imported and removed.
 * Answers whether the layout is ready (the canvas waits for it: no jump from the automatic
 * layout to the saved one).
 */
import { useEffect } from 'react';
import type { SchematicDto } from '@/lib/contracts';
import { useUiPreferences, writeUiPreferences } from '@/lib/ipc-ui-prefs';
import {
  LAYOUT_MODE_KEY,
  LEGACY_KEYS,
  emptyLayoutPrefs,
  knownLayoutIds,
  layoutPrefsKey,
  legacyLayoutPrefs,
  parseLayoutMode,
  parseLayoutPrefs,
  seedLayoutPrefs,
  serializeLayoutPrefs,
} from '../model/personalLayout';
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
  const booted = useSchematicUi((s) => s.layoutLoaded !== null || Object.keys(s.stash).length > 0);
  const hydrate = useSchematicUi((s) => s.hydrateLayout);
  // The chosen mode and the documents of both modes, read once: switching is then instant.
  const chosen = useUiPreferences(LAYOUT_MODE_KEY, { enabled: !booted });
  const convergent = useUiPreferences(layoutPrefsKey('convergent'), { enabled: !booted });
  const radial = useUiPreferences(layoutPrefsKey('radial'), { enabled: !booted });
  const current = useUiPreferences(layoutPrefsKey(mode), { enabled: booted && !loaded });

  useEffect(() => {
    if (booted || chosen.isPending || convergent.isPending || radial.isPending) return;
    const savedConvergent = convergent.isSuccess ? parseLayoutPrefs(convergent.data) : null;
    // One-time import of the browser storage (only Convergente existed then).
    const legacy = savedConvergent === null ? legacyLayoutPrefs(readLegacy) : null;
    const convergentDoc = savedConvergent ?? legacy ?? emptyLayoutPrefs();
    const radialDoc = (radial.isSuccess ? parseLayoutPrefs(radial.data) : null) ?? seedLayoutPrefs(convergentDoc);
    const start = (chosen.isSuccess ? parseLayoutMode(chosen.data) : null) ?? 'convergent';
    hydrate(start, start === 'radial' ? radialDoc : convergentDoc);
    const store = useSchematicUi.getState();
    store.stashLayout(start === 'radial' ? 'convergent' : 'radial', start === 'radial' ? convergentDoc : radialDoc);
    if (convergent.isSuccess) {
      // Written to the database (if there was anything), the old keys are not read again.
      if (legacy) writeUiPreferences(layoutPrefsKey('convergent'), serializeLayoutPrefs(legacy)).catch(() => undefined);
      forgetLegacy();
    }
  }, [booted, chosen.isPending, chosen.isSuccess, chosen.data, convergent.isPending, convergent.isSuccess, convergent.data, radial.isPending, radial.isSuccess, radial.data, hydrate]);

  // A mode whose document was not read ahead (it never is, but never show a stale one).
  useEffect(() => {
    if (!booted || loaded || current.isPending) return;
    hydrate(mode, (current.isSuccess ? parseLayoutPrefs(current.data) : null) ?? seedLayoutPrefs(null));
  }, [booted, loaded, current.isPending, current.isSuccess, current.data, mode, hydrate]);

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
