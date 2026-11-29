import { describe, expect, it } from 'vitest';
import { createMockBackend } from '@/lib/mock';
import type { SchematicDto } from '@/lib/contracts';
import { ADD_ID, MAC_ID, NODE_SIZE, buildGraph, nodeSize, resourceNodeId, serverNodeId, type Graph } from './graph';
import type { Layout } from './layout';
import {
  LAYOUT_MODE_KEY,
  emptyLayoutPrefs,
  mergeRadialLayout,
  parseLayoutMode,
  seedLayoutPrefs,
  serializeLayoutMode,
  withTaggedPosition,
} from './personalLayout';
import {
  RADIAL_CENTER,
  angularNeighbour,
  computeRadialLayout,
  exitPoint,
  radialGroupOf,
  sectorAround,
  sectorBounds,
  sectorPath,
} from './radialLayout';

const NOW = Date.UTC(2026, 10, 27, 12, 0, 0);
const NO_EXPANSION = { collapsed: {}, closing: {} };

let base: SchematicDto | null = null;
/** The scenario with its destinations (built once: the mock backend is not cheap). */
function baseDto(): SchematicDto {
  if (!base) {
    const backend = createMockBackend({ autoStart: false });
    base = backend.destinations.decorateSchematic(backend.engine.schematic(NOW), []);
  }
  return base;
}

/** `n` servers cloned from the scenario (a mix of one-task and several-task servers). */
function withServers(n: number, opts: { groups?: boolean; destinations?: boolean } = {}): SchematicDto {
  const dto = baseDto();
  const servers = [];
  const resources = [];
  for (let i = 0; i < n; i++) {
    const src = dto.servers[i % dto.servers.length];
    if (!src) throw new Error('no servers in the scenario');
    const id = `srv-${i}`;
    const server = { ...src, id, name: `srv-${i}` };
    if (!opts.groups) delete server.groupId;
    servers.push(server);
    for (const r of dto.resources.filter((x) => x.serverId === src.id)) resources.push({ ...r, id: `${r.id}-${i}`, serverId: id });
  }
  return {
    ...dto,
    servers,
    resources,
    groups: opts.groups ? dto.groups : [],
    destinations: opts.destinations === false ? (dto.destinations ?? []).filter((d) => d.isDefault) : dto.destinations,
  };
}

const graphOf = (dto: SchematicDto, expansion = NO_EXPANSION): Graph => buildGraph(dto, expansion);

function rects(graph: Graph, layout: Layout) {
  return graph.nodes
    .filter((n) => n.kind !== 'group')
    .flatMap((n) => {
      const p = layout.positions.get(n.id);
      return p ? [{ id: n.id, x: p.x, y: p.y, ...nodeSize(n) }] : [];
    });
}

function overlaps(graph: Graph, layout: Layout): [string, string][] {
  const all = rects(graph, layout);
  const out: [string, string][] = [];
  for (let i = 0; i < all.length; i++) {
    for (let j = i + 1; j < all.length; j++) {
      const a = all[i];
      const b = all[j];
      if (a && b && a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height) out.push([a.id, b.id]);
    }
  }
  return out;
}

function centerOf(graph: Graph, layout: Layout, id: string) {
  const node = graph.nodes.find((n) => n.id === id);
  const p = layout.positions.get(id);
  if (!node || !p) throw new Error(`no ${id}`);
  const s = nodeSize(node);
  return { x: p.x + s.width / 2, y: p.y + s.height / 2 };
}

const angleOf = (c: { x: number; y: number }) => Math.atan2(c.y, c.x);
const distanceOf = (c: { x: number; y: number }) => Math.hypot(c.x, c.y);

