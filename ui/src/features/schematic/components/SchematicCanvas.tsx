/**
 * The live map: React Flow with custom nodes/edges, the particle canvas, dot
 * grid, zoom/pan, minimap, controls ("Restablecer") and keyboard navigation.
 * Every node the user drags keeps its place (SDD §14.3 "Disposición personal").
 */
import {
  MiniMap,
  Panel,
  ReactFlow,
  useReactFlow,
  type Edge,
  type EdgeMouseHandler,
  type Node,
  type NodeMouseHandler,
  type OnMoveEnd,
  type OnNodeDrag,
  type OnNodesChange,
} from '@xyflow/react';
import { ChevronDown, Crosshair, HardDrive, Maximize, Merge, Minus, Orbit, Plus, RotateCcw, Rows3 } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { quick, reduced as reducedPreset, smooth, spring } from '@/design-system/motion';
import { IconButton, Menu, type MenuItem } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { UNGROUPED, type SchematicDto } from '@/lib/contracts';
import { useReorderServerGroups } from '@/lib/ipc';
import { errorText } from '@/lib/errors';
import { useToasts } from '@/shell/toasts';
import { useGroupActions } from '@/features/servers/components/groups/useGroupActions';
import { useDestinationsUi } from '@/features/destinations/store';
import {
  ADD_ID,
  MAC_ID,
  groupNodeId,
  groupRouteId,
  nodeSize,
  type BranchEdgeData,
  type DeliveryEdgeData,
  type DestinationNodeData,
  type GhostNodeData,
  type FoldedGroupNodeData,
  type GraphNode,
  type LineEdgeData,
  type ServerNodeData,
} from '../model/graph';
import { containerAt, type XY } from '../model/layout';
import { customizedGroups, isCustomized, type LayoutMode } from '../model/personalLayout';
import { angularNeighbour, radialGroupOf } from '../model/radialLayout';
import { lineColor } from '../model/lineStates';
import { ACCENT_HUE, identityTones } from '@/design-system/identity';
import { useTheme } from '@/design-system/useTheme';
import { fadeMap, useLayoutReset } from '../hooks/useLayoutReset';
import { useSchematicFlow } from '../hooks/useSchematicFlow';
import { useSchematicUi, type OriginRect } from '../store';
import { BranchEdge } from './edges/BranchEdge';
import { DeliveryEdge } from './edges/DeliveryEdge';
import { DestinationNode } from './nodes/DestinationNode';
import { GhostVolumeNode } from './nodes/GhostVolumeNode';
import { LineEdge } from './edges/LineEdge';
import { AddServerNode } from './nodes/AddServerNode';
import { FoldedGroupNode } from './nodes/FoldedGroupNode';
import { GroupNode } from './nodes/GroupNode';
import { MacNode } from './nodes/MacNode';
import { ResourceNode } from './nodes/ResourceNode';
import { ServerNode } from './nodes/ServerNode';
import { ParticleLayer } from './particles/ParticleLayer';
import { RadialGroupNode } from './nodes/RadialGroupNode';

const nodeTypes = {
  server: ServerNode,
  resource: ResourceNode,
  mac: MacNode,
  add: AddServerNode,
  serverGroup: GroupNode,
  radialGroup: RadialGroupNode,
  folded: FoldedGroupNode,
  destination: DestinationNode,
  ghost: GhostVolumeNode,
};
const edgeTypes = { line: LineEdge, branch: BranchEdge, delivery: DeliveryEdge };

function rectOf(nodeId: string): OriginRect | null {
  const el = document.querySelector(`.react-flow__node[data-id="${CSS.escape(nodeId)}"] .node-card`);
  if (!el) return null;
  const r = el.getBoundingClientRect();
  return { x: r.left, y: r.top, width: r.width, height: r.height };
}

import { useTrayStatus } from '@/lib/ipc-tray';
import { TaskIndex, ZoomLevel } from './TaskIndex';
import { countOutside, fitPadding } from './fit';

const PANEL_SPACE = 420 + 16 + 24;

function focusNode(nodeId: string) {
  const el = document.querySelector<HTMLElement>(`.react-flow__node[data-id="${CSS.escape(nodeId)}"]`);
  el?.focus();
}

