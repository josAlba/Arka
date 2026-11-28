import { describe, expect, it } from 'vitest';
import { createMockBackend } from '@/lib/mock';
import { UNGROUPED, type SchematicDto } from '@/lib/contracts';
import { ADD_ID, GROUP_PADDING, MAC_ID, buildGraph, destinationNodeId, groupNodeId, nodeSize, type Graph } from './graph';
import { computeLayout, type Layout, type XY } from './layout';
import {
  LEGACY_KEYS,
  PUSH_GAP,
  customizedGroups,
  emptyLayoutPrefs,
  isCustomized,
  knownLayoutIds,
  layoutPrefsKey,
  legacyLayoutPrefs,
  mergeLayout,
  parseLayoutPrefs,
  pruneLayoutPrefs,
  resetGroup,
  resetPositions,
  resetViewport,
  serializeLayoutPrefs,
  withGroupPosition,
  withPosition,
  type LayoutPrefs,
} from './personalLayout';

const NO_EXPANSION = { collapsed: {}, closing: {} };
// A fixed instant: nothing here depends on today's date or the time of day.
const NOW = Date.UTC(2026, 10, 27, 12, 0, 0);

function groupedDto(): SchematicDto {
  return createMockBackend({ autoStart: false }).engine.schematic(NOW);
}

function flatDto(): SchematicDto {
  const dto = groupedDto();
  const servers = dto.servers.map((s) => {
    const copy = { ...s };
    delete copy.groupId;
    return copy;
  });
  return { ...dto, groups: [], servers };
}

async function laidOut(dto: SchematicDto): Promise<{ graph: Graph; computed: Layout }> {
  const graph = buildGraph(dto, NO_EXPANSION);
  return { graph, computed: await computeLayout(graph) };
}

function rectOf(graph: Graph, layout: Layout, id: string) {
  const node = graph.nodes.find((n) => n.id === id);
  const p = layout.positions.get(id);
  if (!node || !p) throw new Error(`no ${id}`);
  const s = node.kind === 'group' || node.kind === 'folded' ? (layout.sizes.get(id) ?? nodeSize(node)) : nodeSize(node);
  return { x: p.x, y: p.y, width: s.width, height: s.height };
}

/** Top-level nodes (containers and free nodes) or the members of one container never overlap. */
function overlapping(graph: Graph, layout: Layout, ids: string[]): [string, string][] {
  const out: [string, string][] = [];
  for (let i = 0; i < ids.length; i++) {
    for (let j = i + 1; j < ids.length; j++) {
      const a = rectOf(graph, layout, ids[i] ?? '');
      const b = rectOf(graph, layout, ids[j] ?? '');
      if (a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height) out.push([ids[i] ?? '', ids[j] ?? '']);
    }
  }
  return out;
}

function sizeOfId(graph: Graph, id: string) {
  const node = graph.nodes.find((n) => n.id === id);
  if (!node) throw new Error(`no ${id}`);
  return nodeSize(node);
}

const topLevel = (graph: Graph) => {
  const members = new Set(graph.nodes.flatMap((n) => (n.kind === 'group' ? n.data.memberIds : [])));
  return graph.nodes.filter((n) => !members.has(n.id) && n.id !== ADD_ID).map((n) => n.id);
};

