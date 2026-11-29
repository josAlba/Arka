/**
 * The growth of a destination (SDD §14.3 Mac panel, §17): the history of the bytes Arka keeps
 * there, the projection to its capacity and the sentence that explains it. Pure.
 */
import type { StorageGrowthDto } from '@/lib/contracts-stats';
import { DAY_MS, dayStart, niceMax } from './scale';

export interface GrowthSample {
  day: string;
  t: number;
  bytes: number;
  versions: number;
}

export interface Projection {
  t0: number;
  b0: number;
  t1: number;
  b1: number;
  /** The projection reaches the capacity inside the chart. */
  reachesCapacity: boolean;
}

export interface GrowthGeometry {
  samples: GrowthSample[];
  /** Bytes Arka can reach in this destination: what it uses plus what is free. */
  capacity?: number;
  projection?: Projection;
  /** Time domain of the x axis (the projection may extend it). */
  t0: number;
  t1: number;
  /** Top of the y axis. */
  yMax: number;
}

/** How far past the history the projection may go, as a share of the history span. */
export const HORIZON_SHARE = 0.5;

type GrowthInput = Pick<StorageGrowthDto, 'points' | 'usedBytes' | 'freeBytes' | 'bytesPerDay' | 'daysUntilFull' | 'from' | 'to'>;

export function growthGeometry(g: GrowthInput): GrowthGeometry {
  const samples = g.points
    .map((p) => ({ day: p.day, t: dayStart(p.day), bytes: Math.max(0, p.bytes), versions: p.versions }))
    .filter((p) => !Number.isNaN(p.t))
    .sort((a, b) => a.t - b.t);
  const first = samples[0];
  const last = samples[samples.length - 1];
  const from = Date.parse(g.from);
  const to = Date.parse(g.to);
  const t0 = first?.t ?? (Number.isNaN(from) ? 0 : from);
  const tLast = last?.t ?? (Number.isNaN(to) ? t0 + DAY_MS : to);
  const capacity = g.freeBytes !== undefined ? g.usedBytes + g.freeBytes : undefined;
  const maxBytes = samples.reduce((m, s) => Math.max(m, s.bytes), 0);

  let projection: Projection | undefined;
  if (last && g.bytesPerDay !== undefined && g.bytesPerDay > 0 && g.daysUntilFull !== undefined && g.daysUntilFull > 0) {
    const span = Math.max(DAY_MS, tLast - t0);
    const horizon = tLast + span * HORIZON_SHARE;
    const full = tLast + g.daysUntilFull * DAY_MS;
    const t1 = Math.min(full, horizon);
    const reachesCapacity = full <= horizon;
    const b1 = reachesCapacity && capacity !== undefined ? capacity : last.bytes + (g.bytesPerDay * (t1 - tLast)) / DAY_MS;
    projection = { t0: tLast, b0: last.bytes, t1, b1, reachesCapacity };
  }
  const top = Math.max(maxBytes, projection?.b1 ?? 0, projection?.reachesCapacity && capacity !== undefined ? capacity : 0);
  return {
    samples,
    ...(capacity !== undefined ? { capacity } : {}),
    ...(projection ? { projection } : {}),
    t0,
    t1: projection ? projection.t1 : Math.max(tLast, t0 + DAY_MS),
    yMax: niceMax(top),
  };
}

/** The sentence under the chart ("Al ritmo actual, el disco se llena en ~4 meses"). */
export type FillForecast =
  | { kind: 'days' | 'weeks' | 'months' | 'years'; count: number }
  | { kind: 'full' }
  | { kind: 'notGrowing' }
  | { kind: 'rate'; bytesPerDay: number }
  | { kind: 'unknown' };

/**
 * Buckets: less than 2 weeks → days; less than 2 months → weeks; less than 2 years → months;
 * then years. Without a date: it does not grow, it grows towards an unknown capacity, or there
 * is not enough history to say.
 */
export function fillForecast(g: Pick<StorageGrowthDto, 'daysUntilFull' | 'bytesPerDay' | 'points'>): FillForecast {
  const d = g.daysUntilFull;
  if (d !== undefined) {
    if (d <= 0) return { kind: 'full' };
    if (d < 14) return { kind: 'days', count: Math.max(1, Math.ceil(d)) };
    if (d < 60) return { kind: 'weeks', count: Math.round(d / 7) };
    if (d < 730) return { kind: 'months', count: Math.max(2, Math.round(d / 30.44)) };
    return { kind: 'years', count: Math.max(2, Math.round(d / 365.25)) };
  }
  if (g.bytesPerDay === undefined || g.points.length < 2) return { kind: 'unknown' };
  if (g.bytesPerDay <= 0) return { kind: 'notGrowing' };
  return { kind: 'rate', bytesPerDay: g.bytesPerDay };
}
