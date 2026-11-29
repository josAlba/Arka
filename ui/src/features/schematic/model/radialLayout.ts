/**
 * "Radial" layout (SDD §14.3): "Este Mac" in the centre, the servers in a circle around it and
 * their resources as satellites between them and the Mac. Pure: no React, no ELK.
 *
 * - The ring is a slightly flattened circle (an ellipse: screens are wider than tall), read from the top, counter-clockwise (top → left → bottom), in the order of
 *   the Convergente column: by group (in their order, "Sin grupo" last), then by server.
 * - Every line starts on the inner ring: the satellites of a server with several tasks (the
 *   server sits just outside them), or the server itself (one task, or folded), a folded
 *   group, and the "+" at the end.
 * - The destinations (the fourth column of Convergente) take an arc on the right, opposite the
 *   servers, which then share the rest of the circle.
 * - Each unit (a server and its satellites) gets the angle it needs (its tangential extent at
 *   its angle) and an even share of what is left. A group also needs room for its label. The
 *   ring grows until nothing overlaps, so 1–30 servers never collide.
 * - Adding a server only shares the ring once more: the others turn a little, in order.
 */
import { UNGROUPED } from '@/lib/contracts';
import { ADD_ID, MAC_ID, NODE_SIZE, nodeSize, type Graph, type GraphNode } from './graph';
import type { Layout, Positions, Size, XY } from './layout';

const TAU = Math.PI * 2;

/** Gap between the Mac and the nearest corner of the inner ring. */
export const MAC_CLEAR = 76;
/** Gap between two neighbours along the ring (px). */
const TANGENT_GAP = 22;
/** Extra gap between two groups (px along the ring). */
const GROUP_GAP = 46;
/** Radial gap between the satellites of a server and the server. */
const RING_GAP = 44;
/** Gap between the Mac and the nearest destination. */
const DEST_CLEAR = 160;
/** The destinations never take more than this of the circle. */
const MAX_DEST_SPAN = (150 * Math.PI) / 180;
/** Angle left empty between the destinations' arc and the servers'. */
const DEST_GAP = (14 * Math.PI) / 180;
/** Padding of a group sector around its members. */
export const SECTOR_PAD = 26;
/** Outer padding: room for the inner half of the label tab. */
const SECTOR_OUTER_PAD = 40;
/** The label of a group sector (dot, name, state, fold and menu). */
export const SECTOR_LABEL: Size = { width: 340, height: 48 };
/** Weight of the "+" in the share of the free angle (it is not a server). */
const ADD_WEIGHT = 0.35;

/** The geometry of a group sector, in flow coordinates. */
export interface Sector {
  center: XY;
  r0: number;
  r1: number;
  /** Start and end angle (radians, screen: y down, increasing clockwise); a1 > a0. */
  a0: number;
  a1: number;
  /** Centre of the label. */
  label: XY;
}

export interface RadialLayout extends Layout {
  /** Sectors of the groups with no member (the others follow their members). */
  sectors: Map<string, Sector>;
}

// ---------------------------------------------------------------------------------------
// Rectangles and angles
// ---------------------------------------------------------------------------------------

/** Extent of a w×h rectangle along the tangent of the circle at angle θ. */
export const tangentExtent = (s: Size, a: number) => Math.abs(s.width * Math.sin(a)) + Math.abs(s.height * Math.cos(a));
/** Extent along the radius at angle θ. */
export const radialExtent = (s: Size, a: number) => Math.abs(s.width * Math.cos(a)) + Math.abs(s.height * Math.sin(a));

/** Distance from the centre of a w×h rectangle to its border, in the direction θ. */
export function boundaryDistance(s: Size, a: number): number {
  const cx = Math.abs(Math.cos(a));
  const cy = Math.abs(Math.sin(a));
  const bx = cx < 1e-9 ? Infinity : s.width / 2 / cx;
  const by = cy < 1e-9 ? Infinity : s.height / 2 / cy;
  return Math.min(bx, by);
}

const polar = (c: XY, r: number, a: number): XY => ({ x: c.x + r * Math.cos(a), y: c.y + r * Math.sin(a) });
const topLeft = (center: XY, s: Size): XY => ({ x: center.x - s.width / 2, y: center.y - s.height / 2 });

