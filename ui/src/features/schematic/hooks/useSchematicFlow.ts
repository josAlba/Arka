/**
 * Read model → graph → ELK layout → spring-tweened positions → React Flow
 * nodes and edges. All the schematic's logic lives here and in model/; the
 * components only render.
 */
import { Position, type Edge, type Node } from '@xyflow/react';
import { useEffect, useMemo, useRef, useState } from 'react';
import type { TFunction } from 'i18next';
import { useTranslation } from 'react-i18next';
import type { SchematicDto } from '@/lib/contracts';
import { useSchematicVolumes } from '@/lib/ipc-destinations';
import {
  ADD_ID,
  GROUP_PADDING,
  MAC_ID,
  NODE_SIZE,
  buildGraph,
  convergenceOffsets,
  groupNodeId,
  layoutSignature,
  nodeSize,
  type Graph,
  type GraphNode,
} from '../model/graph';
import { computeLayout, type Layout, type Positions, type Size, type XY } from '../model/layout';
import { mergeLayout, mergeRadialLayout, type LayoutMode } from '../model/personalLayout';
import { computeRadialLayout, exitPoint, radialGroupOf, sectorAround, sectorBounds, type Sector } from '../model/radialLayout';
import { useSchematicUi } from '../store';
import { useTweenedPositions, type TweenTarget } from './useTweenedPositions';

export interface SchematicFlow {
  graph: Graph;
  nodes: Node[];
  edges: Edge[];
  /** True once the first layout is on screen. */
  ready: boolean;
  /** Layout positions: the automatic layout with the user's places on top (no live drag). */
  layoutPositions: Positions | null;
  /** Size of the group containers (they wrap their members, also the dragged ones). */
  layoutSizes: Map<string, Size>;
  /** Group key of the container each member (server or resource) is drawn in. */
  containerOf: Map<string, string>;
  /** The layout mode on screen. */
  mode: LayoutMode;
  /** Radial: centre of the Mac now (the ring turns around it). */
  center: XY | null;
  setDragPosition: (id: string, x: number, y: number) => void;
  /** Springs the nodes back to the layout (a drag that changes nothing). */
  release: () => void;
}

function handlesFor(node: GraphNode, width: number, height: number, fourth: boolean) {
  const source = { type: 'source' as const, position: Position.Right, x: width - 1, y: height / 2 - 0.5, width: 1, height: 1 };
  const target = { type: 'target' as const, position: Position.Left, x: 0, y: height / 2 - 0.5, width: 1, height: 1 };
  switch (node.kind) {
    case 'server':
    case 'folded':
      return [source];
    case 'resource':
      return [target, source];
    case 'mac':
      // With a fourth column, lines also leave the Mac towards the destinations.
      return fourth ? [target, source] : [target];
    case 'destination':
      return [target];
    case 'ghost':
    case 'add':
    case 'group':
      return [];
  }
}

