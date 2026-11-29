/**
 * Personal layout of the schematic (SDD §14.3 "Disposición personal", RF-62): what the user
 * moved, folded and framed, kept per layout mode in the app database (`ui_prefs`), and how it
 * merges with the automatic layout. Pure: no React, no storage.
 *
 * - A dragged node keeps its place. Inside a group its position is relative to the container
 *   (which grows to contain it); elsewhere it is absolute. A group keeps its own position.
 * - What the user never moved comes from the automatic layout and is pushed (down, or right
 *   for the Mac and the destinations) only as much as needed not to overlap anything.
 * - A saved position that no longer applies (the node changed group, or is gone) is ignored.
 */
import { UNGROUPED, type SchematicDto } from '@/lib/contracts';
import {
  ADD_ID,
  GROUP_PADDING,
  MAC_ID,
  NODE_SIZE,
  destinationNodeId,
  foldedGroupNodeId,
  groupNodeId,
  nodeSize,
  resourceNodeId,
  serverNodeId,
  type Graph,
  type GraphNode,
} from './graph';
import type { Layout, Positions, Size, XY } from './layout';

export type LayoutMode = 'convergent' | 'radial';

/** The `ui_prefs` key of each mode. */
export const layoutPrefsKey = (mode: LayoutMode) => `schematic.layout.${mode}`;

export const LAYOUT_PREFS_VERSION = 1;

/** The `ui_prefs` key of the chosen mode (Convergente | Radial), remembered per user. */
export const LAYOUT_MODE_KEY = 'schematic.mode';

/** The stored mode (`null`: never chosen, or not readable). */
export function parseLayoutMode(raw: string | null | undefined): LayoutMode | null {
  if (!raw) return null;
  try {
    const value: unknown = JSON.parse(raw);
    if (typeof value === 'object' && value !== null && 'mode' in value) {
      const mode = (value as { mode: unknown }).mode; // checked just above: an object with `mode`
      return mode === 'radial' || mode === 'convergent' ? mode : null;
    }
  } catch {
    // not JSON: never chosen
  }
  return null;
}

/** The stored form of a mode (`ui_prefs` holds JSON objects). */
export const serializeLayoutMode = (mode: LayoutMode) => JSON.stringify({ version: LAYOUT_PREFS_VERSION, mode });

/**
 * The first document of a mode never used: the folds and the hidden groups of the other mode
 * (switching does not open or hide anything), none of its places nor its framing.
 */
export function seedLayoutPrefs(from: LayoutPrefs | null): LayoutPrefs {
  const prefs = emptyLayoutPrefs();
  if (!from) return prefs;
  return { ...prefs, collapsed: { ...from.collapsed }, collapsedGroups: { ...from.collapsedGroups }, hiddenGroups: { ...from.hiddenGroups } };
}

/** Where a dragged node was left: absolute, or relative to the container of `group`. */
export interface SavedPosition {
  x: number;
  y: number;
  /** Key of the group container (`UNGROUPED` for "Sin grupo") the position is relative to. */
  group?: string;
}

export interface SavedViewport {
  x: number;
  y: number;
  zoom: number;
}

export interface LayoutPrefs {
  version: typeof LAYOUT_PREFS_VERSION;
  /** Dragged nodes, by node id. */
  positions: Record<string, SavedPosition>;
  /** Dragged group containers (and folded groups), by group key: absolute. */
  groups: Record<string, XY>;
  /** Folded servers. */
  collapsed: Record<string, boolean>;
  /** Folded groups. */
  collapsedGroups: Record<string, boolean>;
  /** Groups hidden by the chips. */
  hiddenGroups: Record<string, boolean>;
  /** The framing (zoom and pan); absent: fit the view. */
  viewport?: SavedViewport;
}

export function emptyLayoutPrefs(): LayoutPrefs {
  return { version: LAYOUT_PREFS_VERSION, positions: {}, groups: {}, collapsed: {}, collapsedGroups: {}, hiddenGroups: {} };
}

