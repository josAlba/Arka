/**
 * "Convergente" layout (SDD §14.3): ELK `layered`, left → right. Servers in the
 * first column, their resources in the middle and every line converging on
 * "Este Mac", which is then anchored on the right and centred vertically.
 */
import type { ELK as ElkApi, ElkNode } from 'elkjs/lib/elk-api';
import { ADD_ID, EMPTY_GROUP_BODY, GROUP_PADDING, MAC_ID, NODE_SIZE, nodeSize, type Graph, type GraphNode } from './graph';

export interface XY {
  x: number;
  y: number;
}

export type Positions = Map<string, XY>;

export interface Size {
  width: number;
  height: number;
}

/** Positions of every node, and the size of the group containers (they wrap their members). */
export interface Layout {
  positions: Positions;
  sizes: Map<string, Size>;
}

// ELK is ~1.4 MB: loaded on demand, in its own chunk, the first time we lay out.
let elkPromise: Promise<ElkApi> | null = null;
function getElk(): Promise<ElkApi> {
  elkPromise ??= import('elkjs/lib/elk.bundled.js').then(({ default: ELK }) => new ELK());
  return elkPromise;
}

const LAYOUT_OPTIONS: Record<string, string> = {
  'elk.algorithm': 'layered',
  'elk.direction': 'RIGHT',
  'elk.edgeRouting': 'SPLINES',
  'elk.layered.spacing.nodeNodeBetweenLayers': '36',
  'elk.spacing.nodeNode': '22',
  'elk.spacing.edgeNode': '24',
  'elk.layered.spacing.edgeNodeBetweenLayers': '24',
  'elk.layered.considerModelOrder.strategy': 'NODES_AND_EDGES',
  'elk.layered.crossingMinimization.forceNodeModelOrder': 'true',
  'elk.layered.nodePlacement.strategy': 'BRANDES_KOEPF',
  'elk.layered.nodePlacement.bk.fixedAlignment': 'BALANCED',
  'elk.layered.layering.strategy': 'LONGEST_PATH_SOURCE',
};

/** Horizontal gap between the right-most column and the Mac. */
export const MAC_GAP = 225;
const ADD_GAP = 22;

/** Vertical gap between two group containers. */
export const GROUP_GAP = 24;
/** A container is at least this wide (room for its header). */
const GROUP_MIN_WIDTH = 648;

/** Gap between the Mac and the fourth column, and between two destinations. */
export const DEST_GAP = 160;
const DEST_SPACING = 18;

const isFourth = (n: GraphNode) => n.kind === 'destination' || n.kind === 'ghost';

export async function computeLayout(graph: Graph): Promise<Layout> {
  // The fourth column is placed after the Mac: ELK never sees it.
  const core: Graph = {
    ...graph,
    nodes: graph.nodes.filter((n) => !isFourth(n)),
    edges: graph.edges.filter((e) => e.kind !== 'delivery'),
  };
  const layout = core.grouped ? await computeGroupedLayout(core) : { positions: await computeFlatLayout(core), sizes: new Map<string, Size>() };
  placeDestinations(graph, layout.positions);
  return layout;
}

/** Destinations right of the Mac, stacked and centred on it (SDD §14.3). */
export function placeDestinations(graph: Graph, positions: Positions): void {
  const fourth = graph.nodes.filter(isFourth);
  const mac = positions.get(MAC_ID);
  if (fourth.length === 0 || !mac) return;
  const heights = fourth.map((n) => nodeSize(n).height);
  const total = heights.reduce((s, h) => s + h, 0) + DEST_SPACING * (fourth.length - 1);
  let y = mac.y + NODE_SIZE.mac.height / 2 - total / 2;
  const x = mac.x + NODE_SIZE.mac.width + DEST_GAP;
  fourth.forEach((n, i) => {
    positions.set(n.id, { x, y });
    y += (heights[i] ?? 0) + DEST_SPACING;
  });
}