describe('stored layout', () => {
  it('round-trips and keeps one document per mode', () => {
    let prefs = withPosition(emptyLayoutPrefs(), 's:a', { x: 10.04, y: -20 });
    prefs = withPosition(prefs, 'r:b', { x: 400, y: 300 }, { key: 'grp', origin: { x: 100, y: 100 } });
    prefs = withGroupPosition(prefs, 'grp', { x: 5, y: 6 });
    prefs = { ...prefs, collapsed: { a: true }, collapsedGroups: { grp: true }, hiddenGroups: { other: true }, viewport: { x: 1, y: 2, zoom: 0.8 } };
    const back = parseLayoutPrefs(serializeLayoutPrefs(prefs));
    expect(back).toEqual({ ...prefs, positions: { 's:a': { x: 10, y: -20 }, 'r:b': { x: 300, y: 200, group: 'grp' } } });
    expect(layoutPrefsKey('convergent')).toBe('schematic.layout.convergent');
    expect(layoutPrefsKey('radial')).toBe('schematic.layout.radial');
  });

  it('drops broken entries without losing the rest', () => {
    const raw = JSON.stringify({
      version: 1,
      positions: { ok: { x: 1, y: 2 }, nan: { x: 'a', y: 2 }, far: { x: 1e9, y: 0 }, rel: { x: 3, y: 4, group: 'g' } },
      groups: { g: { x: 0, y: 0 }, bad: null },
      collapsed: { a: true, b: 'yes' },
      viewport: { x: 0, y: 0, zoom: 0 },
    });
    const prefs = parseLayoutPrefs(raw);
    expect(prefs?.positions).toEqual({ ok: { x: 1, y: 2 }, rel: { x: 3, y: 4, group: 'g' } });
    expect(prefs?.groups).toEqual({ g: { x: 0, y: 0 } });
    expect(prefs?.collapsed).toEqual({ a: true });
    expect(prefs?.viewport).toBeUndefined();
    expect(parseLayoutPrefs('{nope')).toBeNull();
    expect(parseLayoutPrefs(JSON.stringify({ version: 2 }))).toBeNull();
    expect(parseLayoutPrefs(null)).toBeNull();
  });

  it('a member never sits above the header nor left of the padding', () => {
    const prefs = withPosition(emptyLayoutPrefs(), 's:a', { x: 90, y: 90 }, { key: 'g', origin: { x: 100, y: 100 } });
    expect(prefs.positions['s:a']).toEqual({ x: GROUP_PADDING.left, y: GROUP_PADDING.top, group: 'g' });
  });

  it('customized means something was moved (the framing alone does not count)', () => {
    const framed: LayoutPrefs = { ...emptyLayoutPrefs(), viewport: { x: 0, y: 0, zoom: 1 } };
    expect(isCustomized(framed)).toBe(false);
    const moved = withPosition(emptyLayoutPrefs(), 'mac', { x: 0, y: 0 });
    expect(isCustomized(moved)).toBe(true);
    const inGroup = withGroupPosition(withPosition(emptyLayoutPrefs(), 's:a', { x: 50, y: 90 }, { key: 'g1', origin: { x: 0, y: 0 } }), 'g2', { x: 0, y: 0 });
    expect(customizedGroups(inGroup).sort()).toEqual(['g1', 'g2']);
  });

  it('resets everything, the framing, or one group', () => {
    let prefs: LayoutPrefs = withPosition(emptyLayoutPrefs(), 'mac', { x: 1, y: 1 });
    prefs = withPosition(prefs, 's:a', { x: 50, y: 90 }, { key: 'g1', origin: { x: 0, y: 0 } });
    prefs = withPosition(prefs, 's:b', { x: 50, y: 90 }, { key: 'g2', origin: { x: 0, y: 0 } });
    prefs = withGroupPosition(prefs, 'g1', { x: 9, y: 9 });
    prefs = { ...prefs, viewport: { x: 3, y: 4, zoom: 1.2 }, collapsed: { a: true } };

    const all = resetPositions(prefs);
    expect(isCustomized(all)).toBe(false);
    expect(all.collapsed).toEqual({ a: true });
    expect(all.viewport).toEqual(prefs.viewport);

    expect(resetViewport(prefs).viewport).toBeUndefined();
    expect(resetViewport(prefs).positions).toEqual(prefs.positions);

    const one = resetGroup(prefs, 'g1');
    expect(Object.keys(one.positions).sort()).toEqual(['mac', 's:b']);
    expect(one.groups).toEqual({});
  });

  it('forgets what was deleted', () => {
    const dto = groupedDto();
    let prefs = withPosition(emptyLayoutPrefs(), 's:srv-web-01', { x: 1, y: 1 });
    prefs = withPosition(prefs, 's:gone', { x: 1, y: 1 });
    prefs = withPosition(prefs, MAC_ID, { x: 1, y: 1 });
    prefs = withGroupPosition(withGroupPosition(prefs, 'grp-produccion', { x: 0, y: 0 }), 'grp-gone', { x: 0, y: 0 });
    prefs = { ...prefs, collapsed: { 'srv-web-01': true, gone: true }, hiddenGroups: { 'grp-gone': true, [UNGROUPED]: true } };
    const pruned = pruneLayoutPrefs(prefs, knownLayoutIds(dto));
    expect(Object.keys(pruned.positions).sort()).toEqual([MAC_ID, 's:srv-web-01']);
    expect(pruned.groups).toEqual({ 'grp-produccion': { x: 0, y: 0 } });
    expect(pruned.collapsed).toEqual({ 'srv-web-01': true });
    expect(pruned.hiddenGroups).toEqual({ [UNGROUPED]: true });
  });

  it('imports the browser storage of before 2B-layout once', () => {
    const storage: Record<string, string> = {
      [LEGACY_KEYS.positions]: JSON.stringify({ 's:a': { x: 1, y: 2 }, bad: 3 }),
      [LEGACY_KEYS.collapsedGroups]: JSON.stringify({ 'grp-clientes': true }),
      [LEGACY_KEYS.hiddenGroups]: '{broken',
    };
    const prefs = legacyLayoutPrefs((k) => storage[k] ?? null);
    expect(prefs?.positions).toEqual({ 's:a': { x: 1, y: 2 } });
    expect(prefs?.collapsedGroups).toEqual({ 'grp-clientes': true });
    expect(prefs?.hiddenGroups).toEqual({});
    expect(legacyLayoutPrefs(() => null)).toBeNull();
  });
});

