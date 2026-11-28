/**
 * Geometry of the step "Cuándo" (SDD §14.9): the visible window, instant ↔ x, snapping the
 * cursor to the versions, keyboard steps and the day ticks of the axis. Pure.
 */
import type { RestoreLaneDto } from '@/lib/contracts';

export type TimeRange = '24h' | '7d' | '30d' | 'all';
export const RANGES: readonly TimeRange[] = ['24h', '7d', '30d', 'all'];

const HOUR = 3_600_000;
const DAY = 24 * HOUR;
const SPAN: Record<Exclude<TimeRange, 'all'>, number> = { '24h': DAY, '7d': 7 * DAY, '30d': 30 * DAY };

export interface TimeWindow {
  from: number;
  to: number;
}

/** Every version instant of the lanes, ascending (restorable or not). */
export function instants(lanes: readonly Pick<RestoreLaneDto, 'versions'>[]): number[] {
  return lanes.flatMap((l) => l.versions.map((v) => Date.parse(v.createdAt))).sort((a, b) => a - b);
}

/**
 * The window shown: the last `range` up to now, with a margin so the points do not sit on the
 * edges. `all` spans from the oldest version.
 */
export function timeWindow(lanes: readonly Pick<RestoreLaneDto, 'versions'>[], now: number, range: TimeRange): TimeWindow {
  const all = instants(lanes);
  const oldest = all[0] ?? now - DAY;
  const span = range === 'all' ? Math.max(HOUR, now - oldest) : SPAN[range];
  const margin = span * 0.04;
  return { from: now - span - margin, to: now + margin };
}

/** The smallest preset range that shows at least `count` versions (or everything). */
export function defaultRange(lanes: readonly Pick<RestoreLaneDto, 'versions'>[], now: number, count = 4): TimeRange {
  const all = instants(lanes);
  for (const r of ['7d', '30d'] as const) {
    if (all.filter((t) => t >= now - SPAN[r]).length >= Math.min(count, all.length)) return r;
  }
  return 'all';
}

export function xOf(t: number, w: TimeWindow, width: number): number {
  return ((t - w.from) / (w.to - w.from)) * width;
}

export function tOf(x: number, w: TimeWindow, width: number): number {
  return w.from + (Math.min(width, Math.max(0, x)) / Math.max(1, width)) * (w.to - w.from);
}

/** The instant of the nearest version within `tolerancePx` of `t`, or `t` itself. */
export function snap(t: number, points: readonly number[], w: TimeWindow, width: number, tolerancePx = 8): number {
  let best = t;
  let bestD = tolerancePx;
  for (const p of points) {
    const d = Math.abs(xOf(p, w, width) - xOf(t, w, width));
    if (d <= bestD) {
      best = p;
      bestD = d;
    }
  }
  return best;
}

/** Keyboard: the previous / next version instant across every lane (←/→). */
export function stepTo(t: number, points: readonly number[], direction: -1 | 1): number | undefined {
  if (direction > 0) return points.find((p) => p > t);
  for (let i = points.length - 1; i >= 0; i--) {
    const p = points[i];
    if (p !== undefined && p < t) return p;
  }
  return undefined;
}

export interface AxisTick {
  t: number;
  /** A midnight (day label) or an hour within a day. */
  kind: 'day' | 'hour';
}

/** Midnights inside the window (thinned to ~`max`), or every 3 h when it spans ≤ 36 h. */
export function axisTicks(w: TimeWindow, max = 10): AxisTick[] {
  const span = w.to - w.from;
  const out: AxisTick[] = [];
  if (span <= 36 * HOUR) {
    const start = new Date(w.from);
    start.setMinutes(0, 0, 0);
    for (let t = start.getTime(); t <= w.to; t += HOUR) {
      if (t < w.from) continue;
      const h = new Date(t).getHours();
      if (h === 0) out.push({ t, kind: 'day' });
      else if (h % 3 === 0) out.push({ t, kind: 'hour' });
    }
    return out;
  }
  const first = new Date(w.from);
  first.setHours(24, 0, 0, 0);
  const days: number[] = [];
  for (let d = new Date(first); d.getTime() <= w.to; d.setDate(d.getDate() + 1)) days.push(d.getTime());
  const every = Math.max(1, Math.ceil(days.length / max));
  return days.filter((_, i) => (days.length - 1 - i) % every === 0).map((t) => ({ t, kind: 'day' }));
}

/** Rough split of a gap for the warning ("45 min", "3 h 20 min", "2 días"). */
export function gapParts(seconds: number): { days: number; hours: number; minutes: number } {
  const minutes = Math.round(seconds / 60);
  return { days: Math.floor(minutes / 1440), hours: Math.floor((minutes % 1440) / 60), minutes: minutes % 60 };
}
