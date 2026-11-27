/**
 * The live map: React Flow with custom nodes/edges, the particle canvas, dot
 * grid, zoom/pan, minimap, controls ("Reorganizar") and keyboard navigation.
 */
import {
  Background,
  BackgroundVariant,
  MiniMap,
  Panel,
  ReactFlow,
  useReactFlow,
  type Edge,
  type EdgeMouseHandler,
  type Node,
  type NodeMouseHandler,
  type OnNodesChange,
} from '@xyflow/react';
import { LayoutGrid, Maximize, Minus, Plus } from 'lucide-react';
import { motion } from 'motion/react';
import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, smooth, spring } from '@/design-system/motion';
import { IconButton } from '@/design-system/primitives';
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
import { containerAt } from '../model/layout';
import { lineColor } from '../model/lineStates';
import { ACCENT_HUE, identityTones } from '@/design-system/identity';
import { useTheme } from '@/design-system/useTheme';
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

const nodeTypes = {
  server: ServerNode,
  resource: ResourceNode,
  mac: MacNode,
  add: AddServerNode,
  serverGroup: GroupNode,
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

/** Fit padding that keeps the graph clear of the dock and the edges of the canvas. */
function fitPadding(empty = false, grouped = false) {
  const dock = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--dock-h')) || 0;
  // Empty schematic: the Mac moves right so the invitation has room on the left.
  if (empty) return { top: '80px', bottom: '80px', left: '48%', right: '8%' } as const;
  // With groups, the chips bar sits on top of the canvas.
  return { top: grouped ? '68px' : '24px', bottom: `${Math.round(dock + 64)}px`, left: '56px', right: '56px' } as const;
}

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
  const moveNode = useSchematicUi((s) => s.moveNode);
  const reorganize = useSchematicUi((s) => s.reorganize);
  const setAddServerOpen = useSchematicUi((s) => s.setAddServerOpen);
  const focusRequest = useSchematicUi((s) => s.focusRequest);
  const toggleGroupCollapsed = useSchematicUi((s) => s.toggleGroupCollapsed);
  const setDropTarget = useSchematicUi((s) => s.setDropTarget);
  const setReorder = useSchematicUi((s) => s.setReorder);
  const setDragging = useSchematicUi((s) => s.setDragging);
  const groupActions = useGroupActions();
  const reorderGroups = useReorderServerGroups();
  const toast = useToasts((s) => s.push);
  const [spin, setSpin] = useState(0);

  const empty = dto.servers.length === 0;
  const selection = useSchematicUi((s) => s.selection);

  // First fit once the layout is on screen (and the dock had a moment to appear).
  const fitted = useRef(false);
  useEffect(() => {
    if (!flow.ready || fitted.current) return;
    fitted.current = true;
    void rf.fitView({ padding: fitPadding(empty, flow.graph.grouped), maxZoom: empty ? 0.9 : 1, duration: 0 });
    const id = setTimeout(() => void rf.fitView({ padding: fitPadding(empty, flow.graph.grouped), maxZoom: empty ? 0.9 : 1, duration: reduced ? 0 : 400 }), 350);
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
      flow.release();
      return;
    }
    flow.release();
    const group = dto.groups?.find((g) => g.id === key);
    groupActions.moveServer(node.data.server, group ? group.id : null, group?.name ?? t('groups.ungrouped'));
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

  const onNodesChange = useCallback<OnNodesChange>(
    (changes) => {
      for (const change of changes.getByType('position')) {
        if (!change.position) continue;
        flow.setDragPosition(change.id, change.position.x, change.position.y);
        const node = flow.graph.grouped ? flow.graph.nodes.find((n) => n.id === change.id) : undefined;
        const done = change.dragging === false;
        if (node?.kind === 'server') dragServer(node, change.position.x, change.position.y, done);
        else if (node?.kind === 'group' || node?.kind === 'folded') dragGroup(node, change.position.x, change.position.y, done);
        else if (!flow.graph.grouped && done) {
          moveNode(change.id, change.position);
          flow.release();
        }
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps -- the drag helpers read the latest flow
    [flow, moveNode],
  );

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
      else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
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
    [flow.nodes, flow.edges, open],
  );

  const doReorganize = () => {
    setSpin((s) => s + 1);
    reorganize();
    setTimeout(() => void rf.fitView({ padding: fitPadding(false, flow.graph.grouped), maxZoom: 1, duration: reduced ? 0 : 700 }), 80);
  };

  return (
    <div className="absolute inset-0" onKeyDown={onKeyDown}>
      <ReactFlow
        nodes={flow.nodes}
        edges={flow.edges}
        nodeTypes={nodeTypes}
        edgeTypes={edgeTypes}
        onNodesChange={onNodesChange}
        onNodeClick={onNodeClick}
        onNodeMouseEnter={onNodeMouseEnter}
        onNodeMouseLeave={clearHover}
        onEdgeMouseEnter={onEdgeMouseEnter}
        onEdgeMouseLeave={clearHover}
        onPaneClick={() => select(null)}
        minZoom={0.06}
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
        <Background variant={BackgroundVariant.Dots} gap={22} size={1.5} color="var(--grid-dot)" bgColor="var(--bg-0)" />
        {!reduced && <ParticleLayer />}
        {!empty && (
        <Panel position="bottom-left" style={{ marginBottom: 'calc(var(--dock-h, 0px) + 12px)' }}>
          <div
            role="toolbar"
            aria-label={t('schematic.controls.label')}
            className="glass flex items-center gap-0.5 rounded-md border border-border-1 p-1 shadow-float"
          >
            <IconButton size="sm" label={t('schematic.controls.zoomOut')} icon={<Minus size={14} />} onClick={() => void rf.zoomOut({ duration: 200 })} />
            <IconButton size="sm" label={t('schematic.controls.zoomIn')} icon={<Plus size={14} />} onClick={() => void rf.zoomIn({ duration: 200 })} />
            <IconButton
              size="sm"
              label={t('schematic.controls.fit')}
              icon={<Maximize size={13} />}
              onClick={() => void rf.fitView({ padding: fitPadding(false, flow.graph.grouped), maxZoom: 1, duration: reduced ? 0 : 500 })}
            />
            <span className="mx-1 h-4 w-px bg-border-2" aria-hidden />
            <button
              type="button"
              onClick={doReorganize}
              className="flex h-7 items-center gap-1.5 rounded-sm px-2 text-xs font-medium text-fg-2 transition-colors hover:bg-hover hover:text-fg-1"
            >
              <motion.span
                animate={{ rotate: spin * 180 }}
                transition={reduced ? reducedPreset : spring.snappy}
                className="grid place-items-center"
              >
                <LayoutGrid size={13} aria-hidden />
              </motion.span>
              {t('schematic.controls.reorganize')}
            </button>
          </div>
        </Panel>
        )}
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
            return 'var(--border-2)';
          }}
          ariaLabel={null}
        />
        )}
      </ReactFlow>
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
