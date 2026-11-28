import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { getBackend } from '@/lib/ipc';
import { emptyLayoutPrefs, isCustomized, layoutPrefsKey, parseLayoutPrefs, withPosition } from './model/personalLayout';
import { LAYOUT_WRITE_MS, flushLayoutWrites, useSchematicUi } from './store';

const KEY = layoutPrefsKey('convergent');

function stored() {
  return getBackend().getUiPreferences(KEY);
}

/** What the mock database holds, synchronously (its localStorage entry). */
function peek(): Promise<string | null> {
  const all: unknown = JSON.parse(localStorage.getItem('arka.mock.uiPrefs') ?? '{}');
  return Promise.resolve(typeof all === 'object' && all !== null && KEY in all ? String((all as Record<string, unknown>)[KEY]) : null); // parsed above
}

beforeEach(() => {
  localStorage.clear();
  useSchematicUi.setState({ layoutLoaded: null, layout: { positions: {}, groups: {} }, collapsed: {}, collapsedGroups: {}, hiddenGroups: {}, layoutEpoch: 0 });
});

afterEach(() => {
  vi.useRealTimers();
});

describe('personal layout in the store (SDD §14.3 "Disposición personal")', () => {
  it('writes nothing before the stored layout was read', async () => {
    useSchematicUi.getState().savePosition('mac', { x: 1, y: 2 });
    flushLayoutWrites();
    expect(await stored()).toBeNull();
  });

  it('coalesces the writes every 500 ms into the app preferences', async () => {
    vi.useFakeTimers();
    const ui = useSchematicUi.getState();
    ui.hydrateLayout('convergent', emptyLayoutPrefs());
    ui.savePosition('mac', { x: 1, y: 2 });
    ui.savePosition('s:a', { x: 100, y: 120 }, { key: 'g', origin: { x: 10, y: 10 } });
    ui.saveGroupPosition('g', { x: 7, y: 8 });
    ui.toggleGroupHidden('g2');
    ui.saveViewport({ x: 3, y: 4, zoom: 0.5 });
    vi.advanceTimersByTime(LAYOUT_WRITE_MS - 1);
    expect(await peek()).toBeNull();
    // The window closes, then the (mock) backend answers.
    await vi.advanceTimersByTimeAsync(1 + 2_000);
    vi.useRealTimers();
    const prefs = parseLayoutPrefs(await stored());
    expect(prefs?.positions).toEqual({ mac: { x: 1, y: 2 }, 's:a': { x: 90, y: 110, group: 'g' } });
    expect(prefs?.groups).toEqual({ g: { x: 7, y: 8 } });
    expect(prefs?.hiddenGroups).toEqual({ g2: true });
    expect(prefs?.viewport).toEqual({ x: 3, y: 4, zoom: 0.5 });
  });

  it('reset and undo', () => {
    const ui = useSchematicUi.getState();
    const saved = { ...withPosition(emptyLayoutPrefs(), 'mac', { x: 1, y: 2 }), viewport: { x: 5, y: 6, zoom: 1.1 }, collapsed: { s: true } };
    ui.hydrateLayout('convergent', saved);
    expect(isCustomized(useSchematicUi.getState().layout)).toBe(true);

    const before = ui.resetLayout({ kind: 'all' });
    const after = useSchematicUi.getState();
    expect(isCustomized(after.layout)).toBe(false);
    expect(after.layout.viewport).toBeUndefined();
    expect(after.collapsed).toEqual({ s: true });
    expect(after.layoutEpoch).toBe(1);

    useSchematicUi.getState().restoreLayout(before);
    const undone = useSchematicUi.getState();
    expect(undone.layout.positions).toEqual(saved.positions);
    expect(undone.layout.viewport).toEqual(saved.viewport);
    expect(undone.layoutEpoch).toBe(2);

    // Only the framing: the places stay and nothing glides.
    useSchematicUi.getState().resetLayout({ kind: 'viewport' });
    expect(useSchematicUi.getState().layout.positions).toEqual(saved.positions);
    expect(useSchematicUi.getState().layoutEpoch).toBe(2);
  });
});