/** Brings `a` within π of `ref` (so a run of angles never jumps across ±π). */
export function unwrap(a: number, ref: number): number {
  let out = a;
  while (out - ref > Math.PI) out -= TAU;
  while (out - ref < -Math.PI) out += TAU;
  return out;
}

/** Where a segment from the centre of a rectangle towards `toward` leaves it (+ `pad`). */
export function exitPoint(center: XY, s: Size, toward: XY, pad = 0): XY {
  const a = Math.atan2(toward.y - center.y, toward.x - center.x);
  const d = boundaryDistance(s, a) + pad;
  return polar(center, d, a);
}

// ---------------------------------------------------------------------------------------
// Units of the ring
// ---------------------------------------------------------------------------------------

interface Unit {
  /** Line sources on the inner ring (the satellites, or the node itself). */
  inner: { id: string; size: Size }[];
  /** The server behind its satellites (several tasks, expanded). */
  outer?: { id: string; size: Size };
  /** Group key the unit belongs to (absent: no groups, a folded group or the "+"). */
  group?: string;
  weight: number;
}

interface Block {
  /** A group (key) or a loose unit. */
  group?: string;
  units: Unit[];
  /** A group with no member: only its label. */
  empty: boolean;
}

/** The ring in reading order: blocks of units (a group is one block). */
function ringBlocks(graph: Graph): Block[] {
  const byId = new Map(graph.nodes.map((n) => [n.id, n]));
  const resourcesOf = new Map<string, GraphNode[]>();
  for (const n of graph.nodes) {
    if (n.kind !== 'resource') continue;
    const list = resourcesOf.get(n.parentId) ?? [];
    list.push(n);
    resourcesOf.set(n.parentId, list);
  }
  const serverUnit = (server: GraphNode, group?: string): Unit => {
    const satellites = resourcesOf.get(server.id) ?? [];
    const base = group !== undefined ? { group } : {};
    if (satellites.length === 0) return { inner: [{ id: server.id, size: nodeSize(server) }], weight: 1, ...base };
    return {
      inner: satellites.map((r) => ({ id: r.id, size: nodeSize(r) })),
      outer: { id: server.id, size: nodeSize(server) },
      weight: 1,
      ...base,
    };
  };

  const blocks: Block[] = [];
  const grouped = new Set<string>();
  for (const n of graph.nodes) {
    if (n.kind === 'group') {
      const servers = n.data.memberIds.map((id) => byId.get(id)).filter((m): m is GraphNode => m?.kind === 'server');
      for (const id of n.data.memberIds) grouped.add(id);
      blocks.push({ group: n.data.key, units: servers.map((s) => serverUnit(s, n.data.key)), empty: servers.length === 0 });
    } else if (n.kind === 'folded') {
      blocks.push({ units: [{ inner: [{ id: n.id, size: nodeSize(n) }], weight: 1 }], empty: false });
    } else if (n.kind === 'server' && !grouped.has(n.id)) {
      blocks.push({ units: [serverUnit(n)], empty: false });
    }
  }
  const add = byId.get(ADD_ID);
  if (add) blocks.push({ units: [{ inner: [{ id: ADD_ID, size: nodeSize(add) }], weight: ADD_WEIGHT }], empty: false });
  return blocks;
}

/**
 * The ring is an ellipse, flatter than a circle (screens are wider than tall): a point at
 * parameter θ sits at (R cos θ, ASPECT · R sin θ).
 */
export const ASPECT = 0.7;
/** Point of the ring of "radius" `r` at parameter `a`. */
const ringPoint = (r: number, a: number): XY => ({ x: RADIAL_CENTER.x + r * Math.cos(a), y: RADIAL_CENTER.y + ASPECT * r * Math.sin(a) });
/** Length of the ring per radian and per unit of radius at `a` (1 at the top, ASPECT at the sides). */
const ringSpeed = (a: number) => Math.hypot(Math.sin(a), ASPECT * Math.cos(a));
/** Distance from the centre per unit of radius at `a`. */
const ringReach = (a: number) => Math.hypot(Math.cos(a), ASPECT * Math.sin(a));

/**
 * What the unit needs along the ring at θ (its widest ring), in px of a ring of radius 1 (so
 * that need / R is its angle).
 */
