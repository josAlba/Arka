/**
 * UI state of the schematic (zustand): expansion, hover route, selection (side panel),
 * one-shot requests and the personal layout (SDD §14.3 "Disposición personal"): dragged
 * positions, folds, groups hidden by the chips and the framing. The personal layout is kept
 * per layout mode in the app database (`ui_prefs`), written at most every 500 ms.
 */
import { create } from 'zustand';
import { writeUiPreferences } from '@/lib/ipc-ui-prefs';
import { createCoalescer, type Coalescer } from './model/coalesce';
import type { HoverTarget } from './model/highlight';
import type { XY } from './model/layout';
import {
  LAYOUT_MODE_KEY,
  emptyLayoutPrefs,
  layoutPrefsKey,
  pruneLayoutPrefs,
  resetGroup,
  resetPositions,
  resetViewport,
  serializeLayoutMode,
  serializeLayoutPrefs,
  withGroupPosition,
  withPosition,
  withTaggedPosition,
  type LayoutMode,
  type LayoutPrefs,
  type SavedViewport,
  type knownLayoutIds,
} from './model/personalLayout';

/** The personal layout is written at most this often. */
export const LAYOUT_WRITE_MS = 500;

/** What "Restablecer" resets. */
export type LayoutResetScope = { kind: 'all' } | { kind: 'viewport' } | { kind: 'group'; key: string };

export interface OriginRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export type Selection =
  | { kind: 'plan'; planId: string; origin: OriginRect | null }
  | { kind: 'mac'; origin: OriginRect | null }
  /** The server panel (SDD §14.3): health, accesses, tasks and the slots of the features. */
  | { kind: 'server'; serverId: string; origin: OriginRect | null }
  | null;

type PersonalLayout = Pick<LayoutPrefs, 'positions' | 'groups' | 'viewport'>;

interface SchematicUiState {
  collapsed: Record<string, boolean>;
  closing: Record<string, boolean>;
  hover: HoverTarget;
  selection: Selection;
  /** Layout mode of the schematic (Convergente | Radial), each with its own personal layout. */
  layoutMode: LayoutMode;
  /** The documents of the modes not on screen (read ahead, or left when switching). */
  stash: Partial<Record<LayoutMode, LayoutPrefs>>;
  /** The mode whose personal layout was read from the backend (`null`: not yet). */
  layoutLoaded: LayoutMode | null;
  /** Dragged positions, group positions and the framing of the current mode. */
  layout: PersonalLayout;
  /** Incremented by "Restablecer" (and its undo): the nodes glide home, staggered. */
  layoutEpoch: number;
  /** ⌘K "go to server": the canvas centres this node once. */
  focusRequest: { nodeId: string; seq: number } | null;
  addServerOpen: boolean;

  /** Folded groups (by group key), saved per group. */
  collapsedGroups: Record<string, boolean>;
  /** Groups playing their fold animation. */
  closingGroups: Record<string, boolean>;
  /** Groups hidden by the chips (view filter). */
  hiddenGroups: Record<string, boolean>;
  /** Container lit while a server is dragged over it (group key). */
  dropTarget: string | null;
  /** Node being dragged (drawn above the others). */
  dragging: string | null;
  setDragging: (nodeId: string | null) => void;
  /** A group header is being dragged (reorder): its key and where it would land. */
  reorder: { key: string; index: number } | null;
  toggleGroupCollapsed: (key: string, reducedMotion: boolean) => void;
  setGroupCollapsed: (key: string, collapsed: boolean) => void;
  toggleGroupHidden: (key: string) => void;
  showAllGroups: () => void;
  setDropTarget: (key: string | null) => void;
  setReorder: (reorder: { key: string; index: number } | null) => void;

  /** Large inventories start folded (each server = one line) until the user opens one. */
  defaultCollapsed: boolean;
  setDefaultCollapsed: (value: boolean) => void;
  toggleCollapsed: (serverId: string, reducedMotion: boolean) => void;
  setHover: (hover: HoverTarget) => void;
  select: (selection: Selection) => void;
  requestFocus: (nodeId: string) => void;
  setAddServerOpen: (open: boolean) => void;