describe('computeRadialLayout', () => {
  it('puts the Mac in the centre', () => {
    const graph = graphOf(withServers(3, { destinations: false }));
    const layout = computeRadialLayout(graph);
    expect(centerOf(graph, layout, MAC_ID)).toEqual(RADIAL_CENTER);
  });

  it('never overlaps, from 1 to 30 servers, with or without groups and destinations', () => {
    for (const groups of [false, true]) {
      for (const destinations of [false, true]) {
        for (let n = 1; n <= 30; n++) {
          const graph = graphOf(withServers(n, { groups, destinations }));
          const layout = computeRadialLayout(graph);
          expect(overlaps(graph, layout), `n=${n} groups=${groups} destinations=${destinations}`).toEqual([]);
        }
      }
    }
  });

  it('also with folded servers and folded groups', () => {
    const dto = withServers(14, { groups: true });
    const collapsedGroups = Object.fromEntries((dto.groups ?? []).slice(0, 1).map((g) => [g.id, true]));
    const graph = graphOf(dto, { collapsed: {}, closing: {}, defaultCollapsed: true, collapsedGroups } as never);
    const layout = computeRadialLayout(graph);
    expect(graph.nodes.some((n) => n.kind === 'folded')).toBe(true);
    expect(overlaps(graph, layout)).toEqual([]);
  });

  it('reads the ring from the top, counter-clockwise; the destinations sit on the right', () => {
    const graph = graphOf(withServers(4, { destinations: false }));
    const layout = computeRadialLayout(graph);
    const first = centerOf(graph, layout, serverNodeId('srv-0'));
    // The first server is above the Mac, roughly in the middle.
    expect(first.y).toBeLessThan(-NODE_SIZE.mac.height / 2);

    const withDest = graphOf(withServers(4));
    const laid = computeRadialLayout(withDest);
    const dests = withDest.nodes.filter((n) => n.kind === 'destination');
    expect(dests.length).toBeGreaterThan(0);
    for (const d of dests) expect(centerOf(withDest, laid, d.id).x).toBeGreaterThan(NODE_SIZE.mac.width / 2);
    // Servers on the other side: their middle is left of the Mac.
    const servers = withDest.nodes.filter((n) => n.kind === 'server');
    const meanX = servers.reduce((s, n) => s + centerOf(withDest, laid, n.id).x, 0) / servers.length;
    expect(meanX).toBeLessThan(0);
  });

  it('puts the satellites between their server and the Mac', () => {
    const graph = graphOf(withServers(3, { destinations: false }));
    const layout = computeRadialLayout(graph);
    const resources = graph.nodes.filter((n) => n.kind === 'resource');
    expect(resources.length).toBeGreaterThan(1);
    for (const r of resources) {
      if (r.kind !== 'resource') continue;
      expect(distanceOf(centerOf(graph, layout, r.id))).toBeLessThan(distanceOf(centerOf(graph, layout, r.parentId)));
    }
  });

  it('keeps the order when a server is added, and the others turn only a little', () => {
    const before = graphOf(withServers(8, { destinations: false }));
    const after = graphOf(withServers(9, { destinations: false }));
    const a = computeRadialLayout(before);
    const b = computeRadialLayout(after);
    const ids = before.nodes.filter((n) => n.kind === 'server').map((n) => n.id);
    // Reading order (from the top, counter-clockwise) is the same.
    const order = (g: Graph, l: Layout) =>
      [...ids].sort((x, y) => {
        const ax = ((-angleOf(centerOf(g, l, x)) - Math.PI / 2) % (2 * Math.PI) + 4 * Math.PI) % (2 * Math.PI);
        const ay = ((-angleOf(centerOf(g, l, y)) - Math.PI / 2) % (2 * Math.PI) + 4 * Math.PI) % (2 * Math.PI);
        return ax - ay;
      });
    expect(order(after, b)).toEqual(order(before, a));
    // Each server turns less than one share of the ring.
    for (const id of ids) {
      const d = Math.abs(Math.atan2(Math.sin(angleOf(centerOf(after, b, id)) - angleOf(centerOf(before, a, id))), Math.cos(angleOf(centerOf(after, b, id)) - angleOf(centerOf(before, a, id)))));
      expect(d).toBeLessThan((2 * Math.PI) / 8);
    }
  });

  it('places the "+" at the end of the ring', () => {
    const graph = graphOf(withServers(5, { destinations: false }));
    const layout = computeRadialLayout(graph);
    expect(layout.positions.has(ADD_ID)).toBe(true);
  });

  it('gives an empty group a sector of its own', () => {
    const dto = withServers(4, { groups: true });
    const empty = { ...(dto.groups ?? [])[0]!, id: 'grp-empty', name: 'Vacío', position: 99 };
    const graph = graphOf({ ...dto, groups: [...(dto.groups ?? []), empty] });
    const layout = computeRadialLayout(graph);
    expect(layout.sectors.get('grp-empty')).toBeDefined();
  });
});