export function SchematicCanvas({ dto }: { dto: SchematicDto }) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const { theme } = useTheme();
  const flow = useSchematicFlow(dto, reduced);
  const rf = useReactFlow();
  const setHover = useSchematicUi((s) => s.setHover);
  const select = useSchematicUi((s) => s.select);
  const savePosition = useSchematicUi((s) => s.savePosition);
  const saveGroupPosition = useSchematicUi((s) => s.saveGroupPosition);
  const saveViewport = useSchematicUi((s) => s.saveViewport);
  const saveTaggedPosition = useSchematicUi((s) => s.saveTaggedPosition);
  const setLayoutMode = useSchematicUi((s) => s.setLayoutMode);
  const chosenMode = useSchematicUi((s) => s.layoutMode);
  const customized = useSchematicUi((s) => isCustomized(s.layout));
  const customGroups = useSchematicUi((s) => customizedGroups(s.layout).sort().join('\u0000'));
  const setAddServerOpen = useSchematicUi((s) => s.setAddServerOpen);
  const focusRequest = useSchematicUi((s) => s.focusRequest);
  const toggleGroupCollapsed = useSchematicUi((s) => s.toggleGroupCollapsed);
  const setDropTarget = useSchematicUi((s) => s.setDropTarget);
  const setReorder = useSchematicUi((s) => s.setReorder);
  const setDragging = useSchematicUi((s) => s.setDragging);
  const groupActions = useGroupActions();
  const reorderGroups = useReorderServerGroups();
  const toast = useToasts((s) => s.push);
  const dense = dto.servers.length > 12 || dto.resources.length > 24;
  const paused = !!useTrayStatus().data?.pause;
  const resetLayout = useLayoutReset(flow.graph.grouped, dense);
  /** A container drag started on the header handle (reorder) or on its empty area (move). */
  const containerDrag = useRef<'reorder' | 'move'>('move');

  const empty = dto.servers.length === 0;
  const selection = useSchematicUi((s) => s.selection);

  // First frame: the saved framing, or a fit once the layout is on screen (and the dock had
  // a moment to appear).
  const fitted = useRef(false);
  useEffect(() => {
    if (!flow.ready || fitted.current) return;
    fitted.current = true;
    const saved = useSchematicUi.getState().layout.viewport;
    if (saved && !empty) {
      void rf.setViewport(saved, { duration: 0 });
      return;
    }
    void rf.fitView({ padding: fitPadding(empty, flow.graph.grouped, dense), maxZoom: empty ? 0.9 : 1, duration: 0 });
    const id = setTimeout(() => void rf.fitView({ padding: fitPadding(empty, flow.graph.grouped, dense), maxZoom: empty ? 0.9 : 1, duration: reduced ? 0 : 400 }), 350);
    return () => clearTimeout(id);
  }, [flow.ready, rf, empty, reduced]); // eslint-disable-line react-hooks/exhaustive-deps

  // Opening a panel slides the map left if the Mac would end up under it.
  useEffect(() => {
    if (!selection) return;
    const mac = rectOf(MAC_ID);
    if (!mac) return;
    const limit = window.innerWidth - PANEL_SPACE;
    const overlap = mac.x + mac.width - limit;
    if (overlap <= 0) return;
    const vp = rf.getViewport();
    void rf.setViewport({ ...vp, x: vp.x - overlap }, { duration: reduced ? 0 : 450 });
  }, [selection, rf, reduced]);

  // ⌘K "go to server".
  useEffect(() => {
    if (!focusRequest) return;
    void rf.fitView({ nodes: [{ id: focusRequest.nodeId }], padding: 1.4, maxZoom: 1.1, duration: reduced ? 0 : 600 });
    const id = setTimeout(() => focusNode(focusRequest.nodeId), reduced ? 0 : 620);
    return () => clearTimeout(id);
  }, [focusRequest, rf, reduced]);

  /** Where the nodes are going (the layout, not the glide), widened so it never zooms past 1. */
  const targetBounds = () => {
    if (!flow.layoutPositions) return null;
    let x0 = Infinity;
    let y0 = Infinity;
    let x1 = -Infinity;
    let y1 = -Infinity;
    for (const node of flow.graph.nodes) {
      if (node.kind === 'group') continue;
      const p = flow.layoutPositions.get(node.id);
      if (!p) continue;
      const s = nodeSize(node);
      x0 = Math.min(x0, p.x);
      y0 = Math.min(y0, p.y);
      x1 = Math.max(x1, p.x + s.width);
      y1 = Math.max(y1, p.y + s.height);
    }
    if (!Number.isFinite(x0)) return null;
    // Room for the labels of the group sectors (Radial) around the ring.
    const margin = flow.mode === 'radial' && flow.graph.grouped ? 60 : 0;
    const canvas = document.querySelector('.react-flow')?.getBoundingClientRect();
    const minW = (canvas?.width ?? 0) * 0.7;
    const minH = (canvas?.height ?? 0) * 0.6;
    const w = Math.max(x1 - x0 + 2 * margin, minW);
    const h = Math.max(y1 - y0 + 2 * margin, minH);
    return { x: (x0 + x1) / 2 - w / 2, y: (y0 + y1) / 2 - h / 2, width: w, height: h };
  };

  /**
   * Switching Convergente ⇄ Radial (SDD §14.3): the nodes glide to the other layout while the
   * camera frames where they are going (or the framing saved in that mode). Reduced motion: a
   * short fade and the new framing at once.
   */
  const shownMode = useRef(flow.mode);
  useEffect(() => {
    if (!flow.ready || shownMode.current === flow.mode) return;
    shownMode.current = flow.mode;
    if (reduced) fadeMap();
    const saved = useSchematicUi.getState().layout.viewport;
    if (saved) {
      void rf.setViewport(saved, { duration: reduced ? 0 : 700 });
      return;
    }
    const bounds = targetBounds();
    if (bounds) void rf.fitBounds(bounds, { padding: fitPadding(false, flow.graph.grouped, dense), duration: reduced ? 0 : 700 });
  }, [flow.mode, flow.ready]); // eslint-disable-line react-hooks/exhaustive-deps

  const switchMode = (mode: LayoutMode) => {
    if (mode === chosenMode) return;
    select(null);
    setLayoutMode(mode);
  };

  /** Container (group key) under a point: a group, a folded group or "Sin grupo". */
  const groupAt = useCallback(
    (x: number, y: number): string | null => {
      if (!flow.layoutPositions) return null;
      const containers = flow.graph.nodes.filter((n) => n.kind === 'group' || n.kind === 'folded');
      const hit = containerAt({ x, y }, { positions: flow.layoutPositions, sizes: flow.layoutSizes }, containers.map((n) => n.id));
      const node = containers.find((n) => n.id === hit);
      return node && (node.kind === 'group' || node.kind === 'folded') ? node.data.key : null;
    },
    [flow.graph, flow.layoutPositions, flow.layoutSizes],
  );

  /** Dragging a server to another container moves it of group (SDD §14.3). */
  const dragServer = (node: Extract<GraphNode, { kind: 'server' }>, x: number, y: number, done: boolean) => {
    const size = nodeSize(node);
    const key = groupAt(x + size.width / 2, y + size.height / 2);
    const current = node.data.groupKey ?? UNGROUPED;
    if (!done) {
      setDragging(node.id);
      setDropTarget(key !== null && key !== current ? key : null);
      return;
    }
    setDragging(null);
    setDropTarget(null);
    if (key === null || key === current) {
      // Stays in its group: that is its place now (the container grows around it).
      dropMember(node.id, { x, y }, current);
      flow.release();
      return;
    }
    flow.release();
    const group = dto.groups?.find((g) => g.id === key);
    groupActions.moveServer(node.data.server, group ? group.id : null, group?.name ?? t('groups.ungrouped'));
  };

  /** Saves where a member was dropped, relative to its container. */
  const dropMember = (nodeId: string, at: XY, key: string) => {
    const origin = flow.layoutPositions?.get(groupNodeId(key));
    if (origin) savePosition(nodeId, at, { key, origin });
  };

  /** Dragging the empty area of a container (or a folded group) moves it: its members follow. */
  const moveContainer = (node: GraphNode, x: number, y: number, done: boolean) => {
    if (!(node.kind === 'group' || node.kind === 'folded') || !flow.layoutPositions) return;
    const base = flow.layoutPositions.get(node.id);
    if (!base) return;
    if (node.kind === 'group') {
      for (const id of node.data.memberIds) {
        const p = flow.layoutPositions.get(id);
        if (p) flow.setDragPosition(id, p.x + x - base.x, p.y + y - base.y);
      }
    }
    if (!done) {
      setDragging(node.id);
      return;
    }
    setDragging(null);
    if (Math.abs(x - base.x) > 0.5 || Math.abs(y - base.y) > 0.5) saveGroupPosition(node.data.key, { x, y });
    flow.release();
  };

  /** Dragging a group header reorders the groups: its members follow it. */
  const dragGroup = (node: GraphNode, x: number, y: number, done: boolean) => {
    if (!(node.kind === 'group' || node.kind === 'folded') || !node.data.group || !flow.layoutPositions) return;
    const base = flow.layoutPositions.get(node.id);
    if (!base) return;
    const dx = x - base.x;
    const dy = y - base.y;
    if (node.kind === 'group') {
      for (const id of node.data.memberIds) {
        const p = flow.layoutPositions.get(id);
        if (p) flow.setDragPosition(id, p.x + dx, p.y + dy);
      }
    }
    const height = (node.kind === 'group' ? flow.layoutSizes.get(node.id)?.height : nodeSize(node).height) ?? 0;
    const center = y + height / 2;
    const others = flow.graph.nodes.filter(
      (n): n is Extract<GraphNode, { kind: 'group' | 'folded' }> => (n.kind === 'group' || n.kind === 'folded') && n.data.group !== null && n.id !== node.id,
    );
    const index = others.filter((n) => {
      const p = flow.layoutPositions?.get(n.id);
      const h = (n.kind === 'group' ? flow.layoutSizes.get(n.id)?.height : nodeSize(n).height) ?? 0;
      return p !== undefined && p.y + h / 2 < center;
    }).length;
    const key = node.data.key;
    if (!done) {
      setDragging(node.id);
      setReorder({ key, index });
      return;
    }
    setDragging(null);
    setReorder(null);
    const all = [...(dto.groups ?? [])].sort((a, b) => a.position - b.position).map((g) => g.id);
    const rest = all.filter((id) => id !== key);
    const before = others[index]?.data.key;
    const at = before ? rest.indexOf(before) : rest.indexOf(others.at(-1)?.data.key ?? '') + 1;
    rest.splice(at < 0 ? rest.length : at, 0, key);
    if (rest.join() === all.join()) {
      flow.release();
      return;
    }
    flow.release();
    reorderGroups.mutate(rest, { onError: (e) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }) });
  };

  const onNodeDragStart = useCallback<OnNodeDrag>((event, node) => {
    const onHandle = event.target instanceof Element && event.target.closest('.group-drag-handle') !== null;
    containerDrag.current = onHandle && (node.type === 'serverGroup' || node.type === 'folded') ? 'reorder' : 'move';
  }, []);

  const onNodesChange = useCallback<OnNodesChange>(
    (changes) => {
      for (const change of changes.getByType('position')) {
        if (!change.position) continue;
        const { x, y } = change.position;
        flow.setDragPosition(change.id, x, y);
        const node = flow.graph.nodes.find((n) => n.id === change.id);
        if (!node) continue;
        const done = change.dragging === false;
        if (flow.mode === 'radial') {
          // Radial: every node keeps the place it is dropped at (absolute, tagged with its group).
          if (node.kind === 'group') continue;
          if (!done) {
            setDragging(node.id);
            continue;
          }
          setDragging(null);
          const byId = new Map(flow.graph.nodes.map((n) => [n.id, n]));
          saveTaggedPosition(node.id, { x, y }, radialGroupOf(node, byId));
          flow.release();
          continue;
        }
        if (node.kind === 'group' || node.kind === 'folded') {
          if (containerDrag.current === 'reorder') dragGroup(node, x, y, done);
          else moveContainer(node, x, y, done);
        } else if (node.kind === 'server' && flow.graph.grouped) {
          dragServer(node, x, y, done);
        } else if (!done) {
          setDragging(node.id);
        } else {
          setDragging(null);
          const key = flow.containerOf.get(node.id);
          if (key !== undefined) dropMember(node.id, { x, y }, key);
          else savePosition(node.id, { x, y });
          flow.release();
        }
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps -- the drag helpers read the latest flow
    [flow, savePosition, saveTaggedPosition],
  );

  // Destinations out of sight (SDD §14.3): a framing saved before a destination existed can leave
  // the fourth column outside the canvas. Say so, with a button that shows them.
  const [hiddenDestinations, setHiddenDestinations] = useState(0);
  const destinationIds = useMemo(() => flow.nodes.filter((n) => n.type === 'destination').map((n) => n.id), [flow.nodes]);
  const measureDestinations = useCallback(() => {
    const canvas = document.querySelector('.react-flow')?.getBoundingClientRect();
    if (!canvas) return;
    const view = { x: canvas.left, y: canvas.top, width: canvas.width, height: canvas.height };
    setHiddenDestinations(countOutside(destinationIds.map(rectOf), view));
  }, [destinationIds]);
  useEffect(() => {
    if (!flow.ready) return;
    // After the first framing (and its delayed fit) and after every layout change.
    const id = setTimeout(measureDestinations, 800);
    return () => clearTimeout(id);
  }, [flow.ready, measureDestinations]);
  /** The user zoomed or panned (programmatic moves have no event: fits are not saved). */
  const onMoveEnd = useCallback<OnMoveEnd>(
    (event, viewport) => {
      if (event) saveViewport(viewport);
      measureDestinations();
    },
    [saveViewport, measureDestinations],
  );
  const keepViewport = () => saveViewport(rf.getViewport());

  const showDestinations = () =>
    void rf.fitView({ padding: fitPadding(false, flow.graph.grouped, dense), maxZoom: 1, duration: reduced ? 0 : 500 }).then(() => {
      keepViewport();
      measureDestinations();
    });

  const open = useCallback(
    (node: Node, fromHeader = false) => {
      if (node.id === MAC_ID) {
        select({ kind: 'mac', origin: rectOf(node.id) });
        return;
      }
      if (node.id === ADD_ID) {
        setAddServerOpen(true);
        return;
      }
      if (node.type === 'destination') {
        useDestinationsUi.getState().openDetail((node.data as DestinationNodeData).destination.id); // node.type guarantees the data shape
        return;
      }
      if (node.type === 'ghost') {
        useDestinationsUi.getState().openWizard((node.data as GhostNodeData).volume.uuid); // node.type guarantees the data shape
        return;
      }
      if (node.type === 'serverGroup' || node.type === 'radialGroup') {
        // The empty area of a container behaves like the pane: it closes the panel.
        select(null);
        return;
      }
      if (node.type === 'folded') {
        toggleGroupCollapsed((node.data as FoldedGroupNodeData).key, reduced); // node.type === 'folded' guarantees the data shape
        return;
      }
      if (node.type === 'resource') {
        const planId = node.id.slice(2);
        select({ kind: 'plan', planId, origin: rectOf(node.id) });
        return;
      }
      if (node.type === 'server') {
        const data = node.data as ServerNodeData; // node.type === 'server' guarantees the data shape
        // A merged node is the server and its only task: the body opens the task, the server
        // part (`fromHeader`) opens the server panel. Folding has its own chevron.
        if (data.mode === 'merged' && data.resources[0] && !fromHeader) {
          select({ kind: 'plan', planId: data.resources[0].id, origin: rectOf(node.id) });
        } else {
          select({ kind: 'server', serverId: data.server.id, origin: rectOf(node.id) });
        }
      }
    },
    [select, setAddServerOpen, toggleGroupCollapsed, reduced],
  );

  const onNodeClick = useCallback<NodeMouseHandler>(
    (event, node) => open(node, event.target instanceof Element && event.target.closest('[data-server-header]') !== null),
    [open],
  );

  const onNodeMouseEnter = useCallback<NodeMouseHandler>(
    (_, node) => {
      if (useSchematicUi.getState().dragging) return;
      if (node.type === 'server') {
        const data = node.data as ServerNodeData; // see onNodeClick
        const only = data.resources[0];
        setHover(
          data.mode === 'merged' && only
            ? { kind: 'plan', planId: only.id, serverId: data.server.id }
            : { kind: 'server', serverId: data.server.id },
        );
      } else if (node.type === 'destination') {
        const data = node.data as DestinationNodeData; // see onNodeClick
        setHover({ kind: 'destination', destinationId: data.destination.id, planIds: data.planIds, serverIds: data.serverIds });
      } else if (node.type === 'folded') {
        const data = node.data as FoldedGroupNodeData; // see onNodeClick
        setHover({ kind: 'plans', planIds: data.resources.map((r) => r.id), serverId: groupRouteId(data.key) });
      } else if (node.type === 'resource') {
        const planId = node.id.slice(2);
        const resource = dto.resources.find((r) => r.id === planId);
        if (resource) setHover({ kind: 'plan', planId, serverId: resource.serverId });
      }
    },
    [dto.resources, setHover],
  );
  const clearHover = useCallback(() => setHover(null), [setHover]);

  const onEdgeMouseEnter = useCallback<EdgeMouseHandler>(
    (_, edge: Edge) => {
      if (edge.type === 'delivery') {
        const d = edge.data as DeliveryEdgeData; // edge.type guarantees the data shape
        setHover({ kind: 'destination', destinationId: d.destinationId, planIds: d.planIds, serverIds: d.serverIds });
        return;
      }
      const data = edge.data as LineEdgeData | BranchEdgeData | undefined; // our edges always carry data
      if (data) setHover({ kind: 'plans', planIds: data.planIds, serverId: data.serverId });
    },
    [setHover],
  );

  // Keyboard: Tab between nodes (React Flow), arrows along connections, Enter opens.
  const onKeyDown = useCallback(
    (e: KeyboardEvent<HTMLDivElement>) => {
      const el = e.target instanceof HTMLElement ? e.target.closest<HTMLElement>('.react-flow__node') : null;
      const id = el?.dataset.id;
      if (!id) return;
      const node = flow.nodes.find((n) => n.id === id);
      if (!node) return;
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        open(node);
        return;
      }
      let next: string | undefined;
      if (e.key === 'ArrowRight') next = flow.edges.find((edge) => edge.source === id)?.target;
      else if (e.key === 'ArrowLeft') next = flow.edges.find((edge) => edge.target === id)?.source;
      else if ((e.key === 'ArrowDown' || e.key === 'ArrowUp') && flow.mode === 'radial' && flow.center) {
        // Radial: around the Mac, in the reading order of the ring, among the same ring.
        const ring = (type: string | undefined) => (type === 'server' || type === 'folded' || type === 'add' ? 'outer' : type);
        const kin = flow.nodes
          .filter((n) => ring(n.type) === ring(node.type))
          .map((n) => ({ id: n.id, center: { x: n.position.x + (n.width ?? 0) / 2, y: n.position.y + (n.height ?? 0) / 2 } }));
        next = angularNeighbour(kin, id, flow.center, e.key === 'ArrowDown' ? 1 : -1);
      } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        const column = flow.nodes
          .filter((n) => Math.abs(n.position.x - node.position.x) < 80)
          .sort((a, b) => a.position.y - b.position.y);
        const i = column.findIndex((n) => n.id === id);
        next = column[i + (e.key === 'ArrowDown' ? 1 : -1)]?.id;
      }
      if (next) {
        e.preventDefault();
        focusNode(next);
      }
    },
    [flow.nodes, flow.edges, flow.mode, flow.center, open],
  );

  const groupName = (key: string) => (key === UNGROUPED ? t('groups.ungrouped') : (dto.groups?.find((g) => g.id === key)?.name ?? key));
  const resetItems: MenuItem[] = [
    { key: 'viewport', label: t('schematic.layout.resetViewport'), icon: <Crosshair size={14} />, onSelect: () => resetLayout({ kind: 'viewport' }) },
    ...(customGroups ? customGroups.split('\u0000') : []).map(
      (key, i): MenuItem => ({
        key: `group-${key}`,
        label: t('schematic.layout.resetGroup', { name: groupName(key) }),
        icon: <Rows3 size={14} />,
        onSelect: () => resetLayout({ kind: 'group', key }),
        separatorBefore: i === 0,
      }),
    ),
  ];

  return (
    <div className="absolute inset-0" onKeyDown={onKeyDown}>
      <ReactFlow
        className="backup-map"
        nodes={flow.nodes}
        edges={flow.edges}
        nodeTypes={nodeTypes}
        edgeTypes={edgeTypes}
        onNodesChange={onNodesChange}
        onNodeDragStart={onNodeDragStart}
        onMoveEnd={onMoveEnd}
        onNodeClick={onNodeClick}
        onNodeMouseEnter={onNodeMouseEnter}
        onNodeMouseLeave={clearHover}
        onEdgeMouseEnter={onEdgeMouseEnter}
        onEdgeMouseLeave={clearHover}
        onPaneClick={() => select(null)}
        minZoom={0.01}
        maxZoom={1.75}
        panOnScroll
        zoomOnPinch
        selectionOnDrag={false}
        nodesConnectable={false}
        elementsSelectable={false}
        nodesFocusable
        edgesFocusable={false}
        onlyRenderVisibleElements={false}
        aria-label={t('schematic.title')}
      >
        {!reduced && <ParticleLayer />}
        {!empty && (
        <Panel position="bottom-left" style={{ marginBottom: 'calc(var(--dock-h, 0px) + 12px)' }}>
          <div
            role="toolbar"
            aria-label={t('schematic.controls.label')}
            className="glass flex items-center gap-0.5 rounded-md border border-border-1 p-1 shadow-float"
          >
            <ModeSwitch mode={chosenMode} onChange={switchMode} reduced={reduced} />
            <span className="mx-1 h-4 w-px bg-border-2" aria-hidden />
            <IconButton size="sm" label={t('schematic.controls.zoomOut')} icon={<Minus size={14} />} onClick={() => void rf.zoomOut({ duration: reduced ? 0 : quick.duration * 1000 }).then(keepViewport)} />
            <ZoomLevel />
            <IconButton size="sm" label={t('schematic.controls.zoomIn')} icon={<Plus size={14} />} onClick={() => void rf.zoomIn({ duration: reduced ? 0 : quick.duration * 1000 }).then(keepViewport)} />
            <IconButton
              size="sm"
              label={t('schematic.controls.fit')}
              icon={<Maximize size={13} />}
              onClick={() => void rf.fitView({ padding: fitPadding(false, flow.graph.grouped, dense), maxZoom: 1, duration: reduced ? 0 : 500 }).then(keepViewport)}
            />
            {/* Only once the layout was touched (SDD §14.3 "Disposición personal"). */}
            <AnimatePresence initial={false}>
              {customized && (
                <motion.div
                  key="reset"
                  initial={{ opacity: 0, x: reduced ? 0 : -6 }}
                  animate={{ opacity: 1, x: 0 }}
                  exit={{ opacity: 0 }}
                  transition={reduced ? reducedPreset : quick}
                  className="flex items-center gap-0.5"
                >
                  <span className="mx-1 h-4 w-px bg-border-2" aria-hidden />
                  <button
                    type="button"
                    onClick={() => resetLayout({ kind: 'all' })}
                    aria-label={t('schematic.layout.resetAria')}
                    className="flex h-7 items-center gap-1.5 rounded-sm px-2 text-xs font-medium text-fg-2 transition-colors hover:bg-hover hover:text-fg-1"
                  >
                    <span className="relative grid place-items-center">
                      <RotateCcw size={13} aria-hidden />
                      <span
                        aria-hidden
                        title={t('schematic.layout.custom')}
                        className="absolute -top-0.5 -right-1 size-1.5 rounded-full bg-accent ring-2 ring-bg-1"
                      />
                    </span>
                    {t('schematic.layout.resetButton')}
                  </button>
                  <Menu
                    align="start"
                    side="top"
                    trigger={<IconButton size="sm" label={t('schematic.layout.resetMenu')} icon={<ChevronDown size={13} />} tooltip={false} />}
                    items={resetItems}
                  />
                </motion.div>
              )}
            </AnimatePresence>
          </div>
        </Panel>
        )}
        <AnimatePresence>
          {!empty && hiddenDestinations > 0 && (
            <Panel position="top-right"
              // Below the map actions and, while paused, the pause band.
              style={{ marginTop: paused ? 104 : 56 }}>
              <motion.div
                key="hidden-destinations"
                role="status"
                initial={{ opacity: 0, y: reduced ? 0 : -6 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0 }}
                transition={reduced ? reducedPreset : quick}
                className="glass flex items-center gap-2 rounded-md border border-border-1 py-1 pr-1 pl-3 text-xs text-fg-2 shadow-float"
                data-testid="hidden-destinations"
              >
                <HardDrive size={13} aria-hidden className="text-fg-3" />
                {t('schematic.destinationsHidden', { count: hiddenDestinations })}
                <button
                  type="button"
                  onClick={showDestinations}
                  className="h-6 rounded-sm px-2 font-medium text-info transition-colors hover:bg-hover"
                >
                  {t('schematic.destinationsShow')}
                </button>
              </motion.div>
            </Panel>
          )}
        </AnimatePresence>
        {!empty && !selection && (
        <MiniMap
          position="bottom-right"
          style={{ width: 168, height: 104, marginBottom: 'calc(var(--dock-h, 0px) + 12px)' }}
          pannable
          zoomable
          nodeBorderRadius={6}
          bgColor="var(--bg-1)"
          maskColor="color-mix(in oklab, var(--bg-0) 62%, transparent)"
          nodeColor={(n) => {
            if (n.id === MAC_ID) return 'var(--fg-3)';
            // Each node in the identity colour of its server or group, in the tonality of its state.
            if (n.type === 'resource') {
              const { resource } = n.data as { resource: SchematicDto['resources'][number] }; // resource node data
              return lineColor(resource.lineState, identityTones(resource.identity.hue, theme));
            }
            if (n.type === 'server') {
              const d = n.data as ServerNodeData; // server node data
              return lineColor(d.aggregate, identityTones(d.server.identity.hue, theme));
            }
            if (n.type === 'folded') {
              const d = n.data as FoldedGroupNodeData; // folded group data
              return lineColor(d.aggregate, identityTones(d.group.identity.hue, theme));
            }
            if (n.type === 'destination') {
              const d = n.data as DestinationNodeData; // destination node data
              return lineColor(d.destination.lineState, identityTones(ACCENT_HUE, theme));
            }
            if (n.type === 'serverGroup') return 'color-mix(in oklab, var(--fg-3) 14%, transparent)';
            if (n.type === 'radialGroup') return 'transparent';
            return 'var(--border-2)';
          }}
          ariaLabel={null}
        />
        )}
      </ReactFlow>
      {dense && flow.ready && !selection && <TaskIndex graph={flow.graph} />}
      {!flow.ready && (
        <motion.div
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          transition={reduced ? reducedPreset : smooth}
          className="pointer-events-none absolute inset-0 grid place-items-center text-sm text-fg-3"
        >
          {t('schematic.loading')}
        </motion.div>
      )}
    </div>
  );
}

