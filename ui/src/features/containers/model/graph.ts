/**
 * The graph of the Containers tab (SDD §14.8), pure: nodes, edges and a column layout.
 *
 * - **By server**: servers → compose projects (when two or more containers share the
 *   label) → containers; a container without a project hangs from its server.
 * - **By group**: the user groups in their order, "Sin grupo" last and the ghost
 *   "+ Nuevo grupo" → containers (each one with the name of its server).
 * - Folded servers, projects and groups show one aggregated line; with more than 12
 *   servers everything starts folded.
 */
import type { Edge, Node } from '@xyflow/react';
import type { ContainerDto, ContainerGroupDto, ContainerMapDto, ContainerServerDto, ContainerStatus } from '@/lib/contracts-containers';
import type { ContainerView } from '../store';
import { isProblem, worst } from './status';

export const UNGROUPED = '__ungrouped__';
export const NEW_GROUP = '__new_group__';

export const SIZE = {
  server: { width: 300, height: 116 },
  project: { width: 236, height: 76 },
  container: { width: 312, height: 140 },
  containerCompact: { width: 312, height: 100 },
  group: { width: 288, height: 104 },
  ghost: { width: 288, height: 56 },
} as const;

const COLUMN = { left: 0, middle: 380, right: 700 } as const;
const ROW_GAP = 14;
const BLOCK_GAP = 44;
/** More servers than this: everything starts folded. */
export const FOLD_ABOVE = 12;

export interface ServerNodeData extends Record<string, unknown> {
  server: ContainerServerDto;
  /** The global pause. */
  paused: boolean;
  folded: boolean;
  /** Most relevant status of what is shown (folded: of all its containers). */
  status: ContainerStatus;
  count: number;
}

export interface ProjectNodeData extends Record<string, unknown> {
  serverId: string;
  project: string;
  containers: ContainerDto[];
  status: ContainerStatus;
  folded: boolean;
  live: boolean;
}

export interface ContainerNodeData extends Record<string, unknown> {
  container: ContainerDto;
  live: boolean;
  /** Name of its server (by-group view). */
  serverName?: string;
  group?: ContainerGroupDto;
}

export interface GroupNodeData extends Record<string, unknown> {
  group?: ContainerGroupDto;
  /** "Sin grupo". */
  ungrouped: boolean;
  containers: ContainerDto[];
  status: ContainerStatus;
  folded: boolean;
}

export type FlowNode =
  | Node<ServerNodeData, 'cserver'>
  | Node<ProjectNodeData, 'cproject'>
  | Node<ContainerNodeData, 'ccontainer'>
  | Node<GroupNodeData, 'cgroup'>
  | Node<Record<string, never>, 'cghost'>;

export interface StatusEdgeData extends Record<string, unknown> {
  status: ContainerStatus;
  /** The container at the end, for the traffic particles. */
  containerId?: string;
}

export type FlowEdge = Edge<StatusEdgeData, 'cstatus'>;

export interface Filters {
  search: string;
  onlyProblems: boolean;
  statuses: readonly ContainerStatus[];
  servers: readonly string[];
  groups: readonly string[];
}

export function matchesFilters(c: ContainerDto, f: Filters): boolean {
  const q = f.search.trim().toLowerCase();
  if (q && !c.name.toLowerCase().includes(q) && !c.image.toLowerCase().includes(q)) return false;
  if (f.onlyProblems && !isProblem(c.status)) return false;
  if (f.statuses.length > 0 && !f.statuses.includes(c.status)) return false;
  if (f.servers.length > 0 && !f.servers.includes(c.serverId)) return false;
  if (f.groups.length > 0 && !f.groups.includes(c.groupId ?? UNGROUPED)) return false;
  return true;
}

export const serverNodeId = (id: string) => `cs:${id}`;
export const projectNodeId = (serverId: string, project: string) => `cp:${serverId}:${project}`;
export const containerNodeId = (serverId: string, id: string) => `cc:${serverId}:${id}`;
export const groupNodeId = (id: string) => `cg:${id}`;