function unitNeed(u: Unit, a: number): number {
  const inner = u.inner.reduce((s, n) => s + tangentExtent(n.size, a), 0) + TANGENT_GAP * (u.inner.length - 1);
  const outer = u.outer ? tangentExtent(u.outer.size, a) : 0;
  return (Math.max(inner, outer) + TANGENT_GAP) / ringSpeed(a);
}

function blockNeed(b: Block, angles: number[], offset: number): number {
  const units = b.units.reduce((s, u, i) => s + unitNeed(u, angles[offset + i] ?? 0), 0);
  const mid = angles[offset + Math.floor(Math.max(0, b.units.length - 1) / 2)] ?? 0;
  const label = b.group !== undefined ? (tangentExtent(SECTOR_LABEL, mid) + TANGENT_GAP) / ringSpeed(mid) : 0;
  return Math.max(units, label) + (b.group !== undefined ? GROUP_GAP / ringSpeed(mid) : 0);
}

// ---------------------------------------------------------------------------------------
// The layout
// ---------------------------------------------------------------------------------------

/** Centre of the Mac (the layout keeps it at the origin). */
export const RADIAL_CENTER: XY = { x: 0, y: 0 };

const isFourth = (n: GraphNode) => n.kind === 'destination' || n.kind === 'ghost';

interface Placement {
  positions: Positions;
  sectors: Map<string, Sector>;
  rects: { id: string; x: number; y: number; width: number; height: number }[];
}

export function computeRadialLayout(graph: Graph): RadialLayout {
  const positions: Positions = new Map();
  const mac = graph.nodes.find((n) => n.id === MAC_ID);
  if (mac) positions.set(MAC_ID, topLeft(RADIAL_CENTER, NODE_SIZE.mac));
  const blocks = ringBlocks(graph);
  const fourth = graph.nodes.filter(isFourth);
  if (blocks.length === 0 && fourth.length === 0) return { positions, sizes: new Map(), sectors: new Map() };

  // 1. The destinations: an arc on the right, centred on the Mac.
  const destNeeds = fourth.map((n) => tangentExtent(nodeSize(n), 0) + TANGENT_GAP);
  const destTotal = destNeeds.reduce((s, v) => s + v, 0);
  const destRadius = Math.max(
    boundaryDistance(NODE_SIZE.mac, 0) + DEST_CLEAR + Math.max(0, ...fourth.map((n) => radialExtent(nodeSize(n), 0) / 2)),
    destTotal / MAX_DEST_SPAN,
  );
  const destSpan = fourth.length > 0 ? destTotal / destRadius : 0;

  // 2. The servers: the rest of the circle, centred on the left (top first without destinations).
  const span = fourth.length > 0 ? TAU - destSpan - 2 * DEST_GAP : TAU;
  const start = fourth.length > 0 ? -destSpan / 2 - DEST_GAP : -Math.PI / 2;
  const units = blocks.flatMap((b) => b.units);

  let radius = 0;
  let angles = units.map((_, i) => start - (span * (i + 0.5)) / Math.max(1, units.length));
  let ranges: [number, number][] = [];
  let placement: Placement | null = null;
  // Angles depend on the extents, which depend on the angles: a few rounds settle them.
  for (let round = 0; round < 6; round++) {
    const needs = blockNeeds(blocks, angles);
    const total = needs.reduce((s, v) => s + v, 0);
    const minRadius = Math.max(
      0,
      ...units.flatMap((u, i) =>
        u.inner.map((n) => {
          const a = angles[i] ?? 0;
          const p = ringPoint(1, a);
          const dir = Math.atan2(p.y, p.x);
          return (boundaryDistance(NODE_SIZE.mac, dir) + MAC_CLEAR + radialExtent(n.size, dir) / 2) / ringReach(a);
        }),
      ),
    );
    radius = Math.max(minRadius, total / span, radius * 0.98);
    ({ angles, ranges } = spread(blocks, angles, radius, span, start, fourth.length === 0));
  }

  // 3. Grow until nothing overlaps (a wide card near the destinations, a crowded ring).
  for (let attempt = 0; attempt < 40; attempt++) {
    placement = place(graph, blocks, angles, ranges, radius, fourth, destRadius, destSpan);
    if (!overlapping(placement.rects)) break;
    radius *= 1.06;
    ({ angles, ranges } = spread(blocks, angles, radius, span, start, fourth.length === 0));
  }
  const final = placement ?? place(graph, blocks, angles, ranges, radius, fourth, destRadius, destSpan);
  for (const [id, p] of final.positions) positions.set(id, p);
  return { positions, sizes: new Map(), sectors: final.sectors };
}