export function useSchematicFlow(dto: SchematicDto | undefined, reducedMotion: boolean): SchematicFlow {
  const { t } = useTranslation();
  const { t: td } = useTranslation('destinations');
  const volumes = useSchematicVolumes().data;
  const collapsed = useSchematicUi((s) => s.collapsed);
  const closing = useSchematicUi((s) => s.closing);
  const personal = useSchematicUi((s) => s.layout);
  const layoutEpoch = useSchematicUi((s) => s.layoutEpoch);
  const defaultCollapsed = useSchematicUi((s) => s.defaultCollapsed);
  const collapsedGroups = useSchematicUi((s) => s.collapsedGroups);
  const closingGroups = useSchematicUi((s) => s.closingGroups);
  const hiddenGroups = useSchematicUi((s) => s.hiddenGroups);
  const dragging = useSchematicUi((s) => s.dragging);
  const mode = useSchematicUi((s) => s.layoutMode);
  const radial = mode === 'radial';

  const graph = useMemo<Graph>(
    () =>
      dto
        ? buildGraph(
            dto,
            { collapsed, closing, defaultCollapsed, collapsedGroups, closingGroups, hiddenGroups },
            volumes ? { volumes } : {},
          )
        : { nodes: [], edges: [], grouped: false },
    [dto, collapsed, closing, defaultCollapsed, collapsedGroups, closingGroups, hiddenGroups, volumes],
  );

  // ELK runs only when the structure changes, not on every live update.
  const signature = `${mode}#${layoutSignature(graph)}`;
  const requested = useRef<string | null>(null);
  const [layout, setLayout] = useState<({ signature: string; sectors?: Map<string, Sector> } & Layout) | null>(null);
  useEffect(() => {
    if (!dto || requested.current === signature) return;
    requested.current = signature;
    const compute = radial ? Promise.resolve(computeRadialLayout(graph)) : computeLayout(graph);
    void compute.then((result) => {
      // Drop stale answers: only the latest requested structure lands.
      if (requested.current === signature) setLayout({ signature, ...result });
    });
  }, [dto, graph, signature, radial]);

  const parents = useMemo(() => {
    const m = new Map<string, string>();
    for (const n of graph.nodes) {
      if (n.kind === 'resource') m.set(n.id, n.parentId);
      // Unfolding a group: its servers emerge from the container.
      if (n.kind === 'server' && n.data.groupKey !== undefined) m.set(n.id, groupNodeId(n.data.groupKey));
    }
    return m;
  }, [graph]);
  const order = useMemo(() => {
    const m = new Map<string, number>();
    let i = 0;
    for (const n of graph.nodes) {
      if (n.kind === 'resource') m.set(n.id, n.data.index);
      if (n.kind === 'server') m.set(n.id, i++);
    }
    return m;
  }, [graph]);

  // The automatic layout with the user's places on top (SDD §14.3 "Disposición personal").
  const byId = useMemo(() => new Map(graph.nodes.map((n) => [n.id, n])), [graph]);
  const merged = useMemo<Layout | null>(() => {
    if (!layout) return null;
    // A layout of the other mode still on screen while the new one is computed: keep it.
    if (layout.signature.startsWith('radial#') !== radial) return layout;
    return radial ? mergeRadialLayout(graph, layout, personal, (n) => radialGroupOf(n, byId)) : mergeLayout(graph, layout, personal);
  }, [layout, graph, personal, radial, byId]);
  const radialNow = layout?.signature.startsWith('radial#') === true;

  const containerOf = useMemo(() => {
    const m = new Map<string, string>();
    for (const n of graph.nodes) if (n.kind === 'group') for (const id of n.data.memberIds) m.set(id, n.data.key);
    return m;
  }, [graph]);

  const target = useMemo<TweenTarget | null>(() => {
    if (!merged) return null;
    const positions: Positions = new Map();
    for (const node of graph.nodes) {
      // Radial: a group is a sector around its members, drawn where they are (not tweened).
      if (radialNow && node.kind === 'group') continue;
      const base = merged.positions.get(node.id);
      if (base) positions.set(node.id, base);
    }
    // Closing children travel back into their server.
    for (const node of graph.nodes) {
      if (node.kind === 'resource' && node.data.closing) {
        const parent = positions.get(node.parentId);
        if (parent) positions.set(node.id, { x: parent.x + 40, y: parent.y });
      }
    }
    // A folding group gathers its members under its header.
    for (const node of graph.nodes) {
      if (node.kind !== 'group' || !node.data.closing) continue;
      if (radialNow) {
        // Radial: the members gather where the folded group will sit (their middle).
        const at = node.data.memberIds.map((id) => positions.get(id)).filter((p): p is XY => p !== undefined);
        if (at.length === 0) continue;
        const mid = { x: at.reduce((s, p) => s + p.x, 0) / at.length, y: at.reduce((s, p) => s + p.y, 0) / at.length };
        for (const id of node.data.memberIds) positions.set(id, mid);
        continue;
      }
      const box = positions.get(node.id);
      if (!box) continue;
      for (const id of node.data.memberIds) positions.set(id, { x: box.x + GROUP_PADDING.left, y: box.y + 8 });
    }
    return {
      positions,
      originOf: (id) => parents.get(id),
      orderOf: (id) => order.get(id) ?? 0,
      // "Restablecer" (and its undo): everything glides home, staggered.
      epoch: layoutEpoch,
    };
  }, [merged, graph, parents, order, layoutEpoch, radialNow]);

  const { positions, setImmediate, release } = useTweenedPositions(target, reducedMotion);

  /** Radial: the centre of the Mac where it is now. */
  const center = useMemo<XY | null>(() => {
    if (!radialNow) return null;
    const mac = positions.get(MAC_ID);
    return mac ? { x: mac.x + NODE_SIZE.mac.width / 2, y: mac.y + NODE_SIZE.mac.height / 2 } : null;
  }, [radialNow, positions]);

  const nodes = useMemo<Node[]>(() => {
    const out: Node[] = [];
    const fourth = graph.nodes.some((n) => n.kind === 'destination');
    for (const node of graph.nodes) {
      if (radialNow && node.kind === 'group') {
        const sector = radialSector(node, positions, byId, center, layout?.sectors);
        if (!sector) continue;
        const box = sectorBounds(sector);
        out.push({
          id: node.id,
          type: 'radialGroup',
          position: { x: box.x, y: box.y },
          data: { ...node.data, sector, origin: { x: box.x, y: box.y } },
          width: box.width,
          height: box.height,
          measured: { width: box.width, height: box.height },
          handles: [],
          draggable: false,
          focusable: false,
          selectable: false,
          connectable: false,
          deletable: false,
          // The sector is a backdrop: only its label takes the pointer.
          style: { pointerEvents: 'none' },
          zIndex: -1,
          ariaLabel: ariaFor(node, t, td),
        });
        continue;
      }
      const p = positions.get(node.id);
      if (!p) continue;
      const { width, height } = node.kind === 'group' || node.kind === 'folded' ? (merged?.sizes.get(node.id) ?? nodeSize(node)) : nodeSize(node);
      const container = node.kind === 'group';
      out.push({
        id: node.id,
        // `group` is a built-in React Flow type with its own styles: ours is `serverGroup`.
        type: container ? 'serverGroup' : node.kind,
        position: p,
        data: node.data,
        width,
        height,
        measured: { width, height },
        handles: handlesFor(node, width, height, fourth),
        // Every node the user can place (SDD §14.3 "Disposición personal"): servers (also to
        // another group), resources, the Mac, destinations and the containers themselves
        // (their empty area moves them; the header handle reorders them).
        draggable:
          node.kind === 'server' ||
          node.kind === 'folded' ||
          node.kind === 'resource' ||
          node.kind === 'mac' ||
          node.kind === 'destination' ||
          container,
        ...(container ? { focusable: false } : {}),
        selectable: false,
        connectable: false,
        deletable: false,
        zIndex: node.id === dragging && !container ? 20 : node.kind === 'mac' ? 2 : container ? -1 : 1,
        ariaLabel: ariaFor(node, t, td),
      });
    }
    return out;
  }, [graph, positions, merged, dragging, t, td, radialNow, byId, center, layout?.sectors]);

  const edges = useMemo<Edge[]>(() => {
    const mac = positions.get(MAC_ID);
    const macSize = NODE_SIZE.mac;
    const sources = graph.edges
      .filter((e) => e.kind === 'line')
      .map((e) => {
        const p = positions.get(e.source);
        const node = graph.nodes.find((n) => n.id === e.source);
        const h = node ? nodeSize(node).height : 0;
        return { edgeId: e.id, sourceY: (p?.y ?? 0) + h / 2 };
      });
    const offsets = mac && !radialNow ? convergenceOffsets(sources, macSize.height) : new Map<string, number>();
    const out: Edge[] = [];
    for (const e of graph.edges) {
      if (!positions.has(e.source) || !positions.has(e.target)) continue;
      const ends = radialNow ? spokeEnds(e.source, e.target, positions, byId) : undefined;
      const data = e.kind === 'line' ? { ...e.data, targetOffset: offsets.get(e.id) ?? 0 } : e.data;
      out.push({
        id: e.id,
        type: e.kind,
        source: e.source,
        target: e.target,
        data: ends ? { ...data, ends } : data,
        selectable: false,
        focusable: false,
        zIndex: 0,
      });
    }
    return out;
  }, [graph, positions, radialNow, byId]);

  return {
    graph,
    nodes,
    edges,
    ready: merged !== null && positions.size > 0,
    layoutPositions: merged?.positions ?? null,
    layoutSizes: merged?.sizes ?? new Map(),
    containerOf,
    mode: radialNow ? 'radial' : 'convergent',
    center,
    setDragPosition: (id, x, y) => setImmediate(id, { x, y }),
    release,
  };
}