export interface Graph {
  nodes: FlowNode[];
  edges: FlowEdge[];
  /** Containers drawn (after the filters). */
  shown: number;
}

function containerHeight(live: boolean): number {
  return live ? SIZE.container.height : SIZE.containerCompact.height;
}

function edge(source: string, target: string, status: ContainerStatus, containerId?: string): FlowEdge {
  return {
    id: `${source}->${target}`,
    source,
    target,
    type: 'cstatus',
    data: { status, ...(containerId ? { containerId } : {}) },
    selectable: false,
    focusable: false,
  };
}

/** Folded by the user, or by default with many servers. */
export function isFolded(key: string, folded: Readonly<Record<string, boolean>>, defaultFolded: boolean): boolean {
  return folded[key] ?? defaultFolded;
}

/**
 * Builds the graph. `folded` holds the explicit choices (server id, `p:<server>:<project>`,
 * group id); without one, servers start folded when there are more than 12.
 */
export function buildGraph(map: ContainerMapDto, view: ContainerView, filters: Filters, folded: Readonly<Record<string, boolean>>): Graph {
  return view === 'groups' ? byGroup(map, filters, folded) : byServer(map, filters, folded);
}

function byServer(map: ContainerMapDto, filters: Filters, folded: Readonly<Record<string, boolean>>): Graph {
  const nodes: FlowNode[] = [];
  const edges: FlowEdge[] = [];
  const many = map.servers.length > FOLD_ABOVE;
  const groups = new Map(map.groups.map((g) => [g.id, g]));
  let shown = 0;
  // Each server is a block (laid out from y = 0) packed later into balanced columns.
  const blocks: { nodes: FlowNode[]; height: number }[] = [];
  // Servers with live data first, then by name.
  const ordered = [...map.servers].sort((a, b) => Number(b.live) - Number(a.live) || a.name.localeCompare(b.name));
  for (const server of ordered) {
    const y = 0;
    const start = nodes.length;
    if (filters.servers.length > 0 && !filters.servers.includes(server.id)) continue;
    const all = map.containers.filter((c) => c.serverId === server.id);
    const visible = all.filter((c) => matchesFilters(c, filters));
    const filtering = filters.search.trim() !== '' || filters.onlyProblems || filters.statuses.length > 0 || filters.groups.length > 0;
    if (filtering && visible.length === 0) continue;
    const sid = serverNodeId(server.id);
    const fold = isFolded(server.id, folded, many);
    const status = server.live ? worst((fold ? all : visible).map((c) => c.status)) : 'noData';
    const top = y;
    if (fold) {
      nodes.push({
        id: sid,
        type: 'cserver',
        position: { x: COLUMN.left, y },
        data: { server, paused: map.paused, folded: true, status, count: all.length },
        width: SIZE.server.width,
        height: SIZE.server.height,
      });
      blocks.push({ nodes: nodes.splice(start), height: SIZE.server.height });
      continue;
    }
    // Projects with two or more containers; the rest hang from the server.
    const byProject = new Map<string, ContainerDto[]>();
    for (const c of visible) if (c.project) byProject.set(c.project, [...(byProject.get(c.project) ?? []), c]);
    const projects = [...byProject.entries()].filter(([, list]) => list.length >= 2).sort(([a], [b]) => a.localeCompare(b));
    const inProject = new Set(projects.flatMap(([, list]) => list.map((c) => c.id)));
    const standalone = visible.filter((c) => !inProject.has(c.id));
    let cy = y;
    for (const [project, list] of projects) {
      const key = `p:${server.id}:${project}`;
      const pfold = isFolded(key, folded, false);
      const pid = projectNodeId(server.id, project);
      const pstatus = server.live ? worst(list.map((c) => c.status)) : 'noData';
      const start = cy;
      if (!pfold) {
        for (const c of list) {
          const h = containerHeight(server.live);
          const id = containerNodeId(server.id, c.id);
          nodes.push({
            id,
            type: 'ccontainer',
            position: { x: COLUMN.right, y: cy },
            data: { container: c, live: server.live, ...(c.groupId && groups.get(c.groupId) ? { group: groups.get(c.groupId) } : {}) },
            width: SIZE.container.width,
            height: h,
          });
          edges.push(edge(pid, id, c.status, c.id));
          cy += h + ROW_GAP;
          shown++;
        }
      } else {
        cy += SIZE.project.height + ROW_GAP;
      }
      const end = cy - ROW_GAP;
      nodes.push({
        id: pid,
        type: 'cproject',
        position: { x: COLUMN.middle, y: Math.round((start + end) / 2 - SIZE.project.height / 2) },
        data: { serverId: server.id, project, containers: list, status: pstatus, folded: pfold, live: server.live },
        width: SIZE.project.width,
        height: SIZE.project.height,
      });
      edges.push(edge(sid, pid, pstatus));
    }
    for (const c of standalone) {
      const h = containerHeight(server.live);
      const id = containerNodeId(server.id, c.id);
      nodes.push({
        id,
        type: 'ccontainer',
        position: { x: COLUMN.right, y: cy },
        data: { container: c, live: server.live, ...(c.groupId && groups.get(c.groupId) ? { group: groups.get(c.groupId) } : {}) },
        width: SIZE.container.width,
        height: h,
      });
      edges.push(edge(sid, id, c.status, c.id));
      cy += h + ROW_GAP;
      shown++;
    }
    const bottom = Math.max(cy - ROW_GAP, top + SIZE.server.height);
    nodes.push({
      id: sid,
      type: 'cserver',
      position: { x: COLUMN.left, y: Math.round((top + bottom) / 2 - SIZE.server.height / 2) },
      data: { server, paused: map.paused, folded: false, status, count: all.length },
      width: SIZE.server.width,
      height: SIZE.server.height,
    });
    blocks.push({ nodes: nodes.splice(start), height: bottom - top });
  }
  pack(blocks, nodes);
  // Servers first: React Flow draws later nodes above earlier ones.
  nodes.sort((a, b) => order(a) - order(b));
  return { nodes, edges, shown };
}