/** Coordinates beyond this are nonsense (a broken value), not a place on the map. */
const LIMIT = 1_000_000;
const MIN_ZOOM = 0.01;
const MAX_ZOOM = 10;

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === 'object' && v !== null && !Array.isArray(v);
const isCoord = (v: unknown): v is number => typeof v === 'number' && Number.isFinite(v) && Math.abs(v) < LIMIT;

function readXY(v: unknown): XY | null {
  return isRecord(v) && isCoord(v.x) && isCoord(v.y) ? { x: v.x, y: v.y } : null;
}

function readFlags(v: unknown): Record<string, boolean> {
  const out: Record<string, boolean> = {};
  if (!isRecord(v)) return out;
  for (const [k, flag] of Object.entries(v)) if (typeof flag === 'boolean') out[k] = flag;
  return out;
}

function readViewport(v: unknown): SavedViewport | undefined {
  const xy = readXY(v);
  if (!xy || !isRecord(v)) return undefined;
  const zoom = v.zoom;
  return typeof zoom === 'number' && Number.isFinite(zoom) && zoom >= MIN_ZOOM && zoom <= MAX_ZOOM ? { ...xy, zoom } : undefined;
}

/**
 * Reads a stored layout, keeping what is valid and dropping the rest (a broken entry never
 * hides the others). `null`: nothing usable (absent, not JSON or another version).
 */
export function parseLayoutPrefs(raw: string | null | undefined): LayoutPrefs | null {
  if (!raw) return null;
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!isRecord(value) || value.version !== LAYOUT_PREFS_VERSION) return null;
  const prefs = emptyLayoutPrefs();
  if (isRecord(value.positions)) {
    for (const [id, p] of Object.entries(value.positions)) {
      const xy = readXY(p);
      if (!xy || !isRecord(p)) continue;
      prefs.positions[id] = typeof p.group === 'string' ? { ...xy, group: p.group } : xy;
    }
  }
  if (isRecord(value.groups)) {
    for (const [key, p] of Object.entries(value.groups)) {
      const xy = readXY(p);
      if (xy) prefs.groups[key] = xy;
    }
  }
  prefs.collapsed = readFlags(value.collapsed);
  prefs.collapsedGroups = readFlags(value.collapsedGroups);
  prefs.hiddenGroups = readFlags(value.hiddenGroups);
  const viewport = readViewport(value.viewport);
  if (viewport) prefs.viewport = viewport;
  return prefs;
}

const round = (v: number) => Math.round(v * 10) / 10;

export function serializeLayoutPrefs(prefs: LayoutPrefs): string {
  const positions: Record<string, SavedPosition> = {};
  for (const [id, p] of Object.entries(prefs.positions)) {
    positions[id] = p.group === undefined ? { x: round(p.x), y: round(p.y) } : { x: round(p.x), y: round(p.y), group: p.group };
  }
  const groups: Record<string, XY> = {};
  for (const [key, p] of Object.entries(prefs.groups)) groups[key] = { x: round(p.x), y: round(p.y) };
  return JSON.stringify({ ...prefs, positions, groups });
}

/** The user moved something: "Restablecer" shows. The framing alone does not count. */
export function isCustomized(prefs: Pick<LayoutPrefs, 'positions' | 'groups'>): boolean {
  return Object.keys(prefs.positions).length > 0 || Object.keys(prefs.groups).length > 0;
}

/** Group keys with something moved (the container or a member). */
export function customizedGroups(prefs: Pick<LayoutPrefs, 'positions' | 'groups'>): string[] {
  const keys = new Set(Object.keys(prefs.groups));
  for (const p of Object.values(prefs.positions)) if (p.group !== undefined) keys.add(p.group);
  return [...keys];
}

/** Back to the automatic layout (positions and groups); the framing and the folds stay. */
export function resetPositions(prefs: LayoutPrefs): LayoutPrefs {
  return { ...prefs, positions: {}, groups: {} };
}

/** Back to the automatic framing (fit). */
export function resetViewport(prefs: LayoutPrefs): LayoutPrefs {
  const rest = { ...prefs };
  delete rest.viewport;
  return rest;
}

