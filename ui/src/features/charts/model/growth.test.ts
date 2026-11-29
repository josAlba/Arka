import { describe, expect, it } from 'vitest';
import type { StorageGrowthDto } from '@/lib/contracts-stats';
import { fillForecast, growthGeometry } from './growth';
import { DAY_MS } from './scale';

const GB = 1e9;

function growth(days: number, perDay: number, extra: Partial<StorageGrowthDto> = {}): StorageGrowthDto {
  const start = Date.UTC(2026, 9, 29);
  const points = Array.from({ length: days }, (_, i) => ({
    day: new Date(start + i * DAY_MS).toISOString().slice(0, 10),
    bytes: 10 * GB + i * perDay,
    versions: 10 + i,
  }));
  const used = points[points.length - 1]?.bytes ?? 0;
  return {
    destinationId: 'mac',
    range: 'days30',
    from: new Date(start).toISOString(),
    to: new Date(start + days * DAY_MS).toISOString(),
    points,
    usedBytes: used,
    versions: 10 + days,
    breakdown: [],
    ...extra,
  };
}

describe('growthGeometry', () => {
  it('projects up to the capacity when it is close', () => {
    // 30 days of history, 1 GB/day, 10 days of space left.
    const g = growth(30, GB, { freeBytes: 10 * GB, totalBytes: 500 * GB, bytesPerDay: GB, daysUntilFull: 10 });
    const geo = growthGeometry(g);
    expect(geo.samples).toHaveLength(30);
    expect(geo.capacity).toBe(g.usedBytes + 10 * GB);
    expect(geo.projection).toMatchObject({ reachesCapacity: true, b0: g.usedBytes, b1: g.usedBytes + 10 * GB });
    expect(geo.projection?.t1).toBe((geo.samples[29]?.t ?? 0) + 10 * DAY_MS);
    expect(geo.t1).toBe(geo.projection?.t1);
    expect(geo.yMax).toBeGreaterThanOrEqual(geo.capacity ?? Infinity);
  });

  it('stops the projection at the horizon when the capacity is far', () => {
    const g = growth(31, GB, { freeBytes: 400 * GB, bytesPerDay: GB, daysUntilFull: 400 });
    const geo = growthGeometry(g);
    const last = geo.samples[30]?.t ?? 0;
    expect(geo.projection?.reachesCapacity).toBe(false);
    // Half of the 30 days of history.
    expect(geo.projection?.t1).toBe(last + 15 * DAY_MS);
    expect(geo.projection?.b1).toBe(g.usedBytes + 15 * GB);
  });

  it('has no projection when it does not grow', () => {
    const geo = growthGeometry(growth(10, 0, { freeBytes: GB, bytesPerDay: 0 }));
    expect(geo.projection).toBeUndefined();
    expect(geo.t1).toBe(geo.samples[9]?.t);
  });

  it('copes with an empty history', () => {
    const geo = growthGeometry(growth(0, 0));
    expect(geo.samples).toEqual([]);
    expect(geo.t1).toBeGreaterThan(geo.t0);
    expect(geo.yMax).toBe(1);
  });
});

describe('fillForecast', () => {
  const f = (daysUntilFull?: number, bytesPerDay?: number, points = 10) =>
    fillForecast({
      ...(daysUntilFull !== undefined ? { daysUntilFull } : {}),
      ...(bytesPerDay !== undefined ? { bytesPerDay } : {}),
      points: Array.from({ length: points }, (_, i) => ({ day: `2026-11-${String(i + 1).padStart(2, '0')}`, bytes: i, versions: i })),
    });

  it('rounds the time to the closest meaningful unit', () => {
    expect(f(0.4, GB)).toEqual({ kind: 'days', count: 1 });
    expect(f(5.2, GB)).toEqual({ kind: 'days', count: 6 });
    expect(f(14, GB)).toEqual({ kind: 'weeks', count: 2 });
    expect(f(59, GB)).toEqual({ kind: 'weeks', count: 8 });
    expect(f(60, GB)).toEqual({ kind: 'months', count: 2 });
    expect(f(122, GB)).toEqual({ kind: 'months', count: 4 });
    expect(f(729, GB)).toEqual({ kind: 'months', count: 24 });
    expect(f(730, GB)).toEqual({ kind: 'years', count: 2 });
    expect(f(3650, GB)).toEqual({ kind: 'years', count: 10 });
  });

  it('says when it is already full', () => {
    expect(f(0, GB)).toEqual({ kind: 'full' });
  });

  it('explains why there is no date', () => {
    expect(f(undefined, 0)).toEqual({ kind: 'notGrowing' });
    expect(f(undefined, -GB)).toEqual({ kind: 'notGrowing' });
    expect(f(undefined, GB)).toEqual({ kind: 'rate', bytesPerDay: GB });
    expect(f(undefined, undefined)).toEqual({ kind: 'unknown' });
    expect(f(undefined, GB, 1)).toEqual({ kind: 'unknown' });
  });
});