async function computeFlatLayout(graph: Graph): Promise<Positions> {
  const layoutNodes = graph.nodes.filter((n) => n.id !== ADD_ID);
  const root: ElkNode = {
    id: 'root',
    layoutOptions: LAYOUT_OPTIONS,
    children: layoutNodes.map((n): ElkNode => {
      const size = nodeSize(n);
      return {
        id: n.id,
        width: size.width,
        height: size.height,
        layoutOptions:
          n.kind === 'mac'
            ? { 'elk.layered.layering.layerConstraint': 'LAST' }
            : n.kind === 'server'
              ? { 'elk.layered.layering.layerConstraint': 'FIRST' }
              : undefined,
      };
    }),
    edges: graph.edges.map((e) => ({ id: e.id, sources: [e.source], targets: [e.target] })),
  };
  const elk = await getElk();
  const result = await elk.layout(root);
  const positions: Positions = new Map();
  for (const child of result.children ?? []) positions.set(child.id, { x: child.x ?? 0, y: child.y ?? 0 });
  return anchor(graph, positions);
}

/**
 * With groups: ELK compound nodes (group → servers → resources). Each container is laid out
 * left → right like the flat schematic; the containers stack in the servers column, in
 * their order, with the same width; the Mac is then anchored on the right.
 */
async function computeGroupedLayout(graph: Graph): Promise<Layout> {
  const byId = new Map(graph.nodes.map((n) => [n.id, n]));
  const containers = graph.nodes.filter((n) => n.kind === 'group' || n.kind === 'folded');
  const leaf = (n: GraphNode): ElkNode => {
    const size = nodeSize(n);
    return {
      id: n.id,
      width: size.width,
      height: size.height,
      layoutOptions: n.kind === 'server' ? { 'elk.layered.layering.layerConstraint': 'FIRST' } : undefined,
    };
  };
  const padding = `[top=${GROUP_PADDING.top},left=${GROUP_PADDING.left},bottom=${GROUP_PADDING.bottom},right=${GROUP_PADDING.right}]`;
  const children = containers.map((c): ElkNode => {
    if (c.kind === 'folded') return leaf(c);
    const members = c.data.memberIds.map((id) => byId.get(id)).filter((n): n is GraphNode => n !== undefined);
    if (members.length === 0) {
      return {
        id: c.id,
        width: GROUP_PADDING.left + NODE_SIZE.server.width + GROUP_PADDING.right,
        height: GROUP_PADDING.top + EMPTY_GROUP_BODY + GROUP_PADDING.bottom,
      };
    }
    const ids = new Set(c.data.memberIds);
    return {
      id: c.id,
      // One layering for the whole group: servers keep their order (no component packing).
      layoutOptions: { ...LAYOUT_OPTIONS, 'elk.padding': padding, 'elk.separateConnectedComponents': 'false' },
      children: members.map(leaf),
      edges: graph.edges
        .filter((e) => ids.has(e.source) && ids.has(e.target))
        .map((e) => ({ id: e.id, sources: [e.source], targets: [e.target] })),
    };
  });
  const elk = await getElk();
  const result = await elk.layout({
    id: 'root',
    layoutOptions: { ...LAYOUT_OPTIONS, 'elk.spacing.nodeNode': String(GROUP_GAP) },
    children,
  });

  // Members relative to their container; containers stacked in order.
  const positions: Positions = new Map();
  const sizes = new Map<string, Size>();
  let y = 0;
  for (const c of containers) {
    const laid = result.children?.find((n) => n.id === c.id);
    let height = laid?.height ?? nodeSize(c).height;
    // A merged server spans both columns. Reserve its entire row before
    // aligning the next branch, otherwise ELK can put a resource behind it.
    if (c.kind === 'group' && c.data.memberIds.length) {
      const members = c.data.memberIds.map(id => byId.get(id)).filter((n): n is GraphNode => !!n);
      const order = new Map(laid?.children?.map(child => [child.id, child.y ?? 0]));
      const resourceX = GROUP_PADDING.left + NODE_SIZE.merged.width - NODE_SIZE.resource.width;
      const gap = Number(LAYOUT_OPTIONS['elk.spacing.nodeNode']);
      let top = GROUP_PADDING.top;
      for (const server of members) {
        if (server.kind !== 'server') continue;
        const resources = members.filter(n => n.parentId === server.id)
          .sort((a, b) => (order.get(a.id) ?? 0) - (order.get(b.id) ?? 0));
        const step = NODE_SIZE.resource.height + gap;
        const branch = Math.max(nodeSize(server).height, resources.length * step - gap);
        positions.set(server.id, { x: GROUP_PADDING.left, y: y + top + (branch - nodeSize(server).height) / 2 });
        resources.forEach((resource, index) => {
          positions.set(resource.id, { x: resourceX, y: y + top + index * step });
        });
        top += branch + gap;
      }
      height = top - gap + GROUP_PADDING.bottom;
    }
    positions.set(c.id, { x: 0, y });
    sizes.set(c.id, { width: laid?.width ?? nodeSize(c).width, height });
    y += height + GROUP_GAP;
  }

  // Same width for every container: the widest content (or room for the header).
  let width = GROUP_MIN_WIDTH;
  for (const c of containers) {
    if (c.kind !== 'group') continue;
    for (const id of c.data.memberIds) {
      const node = byId.get(id);
      const p = positions.get(id);
      if (node && p) width = Math.max(width, p.x + nodeSize(node).width + GROUP_PADDING.right);
    }
  }
  // Folded groups too: their line leaves from the edge of the column, clear of the others.
  for (const c of containers) {
    const size = sizes.get(c.id);
    if (size) sizes.set(c.id, { width, height: size.height });
  }

  // Mac on the right, vertically centred; "+" under the last container.
  const bottom = y - GROUP_GAP;
  const mac = graph.nodes.find((n) => n.id === MAC_ID);
  if (mac) {
    const s = nodeSize(mac);
    positions.set(MAC_ID, containers.length === 0 ? { x: 0, y: 0 } : { x: width + MAC_GAP, y: bottom / 2 - s.height / 2 });
  }
  if (graph.nodes.some((n) => n.id === ADD_ID)) positions.set(ADD_ID, { x: 0, y: Math.max(0, bottom) + ADD_GAP });
  return { positions, sizes };
}