/** Only one group: its container and its members go back to the automatic layout. */
export function resetGroup(prefs: LayoutPrefs, key: string): LayoutPrefs {
  const groups = { ...prefs.groups };
  delete groups[key];
  const positions: Record<string, SavedPosition> = {};
  for (const [id, p] of Object.entries(prefs.positions)) if (p.group !== key) positions[id] = p;
  return { ...prefs, positions, groups };
}

/** Saves where a node was dropped (relative to its container when `group` is given). */
export function withPosition(prefs: LayoutPrefs, nodeId: string, at: XY, container?: { key: string; origin: XY }): LayoutPrefs {
  const saved: SavedPosition = container
    ? { ...clampMember({ x: at.x - container.origin.x, y: at.y - container.origin.y }), group: container.key }
    : { x: at.x, y: at.y };
  return { ...prefs, positions: { ...prefs.positions, [nodeId]: saved } };
}

/**
 * Radial: where a node was dropped, absolute, tagged with the group it belongs to (so
 * "Restablecer solo este grupo" finds it, and a node that changed group is laid out again).
 */
export function withTaggedPosition(prefs: LayoutPrefs, nodeId: string, at: XY, group?: string): LayoutPrefs {
  const saved: SavedPosition = group === undefined ? { x: at.x, y: at.y } : { x: at.x, y: at.y, group };
  return { ...prefs, positions: { ...prefs.positions, [nodeId]: saved } };
}

/** Saves where a group container (or folded group) was dropped. */
export function withGroupPosition(prefs: LayoutPrefs, key: string, at: XY): LayoutPrefs {
  return { ...prefs, groups: { ...prefs.groups, [key]: { x: at.x, y: at.y } } };
}

/** A member never goes above the header nor left of the padding of its container. */
function clampMember(p: XY): XY {
  return { x: Math.max(GROUP_PADDING.left, p.x), y: Math.max(GROUP_PADDING.top, p.y) };
}

/** The node ids and group keys the read model still has: anything else is forgotten. */
export function knownLayoutIds(dto: SchematicDto): { nodes: Set<string>; groups: Set<string>; servers: Set<string> } {
  const nodes = new Set<string>([MAC_ID, ADD_ID]);
  const servers = new Set<string>();
  for (const s of dto.servers) {
    nodes.add(serverNodeId(s.id));
    servers.add(s.id);
  }
  for (const r of dto.resources) nodes.add(resourceNodeId(r.id));
  for (const d of dto.destinations ?? []) nodes.add(destinationNodeId(d.id));
  const groups = new Set<string>([UNGROUPED, ...(dto.groups ?? []).map((g) => g.id)]);
  return { nodes, groups, servers };
}

/** Forgets what belongs to deleted servers, tasks, destinations or groups ("libera su sitio"). */
export function pruneLayoutPrefs(prefs: LayoutPrefs, known: ReturnType<typeof knownLayoutIds>): LayoutPrefs {
  const positions: Record<string, SavedPosition> = {};
  for (const [id, p] of Object.entries(prefs.positions)) {
    if (known.nodes.has(id) && (p.group === undefined || known.groups.has(p.group))) positions[id] = p;
  }
  const keep = <T,>(record: Record<string, T>, ids: Set<string>) => Object.fromEntries(Object.entries(record).filter(([k]) => ids.has(k)));
  return {
    ...prefs,
    positions,
    groups: keep(prefs.groups, known.groups),
    collapsed: keep(prefs.collapsed, known.servers),
    collapsedGroups: keep(prefs.collapsedGroups, known.groups),
    hiddenGroups: keep(prefs.hiddenGroups, known.groups),
  };
}

/** The localStorage keys of the schematic before the personal layout (imported once, then removed). */
export const LEGACY_KEYS = {
  positions: 'arka.schematic.positions',
  collapsed: 'arka.schematic.collapsed',
  collapsedGroups: 'arka.schematic.groups.collapsed',
  hiddenGroups: 'arka.schematic.groups.hidden',
} as const;