const rectOf = (node: GraphNode, p: XY) => ({ x: p.x, y: p.y, ...nodeSize(node) });

/** Radial: the sector of a group around its members now (or the layout's, when it has none). */
function radialSector(
  node: Extract<GraphNode, { kind: 'group' }>,
  positions: Positions,
  byId: Map<string, GraphNode>,
  center: XY | null,
  fallback: Map<string, Sector> | undefined,
): Sector | null {
  if (!center) return null;
  const members = node.data.memberIds.flatMap((id) => {
    const m = byId.get(id);
    const p = positions.get(id);
    return m && p ? [rectOf(m, p)] : [];
  });
  if (members.length > 0) return sectorAround(center, members);
  const empty = fallback?.get(node.data.key);
  return empty ? { ...empty, center, label: { x: empty.label.x + center.x, y: empty.label.y + center.y } } : null;
}

/** Radial: a spoke from where the source leaves towards the target to where it enters it. */
function spokeEnds(source: string, target: string, positions: Positions, byId: Map<string, GraphNode>) {
  const s = byId.get(source);
  const t = byId.get(target);
  const sp = positions.get(source);
  const tp = positions.get(target);
  if (!s || !t || !sp || !tp) return undefined;
  const ss = nodeSize(s);
  const ts = nodeSize(t);
  const sc = { x: sp.x + ss.width / 2, y: sp.y + ss.height / 2 };
  const tc = { x: tp.x + ts.width / 2, y: tp.y + ts.height / 2 };
  const a = exitPoint(sc, ss, tc, 2);
  const b = exitPoint(tc, ts, sc, t.kind === 'mac' ? 6 : 3);
  return { sx: a.x, sy: a.y, tx: b.x, ty: b.y };
}