function blockNeeds(blocks: Block[], angles: number[]): number[] {
  let offset = 0;
  return blocks.map((b) => {
    const a = angles[offset] ?? 0;
    const need = b.empty ? (tangentExtent(SECTOR_LABEL, a) + TANGENT_GAP + GROUP_GAP) / ringSpeed(a) : blockNeed(b, angles, offset);
    offset += b.units.length;
    return need;
  });
}

/**
 * Centre angle of every unit: each block its need plus an even share (by weight) of the free
 * angle, counter-clockwise from `start` (or, around the whole circle, the first one at the
 * top). Inside a block the units share its angle by need; the group gap stays at its edges.
 */
function spread(blocks: Block[], angles: number[], radius: number, span: number, start: number, fullCircle: boolean): Spread {
  const needs = blockNeeds(blocks, angles).map((px) => px / radius);
  const used = needs.reduce((s, v) => s + v, 0);
  const weights = blocks.map((b) => (b.empty ? 0.5 : b.units.reduce((s, u) => s + u.weight, 0)));
  const totalWeight = weights.reduce((s, v) => s + v, 0) || 1;
  const free = Math.max(0, span - used);
  const squeeze = used > span ? span / used : 1;
  const shares = needs.map((n, i) => (n + (free * (weights[i] ?? 0)) / totalWeight) * squeeze);
  let cursor = fullCircle ? -Math.PI / 2 + (shares[0] ?? 0) / 2 : start;
  const out: number[] = [];
  const ranges: [number, number][] = [];
  let offset = 0;
  blocks.forEach((b, bi) => {
    const share = shares[bi] ?? 0;
    ranges.push([cursor - share, cursor]);
    const gap = b.group !== undefined ? Math.min(share / 2, GROUP_GAP / (radius * ringSpeed(cursor - share / 2))) : 0;
    const unitsPx = b.units.map((u, i) => unitNeed(u, angles[offset + i] ?? 0));
    const sum = unitsPx.reduce((s, v) => s + v, 0) || 1;
    let inner = cursor - gap / 2;
    for (const px of unitsPx) {
      const w = ((share - gap) * px) / sum;
      out.push(inner - w / 2);
      inner -= w;
    }
    cursor -= share;
    offset += b.units.length;
  });
  return { angles: out, ranges };
}

interface Spread {
  /** Centre angle of each unit. */
  angles: number[];
  /** [end, start] of each block (counter-clockwise: the start is the larger angle). */
  ranges: [number, number][];
}