/** What the browser storage had (`null`: nothing). Old positions were absolute, flat only. */
export function legacyLayoutPrefs(read: (key: string) => string | null): LayoutPrefs | null {
  const json = (key: string): unknown => {
    const raw = read(key);
    if (!raw) return undefined;
    try {
      return JSON.parse(raw) as unknown;
    } catch {
      return undefined;
    }
  };
  const positions = json(LEGACY_KEYS.positions);
  const collapsed = json(LEGACY_KEYS.collapsed);
  const collapsedGroups = json(LEGACY_KEYS.collapsedGroups);
  const hiddenGroups = json(LEGACY_KEYS.hiddenGroups);
  if (positions === undefined && collapsed === undefined && collapsedGroups === undefined && hiddenGroups === undefined) return null;
  const prefs = emptyLayoutPrefs();
  if (isRecord(positions)) {
    for (const [id, p] of Object.entries(positions)) {
      const xy = readXY(p);
      if (xy) prefs.positions[id] = xy;
    }
  }
  prefs.collapsed = readFlags(collapsed);
  prefs.collapsedGroups = readFlags(collapsedGroups);
  prefs.hiddenGroups = readFlags(hiddenGroups);
  return prefs;
}

// ---------------------------------------------------------------------------------------
// Merge with the automatic layout
// ---------------------------------------------------------------------------------------

/** Gap left between a pushed node and what it was pushed away from. */
export const PUSH_GAP = 22;

interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** A real overlap: nodes the automatic layout set close together (closer than the gap) stay. */
const overlaps = (a: Rect, b: Rect) => a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;

/** Down or right (Convergente), or away from a point (Radial: from the centre of the Mac). */
type Direction = 'down' | 'right' | { from: XY };

/** Step of a radial push (px). */
const RADIAL_STEP = 16;

/**
 * Moves `rect` (down or right) until it overlaps none of `placed`. Only ever increases the
 * coordinate, so it ends: at most one step per placed rectangle.
 */
function pushClear(rect: Rect, placed: readonly Rect[], direction: Direction): Rect {
  const out = { ...rect };
  if (typeof direction === 'object') {
    // Out along the radius, in small steps (bounded: ~6 400 px at most).
    const cx = out.x + out.width / 2 - direction.from.x;
    const cy = out.y + out.height / 2 - direction.from.y;
    const len = Math.hypot(cx, cy);
    const ux = len < 1e-6 ? 0 : cx / len;
    const uy = len < 1e-6 ? -1 : cy / len;
    for (let guard = 0; guard < 400; guard++) {
      const padded = { x: out.x - PUSH_GAP / 2, y: out.y - PUSH_GAP / 2, width: out.width + PUSH_GAP, height: out.height + PUSH_GAP };
      if (!placed.some((p) => overlaps(padded, p))) return out;
      out.x += ux * RADIAL_STEP;
      out.y += uy * RADIAL_STEP;
    }
    return out;
  }
  for (let guard = 0; guard <= placed.length; guard++) {
    const hits = placed.filter((p) => overlaps(out, p));
    if (hits.length === 0) return out;
    if (direction === 'down') out.y = Math.max(...hits.map((h) => h.y + h.height)) + PUSH_GAP;
    else out.x = Math.max(...hits.map((h) => h.x + h.width)) + PUSH_GAP;
  }
  return out;
}

interface Item {
  id: string;
  /** Where the automatic layout (or the user) puts it, before pushing. */
  at: XY;
  size: Size;
  fixed: boolean;
  direction: Direction;
  /** Processing rank among the movable items (lower first). */
  rank: number;
}

/**
 * Places `items`: the fixed ones where they are, then the movable ones in rank order (then
 * top to bottom, left to right), each pushed only as much as needed. Answers the final
 * positions; `follow` lets a movable item start from where its parent ended up.
 */
