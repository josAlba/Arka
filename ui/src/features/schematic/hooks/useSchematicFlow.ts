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
import { useVolumes } from '@/lib/ipc-destinations';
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
import { computeLayout, type Layout, type Positions, type Size } from '../model/layout';
import { useSchematicUi } from '../store';
import { useTweenedPositions, type TweenTarget } from './useTweenedPositions';

export interface SchematicFlow {
  graph: Graph;
  nodes: Node[];
  edges: Edge[];
  /** True once the first layout is on screen. */
  ready: boolean;
  /** Layout positions (without user drags), for "Reorganizar" and fit. */
  layoutPositions: Positions | null;
  /** Size of the group containers (they wrap their members). */
  layoutSizes: Map<string, Size>;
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
  const volumes = useVolumes().data;
  const collapsed = useSchematicUi((s) => s.collapsed);
  const closing = useSchematicUi((s) => s.closing);
  const userPositions = useSchematicUi((s) => s.userPositions);
  const layoutEpoch = useSchematicUi((s) => s.layoutEpoch);
  const defaultCollapsed = useSchematicUi((s) => s.defaultCollapsed);
  const collapsedGroups = useSchematicUi((s) => s.collapsedGroups);
  const closingGroups = useSchematicUi((s) => s.closingGroups);
  const hiddenGroups = useSchematicUi((s) => s.hiddenGroups);
  const dragging = useSchematicUi((s) => s.dragging);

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
  const signature = layoutSignature(graph);
  const requested = useRef<string | null>(null);
  const [layout, setLayout] = useState<({ signature: string } & Layout) | null>(null);
  useEffect(() => {
    if (!dto || requested.current === signature) return;
    requested.current = signature;
    void computeLayout(graph).then((result) => {
      // Drop stale answers: only the latest requested structure lands.
      if (requested.current === signature) setLayout({ signature, ...result });
    });
  }, [dto, graph, signature]);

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

  const target = useMemo<TweenTarget | null>(() => {
    if (!layout) return null;
    const positions: Positions = new Map();
    for (const node of graph.nodes) {
      // With groups, containers own the positions: user drags only move nodes temporarily.
      const base = (graph.grouped ? undefined : userPositions[node.id]) ?? layout.positions.get(node.id);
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
      const box = positions.get(node.id);
      if (!box) continue;
      for (const id of node.data.memberIds) positions.set(id, { x: box.x + GROUP_PADDING.left, y: box.y + 8 });
    }
    return {
      positions,
      originOf: (id) => parents.get(id),
      orderOf: (id) => order.get(id) ?? 0,
    };
    // layoutEpoch forces a fresh target object so "Reorganizar" always replays.
  }, [layout, graph, userPositions, parents, order, layoutEpoch]); // eslint-disable-line react-hooks/exhaustive-deps

  const { positions, setImmediate, release } = useTweenedPositions(target, reducedMotion);

  const nodes = useMemo<Node[]>(() => {
    const out: Node[] = [];
    const fourth = graph.nodes.some((n) => n.kind === 'destination');
    for (const node of graph.nodes) {
      const p = positions.get(node.id);
      if (!p) continue;
      const { width, height } = node.kind === 'group' || node.kind === 'folded' ? (layout?.sizes.get(node.id) ?? nodeSize(node)) : nodeSize(node);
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
        // Groups: servers move between containers, headers reorder them, resources stay.
        draggable:
          node.kind === 'server' ||
          node.kind === 'folded' ||
          (node.kind === 'resource' && !graph.grouped) ||
          (container && node.data.group !== null),
        ...(container ? { dragHandle: '.group-drag-handle', focusable: false, style: { pointerEvents: 'none' as const } } : {}),
        selectable: false,
        connectable: false,
        deletable: false,
        zIndex: node.id === dragging && !container ? 20 : node.kind === 'mac' ? 2 : container ? -1 : 1,
        ariaLabel: ariaFor(node, t, td),
      });
    }
    return out;
  }, [graph, positions, layout, dragging, t, td]);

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
    const offsets = mac ? convergenceOffsets(sources, macSize.height) : new Map<string, number>();
    const out: Edge[] = [];
    for (const e of graph.edges) {
      if (!positions.has(e.source) || !positions.has(e.target)) continue;
      out.push({
        id: e.id,
        type: e.kind,
        source: e.source,
        target: e.target,
        data: e.kind === 'line' ? { ...e.data, targetOffset: offsets.get(e.id) ?? 0 } : e.data,
        selectable: false,
        focusable: false,
        zIndex: 0,
      });
    }
    return out;
  }, [graph, positions]);

  return {
    graph,
    nodes,
    edges,
    ready: layout !== null && positions.size > 0,
    layoutPositions: layout?.positions ?? null,
    layoutSizes: layout?.sizes ?? new Map(),
    setDragPosition: (id, x, y) => setImmediate(id, { x, y }),
    release,
  };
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
