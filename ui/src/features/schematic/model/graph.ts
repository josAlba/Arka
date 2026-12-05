/**
 * Turns the `SchematicDto` read model into the graph the schematic draws:
 * servers → resources → this Mac (SDD §14.3 "Expansión servidor → recursos").
 * With server groups (§14.3 "Grupos de servidores"), servers live inside a container per
 * group (plus "Sin grupo"); a folded group is one compact node with one aggregated line.
 * Pure: no React, no layout (positions come from ELK in layout.ts).
 */
import { tierDensity, tierStroke } from '@/features/destinations/model/speed';
import {
  UNGROUPED,
  type LineState,
  type ResourceNodeDto,
  type SchematicDto,
  type ServerGroupDto,
  type ServerNodeDto,
  type TransitDto,
} from '@/lib/contracts';
import type { DestinationDto, SchematicVolume } from '@/lib/contracts-destinations';
import { ACCENT_HUE } from '@/design-system/identity';
import { hasFourthColumn, unknownVolumes } from '@/features/destinations/model/destinations';
import type { LineEnds } from './geometry';
import { aggregateLineState } from './lineStates';
import { aggregateTransit } from './transit';

export const MAC_ID = 'mac';
export const ADD_ID = 'add-server';

export const serverNodeId = (serverId: string) => `s:${serverId}`;
export const resourceNodeId = (planId: string) => `r:${planId}`;
export const lineEdgeId = (planId: string) => `l:${planId}`;
export const branchEdgeId = (planId: string) => `b:${planId}`;
export const aggregateEdgeId = (serverId: string) => `a:${serverId}`;
/** Key of a group container: the group id, or `UNGROUPED` for "Sin grupo". */
export const groupKeyOf = (server: Pick<ServerNodeDto, 'groupId'>) => server.groupId ?? UNGROUPED;
export const groupNodeId = (key: string) => `g:${key}`;
export const foldedGroupNodeId = (key: string) => `gf:${key}`;
export const groupEdgeId = (key: string) => `ga:${key}`;
/** The fourth column (SDD §14.3 "Destinos"). */
export const destinationNodeId = (destinationId: string) => `d:${destinationId}`;
export const ghostNodeId = (volumeUuid: string) => `dg:${volumeUuid}`;
export const deliveryEdgeId = (destinationId: string) => `dl:${destinationId}`;
/** Route key of a folded group's line (hover highlight). */
export const groupRouteId = (key: string) => `group:${key}`;

/** Fixed node sizes: ELK lays out with them and the cards render at them. */
export const NODE_SIZE = {
  server: { width: 236, height: 96 },
  /** Server + its only resource side by side (wide, low: keeps the column short). */
  merged: { width: 548, height: 124 },
  resource: { width: 316, height: 124 },
  mac: { width: 340, height: 416 },
  add: { width: 268, height: 56 },
  /** A folded group: header, counts and state mini-indicators (as wide as the containers). */
  folded: { width: 720, height: 96 },
  /** A destination of the fourth column. */
  destination: { width: 264, height: 132 },
  /** "¿Usar KINGSTON como destino?" */
  ghost: { width: 264, height: 76 },
} as const;

/** Inner padding of a group container (the header lives in `top`). */
export const GROUP_PADDING = { top: 60, right: 18, bottom: 18, left: 18 } as const;
/** Height of an empty container ("Sin grupo" with no servers, a new group). */
export const EMPTY_GROUP_BODY = 56;

/**
 * - `merged`: one task → the resource lives inside the server card.
 * - `branch`: several tasks, expanded → one child node per resource.
 * - `collapsed`: several tasks, folded → one aggregated line.
 */
export type ServerMode = 'merged' | 'branch' | 'collapsed';

export interface ServerNodeData extends Record<string, unknown> {
  server: ServerNodeDto;
  resources: ResourceNodeDto[];
  mode: ServerMode;
  aggregate: LineState;
  closing: boolean;
  /** Container of the server, when the schematic has groups. */
  groupKey?: string;
}