  /** The personal layout read from the backend (once per mode). */
  hydrateLayout: (mode: LayoutMode, prefs: LayoutPrefs) => void;
  /** The document of a mode not on screen, read ahead (switching is then instant). */
  stashLayout: (mode: LayoutMode, prefs: LayoutPrefs) => void;
  /** The mode switch (SDD §14.3): remembered, and each mode brings back its own layout. */
  setLayoutMode: (mode: LayoutMode) => void;
  /** Radial: a node dropped, absolute, tagged with its group. */
  saveTaggedPosition: (nodeId: string, at: XY, group?: string) => void;
  /** A node was dropped: absolute, or relative to the container of its group. */
  savePosition: (nodeId: string, at: XY, container?: { key: string; origin: XY }) => void;
  /** A group container (or folded group) was dropped. */
  saveGroupPosition: (key: string, at: XY) => void;
  /** The user zoomed or panned. */
  saveViewport: (viewport: SavedViewport) => void;
  /** "Restablecer": answers the layout before, for "Deshacer". */
  resetLayout: (scope: LayoutResetScope) => LayoutPrefs;
  /** "Deshacer": puts a previous personal layout back (positions, groups and framing). */
  restoreLayout: (prefs: LayoutPrefs) => void;
  /** Queues the write of the current layout as it is (the one-time import). */
  persistLayout: () => void;
}

/** The whole document of the current mode, as stored. */
export function layoutDocument(s: Pick<SchematicUiState, 'layout' | 'collapsed' | 'collapsedGroups' | 'hiddenGroups'>): LayoutPrefs {
  const doc: LayoutPrefs = {
    ...emptyLayoutPrefs(),
    positions: s.layout.positions,
    groups: s.layout.groups,
    collapsed: s.collapsed,
    collapsedGroups: s.collapsedGroups,
    hiddenGroups: s.hiddenGroups,
  };
  if (s.layout.viewport) doc.viewport = s.layout.viewport;
  return doc;
}

const personal = (prefs: LayoutPrefs): PersonalLayout => ({
  positions: prefs.positions,
  groups: prefs.groups,
  ...(prefs.viewport ? { viewport: prefs.viewport } : {}),
});

/** Ids the read model still has: saved entries of deleted things are dropped on write. */
let known: ReturnType<typeof knownLayoutIds> | null = null;
export function setKnownLayoutIds(ids: ReturnType<typeof knownLayoutIds>): void {
  known = ids;
}

const writers = new Map<LayoutMode, Coalescer<LayoutPrefs>>();
function writerFor(mode: LayoutMode): Coalescer<LayoutPrefs> {
  let writer = writers.get(mode);
  if (!writer) {
    writer = createCoalescer<LayoutPrefs>(LAYOUT_WRITE_MS, (doc) => {
      const pruned = known ? pruneLayoutPrefs(doc, known) : doc;
      writeUiPreferences(layoutPrefsKey(mode), serializeLayoutPrefs(pruned)).catch(() => {
        // Not saved (backend unavailable): the layout stays on screen; the next change retries.
      });
    });
    writers.set(mode, writer);
  }
  return writer;
}

/** Writes the pending layout now (leaving the page or the app). */
export function flushLayoutWrites(): void {
  for (const writer of writers.values()) writer.flush();
}

/** Duration of the closing animation before the children leave the graph. */
export const CLOSE_MS = 320;

let focusSeq = 0;