/** Which container (by node id) contains a point, if any. */
export function containerAt(
  point: XY,
  layout: { positions: Positions; sizes: Map<string, Size> },
  candidates: readonly string[],
): string | null {
  for (const id of candidates) {
    const p = layout.positions.get(id);
    const s = layout.sizes.get(id);
    if (p && s && point.x >= p.x && point.x <= p.x + s.width && point.y >= p.y && point.y <= p.y + s.height) return id;
  }
  return null;
}

/** Left-aligns each column (ELK centres nodes of different widths inside a layer). */
function alignColumns(graph: Graph, positions: Positions): void {
  for (const kind of ['server', 'resource'] as const) {
    const ids = graph.nodes.filter((n) => n.kind === kind).map((n) => n.id);
    const xs = ids.map((id) => positions.get(id)?.x).filter((x): x is number => x !== undefined);
    if (xs.length === 0) continue;
    const left = Math.min(...xs);
    for (const id of ids) {
      const p = positions.get(id);
      if (p) positions.set(id, { x: left, y: p.y });
    }
  }
}

/** Mac on the right, vertically centred; "+" under the server column. */
export function anchor(graph: Graph, positions: Positions): Positions {
  const out: Positions = new Map(positions);
  alignColumns(graph, out);
  let minX = Infinity;
  let maxRight = -Infinity;
  let minY = Infinity;
  let maxBottom = -Infinity;
  let serverBottom = -Infinity;
  let serverLeft = Infinity;
  for (const node of graph.nodes) {
    if (node.id === MAC_ID || node.id === ADD_ID) continue;
    const p = out.get(node.id);
    if (!p) continue;
    const s = nodeSize(node);
    minX = Math.min(minX, p.x);
    maxRight = Math.max(maxRight, p.x + s.width);
    minY = Math.min(minY, p.y);
    maxBottom = Math.max(maxBottom, p.y + s.height);
    if (node.kind === 'server') {
      serverBottom = Math.max(serverBottom, p.y + s.height);
      serverLeft = Math.min(serverLeft, p.x);
    }
  }
  const mac = graph.nodes.find((n) => n.id === MAC_ID);
  if (mac) {
    const s = nodeSize(mac);
    if (!Number.isFinite(maxRight)) {
      out.set(MAC_ID, { x: 0, y: 0 });
    } else {
      const centerY = (minY + maxBottom) / 2;
      out.set(MAC_ID, { x: maxRight + MAC_GAP, y: centerY - s.height / 2 });
    }
  }
  if (graph.nodes.some((n) => n.id === ADD_ID) && Number.isFinite(serverBottom)) {
    out.set(ADD_ID, { x: serverLeft, y: serverBottom + ADD_GAP });
  }
  return out;
}