/** A group container (drawn behind its servers). */
export interface GroupNodeData extends Record<string, unknown> {
  key: string;
  /** `null` = "Sin grupo". */
  group: ServerGroupDto | null;
  servers: ServerNodeDto[];
  resources: ResourceNodeDto[];
  aggregate: LineState;
  /** Node ids drawn inside (servers and resources). */
  memberIds: string[];
  /** Playing the fold animation (members travel into the header). */
  closing: boolean;
}

/** A folded group: one compact node with one aggregated line. */
export interface FoldedGroupNodeData extends Record<string, unknown> {
  key: string;
  group: ServerGroupDto;
  servers: ServerNodeDto[];
  resources: ResourceNodeDto[];
  aggregate: LineState;
}

export interface ResourceNodeData extends Record<string, unknown> {
  resource: ResourceNodeDto;
  server: ServerNodeDto;
  index: number;
  closing: boolean;
}

export interface MacNodeData extends Record<string, unknown> {
  local: SchematicDto['localNode'];
  empty: boolean;
}

export type AddNodeData = Record<string, unknown>;

export interface DestinationNodeData extends Record<string, unknown> {
  destination: DestinationDto;
  /** Plans that keep copies here (hover highlight). */
  planIds: string[];
  serverIds: string[];
  index: number;
}

export interface GhostNodeData extends Record<string, unknown> {
  volume: SchematicVolume;
  index: number;
}

export type GraphNode =
  | { id: string; kind: 'group'; data: GroupNodeData; parentId?: undefined }
  | { id: string; kind: 'folded'; data: FoldedGroupNodeData; parentId?: undefined }
  | { id: string; kind: 'server'; data: ServerNodeData; parentId?: undefined }
  | { id: string; kind: 'resource'; data: ResourceNodeData; parentId: string }
  | { id: string; kind: 'mac'; data: MacNodeData; parentId?: undefined }
  | { id: string; kind: 'add'; data: AddNodeData; parentId?: undefined }
  | { id: string; kind: 'destination'; data: DestinationNodeData; parentId?: undefined }
  | { id: string; kind: 'ghost'; data: GhostNodeData; parentId?: undefined };

export interface LineEdgeData extends Record<string, unknown> {
  /** Radial: the end points (a spoke towards the Mac), instead of the handles. */
  ends?: LineEnds;
  state: LineState;
  /** OKLCH hue of the identity colour the line is painted with (SDD §14.3). */
  hue: number;
  /** When the server went offline (the ⦸ badge says since when). */
  offlineSince?: string;
  planIds: string[];
  serverId: string;
  title: string;
  /** Size of the source, for particle density. */
  sizeBytes: number;
  /** Vertical offset of the end point on the Mac (convergence funnel). */
  targetOffset: number;
  index: number;
  closing: boolean;
  /** Transit lock (SDD §14.3): absent for this same Mac. */
  transit?: TransitDto;
}

export interface BranchEdgeData extends Record<string, unknown> {
  /** Radial: the end points (a spoke towards the Mac), instead of the handles. */
  ends?: LineEnds;
  state: LineState;
  hue: number;
  planIds: string[];
  serverId: string;
  index: number;
  closing: boolean;
}

/** The line Mac → destination: the same states as the resource lines (SDD §14.3). */
export interface DeliveryEdgeData extends Record<string, unknown> {
  /** Radial: the end points (a spoke towards the Mac), instead of the handles. */
  ends?: LineEnds;
  state: LineState;
  hue: number;
  destinationId: string;
  title: string;
  planIds: string[];
  serverIds: string[];
  /** It is a copy of every task that uses it (the small "copia" label). */
  copy: boolean;
  /** At-rest padlock slot (SDD §16.1). */
  encrypted: boolean;
  offlineSince?: string;
  index: number;
  closing: boolean;
  /**
   * Base stroke width in px (the next wave sets it from the measured speed of the
   * destination; "Copiando" adds 1 px plus the glow). Default: "Normal", 2.25 px.
   */
  strokeWidth?: number;
  /** Particle density factor (1 = "Normal"). */
  particleDensity?: number;
}

