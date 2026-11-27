/**
 * The canvas of the tab: React Flow with the container nodes and status lines, the dot
 * grid and zoom/pan. In the by-group view a container (or a whole project, by its menu)
 * is dragged onto a group to move it; groups are reordered by dragging them in their
 * column. Positions animate with the layout (`spring.soft`; a 120 ms fade with reduced
 * motion).
 */
import {
  Background,
  BackgroundVariant,
  Panel,
  ReactFlow,
  useNodesState,
  useNodesInitialized,
  useReactFlow,
  type Node,
  type NodeMouseHandler,
  type OnNodeDrag,
} from '@xyflow/react';
import { Maximize, Minus, Plus } from 'lucide-react';
import { useCallback, useEffect, useMemo, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { IconButton } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { ContainerMapDto } from '@/lib/contracts-containers';
import { errorText } from '@/lib/errors';
import { useReorderContainerGroups } from '@/lib/ipc-containers';
import { useToasts } from '@/shell/toasts';
import { useDropTarget } from '../hooks/useDropTarget';
import { useMoveContainer } from '../hooks/useMoveContainer';
import { UNGROUPED, reorderedGroups, serverNodeId, type ContainerNodeData, type FlowEdge, type FlowNode, type GroupNodeData } from '../model/graph';
import { useContainersUi } from '../store';
import { StatusEdge } from './edges/StatusEdge';
import { ContainerNode } from './nodes/ContainerNode';
import { ContainerGroupNode, NewGroupNode } from './nodes/GroupNode';
import { ContainerProjectNode } from './nodes/ProjectNode';
import { ContainerServerNode } from './nodes/ServerNode';

const nodeTypes = { cserver: ContainerServerNode, cproject: ContainerProjectNode, ccontainer: ContainerNode, cgroup: ContainerGroupNode, cghost: NewGroupNode };
const edgeTypes = { cstatus: StatusEdge };

function center(n: Node) {
  return { x: n.position.x + (n.width ?? 0) / 2, y: n.position.y + (n.height ?? 0) / 2 };
}

/** Fit padding that keeps the graph clear of the run dock (it floats over the canvas). */
function fitPadding() {
  const dock = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--dock-h')) || 0;
  return { top: '24px', bottom: `${Math.round(dock + 48)}px`, left: '48px', right: '48px' } as const;
}

export function ContainerCanvas({ map, nodes: layout, edges }: { map: ContainerMapDto; nodes: FlowNode[]; edges: FlowEdge[] }) {
  const { t } = useTranslation('containers');
  const { t: tg } = useTranslation();
  const rf = useReactFlow();
  const { reduced } = useMotionPreference();
  const [nodes, setNodes, onNodesChange] = useNodesState<Node>(layout);
  const view = useContainersUi((s) => s.view);
  const select = useContainersUi((s) => s.select);
  const togglePicked = useContainersUi((s) => s.togglePicked);
  const focusServerId = useContainersUi((s) => s.focusServerId);
  const focusServer = useContainersUi((s) => s.focusServer);
  const setOver = useDropTarget((s) => s.set);
  const move = useMoveContainer();
  const reorder = useReorderContainerGroups();
  const toast = useToasts((s) => s.push);
  const fitted = useRef<string>('');

  // The layout follows the data; a drag only moves a node until it is dropped.
  useEffect(() => setNodes(layout), [layout, setNodes]);

  // Fit once per layout shape, when the nodes are measured; the timers set `fitted` so a
  // re-run of the effect (another dependency changing) cannot cancel the fit for good.
  const shape = useMemo(() => `${view}:${layout.length}`, [view, layout.length]);
  const measured = useNodesInitialized();
  useEffect(() => {
    if (!measured || layout.length === 0 || fitted.current === shape) return;
    const fit = (duration: number) => void rf.fitView({ padding: fitPadding(), maxZoom: 1, minZoom: 0.15, duration });
    const first = setTimeout(() => fit(0), 30);
    const id = setTimeout(() => {
      fitted.current = shape;
      fit(reduced ? 0 : 400);
    }, 350);
    return () => {
      clearTimeout(first);
      clearTimeout(id);
    };
  }, [shape, measured, layout.length, rf, reduced]);

  // The badge of the schematic: center on its server.
  useEffect(() => {
    if (!focusServerId) return;
    const id = setTimeout(() => {
      void rf.fitView({ nodes: [{ id: serverNodeId(focusServerId) }], padding: 1.2, maxZoom: 1, duration: reduced ? 0 : 600 });
      focusServer(null);
    }, 250);
    return () => clearTimeout(id);
  }, [focusServerId, rf, reduced, focusServer]);

  // The group under the pointer (not under the card: it is grabbed anywhere).
  const groupUnder = useCallback(
    (event: MouseEvent | TouchEvent, dragged: Node) => {
      const point = 'touches' in event ? (event.touches[0] ?? event.changedTouches[0]) : event;
      if (!point) return undefined;
      const p = rf.screenToFlowPosition({ x: point.clientX, y: point.clientY });
      return nodes.find((n) => {
        if (n.type !== 'cgroup' || n.id === dragged.id) return false;
        return p.x >= n.position.x - 24 && p.x <= n.position.x + (n.width ?? 0) + 24 && p.y >= n.position.y - 16 && p.y <= n.position.y + (n.height ?? 0) + 16;
      });
    },
    [nodes, rf],
  );

  const onNodeDrag = useCallback<OnNodeDrag>(
    (event, node) => {
      if (node.type === 'ccontainer') setOver(groupUnder(event, node)?.id ?? null);
    },
    [groupUnder, setOver],
  );

  const onNodeDragStop = useCallback<OnNodeDrag>(
    (event, node) => {
      setOver(null);
      if (node.type === 'ccontainer') {
        const target = groupUnder(event, node);
        const c = (node.data as ContainerNodeData).container; // a `ccontainer` node always carries its container
        if (target) {
          const g = (target.data as GroupNodeData).group; // a `cgroup` node carries its group (absent for "Sin grupo")
          const to = g?.id ?? null;
          if ((c.groupId ?? null) !== to) move({ kind: 'container', serverId: c.serverId, name: c.name }, to, c.name, g?.name ?? null);
        }
      } else if (node.type === 'cgroup') {
        const g = (node.data as GroupNodeData).group; // see above
        if (g) {
          const positions = new Map(
            nodes.filter((n) => n.type === 'cgroup' && n.id !== node.id).map((n) => [((n.data as GroupNodeData).group?.id ?? UNGROUPED), center(n).y]),
          );
          const order = reorderedGroups(map.groups, positions, g.id, center(node).y);
          const current = [...map.groups].sort((a, b) => a.position - b.position).map((x) => x.id);
          if (order.join() !== current.join()) {
            reorder.mutate(order, { onError: (e) => toast({ tone: 'err', text: t('toast.failed', { message: errorText(tg, e) }) }) });
          }
        }
      }
      // Back to the layout (the read model moves the node where it belongs).
      setNodes(layout);
    },
    [groupUnder, layout, map.groups, move, nodes, reorder, setNodes, setOver, t, tg, toast],
  );

  const onNodeClick = useCallback<NodeMouseHandler>(
    (event, node) => {
      if (node.type !== 'ccontainer') return;
      const c = (node.data as ContainerNodeData).container; // see onNodeDragStop
      if (event.shiftKey) togglePicked({ serverId: c.serverId, containerId: c.id });
      else select({ serverId: c.serverId, containerId: c.id });
    },
    [select, togglePicked],
  );

  return (
    <ReactFlow
      nodes={nodes}
      edges={edges}
      nodeTypes={nodeTypes}
      edgeTypes={edgeTypes}
      onNodesChange={onNodesChange}
      onNodeDrag={onNodeDrag}
      onNodeDragStop={onNodeDragStop}
      onNodeClick={onNodeClick}
      nodesConnectable={false}
      nodesDraggable={view === 'groups'}
      elementsSelectable={false}
      minZoom={0.15}
      maxZoom={1.6}
      proOptions={{ hideAttribution: true }}
      className="containers-canvas"
      data-testid="containers-canvas"
    >
      <Background variant={BackgroundVariant.Dots} gap={22} size={1} color="var(--grid-dot, var(--border-2))" />
      <Panel position="bottom-left" style={{ marginBottom: 'calc(var(--dock-h, 0px) + 12px)' }} className="glass flex items-center gap-0.5 rounded-md border border-border-1 p-1">
        <IconButton size="sm" variant="ghost" label={t('controls.zoomOut')} icon={<Minus size={14} />} onClick={() => void rf.zoomOut({ duration: 200 })} />
        <IconButton size="sm" variant="ghost" label={t('controls.zoomIn')} icon={<Plus size={14} />} onClick={() => void rf.zoomIn({ duration: 200 })} />
        <IconButton size="sm" variant="ghost" label={t('controls.fit')} icon={<Maximize size={14} />} onClick={() => void rf.fitView({ padding: fitPadding(), maxZoom: 1, duration: reduced ? 0 : 400 })} />
      </Panel>
    </ReactFlow>
  );
}