function place(items: Item[], follow?: (item: Item, done: Map<string, XY>) => XY): Map<string, XY> {
  const done = new Map<string, XY>();
  const placed: Rect[] = [];
  for (const item of items) {
    if (!item.fixed) continue;
    done.set(item.id, item.at);
    placed.push({ ...item.at, ...item.size });
  }
  const movable = items
    .filter((i) => !i.fixed)
    .sort((a, b) => a.rank - b.rank || a.at.y - b.at.y || a.at.x - b.at.x || a.id.localeCompare(b.id));
  for (const item of movable) {
    const start = follow ? follow(item, done) : item.at;
    const rect = pushClear({ ...start, ...item.size }, placed, item.direction);
    done.set(item.id, { x: rect.x, y: rect.y });
    placed.push(rect);
  }
  return done;
}

const isFourthColumn = (n: GraphNode) => n.kind === 'destination' || n.kind === 'ghost';

function rankOf(n: GraphNode): number {
  switch (n.kind) {
    case 'group':
    case 'folded':
    case 'server':
      return 0;
    case 'resource':
      return 1;
    case 'add':
      return 2;
    case 'mac':
      return 3;
    case 'destination':
    case 'ghost':
      return 4;
  }
}

function validSaved(p: SavedPosition | undefined, group: string | undefined): p is SavedPosition {
  return p !== undefined && isCoord(p.x) && isCoord(p.y) && p.group === group;
}

/**
 * The automatic layout with the user's places on top (SDD §14.3 "Disposición personal").
 * `computed` is ELK's answer for `graph`; the answer has the same shape, with the containers
 * grown to contain their members.
 */
export function mergeLayout(graph: Graph, computed: Layout, prefs: Pick<LayoutPrefs, 'positions' | 'groups'>): Layout {
  // Nothing moved: the automatic layout as it is (and nothing to compute).
  if (!isCustomized(prefs)) return computed;
  const positions: Positions = new Map();
  const sizes = new Map(computed.sizes);
  const byId = new Map(graph.nodes.map((n) => [n.id, n]));
  const sizeOf = (n: GraphNode): Size => (n.kind === 'group' || n.kind === 'folded' ? (sizes.get(n.id) ?? nodeSize(n)) : nodeSize(n));

  // 1. Inside each container: members relative to it; the container grows around them.
  const relative = new Map<string, Map<string, XY>>();
  const members = new Set<string>();
  for (const c of graph.nodes) {
    if (c.kind !== 'group') continue;
    const origin = computed.positions.get(c.id);
    if (!origin) continue;
    const items: Item[] = [];
    for (const id of c.data.memberIds) {
      const node = byId.get(id);
      if (!node) continue;
      members.add(id);
      const saved = prefs.positions[id];
      const comp = computed.positions.get(id);
      if (validSaved(saved, c.data.key)) {
        items.push({ id, at: clampMember(saved), size: nodeSize(node), fixed: true, direction: 'down', rank: 0 });
      } else if (comp) {
        items.push({ id, at: { x: comp.x - origin.x, y: comp.y - origin.y }, size: nodeSize(node), fixed: false, direction: 'down', rank: rankOf(node) });
      }
    }
    const placed = place(items, followParent(items, byId));
    relative.set(c.id, placed);
    const size = sizes.get(c.id) ?? nodeSize(c);
    let width = size.width;
    let height = size.height;
    for (const [id, p] of placed) {
      const node = byId.get(id);
      if (!node) continue;
      const s = nodeSize(node);
      width = Math.max(width, p.x + s.width + GROUP_PADDING.right);
      height = Math.max(height, p.y + s.height + GROUP_PADDING.bottom);
    }
    sizes.set(c.id, { width, height });
  }

  // 2. The top level: containers, free nodes, the Mac and the fourth column.
  const items: Item[] = [];
  for (const n of graph.nodes) {
    if (members.has(n.id)) continue;
    const comp = computed.positions.get(n.id);
    const container = n.kind === 'group' || n.kind === 'folded';
    const saved = container ? prefs.groups[n.data.key] : prefs.positions[n.id];
    const valid = container ? saved !== undefined && isCoord(saved.x) && isCoord(saved.y) : validSaved(prefs.positions[n.id], undefined);
    const direction: Direction = n.kind === 'mac' || isFourthColumn(n) ? 'right' : 'down';
    if (valid && saved) items.push({ id: n.id, at: { x: saved.x, y: saved.y }, size: sizeOf(n), fixed: true, direction, rank: rankOf(n) });
    else if (comp) items.push({ id: n.id, at: comp, size: sizeOf(n), fixed: false, direction, rank: rankOf(n) });
  }
  const macComputed = computed.positions.get(MAC_ID);
  const followTop = followParent(items, byId);
  const top = place(items, (item, done) => {
    // The destinations hang from the Mac: if it moved, they come along.
    const node = byId.get(item.id);
    const mac = done.get(MAC_ID);
    if (node && isFourthColumn(node) && mac && macComputed) return { x: item.at.x + mac.x - macComputed.x, y: item.at.y + mac.y - macComputed.y };
    return followTop(item, done);
  });
  for (const [id, p] of top) positions.set(id, p);

  // 3. Members back to absolute coordinates.
  for (const [containerId, rel] of relative) {
    const origin = positions.get(containerId);
    if (!origin) continue;
    for (const [id, p] of rel) positions.set(id, { x: origin.x + p.x, y: origin.y + p.y });
  }
  return { positions, sizes };
}