export type GraphEdge =
  | { id: string; kind: 'line'; source: string; target: string; data: LineEdgeData }
  | { id: string; kind: 'branch'; source: string; target: string; data: BranchEdgeData }
  | { id: string; kind: 'delivery'; source: string; target: string; data: DeliveryEdgeData };

export interface Graph {
  nodes: GraphNode[];
  edges: GraphEdge[];
  /** The schematic has groups: servers live in containers. */
  grouped: boolean;
}

export interface ExpansionState {
  collapsed: Readonly<Record<string, boolean>>;
  /** Servers playing their closing animation (children still on screen). */
  closing: Readonly<Record<string, boolean>>;
  /** Fold servers the user has not opened or closed explicitly. */
  defaultCollapsed?: boolean;
  /** Folded groups (by key). */
  collapsedGroups?: Readonly<Record<string, boolean>>;
  /** Groups playing their fold animation. */
  closingGroups?: Readonly<Record<string, boolean>>;
  /** Groups hidden by the chips (view filter, data unchanged). */
  hiddenGroups?: Readonly<Record<string, boolean>>;
}

export function serverMode(resourceCount: number, collapsed: boolean): ServerMode {
  if (resourceCount <= 1) return 'merged';
  return collapsed ? 'collapsed' : 'branch';
}

/** What the schematic draws besides the read model: the volumes mounted now (ghost nodes). */
export interface GraphExtras {
  volumes?: readonly SchematicVolume[];
}

export function buildGraph(dto: SchematicDto, expansion: ExpansionState, extras: GraphExtras = {}): Graph {
  const nodes: GraphNode[] = [];
  const edges: GraphEdge[] = [];
  const byServer = new Map<string, ResourceNodeDto[]>();
  for (const r of dto.resources) {
    const list = byServer.get(r.serverId) ?? [];
    list.push(r);
    byServer.set(r.serverId, list);
  }
  const counter = { line: 0 };
  const groups = [...(dto.groups ?? [])].sort((a, b) => a.position - b.position);

  if (groups.length === 0) {
    for (const server of dto.servers) addServer(server, byServer, expansion, nodes, edges, counter);
  } else {
    const containers: { key: string; group: ServerGroupDto | null }[] = [
      ...groups.map((g) => ({ key: g.id, group: g })),
      { key: UNGROUPED, group: null },
    ];
    const known = new Set(groups.map((g) => g.id));
    for (const { key, group } of containers) {
      if (expansion.hiddenGroups?.[key]) continue;
      const servers = dto.servers.filter((s) => (known.has(s.groupId ?? '') ? s.groupId : UNGROUPED) === key);
      const resources = servers.flatMap((s) => byServer.get(s.id) ?? []);
      const aggregate = aggregateLineState(resources.map((r) => r.lineState));
      const closing = expansion.closingGroups?.[key] === true;
      if (group && expansion.collapsedGroups?.[key] && !closing) {
        const id = foldedGroupNodeId(key);
        nodes.push({ id, kind: 'folded', data: { key, group, servers, resources, aggregate } });
        edges.push({
          id: groupEdgeId(key),
          kind: 'line',
          source: id,
          target: MAC_ID,
          // Folded, the aggregated line takes the colour of the group.
          data: lineData(
            aggregate,
            group.identity.hue,
            resources.map((r) => r.id),
            groupRouteId(key),
            group.name,
            resources.reduce((sum, r) => sum + (r.sizeBytes ?? 0), 0),
            counter.line++,
            false,
          ),
        });
        continue;
      }
      const container: GraphNode = {
        id: groupNodeId(key),
        kind: 'group',
        data: { key, group, servers, resources, aggregate, memberIds: [], closing },
      };
      nodes.push(container);
      const first = nodes.length;
      for (const server of servers) addServer(server, byServer, expansion, nodes, edges, counter, key, closing);
      container.data.memberIds = nodes.slice(first).map((n) => n.id);
    }
  }

  // Transit lock of every line: from the resources it carries.
  const byPlan = new Map(dto.resources.map((r) => [r.id, r]));
  for (const edge of edges) {
    if (edge.kind !== 'line') continue;
    const transit = aggregateTransit(edge.data.planIds.map((id) => byPlan.get(id)?.transit));
    if (transit) edge.data.transit = transit;
  }

  nodes.push({ id: MAC_ID, kind: 'mac', data: { local: dto.localNode, empty: dto.servers.length === 0 } });
  if (dto.servers.length > 0) nodes.push({ id: ADD_ID, kind: 'add', data: {} });
  addDestinations(dto, extras, nodes, edges);
  return { nodes, edges, grouped: groups.length > 0 };
}

