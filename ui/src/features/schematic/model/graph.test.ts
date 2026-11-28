import { describe, expect, it } from 'vitest';
import { createMockBackend } from '@/lib/mock';
import { ADD_ID, MAC_ID, aggregateEdgeId, buildGraph, convergenceOffsets, layoutSignature, serverMode } from './graph';
import { computeKpis } from './kpis';
import { onRoute } from './highlight';

function scenario() {
  const backend = createMockBackend({ autoStart: false });
  return backend.engine.schematic(Date.now());
}

describe('buildGraph', () => {
  it('opens web-01 in two branches and integrates single-task servers', () => {
    const g = buildGraph(scenario(), { collapsed: {}, closing: {} });
    const web = g.nodes.find((n) => n.id === 's:srv-web-01');
    const api = g.nodes.find((n) => n.id === 's:srv-api-02');
    expect(web?.kind === 'server' && web.data.mode).toBe('branch');
    expect(api?.kind === 'server' && api.data.mode).toBe('merged');
    expect(g.nodes.filter((n) => n.kind === 'resource').map((n) => n.id)).toEqual(['r:plan-shop', 'r:plan-www']);
    // Each resource has its own line to the Mac; merged servers link directly.
    expect(g.edges.filter((e) => e.kind === 'line' && e.target === MAC_ID)).toHaveLength(6);
    expect(g.edges.find((e) => e.id === 'l:plan-api')?.source).toBe('s:srv-api-02');
    expect(g.nodes.some((n) => n.id === ADD_ID)).toBe(true);
  });

  it('collapsing a server leaves one aggregated line with the most relevant state', () => {
    const g = buildGraph(scenario(), { collapsed: { 'srv-web-01': true }, closing: {} });
    expect(g.nodes.some((n) => n.kind === 'resource')).toBe(false);
    const agg = g.edges.find((e) => e.id === aggregateEdgeId('srv-web-01'));
    expect(agg?.data.state).toBe('copying');
    expect(agg?.data.planIds).toEqual(['plan-shop', 'plan-www']);
  });

  it('keeps the children while the closing animation plays', () => {
    const g = buildGraph(scenario(), { collapsed: { 'srv-web-01': true }, closing: { 'srv-web-01': true } });
    const children = g.nodes.filter((n) => n.kind === 'resource');
    expect(children).toHaveLength(2);
    expect(children.every((n) => n.kind === 'resource' && n.data.closing)).toBe(true);
  });

  it('the layout signature ignores live data but not structure', () => {
    const dto = scenario();
    const a = layoutSignature(buildGraph(dto, { collapsed: {}, closing: {} }));
    const changed = { ...dto, resources: dto.resources.map((r) => ({ ...r, storedBytes: r.storedBytes + 1 })) };
    expect(layoutSignature(buildGraph(changed, { collapsed: {}, closing: {} }))).toBe(a);
    expect(layoutSignature(buildGraph(dto, { collapsed: { 'srv-web-01': true }, closing: {} }))).not.toBe(a);
  });

  it('serverMode', () => {
    expect(serverMode(1, true)).toBe('merged');
    expect(serverMode(2, false)).toBe('branch');
    expect(serverMode(2, true)).toBe('collapsed');
  });
});

describe('convergenceOffsets', () => {
  it('spreads line ends on the Mac ordered by source height', () => {
    const offsets = convergenceOffsets(
      [
        { edgeId: 'b', sourceY: 300 },
        { edgeId: 'a', sourceY: 10 },
        { edgeId: 'c', sourceY: 900 },
      ],
      400,
    );
    expect(offsets.get('a')).toBeLessThan(offsets.get('b') ?? 0);
    expect(offsets.get('b')).toBeLessThan(offsets.get('c') ?? 0);
    expect(offsets.get('b')).toBeCloseTo(0);
  });
});

describe('kpis and highlight', () => {
  it('counts the scenario', () => {
    const k = computeKpis(scenario());
    expect(k).toMatchObject({ enabled: 5, copying: 1, errors: 1, warnings: 1, upToDate: 3 });
  });

  it('lights the route server → resource → Mac only', () => {
    const hover = { kind: 'plan', planId: 'plan-shop', serverId: 'srv-web-01' } as const;
    expect(onRoute(hover, { serverId: 'srv-web-01', planIds: ['plan-shop'] })).toBe(true);
    expect(onRoute(hover, { serverId: 'srv-web-01', planIds: ['plan-www'] })).toBe(false);
    expect(onRoute(hover, { serverId: 'srv-web-01' })).toBe(true);
    expect(onRoute(hover, { isMac: true })).toBe(true);
    expect(onRoute(hover, { serverId: 'srv-api-02', planIds: ['plan-api'] })).toBe(false);
    expect(onRoute(null, { serverId: 'x' })).toBe(true);
  });
});