describe('mergeLayout (SDD §14.3 "Disposición personal")', () => {
  it('without saved places (of nodes on screen) it is the automatic layout', async () => {
    const backend = createMockBackend({ autoStart: false });
    const withDestinations = backend.destinations.decorateSchematic(backend.engine.schematic(NOW), []);
    // A place saved for something that is gone changes nothing (nodes set close together stay).
    const stale = withPosition(emptyLayoutPrefs(), 's:gone', { x: 0, y: 0 });
    for (const dto of [groupedDto(), flatDto(), withDestinations]) {
      const { graph, computed } = await laidOut(dto);
      expect(mergeLayout(graph, computed, emptyLayoutPrefs())).toBe(computed);
      const merged = mergeLayout(graph, computed, stale);
      for (const [id, p] of computed.positions) expect(merged.positions.get(id), id).toEqual(p);
      expect(merged.sizes).toEqual(computed.sizes);
    }
  });

  it('flat: a dragged node keeps its place and a node now in the way is pushed, not the saved one', async () => {
    const { graph, computed } = await laidOut(flatDto());
    expect(graph.grouped).toBe(false);
    const api = computed.positions.get('s:srv-api-02');
    const web = computed.positions.get('s:srv-web-01');
    if (!api || !web) throw new Error('fixture');
    // web-01 dropped exactly where api-02 is.
    const prefs = withPosition(emptyLayoutPrefs(), 's:srv-web-01', api);
    const merged = mergeLayout(graph, computed, prefs);
    expect(merged.positions.get('s:srv-web-01')).toEqual(api);
    const pushed = merged.positions.get('s:srv-api-02');
    expect(pushed?.x).toBe(api.x);
    expect(pushed?.y).toBeGreaterThanOrEqual(api.y + sizeOfId(graph, 's:srv-web-01').height + PUSH_GAP);
    expect(overlapping(graph, merged, topLevel(graph))).toEqual([]);
  });

  it('flat: a resource follows its server when the server is pushed', async () => {
    const { graph, computed } = await laidOut(flatDto());
    const web = computed.positions.get('s:srv-web-01');
    const shop = computed.positions.get('r:plan-shop');
    if (!web || !shop) throw new Error('fixture');
    // The Mac dropped on web-01: web-01 is pushed down and its resources come along.
    const prefs = withPosition(emptyLayoutPrefs(), MAC_ID, { x: web.x, y: web.y });
    const merged = mergeLayout(graph, computed, prefs);
    const webNow = merged.positions.get('s:srv-web-01');
    const shopNow = merged.positions.get('r:plan-shop');
    expect(webNow && webNow.y > web.y).toBe(true);
    expect(shopNow && webNow && shopNow.y - webNow.y).toBeCloseTo(shop.y - web.y, 5);
    expect(overlapping(graph, merged, topLevel(graph))).toEqual([]);
  });

  it('grouped: a member keeps its place relative to its container, which grows around it', async () => {
    const { graph, computed } = await laidOut(groupedDto());
    expect(graph.grouped).toBe(true);
    const container = groupNodeId('grp-produccion');
    const origin = computed.positions.get(container);
    const size = computed.sizes.get(container);
    if (!origin || !size) throw new Error('fixture');
    const at: XY = { x: origin.x + size.width + 200, y: origin.y + 80 };
    const prefs = withPosition(emptyLayoutPrefs(), 's:srv-web-01', at, { key: 'grp-produccion', origin });
    const merged = mergeLayout(graph, computed, prefs);
    expect(merged.positions.get('s:srv-web-01')).toEqual(at);
    const grown = merged.sizes.get(container);
    expect(grown?.width).toBe(at.x - origin.x + sizeOfId(graph, 's:srv-web-01').width + GROUP_PADDING.right);
    // Moving the container moves its member with it (relative position).
    const moved = withGroupPosition(prefs, 'grp-produccion', { x: origin.x - 300, y: origin.y + 1000 });
    const merged2 = mergeLayout(graph, computed, moved);
    expect(merged2.positions.get(container)).toEqual({ x: origin.x - 300, y: origin.y + 1000 });
    expect(merged2.positions.get('s:srv-web-01')).toEqual({ x: at.x - 300, y: at.y + 1000 });
    // Nothing overlaps at the top level (the next containers were pushed as needed).
    expect(overlapping(graph, merged, topLevel(graph))).toEqual([]);
    expect(overlapping(graph, merged2, topLevel(graph))).toEqual([]);
  });

  it('grouped: members never overlap inside their container', async () => {
    const { graph, computed } = await laidOut(groupedDto());
    const container = graph.nodes.find((n) => n.id === groupNodeId('grp-produccion'));
    const origin = computed.positions.get(groupNodeId('grp-produccion'));
    const other = computed.positions.get('s:srv-api-02');
    if (container?.kind !== 'group' || !origin || !other) throw new Error('fixture');
    // web-01 dropped on top of api-02 (same group): api-02 makes room.
    const prefs = withPosition(emptyLayoutPrefs(), 's:srv-web-01', other, { key: 'grp-produccion', origin });
    const merged = mergeLayout(graph, computed, prefs);
    expect(merged.positions.get('s:srv-web-01')).toEqual(other);
    expect(overlapping(graph, merged, container.data.memberIds)).toEqual([]);
  });

  it('a saved position that no longer applies falls back to the automatic one', async () => {
    const { graph, computed } = await laidOut(groupedDto());
    // web-01 was placed while it was in another group (or before the groups existed).
    let prefs = withPosition(emptyLayoutPrefs(), 's:srv-web-01', { x: 5000, y: 5000 }, { key: 'grp-clientes', origin: { x: 0, y: 0 } });
    prefs = withPosition(prefs, 's:srv-api-02', { x: 7000, y: 7000 });
    const merged = mergeLayout(graph, computed, prefs);
    expect(merged.positions.get('s:srv-web-01')).toEqual(computed.positions.get('s:srv-web-01'));
    expect(merged.positions.get('s:srv-api-02')).toEqual(computed.positions.get('s:srv-api-02'));
  });

  it('a new node does not move the saved ones', async () => {
    const dto = groupedDto();
    const before = await laidOut(dto);
    const mac = before.computed.positions.get(MAC_ID);
    const origin = before.computed.positions.get(groupNodeId('grp-produccion'));
    if (!mac || !origin) throw new Error('fixture');
    let prefs = withPosition(emptyLayoutPrefs(), MAC_ID, { x: mac.x + 40, y: mac.y - 30 });
    prefs = withPosition(prefs, 's:srv-web-01', { x: origin.x + 30, y: origin.y + 200 }, { key: 'grp-produccion', origin });
    prefs = withGroupPosition(prefs, 'grp-produccion', origin);
    const merged = mergeLayout(before.graph, before.computed, prefs);

    // A new server joins Producción and a new task appears: ELK lays everything out again.
    const server = dto.servers.find((s) => s.id === 'srv-web-01');
    if (!server) throw new Error('fixture');
    const added: SchematicDto = { ...dto, servers: [...dto.servers, { ...server, id: 'srv-new', name: 'nuevo' }] };
    const after = await laidOut(added);
    const merged2 = mergeLayout(after.graph, after.computed, prefs);
    for (const id of [MAC_ID, 's:srv-web-01', groupNodeId('grp-produccion')]) {
      expect(merged2.positions.get(id), id).toEqual(merged.positions.get(id));
    }
    expect(merged2.positions.has('s:srv-new')).toBe(true);
    const container = after.graph.nodes.find((n) => n.id === groupNodeId('grp-produccion'));
    if (container?.kind !== 'group') throw new Error('fixture');
    expect(overlapping(after.graph, merged2, container.data.memberIds)).toEqual([]);
    expect(overlapping(after.graph, merged2, topLevel(after.graph))).toEqual([]);
  });

  it('a deleted node frees its place', async () => {
    const dto = flatDto();
    const { graph } = await laidOut(dto);
    const prefs = withPosition(emptyLayoutPrefs(), 's:srv-api-02', { x: 1, y: 1 });
    const without = { ...dto, servers: dto.servers.filter((s) => s.id !== 'srv-api-02'), resources: dto.resources.filter((r) => r.serverId !== 'srv-api-02') };
    const after = await laidOut(without);
    const merged = mergeLayout(after.graph, after.computed, prefs);
    expect(merged.positions.has('s:srv-api-02')).toBe(false);
    for (const [id, p] of after.computed.positions) expect(merged.positions.get(id), id).toEqual(p);
    expect(graph.nodes.length).toBeGreaterThan(after.graph.nodes.length);
  });

  it('destinations follow the Mac unless they were placed themselves', async () => {
    const backend = createMockBackend({ autoStart: false });
    const dto = backend.destinations.decorateSchematic(backend.engine.schematic(NOW), []);
    const { graph, computed } = await laidOut(dto);
    const usb = destinationNodeId('dest-usb-azul');
    const nas = destinationNodeId('dest-nas-oficina');
    const mac = computed.positions.get(MAC_ID);
    const usbAt = computed.positions.get(usb);
    const nasAt = computed.positions.get(nas);
    if (!mac || !usbAt || !nasAt) throw new Error('fixture');
    let prefs = withPosition(emptyLayoutPrefs(), MAC_ID, { x: mac.x + 100, y: mac.y + 50 });
    prefs = withPosition(prefs, nas, { x: nasAt.x + 900, y: nasAt.y });
    const merged = mergeLayout(graph, computed, prefs);
    expect(merged.positions.get(usb)).toEqual({ x: usbAt.x + 100, y: usbAt.y + 50 });
    expect(merged.positions.get(nas)).toEqual({ x: nasAt.x + 900, y: nasAt.y });
  });

  it('each mode keeps its own document', () => {
    const convergent = withPosition(emptyLayoutPrefs(), MAC_ID, { x: 1, y: 1 });
    const radial = emptyLayoutPrefs();
    const store = new Map<string, string>([
      [layoutPrefsKey('convergent'), serializeLayoutPrefs(convergent)],
      [layoutPrefsKey('radial'), serializeLayoutPrefs(radial)],
    ]);
    expect(isCustomized(parseLayoutPrefs(store.get(layoutPrefsKey('convergent'))) ?? emptyLayoutPrefs())).toBe(true);
    expect(isCustomized(parseLayoutPrefs(store.get(layoutPrefsKey('radial'))) ?? emptyLayoutPrefs())).toBe(false);
  });
});