function place(
  graph: Graph,
  blocks: Block[],
  angles: number[],
  ranges: [number, number][],
  radius: number,
  fourth: GraphNode[],
  destRadius: number,
  destSpan: number,
): Placement {
  const positions: Positions = new Map();
  const rects: Placement['rects'] = [];
  const put = (id: string, center: XY, s: Size) => {
    const p = topLeft(center, s);
    positions.set(id, p);
    rects.push({ id, x: p.x, y: p.y, width: s.width, height: s.height });
  };
  const mac = graph.nodes.find((n) => n.id === MAC_ID);
  if (mac) rects.push({ id: MAC_ID, ...topLeft(RADIAL_CENTER, NODE_SIZE.mac), ...NODE_SIZE.mac });

  // Satellites fanned along the ring around the angle of their unit; the server behind them.
  const units = blocks.flatMap((b) => b.units);
  units.forEach((u, i) => {
    const a = angles[i] ?? 0;
    const widths = u.inner.map((n) => tangentExtent(n.size, a));
    const total = widths.reduce((s, w) => s + w, 0) + TANGENT_GAP * (u.inner.length - 1);
    let along = total / 2;
    u.inner.forEach((n, j) => {
      const w = widths[j] ?? 0;
      const an = a + (along - w / 2) / (radius * ringSpeed(a));
      along -= w + TANGENT_GAP;
      put(n.id, ringPoint(radius, an), n.size);
    });
    if (u.outer) {
      // Behind its satellites, on the line from the Mac through the middle of the unit.
      const mid = ringPoint(radius, a);
      const dir = Math.atan2(mid.y - RADIAL_CENTER.y, mid.x - RADIAL_CENTER.x);
      const deepest = Math.max(...u.inner.map((n) => radialExtent(n.size, dir)));
      const r = Math.hypot(mid.x - RADIAL_CENTER.x, mid.y - RADIAL_CENTER.y) + deepest / 2 + RING_GAP + radialExtent(u.outer.size, dir) / 2;
      put(u.outer.id, polar(RADIAL_CENTER, r, dir), u.outer.size);
    }
  });

  // Destinations: on their arc, top to bottom (clockwise), centred on the right.
  let along = -destSpan / 2;
  for (const n of fourth) {
    const s = nodeSize(n);
    const w = (tangentExtent(s, 0) + TANGENT_GAP) / destRadius;
    put(n.id, polar(RADIAL_CENTER, destRadius, along + w / 2), s);
    along += w;
  }

  // Empty groups keep a sector of their own (the others follow their members).
  const sectors = new Map<string, Sector>();
  blocks.forEach((b, bi) => {
    const range = ranges[bi];
    if (b.group === undefined || !b.empty || !range) return;
    const pad = Math.min((range[1] - range[0]) / 4, GROUP_GAP / radius / 2);
    const reach = radius * ringReach((range[0] + range[1]) / 2);
    const p0 = ringPoint(radius, range[0] + pad);
    const p1 = ringPoint(radius, range[1] - pad);
    // The sector is round: from the directions of the ends of its stretch of the ring.
    let a0 = Math.atan2(p0.y, p0.x);
    let a1 = unwrap(Math.atan2(p1.y, p1.x), a0);
    if (a1 < a0) [a0, a1] = [a1, a0];
    sectors.set(b.group, sectorGeometry(RADIAL_CENTER, reach - 56, reach + 56, a0, a1));
  });
  return { positions, sectors, rects };
}

/** Any two rectangles closer than a few px (the Mac included). */
function overlapping(rects: Placement['rects']): boolean {
  const pad = 8;
  for (let i = 0; i < rects.length; i++) {
    const a = rects[i];
    if (!a) continue;
    for (let j = i + 1; j < rects.length; j++) {
      const b = rects[j];
      if (!b) continue;
      if (a.x < b.x + b.width + pad && b.x < a.x + a.width + pad && a.y < b.y + b.height + pad && b.y < a.y + a.height + pad) return true;
    }
  }
  return false;
}

// ---------------------------------------------------------------------------------------
// Group sectors
// ---------------------------------------------------------------------------------------

/** A sector from its radii and angles, with its label as a tab on the middle of its outer arc. */
export function sectorGeometry(center: XY, r0: number, r1: number, a0: number, a1: number): Sector {
  const mid = (a0 + a1) / 2;
  // Straddling the arc: never more than half its height inside the sector.
  const labelR = r1 - SECTOR_LABEL.height / 2 + radialExtent(SECTOR_LABEL, mid) / 2;
  return { center, r0: Math.max(0, r0), r1, a0, a1, label: polar(center, labelR, mid) };
}

/** Shortest distance from `c` to a rectangle (0 if inside). */
function nearestDistance(c: XY, r: { x: number; y: number; width: number; height: number }): number {
  const dx = Math.max(r.x - c.x, 0, c.x - (r.x + r.width));
  const dy = Math.max(r.y - c.y, 0, c.y - (r.y + r.height));
  return Math.hypot(dx, dy);
}

/**
 * The sector of a group around where its members are now (also while one is dragged): from
 * the nearest to the farthest point, between the outermost angles, padded.
 */
export function sectorAround(center: XY, members: readonly { x: number; y: number; width: number; height: number }[]): Sector | null {
  const first = members[0];
  if (!first) return null;
  const ref = Math.atan2(first.y + first.height / 2 - center.y, first.x + first.width / 2 - center.x);
  let a0 = Infinity;
  let a1 = -Infinity;
  let r0 = Infinity;
  let r1 = 0;
  for (const m of members) {
    const corners = [
      { x: m.x, y: m.y },
      { x: m.x + m.width, y: m.y },
      { x: m.x, y: m.y + m.height },
      { x: m.x + m.width, y: m.y + m.height },
    ];
    for (const c of corners) {
      const a = unwrap(Math.atan2(c.y - center.y, c.x - center.x), ref);
      a0 = Math.min(a0, a);
      a1 = Math.max(a1, a);
      r1 = Math.max(r1, Math.hypot(c.x - center.x, c.y - center.y));
    }
    r0 = Math.min(r0, nearestDistance(center, m));
  }
  const r0p = Math.max(0, r0 - SECTOR_PAD);
  const r1p = r1 + SECTOR_OUTER_PAD;
  const pad = SECTOR_PAD / Math.max(1, (r0p + r1p) / 2);
  const spanned = Math.min(TAU - 0.02, a1 - a0 + 2 * pad);
  const mid = (a0 + a1) / 2;
  return sectorGeometry(center, r0p, r1p, mid - spanned / 2, mid + spanned / 2);
}

