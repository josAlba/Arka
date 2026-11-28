import { describe, expect, it } from 'vitest';
import type { ContainerDto, ContainerMapDto, ContainerServerDto } from '@/lib/contracts-containers';
import { FOLD_ABOVE, NEW_GROUP, UNGROUPED, buildGraph, groupNodeId, kpis, matchesFilters, reorderedGroups, serverNodeId, type Filters } from './graph';
import { effectiveStatus, metricsProblem, worst } from './status';

const NONE: Filters = { search: '', onlyProblems: false, statuses: [], servers: [], groups: [] };

function server(id: string, extra: Partial<ContainerServerDto> = {}): ContainerServerDto {
  return {
    id,
    name: id,
    host: `${id}.lan`,
    health: 'online',
    identity: { hue: 160, source: 'accent' },
    monitoring: 'onDemand',
    via: 'sftp',
    reachability: 'reachable',
    containerCount: 0,
    runningCount: 0,
    status: 'running',
    problemCount: 0,
    live: true,
    ...extra,
  };
}

function c(serverId: string, name: string, extra: Partial<ContainerDto> = {}): ContainerDto {
  return {
    serverId,
    id: `${serverId}-${name}`.padEnd(64, '0'),
    name,
    image: `${name}:1`,
    state: 'running',
    oomKilled: false,
    health: 'none',
    status: 'running',
    restarts: 0,
    restartLoop: false,
    ports: [],
    changedAt: '2026-11-27T10:00:00Z',
    ...extra,
  };
}

function map(extra: Partial<ContainerMapDto> = {}): ContainerMapDto {
  return {
    paused: false,
    servers: [server('web-01'), server('nas', { live: false, monitoring: 'off', status: 'noData' })],
    groups: [
      { id: 'g1', name: 'Tienda', color: { kind: 'palette', color: 'identity-9' }, hue: 295, position: 0, selectors: [], unmatchedSelectors: [], containerCount: 1, runningCount: 1, status: 'running' },
    ],
    containers: [
      c('web-01', 'shop-db', { project: 'shop', service: 'db', groupId: 'g1', membership: 'exact' }),
      c('web-01', 'shop-api', { project: 'shop', service: 'api', status: 'degraded', state: 'restarting', restartLoop: true, restarts: 4 }),
      c('web-01', 'lonely', { project: 'solo' }),
      c('web-01', 'traefik'),
      c('nas', 'jellyfin', { status: 'noData' }),
    ],
    ...extra,
  };
}

describe('by server', () => {
  it('projects need two containers; the rest hang from the server', () => {
    const g = buildGraph(map(), 'servers', NONE, {});
    const ids = g.nodes.map((n) => n.id);
    expect(ids).toContain('cp:web-01:shop');
    expect(ids).not.toContain('cp:web-01:solo');
    expect(g.edges.some((e) => e.source === serverNodeId('web-01') && e.target.includes('lonely'))).toBe(true);
    expect(g.edges.find((e) => e.target === 'cp:web-01:shop')?.data?.status).toBe('degraded');
    expect(g.shown).toBe(5);
  });

  it('folds a server or a project and starts folded with many servers', () => {
    const folded = buildGraph(map(), 'servers', NONE, { 'web-01': true });
    expect(folded.nodes.filter((n) => n.type === 'ccontainer')).toHaveLength(1);
    const project = buildGraph(map(), 'servers', NONE, { 'p:web-01:shop': true });
    expect(project.nodes.some((n) => n.id.includes('shop-db'))).toBe(false);
    const many = map({ servers: Array.from({ length: FOLD_ABOVE + 1 }, (_, i) => server(`s${i}`)) });
    expect(buildGraph(many, 'servers', NONE, {}).nodes.every((n) => n.type === 'cserver')).toBe(true);
  });

  it('filters and only problems', () => {
    const g = buildGraph(map(), 'servers', { ...NONE, onlyProblems: true }, {});
    expect(g.nodes.filter((n) => n.type === 'ccontainer').map((n) => n.id)).toEqual([expect.stringContaining('shop-api')]);
    expect(matchesFilters(c('web-01', 'db', { image: 'mysql:8.4' }), { ...NONE, search: 'MYSQL' })).toBe(true);
    expect(matchesFilters(c('web-01', 'db'), { ...NONE, groups: [UNGROUPED] })).toBe(true);
  });

  it('packs many servers into balanced columns', () => {
    const servers = Array.from({ length: 8 }, (_, i) => server(`s${i}`));
    const containers = servers.flatMap((s) => [c(s.id, 'a'), c(s.id, 'b'), c(s.id, 'c')]);
    const g = buildGraph(map({ servers, containers }), 'servers', NONE, {});
    const xs = new Set(g.nodes.filter((n) => n.type === 'cserver').map((n) => n.position.x));
    expect(xs.size).toBeGreaterThan(1);
  });
});

describe('by group', () => {
  it('groups in order, "Sin grupo" last and the ghost', () => {
    const g = buildGraph(map(), 'groups', NONE, {});
    const groups = g.nodes.filter((n) => n.type === 'cgroup').sort((a, b) => a.position.y - b.position.y);
    expect(groups.map((n) => n.id)).toEqual([groupNodeId('g1'), groupNodeId(UNGROUPED)]);
    expect(g.nodes.some((n) => n.id === NEW_GROUP)).toBe(true);
    const node = g.nodes.find((n) => n.id.includes('shop-db'));
    expect(node?.data).toMatchObject({ serverName: 'web-01' });
  });

  it('a new order from where a group is dropped', () => {
    const groups = ['a', 'b', 'c'].map((id, position) => ({ ...map().groups[0]!, id, position }));
    const positions = new Map([
      ['a', 100],
      ['b', 300],
    ]);
    expect(reorderedGroups(groups, positions, 'c', 50)).toEqual(['c', 'a', 'b']);
    expect(reorderedGroups(groups, positions, 'c', 999)).toEqual(['a', 'b', 'c']);
  });
});

describe('status', () => {
  it('kpis count only live servers', () => {
    expect(kpis(map())).toMatchObject({ total: 4, running: 3, restarting: 1, failed: 0, unmonitored: 1 });
  });

  it('CPU above 90 % for a minute or memory above 90 % degrade a running container', () => {
    const sample = { id: 'x', cpuPercent: 95, memoryBytes: 10, netRxBps: 0, netTxBps: 0, blockReadBps: 0, blockWriteBps: 0, at: 0 };
    expect(metricsProblem(sample, 0, 30_000)).toBeNull();
    expect(metricsProblem(sample, 0, 60_000)).toBe('hot');
    expect(metricsProblem({ ...sample, cpuPercent: 1, memoryBytes: 95, memoryLimitBytes: 100 }, undefined, 0)).toBe('memory');
    expect(effectiveStatus({ status: 'running' }, 'hot')).toBe('degraded');
    expect(effectiveStatus({ status: 'failed' }, 'hot')).toBe('failed');
    expect(worst(['running', 'failed', 'degraded'])).toBe('failed');
    expect(worst([])).toBe('noData');
  });
});
