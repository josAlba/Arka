import { describe, expect, it } from 'vitest';
import type { StorageSliceDto } from '@/lib/contracts-stats';
import { arcCentroid, arcPath, sunburstLayout, TAU } from './sunburst';

const slices: StorageSliceDto[] = [
  { serverId: 'web', planId: 'shop', bytes: 400, versions: 7 },
  { serverId: 'web', planId: 'www', bytes: 200, versions: 7 },
  { serverId: 'crm', planId: 'crm', bytes: 300, versions: 5 },
  { serverId: 'old', planId: 'gone', bytes: 0, versions: 0 },
  { serverId: 'legacy', planId: 'legacy', bytes: 100, versions: 2 },
];

describe('sunburstLayout', () => {
  const layout = sunburstLayout(slices);

  it('sorts servers and their tasks by bytes and drops empty slices', () => {
    expect(layout.total).toBe(1000);
    expect(layout.servers.map((s) => s.serverId)).toEqual(['web', 'crm', 'legacy']);
    expect(layout.plans.map((p) => p.planId)).toEqual(['shop', 'www', 'crm', 'legacy']);
  });

  it('closes the circle in both rings', () => {
    const span = (arcs: { start: number; end: number }[]) => arcs.reduce((sum, a) => sum + (a.end - a.start), 0);
    expect(span(layout.servers)).toBeCloseTo(TAU, 10);
    expect(span(layout.plans)).toBeCloseTo(TAU, 10);
    expect(layout.servers[0]?.start).toBe(0);
    expect(layout.servers[layout.servers.length - 1]?.end).toBe(TAU);
  });

  it('spans each server exactly over its tasks', () => {
    for (const server of layout.servers) {
      const own = layout.plans.filter((p) => p.serverId === server.serverId);
      expect(own[0]?.start).toBeCloseTo(server.start, 10);
      expect(own[own.length - 1]?.end).toBeCloseTo(server.end, 10);
      expect(own.reduce((sum, p) => sum + p.bytes, 0)).toBe(server.bytes);
      expect(own.reduce((sum, p) => sum + p.versions, 0)).toBe(server.versions);
    }
    expect(layout.servers[0]?.end).toBeCloseTo(0.6 * TAU, 10);
  });

  it('is empty without bytes', () => {
    expect(sunburstLayout([{ serverId: 'a', planId: 'b', bytes: 0, versions: 0 }])).toEqual({ total: 0, servers: [], plans: [] });
  });
});

describe('arcPath', () => {
  it('starts at 12 o’clock and turns clockwise', () => {
    // A quarter from the top to 3 o'clock, radii 10 → 20 around (50, 50).
    expect(arcPath(50, 50, 10, 20, 0, Math.PI / 2)).toBe('M50 30 A20 20 0 0 1 70 50 L60 50 A10 10 0 0 0 50 40 Z');
  });

  it('uses the large arc flag beyond half a turn', () => {
    expect(arcPath(0, 0, 1, 2, 0, Math.PI * 1.5)).toContain(' 0 1 1 ');
  });

  it('draws a full turn as two halves', () => {
    expect(arcPath(0, 0, 1, 2, 0, TAU).match(/M/g)).toHaveLength(2);
  });

  it('finds the middle of a segment', () => {
    expect(arcCentroid(0, 0, 10, 20, 0, Math.PI)).toEqual([15, 0]);
  });
});