const MODES: { mode: LayoutMode; icon: typeof Merge }[] = [
  { mode: 'convergent', icon: Merge },
  { mode: 'radial', icon: Orbit },
];

/** "Convergente | Radial" (SDD §14.3): the layout mode, remembered per user. */
function ModeSwitch({ mode, onChange, reduced }: { mode: LayoutMode; onChange: (mode: LayoutMode) => void; reduced: boolean }) {
  const { t } = useTranslation();
  return (
    <div role="radiogroup" aria-label={t('schematic.mode.label')} className="relative flex items-center gap-0.5" data-testid="schematic-mode">
      {MODES.map(({ mode: m, icon: Icon }) => {
        const active = m === mode;
        return (
          <button
            key={m}
            type="button"
            role="radio"
            aria-checked={active}
            title={t(`schematic.mode.${m}Hint`)}
            onClick={() => onChange(m)}
            onKeyDown={(e) => {
              if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
                e.preventDefault();
                e.stopPropagation();
                onChange(m === 'convergent' ? 'radial' : 'convergent');
              }
            }}
            className={`relative flex h-7 items-center gap-1.5 rounded-sm px-2 text-xs font-medium transition-colors ${active ? 'text-fg-1' : 'text-fg-3 hover:bg-hover hover:text-fg-1'}`}
          >
            {active && (
              <motion.span
                layoutId="schematic-mode-indicator"
                aria-hidden
                className="absolute inset-0 rounded-sm border border-[var(--signal)]/25 bg-[var(--signal)]/10"
                transition={reduced ? { duration: 0 } : spring.snappy}
              />
            )}
            <Icon size={13} aria-hidden className="relative" />
            <span className="relative">{t(`schematic.mode.${m}`)}</span>
          </button>
        );
      })}
    </div>
  );
}