export const useSchematicUi = create<SchematicUiState>()((set, get) => {
  /** Queues the write of the current mode (only once it was read: never over the stored one). */
  const persist = () => {
    const state = get();
    if (state.layoutLoaded !== state.layoutMode) return;
    writerFor(state.layoutMode).push(layoutDocument(state));
  };

  return {
    collapsed: {},
    closing: {},
    hover: null,
    selection: null,
    layoutMode: 'convergent',
    stash: {},
    layoutLoaded: null,
    layout: { positions: {}, groups: {} },
    layoutEpoch: 0,
    focusRequest: null,
    addServerOpen: false,
    defaultCollapsed: false,
    collapsedGroups: {},
    closingGroups: {},
    hiddenGroups: {},
    dropTarget: null,
    dragging: null,
    reorder: null,
    setDragging: (dragging) => {
      if (get().dragging !== dragging) set(dragging ? { dragging, hover: null } : { dragging });
    },

    toggleGroupCollapsed: (key, reducedMotion) => {
      const { collapsedGroups, closingGroups } = get();
      if (closingGroups[key]) return;
      const commit = (value: boolean) => {
        const nextClosing = { ...get().closingGroups };
        delete nextClosing[key];
        set({ collapsedGroups: { ...get().collapsedGroups, [key]: value }, closingGroups: nextClosing });
        persist();
      };
      if (collapsedGroups[key] || reducedMotion) {
        commit(!collapsedGroups[key]);
        return;
      }
      // The members travel into the header, then the group folds.
      set({ closingGroups: { ...closingGroups, [key]: true } });
      setTimeout(() => commit(true), CLOSE_MS);
    },

    setGroupCollapsed: (key, collapsed) => {
      set({ collapsedGroups: { ...get().collapsedGroups, [key]: collapsed } });
      persist();
    },

    toggleGroupHidden: (key) => {
      const next = { ...get().hiddenGroups };
      if (next[key]) delete next[key];
      else next[key] = true;
      set({ hiddenGroups: next });
      persist();
    },

    showAllGroups: () => {
      set({ hiddenGroups: {} });
      persist();
    },

    setDropTarget: (dropTarget) => {
      if (get().dropTarget !== dropTarget) set({ dropTarget });
    },

    setReorder: (reorder) => set({ reorder }),

    setDefaultCollapsed: (defaultCollapsed) => {
      if (get().defaultCollapsed !== defaultCollapsed) set({ defaultCollapsed });
    },

    toggleCollapsed: (serverId, reducedMotion) => {
      const { collapsed, closing, defaultCollapsed } = get();
      if (closing[serverId]) return;
      const commit = (value: boolean) => {
        const nextClosing = { ...get().closing };
        delete nextClosing[serverId];
        set({ collapsed: { ...get().collapsed, [serverId]: value }, closing: nextClosing });
        persist();
      };
      if (collapsed[serverId] ?? defaultCollapsed) {
        commit(false);
        return;
      }
      if (reducedMotion) {
        commit(true);
        return;
      }
      // Play the inverse of the opening animation, then fold.
      set({ closing: { ...closing, [serverId]: true } });
      setTimeout(() => commit(true), CLOSE_MS);
    },

    setHover: (hover) => set({ hover }),

    select: (selection) => set({ selection }),

    requestFocus: (nodeId) => set({ focusRequest: { nodeId, seq: ++focusSeq } }),

    setAddServerOpen: (addServerOpen) => set({ addServerOpen }),

    hydrateLayout: (mode, prefs) => {
      set({
        layoutMode: mode,
        layoutLoaded: mode,
        layout: personal(prefs),
        collapsed: prefs.collapsed,
        collapsedGroups: prefs.collapsedGroups,
        hiddenGroups: prefs.hiddenGroups,
      });
    },

    stashLayout: (mode, prefs) => {
      if (get().layoutMode === mode) return;
      set({ stash: { ...get().stash, [mode]: prefs } });
    },

    setLayoutMode: (mode) => {
      const state = get();
      if (state.layoutMode === mode) return;
      writeUiPreferences(LAYOUT_MODE_KEY, serializeLayoutMode(mode)).catch(() => {
        // Not saved: the mode stays on screen until the next start.
      });
      const stash: Partial<Record<LayoutMode, LayoutPrefs>> = { ...state.stash };
      if (state.layoutLoaded === state.layoutMode) stash[state.layoutMode] = layoutDocument(state);
      const next = stash[mode];
      delete stash[mode];
      if (!next) {
        set({ stash, layoutMode: mode, layoutLoaded: null });
        return;
      }
      set((s) => ({
        stash,
        layoutMode: mode,
        layoutLoaded: mode,
        layout: personal(next),
        collapsed: next.collapsed,
        collapsedGroups: next.collapsedGroups,
        hiddenGroups: next.hiddenGroups,
        closing: {},
        closingGroups: {},
        hover: null,
        // Every node glides to its place in the other mode, staggered.
        layoutEpoch: s.layoutEpoch + 1,
      }));
    },

    saveTaggedPosition: (nodeId, at, group) => {
      const doc = withTaggedPosition(layoutDocument(get()), nodeId, at, group);
      set({ layout: { ...get().layout, positions: doc.positions } });
      persist();
    },

    savePosition: (nodeId, at, container) => {
      const doc = withPosition(layoutDocument(get()), nodeId, at, container);
      set({ layout: { ...get().layout, positions: doc.positions } });
      persist();
    },

    saveGroupPosition: (key, at) => {
      const doc = withGroupPosition(layoutDocument(get()), key, at);
      set({ layout: { ...get().layout, groups: doc.groups } });
      persist();
    },

    saveViewport: (viewport) => {
      const current = get().layout.viewport;
      if (current && current.x === viewport.x && current.y === viewport.y && current.zoom === viewport.zoom) return;
      set({ layout: { ...get().layout, viewport } });
      persist();
    },

    resetLayout: (scope) => {
      const before = layoutDocument(get());
      const after = scope.kind === 'all' ? resetViewport(resetPositions(before)) : scope.kind === 'viewport' ? resetViewport(before) : resetGroup(before, scope.key);
      set((s) => ({ layout: personal(after), layoutEpoch: scope.kind === 'viewport' ? s.layoutEpoch : s.layoutEpoch + 1 }));
      persist();
      return before;
    },

    restoreLayout: (prefs) => {
      set((s) => ({ layout: personal(prefs), layoutEpoch: s.layoutEpoch + 1 }));
      persist();
    },

    persistLayout: persist,
  };
});