const BLOCK_WIDTH = COLUMN.right + SIZE.container.width;
const LANE_GAP = 140;

/**
 * Packs the server blocks into balanced columns (each block in the shortest one, in
 * order), so many servers read on a wide screen instead of one tall strip.
 */
function pack(blocks: { nodes: FlowNode[]; height: number }[], out: FlowNode[]): void {
  const total = blocks.reduce((sum, b) => sum + b.height + BLOCK_GAP, 0);
  const lanes = Math.max(1, Math.min(4, Math.round(Math.sqrt((total * 1.7) / BLOCK_WIDTH)), blocks.length));
  const heights = new Array<number>(lanes).fill(0);
  for (const block of blocks) {
    const lane = heights.indexOf(Math.min(...heights));
    const dx = lane * (BLOCK_WIDTH + LANE_GAP);
    const dy = heights[lane] ?? 0;
    for (const n of block.nodes) out.push({ ...n, position: { x: n.position.x + dx, y: n.position.y + dy } } as FlowNode);
    heights[lane] = dy + block.height + BLOCK_GAP;
  }
}

function order(n: FlowNode): number {
  return n.type === 'cserver' || n.type === 'cgroup' ? 0 : n.type === 'cproject' ? 1 : 2;
}

function byGroup(map: ContainerMapDto, filters: Filters, folded: Readonly<Record<string, boolean>>): Graph {
  const nodes: FlowNode[] = [];
  const edges: FlowEdge[] = [];
  const servers = new Map(map.servers.map((s) => [s.id, s]));
  const columns: { key: string; group?: ContainerGroupDto }[] = [
    ...[...map.groups].sort((a, b) => a.position - b.position).map((g) => ({ key: g.id, group: g })),
    { key: UNGROUPED },
  ];
  let y = 0;
  let shown = 0;
  for (const { key, group } of columns) {
    const members = map.containers.filter((c) => (c.groupId ?? UNGROUPED) === key);
    const visible = members.filter((c) => matchesFilters(c, filters));
    const filtering = filters.search.trim() !== '' || filters.onlyProblems || filters.statuses.length > 0 || filters.servers.length > 0;
    if (filters.groups.length > 0 && !filters.groups.includes(key)) continue;
    // "Sin grupo" without containers is not drawn; a user group always is (drop target).
    if (!group && members.length === 0) continue;
    if (filtering && visible.length === 0 && !group) continue;
    const gid = groupNodeId(key);
    const fold = isFolded(`g:${key}`, folded, false);
    const status = worst(members.map((c) => c.status));
    const top = y;
    let cy = y;
    if (!fold) {
      // Big groups wrap their containers in up to three columns.
      const cols = visible.length <= 3 ? 1 : visible.length <= 8 ? 2 : 3;
      const rowHeights: number[] = [];
      visible.forEach((c, i) => {
        const server = servers.get(c.serverId);
        const live = server?.live ?? false;
        const h = containerHeight(live);
        const row = Math.floor(i / cols);
        const col = i % cols;
        const rowTop = cy + rowHeights.slice(0, row).reduce((sum, x) => sum + x + ROW_GAP, 0);
        rowHeights[row] = Math.max(rowHeights[row] ?? 0, h);
        const id = containerNodeId(c.serverId, c.id);
        nodes.push({
          id,
          type: 'ccontainer',
          position: { x: COLUMN.middle + 40 + col * (SIZE.container.width + 28), y: rowTop },
          data: { container: c, live, ...(server ? { serverName: server.name } : {}), ...(group ? { group } : {}) },
          width: SIZE.container.width,
          height: h,
        });
        edges.push(edge(gid, id, c.status, c.id));
        shown++;
      });
      cy += rowHeights.reduce((sum, x) => sum + x + ROW_GAP, 0);
    }
    const bottom = Math.max(cy - ROW_GAP, top + SIZE.group.height);
    nodes.push({
      id: gid,
      type: 'cgroup',
      position: { x: COLUMN.left, y: Math.round((top + bottom) / 2 - SIZE.group.height / 2) },
      data: { ...(group ? { group } : {}), ungrouped: !group, containers: members, status, folded: fold },
      width: SIZE.group.width,
      height: SIZE.group.height,
      draggable: Boolean(group),
    });
    y = bottom + BLOCK_GAP;
  }
  nodes.push({
    id: NEW_GROUP,
    type: 'cghost',
    position: { x: COLUMN.left, y },
    data: {},
    width: SIZE.ghost.width,
    height: SIZE.ghost.height,
    draggable: false,
  });
  nodes.sort((a, b) => order(a) - order(b));
  return { nodes, edges, shown };
}

/** The new order of the groups after dragging `dragged` to height `y` (by centre). */
export function reorderedGroups(groups: readonly ContainerGroupDto[], positions: ReadonlyMap<string, number>, dragged: string, y: number): string[] {
  const sorted = [...groups].sort((a, b) => a.position - b.position);
  const others = sorted.filter((g) => g.id !== dragged);
  const index = others.findIndex((g) => (positions.get(g.id) ?? 0) > y);
  const ids = others.map((g) => g.id);
  ids.splice(index < 0 ? ids.length : index, 0, dragged);
  return ids;
}

/** KPIs of the strip (SDD §14.8). */
export function kpis(map: ContainerMapDto) {
  const live = new Set(map.servers.filter((s) => s.live).map((s) => s.id));
  const observed = map.containers.filter((c) => live.has(c.serverId));
  return {
    running: observed.filter((c) => c.status === 'running' || c.status === 'starting').length,
    total: observed.length,
    restarting: observed.filter((c) => c.state === 'restarting' || c.restartLoop).length,
    failed: observed.filter((c) => c.status === 'failed').length,
    unmonitored: map.servers.filter((s) => !s.live).length,
  };
}