/**
 * The fourth column: one node per destination besides Este Mac (with only Este Mac it lives in
 * the Mac node and nothing changes), one line Mac → destination each, and a ghost node per
 * volume mounted that no destination uses.
 */
function addDestinations(dto: SchematicDto, extras: GraphExtras, nodes: GraphNode[], edges: GraphEdge[]): void {
  const destinations = hasFourthColumn(dto.destinations) ? (dto.destinations ?? []).filter((d) => !d.isDefault) : [];
  let index = 0;
  for (const d of destinations) {
    const users = dto.resources.filter((r) => (r.targets ?? []).some((t) => t.destinationId === d.id));
    const planIds = users.map((r) => r.id);
    const serverIds = [...new Set(users.map((r) => r.serverId))];
    const copy = users.length > 0 && users.every((r) => (r.targets ?? []).some((t) => t.destinationId === d.id && t.role === 'copy'));
    const id = destinationNodeId(d.id);
    nodes.push({ id, kind: 'destination', data: { destination: d, planIds, serverIds, index } });
    edges.push({
      id: deliveryEdgeId(d.id),
      kind: 'delivery',
      source: MAC_ID,
      target: id,
      data: {
        state: d.lineState,
        hue: ACCENT_HUE,
        destinationId: d.id,
        title: d.name,
        planIds,
        serverIds,
        copy,
        encrypted: d.encrypted,
        // The "autopista" of a fast destination: thickness and particles by tier (SDD §6.11.1).
        strokeWidth: tierStroke(d.speed.tier),
        particleDensity: tierDensity(d.speed.tier),
        ...(d.lineState === 'offline' && d.statusSince ? { offlineSince: d.statusSince } : {}),
        index,
        closing: false,
      },
    });
    index++;
  }
  for (const v of unknownVolumes(extras.volumes)) {
    nodes.push({ id: ghostNodeId(v.uuid), kind: 'ghost', data: { volume: v, index: index++ } });
  }
}