function ariaFor(node: GraphNode, t: TFunction<'translation'>, td: TFunction<'destinations'>): string {
  switch (node.kind) {
    case 'server':
      return t('schematic.server.aria', {
        name: node.data.server.name,
        host: node.data.server.host,
        health: t(`health.${node.data.server.health}`),
        state: t(`lineState.${node.data.aggregate}`),
      });
    case 'resource':
      return t('schematic.resource.aria', {
        title: node.data.resource.title,
        server: node.data.server.name,
        state: t(`lineState.${node.data.resource.lineState}`),
      });
    case 'mac':
      return t('schematic.mac.label');
    case 'add':
      return t('schematic.add.title');
    case 'group': {
      const servers = t('groups.servers', { count: node.data.servers.length });
      const tasks = t('groups.tasks', { count: node.data.resources.length });
      return node.data.group
        ? t('groups.header.aria', { name: node.data.group.name, servers, tasks, state: t(`lineState.${node.data.aggregate}`) })
        : t('groups.header.ungroupedAria', { servers, tasks });
    }
    case 'destination':
      return td('schematic.nodeAria', {
        name: node.data.destination.name,
        kind: td(`kind.${node.data.destination.kind}`),
        state: t(`lineState.${node.data.destination.lineState}`),
      });
    case 'ghost':
      return td('schematic.ghost', { name: node.data.volume.name });
    case 'folded':
      return t('groups.folded.aria', {
        name: node.data.group.name,
        servers: t('groups.servers', { count: node.data.servers.length }),
        tasks: t('groups.tasks', { count: node.data.resources.length }),
        state: t(`lineState.${node.data.aggregate}`),
      });
  }
}

export { ADD_ID, MAC_ID };