/**
 * A resource the user never moved follows its server when the server was pushed (not when
 * the user dragged the server: that only moves the server).
 */
function followParent(items: readonly Item[], byId: Map<string, GraphNode>) {
  const pushable = new Map(items.filter((i) => !i.fixed).map((i) => [i.id, i.at]));
  return (item: Item, done: Map<string, XY>): XY => {
    const node = byId.get(item.id);
    if (node?.kind !== 'resource') return item.at;
    const parentNow = done.get(node.parentId);
    const parentBefore = pushable.get(node.parentId);
    if (!parentNow || !parentBefore) return item.at;
    return { x: item.at.x + parentNow.x - parentBefore.x, y: item.at.y + parentNow.y - parentBefore.y };
  };
}

/**
 * Radial (SDD §14.3): the automatic ring with the user's places on top. Saved positions are
 * absolute (tagged with the group of the node, which must still be its group); what the user
 * never moved is pushed outwards, away from the Mac, only as much as needed. Resources follow
 * their pushed server and the destinations a moved Mac. The group sectors are not placed
 * here: they wrap their members wherever these end up.
 */
export function mergeRadialLayout(
  graph: Graph,
  computed: Layout,
  prefs: Pick<LayoutPrefs, 'positions' | 'groups'>,
  groupOf: (node: GraphNode) => string | undefined,
): Layout {
  if (!isCustomized(prefs)) return computed;
  const byId = new Map(graph.nodes.map((n) => [n.id, n]));
  const macAt = computed.positions.get(MAC_ID);
  const from: XY = macAt ? { x: macAt.x + NODE_SIZE.mac.width / 2, y: macAt.y + NODE_SIZE.mac.height / 2 } : { x: 0, y: 0 };
  const items: Item[] = [];
  for (const n of graph.nodes) {
    if (n.kind === 'group') continue;
    const comp = computed.positions.get(n.id);
    const saved = prefs.positions[n.id];
    const size = nodeSize(n);
    if (validSaved(saved, groupOf(n))) items.push({ id: n.id, at: { x: saved.x, y: saved.y }, size, fixed: true, direction: { from }, rank: rankOf(n) });
    else if (comp) items.push({ id: n.id, at: comp, size, fixed: false, direction: { from }, rank: rankOf(n) });
  }
  const followTop = followParent(items, byId);
  const top = place(items, (item, done) => {
    const node = byId.get(item.id);
    const mac = done.get(MAC_ID);
    if (node && isFourthColumn(node) && mac && macAt) return { x: item.at.x + mac.x - macAt.x, y: item.at.y + mac.y - macAt.y };
    return followTop(item, done);
  });
  return { positions: new Map(top), sizes: computed.sizes };
}

/** Node id of the container of a group key (expanded or folded). */
export function containerNodeIds(key: string): [string, string] {
  return [groupNodeId(key), foldedGroupNodeId(key)];
}