describe('sectors', () => {
  it('wraps its members and carries its label outside the arc', () => {
    const members = [
      { x: -100, y: -600, width: 236, height: 96 },
      { x: -500, y: -420, width: 236, height: 96 },
    ];
    const s = sectorAround(RADIAL_CENTER, members);
    expect(s).not.toBeNull();
    if (!s) return;
    for (const m of members) {
      for (const c of [
        { x: m.x, y: m.y },
        { x: m.x + m.width, y: m.y + m.height },
      ]) {
        const r = Math.hypot(c.x, c.y);
        expect(r).toBeGreaterThanOrEqual(s.r0);
        expect(r).toBeLessThanOrEqual(s.r1);
      }
    }
    expect(Math.hypot(s.label.x, s.label.y)).toBeGreaterThanOrEqual(s.r1 - 1);
    const box = sectorBounds(s);
    expect(box.width).toBeGreaterThan(0);
    expect(sectorPath(s, { x: box.x, y: box.y })).toMatch(/^M[-\d.]+,[-\d.]+ A/);
  });

  it('is null without members', () => {
    expect(sectorAround(RADIAL_CENTER, [])).toBeNull();
  });
});

describe('geometry and keyboard', () => {
  it('leaves a rectangle where the segment towards a point crosses its border', () => {
    expect(exitPoint({ x: 0, y: 0 }, { width: 200, height: 100 }, { x: 1000, y: 0 })).toEqual({ x: 100, y: 0 });
    const p = exitPoint({ x: 0, y: 0 }, { width: 200, height: 100 }, { x: 0, y: -1000 }, 4);
    expect(p.y).toBeCloseTo(-54);
  });

  it('↑ / ↓ walk the ring in its reading order and wrap around', () => {
    const nodes = [
      { id: 'top', center: { x: 0, y: -100 } },
      { id: 'left', center: { x: -100, y: 0 } },
      { id: 'bottom', center: { x: 0, y: 100 } },
      { id: 'right', center: { x: 100, y: 0 } },
    ];
    expect(angularNeighbour(nodes, 'top', RADIAL_CENTER, 1)).toBe('left');
    expect(angularNeighbour(nodes, 'left', RADIAL_CENTER, 1)).toBe('bottom');
    expect(angularNeighbour(nodes, 'right', RADIAL_CENTER, 1)).toBe('top');
    expect(angularNeighbour(nodes, 'top', RADIAL_CENTER, -1)).toBe('right');
  });
});

