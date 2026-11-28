import { describe, expect, it } from 'vitest';
import { createMockBackend } from '@/lib/mock';
import { MAC_ID, buildGraph, deliveryEdgeId, destinationNodeId, ghostNodeId, layoutSignature } from './graph';
import { onRoute } from './highlight';
import { placeDestinations } from './layout';
import { DELIVERY_STROKE_PX, deliveryState } from './delivery';

function world() {
  const backend = createMockBackend({ autoStart: false });
  const dto = backend.destinations.decorateSchematic(backend.engine.schematic(Date.now()), []);
  return { backend, dto, volumes: backend.destinations.detect() };
}

const NO_EXPANSION = { collapsed: {}, closing: {} };

describe('fourth column (SDD §14.3 "Destinos")', () => {
  it('draws one node and one line Mac → destination per destination besides Este Mac', () => {
    const { dto } = world();
    const g = buildGraph(dto, NO_EXPANSION);
    const nodes = g.nodes.filter((n) => n.kind === 'destination').map((n) => n.id);
    expect(nodes).toEqual([destinationNodeId('dest-usb-azul'), destinationNodeId('dest-nas-oficina')]);
    const usb = g.edges.find((e) => e.id === deliveryEdgeId('dest-usb-azul'));
    expect(usb?.source).toBe(MAC_ID);
    expect(usb?.kind === 'delivery' && usb.data.copy).toBe(true);
    expect(usb?.kind === 'delivery' && usb.data.planIds.sort()).toEqual(['plan-shop', 'plan-www']);
    // The NAS is offline: its line says since when.
    const nas = g.edges.find((e) => e.id === deliveryEdgeId('dest-nas-oficina'));
    expect(nas?.kind === 'delivery' && nas.data.state).toBe('offline');
    expect(nas?.kind === 'delivery' && nas.data.offlineSince).toBeDefined();
  });

  it('with only Este Mac nothing changes', () => {
    const { dto } = world();
    const only = { ...dto, destinations: (dto.destinations ?? []).filter((d) => d.isDefault) };
    const g = buildGraph(only, NO_EXPANSION);
    expect(g.nodes.some((n) => n.kind === 'destination')).toBe(false);
    expect(g.edges.some((e) => e.kind === 'delivery')).toBe(false);
    expect(layoutSignature(g)).toBe(layoutSignature(buildGraph({ ...dto, destinations: undefined }, NO_EXPANSION)));
  });

  it('adds a ghost node for a mounted volume that no destination uses', () => {
    const { dto, volumes } = world();
    const g = buildGraph(dto, NO_EXPANSION, { volumes });
    const ghosts = g.nodes.filter((n) => n.kind === 'ghost').map((n) => n.id);
    expect(ghosts).toEqual([ghostNodeId('5E7F-0A21')]);
  });

  it('places the column right of the Mac, centred on it', () => {
    const { dto, volumes } = world();
    const g = buildGraph(dto, NO_EXPANSION, { volumes });
    const positions = new Map([[MAC_ID, { x: 1000, y: 400 }]]);
    placeDestinations(g, positions);
    const ids = g.nodes.filter((n) => n.kind === 'destination' || n.kind === 'ghost').map((n) => n.id);
    const ys = ids.map((id) => positions.get(id)?.y ?? NaN);
    expect(ids.every((id) => (positions.get(id)?.x ?? 0) > 1000)).toBe(true);
    expect(ys).toEqual([...ys].sort((a, b) => a - b));
  });
});

describe('hover both ways', () => {
  const usb = { destinationId: 'dest-usb-azul', planIds: ['plan-shop', 'plan-www'], serverIds: ['srv-web-01'] };
  it('a destination lights the tasks that keep copies there', () => {
    const hover = { kind: 'destination' as const, ...usb };
    expect(onRoute(hover, { serverId: 'srv-web-01', planIds: ['plan-shop'] })).toBe(true);
    expect(onRoute(hover, { serverId: 'srv-crm-db', planIds: ['plan-crm'] })).toBe(false);
    expect(onRoute(hover, { serverId: 'srv-web-01' })).toBe(true);
    expect(onRoute(hover, usb)).toBe(true);
    expect(onRoute(hover, { destinationId: 'dest-nas-oficina', planIds: ['plan-shop'] })).toBe(false);
    expect(onRoute(hover, { isMac: true })).toBe(true);
  });
  it('a task or a server lights its destinations', () => {
    expect(onRoute({ kind: 'plan', planId: 'plan-shop', serverId: 'srv-web-01' }, usb)).toBe(true);
    expect(onRoute({ kind: 'plan', planId: 'plan-crm', serverId: 'srv-crm-db' }, usb)).toBe(false);
    expect(onRoute({ kind: 'server', serverId: 'srv-web-01' }, usb)).toBe(true);
    expect(onRoute({ kind: 'server', serverId: 'srv-api-02' }, usb)).toBe(false);
  });
});

describe('delivery line', () => {
  it('"Normal" is 2.25 px and delivering turns it copying (not when disabled)', () => {
    expect(DELIVERY_STROKE_PX).toBe(2.25);
    expect(deliveryState('pending', true)).toBe('copying');
    expect(deliveryState('offline', false)).toBe('offline');
    expect(deliveryState('disabled', true)).toBe('disabled');
  });
});
