/**
 * Ephemeral UI state of the schematic (zustand): expansion, hover route,
 * selection (side panel), user-dragged positions and one-shot requests.
 */
import { create } from 'zustand';
import type { HoverTarget } from './model/highlight';
import type { XY } from './model/layout';

const POSITIONS_KEY = 'arka.schematic.positions';
const COLLAPSED_KEY = 'arka.schematic.collapsed';
const GROUPS_COLLAPSED_KEY = 'arka.schematic.groups.collapsed';
const GROUPS_HIDDEN_KEY = 'arka.schematic.groups.hidden';

export interface OriginRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export type Selection =
  | { kind: 'plan'; planId: string; origin: OriginRect | null }
  | { kind: 'mac'; origin: OriginRect | null }
  /** The server panel (G-panel): health, accesses, tasks and the slots of the features. */
  | { kind: 'server'; serverId: string; origin: OriginRect | null }
  | null;

interface SchematicUiState {
  collapsed: Record<string, boolean>;
  closing: Record<string, boolean>;
  hover: HoverTarget;
  selection: Selection;
  userPositions: Record<string, XY>;
  /** Incremented by "Reorganizar" to replay the layout transition. */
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
  moveNode: (nodeId: string, position: XY) => void;
  reorganize: () => void;
  requestFocus: (nodeId: string) => void;
  setAddServerOpen: (open: boolean) => void;
}

function load<T>(key: string, fallback: T): T {
  try {
    const raw = globalThis.localStorage?.getItem(key);
    return raw ? (JSON.parse(raw) as T) : fallback; // JSON written by this module only
  } catch {
    return fallback;
  }
}

function save(key: string, value: unknown): void {
  try {
    globalThis.localStorage?.setItem(key, JSON.stringify(value));
  } catch {
    // storage unavailable: keep it in memory
  }
}

/** Duration of the closing animation before the children leave the graph. */
export const CLOSE_MS = 320;

let focusSeq = 0;

export const useSchematicUi = create<SchematicUiState>()((set, get) => ({
  collapsed: load<Record<string, boolean>>(COLLAPSED_KEY, {}),
  closing: {},
  hover: null,
  selection: null,
  userPositions: load<Record<string, XY>>(POSITIONS_KEY, {}),
  layoutEpoch: 0,
  focusRequest: null,
  addServerOpen: false,
  defaultCollapsed: false,
  collapsedGroups: load<Record<string, boolean>>(GROUPS_COLLAPSED_KEY, {}),
  closingGroups: {},
  hiddenGroups: load<Record<string, boolean>>(GROUPS_HIDDEN_KEY, {}),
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
      const next = { ...get().collapsedGroups, [key]: value };
      save(GROUPS_COLLAPSED_KEY, next);
      const nextClosing = { ...get().closingGroups };
      delete nextClosing[key];
      set({ collapsedGroups: next, closingGroups: nextClosing });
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
    const next = { ...get().collapsedGroups, [key]: collapsed };
    save(GROUPS_COLLAPSED_KEY, next);
    set({ collapsedGroups: next });
  },

  toggleGroupHidden: (key) => {
    const next = { ...get().hiddenGroups };
    if (next[key]) delete next[key];
    else next[key] = true;
    save(GROUPS_HIDDEN_KEY, next);
    set({ hiddenGroups: next });
  },

  showAllGroups: () => {
    save(GROUPS_HIDDEN_KEY, {});
    set({ hiddenGroups: {} });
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
      const next = { ...get().collapsed, [serverId]: value };
      save(COLLAPSED_KEY, next);
      const nextClosing = { ...get().closing };
      delete nextClosing[serverId];
      set({ collapsed: next, closing: nextClosing });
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

  moveNode: (nodeId, position) => {
    const userPositions = { ...get().userPositions, [nodeId]: position };
    save(POSITIONS_KEY, userPositions);
    set({ userPositions });
  },

  reorganize: () => {
    save(POSITIONS_KEY, {});
    set((s) => ({ userPositions: {}, layoutEpoch: s.layoutEpoch + 1 }));
  },

  requestFocus: (nodeId) => set({ focusRequest: { nodeId, seq: ++focusSeq } }),

  setAddServerOpen: (addServerOpen) => set({ addServerOpen }),
}));