/** Bounding box of a sector and its label (the node that draws it). */
export function sectorBounds(s: Sector): { x: number; y: number; width: number; height: number } {
  const pts: XY[] = [polar(s.center, s.r0, s.a0), polar(s.center, s.r0, s.a1), polar(s.center, s.r1, s.a0), polar(s.center, s.r1, s.a1)];
  // The arcs bulge out where they cross an axis.
  for (let k = Math.ceil((s.a0 * 2) / Math.PI); (k * Math.PI) / 2 <= s.a1; k++) {
    pts.push(polar(s.center, s.r1, (k * Math.PI) / 2));
    pts.push(polar(s.center, s.r0, (k * Math.PI) / 2));
  }
  const l = SECTOR_LABEL;
  pts.push({ x: s.label.x - l.width / 2, y: s.label.y - l.height / 2 }, { x: s.label.x + l.width / 2, y: s.label.y + l.height / 2 });
  const xs = pts.map((p) => p.x);
  const ys = pts.map((p) => p.y);
  const x = Math.min(...xs);
  const y = Math.min(...ys);
  return { x, y, width: Math.max(...xs) - x, height: Math.max(...ys) - y };
}

/** SVG path of the annular sector, relative to `origin` (the top-left of its node). */
export function sectorPath(s: Sector, origin: XY): string {
  const c = { x: s.center.x - origin.x, y: s.center.y - origin.y };
  const large = s.a1 - s.a0 > Math.PI ? 1 : 0;
  const o0 = polar(c, s.r1, s.a0);
  const o1 = polar(c, s.r1, s.a1);
  const i1 = polar(c, s.r0, s.a1);
  const i0 = polar(c, s.r0, s.a0);
  const f = (p: XY) => `${p.x.toFixed(1)},${p.y.toFixed(1)}`;
  return `M${f(o0)} A${s.r1.toFixed(1)},${s.r1.toFixed(1)} 0 ${large} 1 ${f(o1)} L${f(i1)} A${s.r0.toFixed(1)},${s.r0.toFixed(1)} 0 ${large} 0 ${f(i0)} Z`;
}

// ---------------------------------------------------------------------------------------
// Keyboard
// ---------------------------------------------------------------------------------------

/**
 * ↑ / ↓ in Radial: the previous / next node around the Mac (counter-clockwise is "down", the
 * reading order of the ring), among nodes of the same ring kind.
 */
export function angularNeighbour(
  nodes: readonly { id: string; center: XY }[],
  id: string,
  center: XY,
  step: 1 | -1,
): string | undefined {
  const current = nodes.find((n) => n.id === id);
  if (!current || nodes.length < 2) return undefined;
  const angleOf = (p: XY) => {
    // Reading order: from the top, counter-clockwise → increasing value.
    const a = Math.atan2(p.y - center.y, p.x - center.x);
    return ((-a - Math.PI / 2) % TAU + TAU * 2) % TAU;
  };
  const sorted = [...nodes].sort((a, b) => angleOf(a.center) - angleOf(b.center) || a.id.localeCompare(b.id));
  const i = sorted.findIndex((n) => n.id === id);
  return sorted[(i + step + sorted.length) % sorted.length]?.id;
}

/** Group key a node is tagged with in Radial (the container it belongs to), if any. */
export function radialGroupOf(node: GraphNode, byId: Map<string, GraphNode>): string | undefined {
  if (node.kind === 'server') return node.data.groupKey;
  if (node.kind === 'resource') {
    const parent = byId.get(node.parentId);
    return parent?.kind === 'server' ? parent.data.groupKey : undefined;
  }
  return undefined;
}

export { UNGROUPED };