/** A server node, its resources and their lines (merged, branched or folded). */
function addServer(
  server: ServerNodeDto,
  byServer: Map<string, ResourceNodeDto[]>,
  expansion: ExpansionState,
  nodes: GraphNode[],
  edges: GraphEdge[],
  counter: { line: number },
  groupKey?: string,
  groupClosing = false,
): void {
  const resources = byServer.get(server.id) ?? [];
  const closing = expansion.closing[server.id] === true || groupClosing;
  const folded = expansion.collapsed[server.id] ?? expansion.defaultCollapsed ?? false;
  const mode = serverMode(resources.length, folded && expansion.closing[server.id] !== true);
  const aggregate = aggregateLineState(resources.map((r) => r.lineState));
  const sId = serverNodeId(server.id);
  nodes.push({
    id: sId,
    kind: 'server',
    data: { server, resources, mode, aggregate, closing: groupClosing, ...(groupKey !== undefined ? { groupKey } : {}) },
  });

  if (mode === 'merged') {
    const r = resources[0];
    if (r) {
      edges.push({
        id: lineEdgeId(r.id),
        kind: 'line',
        source: sId,
        target: MAC_ID,
        data: lineData(r.lineState, hueOf(r, server), [r.id], server.id, r.title, r.sizeBytes ?? 0, counter.line++, groupClosing, server.offlineSince),
      });
    }
    return;
  }

  if (mode === 'collapsed') {
    edges.push({
      id: aggregateEdgeId(server.id),
      kind: 'line',
      source: sId,
      target: MAC_ID,
      data: lineData(
        aggregate,
        server.identity.hue,
        resources.map((r) => r.id),
        server.id,
        server.name,
        resources.reduce((sum, r) => sum + (r.sizeBytes ?? 0), 0),
        counter.line++,
        groupClosing,
        server.offlineSince,
      ),
    });
    return;
  }

  resources.forEach((r, index) => {
    const rId = resourceNodeId(r.id);
    nodes.push({ id: rId, kind: 'resource', parentId: sId, data: { resource: r, server, index, closing } });
    edges.push({
      id: branchEdgeId(r.id),
      kind: 'branch',
      source: sId,
      target: rId,
      data: { state: r.lineState, hue: hueOf(r, server), planIds: [r.id], serverId: server.id, index, closing },
    });
    edges.push({
      id: lineEdgeId(r.id),
      kind: 'line',
      source: rId,
      target: MAC_ID,
      data: lineData(r.lineState, hueOf(r, server), [r.id], server.id, r.title, r.sizeBytes ?? 0, counter.line++, closing, server.offlineSince),
    });
  });
}

/** Hue of a resource line: the resource's resolved identity, else its server's. */
function hueOf(resource: ResourceNodeDto, server: ServerNodeDto): number {
  return resource.identity?.hue ?? server.identity.hue;
}

function lineData(
  state: LineState,
  hue: number,
  planIds: string[],
  serverId: string,
  title: string,
  sizeBytes: number,
  index: number,
  closing: boolean,
  offlineSince?: string,
): LineEdgeData {
  return { state, hue, planIds, serverId, title, sizeBytes, targetOffset: 0, index, closing, ...(offlineSince ? { offlineSince } : {}) };
}

export function nodeSize(node: GraphNode): { width: number; height: number } {
  switch (node.kind) {
    case 'server':
      return node.data.mode === 'merged' ? NODE_SIZE.merged : NODE_SIZE.server;
    case 'resource':
      return NODE_SIZE.resource;
    case 'mac':
      return NODE_SIZE.mac;
    case 'add':
      return NODE_SIZE.add;
    case 'folded':
      return NODE_SIZE.folded;
    case 'destination':
      return NODE_SIZE.destination;
    case 'ghost':
      return NODE_SIZE.ghost;
    case 'group':
      // Containers take the size of their members: the layout computes it.
      return { width: 0, height: 0 };
  }
}

/** Signature of what changes the layout (ids, kinds, sizes and links) — not live data. */
export function layoutSignature(graph: Graph): string {
  const n = graph.nodes.map((node) => {
    const s = nodeSize(node);
    const group = node.kind === 'server' && node.data.groupKey !== undefined ? `@${node.data.groupKey}` : '';
    return `${node.id}:${s.width}x${s.height}${group}`;
  });
  const e = graph.edges.map((edge) => `${edge.source}>${edge.target}`);
  return `${n.join('|')}#${e.join('|')}`;
}

/**
 * Spreads the end points of the lines on the Mac's left side, ordered by the
 * source's vertical position, so they converge like a funnel without piling up.
 */
export function convergenceOffsets(
  sources: { edgeId: string; sourceY: number }[],
  macHeight: number,
): Map<string, number> {
  const sorted = [...sources].sort((a, b) => a.sourceY - b.sourceY);
  const n = sorted.length;
  const span = Math.min(macHeight * 0.36, Math.max(0, n - 1) * 12);
  const out = new Map<string, number>();
  sorted.forEach((s, i) => out.set(s.edgeId, n <= 1 ? 0 : -span / 2 + (span * i) / (n - 1)));
  return out;
}