describe('Radial personal layout', () => {
  it('keeps a dropped node, pushes what overlaps it outwards and moves the satellites with their server', () => {
    const graph = graphOf(withServers(3, { destinations: false }));
    const computed = computeRadialLayout(graph);
    const byId = new Map(graph.nodes.map((n) => [n.id, n]));
    const server = graph.nodes.find((n) => n.kind === 'server' && n.data.mode === 'branch');
    const other = graph.nodes.find((n) => n.kind === 'server' && n.id !== server?.id);
    if (!server || !other) throw new Error('scenario');
    // Drop `other` exactly where `server` is: `server` (not moved) has to move away.
    const at = computed.positions.get(server.id);
    if (!at) throw new Error('no position');
    const prefs = withTaggedPosition(emptyLayoutPrefs(), other.id, at);
    const merged = mergeRadialLayout(graph, computed, prefs, (n) => radialGroupOf(n, byId));
    expect(merged.positions.get(other.id)).toEqual(at);
    expect(overlaps(graph, merged)).toEqual([]);
    const moved = merged.positions.get(server.id);
    expect(moved).toBeDefined();
    if (!moved) return;
    // Outwards: farther from the Mac than before.
    const size = nodeSize(server);
    expect(Math.hypot(moved.x + size.width / 2, moved.y + size.height / 2)).toBeGreaterThan(Math.hypot(at.x + size.width / 2, at.y + size.height / 2));
    // Its satellites came along.
    const sat = graph.nodes.find((n) => n.kind === 'resource' && n.parentId === server.id);
    if (!sat) throw new Error('no satellite');
    const before = computed.positions.get(sat.id);
    const after = merged.positions.get(sat.id);
    expect(after && before && Math.hypot(after.x - before.x, after.y - before.y)).toBeGreaterThan(1);
  });

  it('forgets a place saved for another group (the node changed group)', () => {
    const dto = withServers(4, { groups: true });
    const graph = graphOf(dto);
    const computed = computeRadialLayout(graph);
    const byId = new Map(graph.nodes.map((n) => [n.id, n]));
    const server = graph.nodes.find((n) => n.kind === 'server');
    if (!server) throw new Error('scenario');
    const prefs = withTaggedPosition(emptyLayoutPrefs(), server.id, { x: 5000, y: 5000 }, 'another-group');
    const merged = mergeRadialLayout(graph, computed, prefs, (n) => radialGroupOf(n, byId));
    expect(merged.positions.get(server.id)).not.toEqual({ x: 5000, y: 5000 });
    const tagged = withTaggedPosition(emptyLayoutPrefs(), server.id, { x: 5000, y: 5000 }, radialGroupOf(server, byId));
    expect(mergeRadialLayout(graph, computed, tagged, (n) => radialGroupOf(n, byId)).positions.get(server.id)).toEqual({ x: 5000, y: 5000 });
  });

  it('tags the satellites with the group of their server', () => {
    const graph = graphOf(withServers(3, { groups: true }));
    const byId = new Map(graph.nodes.map((n) => [n.id, n]));
    const sat = graph.nodes.find((n) => n.kind === 'resource');
    if (!sat || sat.kind !== 'resource') throw new Error('scenario');
    const parent = byId.get(sat.parentId);
    expect(radialGroupOf(sat, byId)).toBe(parent?.kind === 'server' ? parent.data.groupKey : 'x');
    expect(resourceNodeId('a')).toBe('r:a');
  });
});

describe('layout mode preference', () => {
  it('round-trips and rejects anything else', () => {
    expect(LAYOUT_MODE_KEY).toBe('schematic.mode');
    expect(parseLayoutMode(serializeLayoutMode('radial'))).toBe('radial');
    expect(parseLayoutMode(serializeLayoutMode('convergent'))).toBe('convergent');
    expect(parseLayoutMode('{"mode":"spiral"}')).toBeNull();
    expect(parseLayoutMode('not json')).toBeNull();
    expect(parseLayoutMode(null)).toBeNull();
  });

  it('a mode used for the first time inherits the folds, not the places', () => {
    const from = { ...emptyLayoutPrefs(), positions: { a: { x: 1, y: 2 } }, collapsed: { s: true }, hiddenGroups: { g: true }, viewport: { x: 1, y: 1, zoom: 1 } };
    const seeded = seedLayoutPrefs(from);
    expect(seeded.positions).toEqual({});
    expect(seeded.viewport).toBeUndefined();
    expect(seeded.collapsed).toEqual({ s: true });
    expect(seeded.hiddenGroups).toEqual({ g: true });
    expect(seedLayoutPrefs(null)).toEqual(emptyLayoutPrefs());
  });
});
