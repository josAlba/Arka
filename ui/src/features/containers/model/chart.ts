/**
 * Geometry of the history charts of a container (24 h / 7 d / 30 d): the time window, the
 * runs of consecutive points (a gap is never drawn across), the scale and the ticks. Pure:
 * `HistoryChart` draws with it on a canvas.
 */
import type { MetricsHistoryRange } from '@/lib/contracts-containers';

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

export const RANGE_MS: Record<MetricsHistoryRange, number> = { '24h': DAY, '7d': 7 * DAY, '30d': 30 * DAY };
export const STEP_MS: Record<MetricsHistoryRange, number> = { '24h': MINUTE, '7d': HOUR, '30d': HOUR };

/** The window shown: it ends at the current step, so missing recent points read as a gap. */
export function timeWindow(range: MetricsHistoryRange, now: number): { t0: number; t1: number } {
  const step = STEP_MS[range];
  const t1 = Math.floor(now / step) * step;
  return { t0: t1 - RANGE_MS[range] + step, t1 };
}

/**
 * Runs `[start, end)` of points with no gap between them: two points further apart than one
 * and a half steps belong to different runs (nobody was watching in between).
 */
export function gapRuns(times: readonly number[], step: number): [number, number][] {
  const runs: [number, number][] = [];
  let start = 0;
  for (let i = 1; i <= times.length; i++) {
    const prev = times[i - 1] ?? 0;
    const cur = times[i];
    if (cur === undefined || cur - prev > step * 1.5) {
      if (i > start) runs.push([start, i]);
      start = i;
    }
  }
  return runs;
}

/** The smallest "nice" number ≥ `v` (1, 2, 2.5, 5 × 10ⁿ); 1 for nothing. */
export function niceCeil(v: number): number {
  if (!Number.isFinite(v) || v <= 0) return 1;
  const exp = Math.floor(Math.log10(v));
  const base = 10 ** exp;
  for (const m of [1, 2, 2.5, 5, 10]) if (m * base >= v * (1 - 1e-9)) return m * base;
  return 10 * base;
}

/** The top of the scale: the largest value (and the limit, if drawn), rounded up nicely. */
export function scaleMax(values: readonly number[], extra?: number): number {
  let max = extra ?? 0;
  for (const v of values) if (v > max) max = v;
  return niceCeil(max);
}

/** Pixel position of a time and of a value inside a plot area. */
export function xOf(t: number, t0: number, t1: number, left: number, width: number): number {
  return left + ((t - t0) / Math.max(1, t1 - t0)) * width;
}

export function yOf(v: number, max: number, top: number, height: number): number {
  return top + height - (Math.max(0, Math.min(v, max)) / max) * height;
}

/**
 * Times of the vertical guides: every 6 h (24 h), every day (7 d) or every week (30 d), at a
 * local midnight or hour so they read as round times.
 */
export function timeTicks(range: MetricsHistoryRange, t0: number, t1: number): number[] {
  const every = range === '24h' ? 6 * HOUR : range === '7d' ? DAY : 7 * DAY;
  const first = new Date(t0);
  if (range === '24h') first.setHours(Math.ceil(first.getHours() / 6) * 6, 0, 0, 0);
  else first.setHours(24, 0, 0, 0);
  const ticks: number[] = [];
  for (let t = first.getTime(); t <= t1; ) {
    if (t >= t0) ticks.push(t);
    const next = new Date(t);
    // Calendar steps (a DST day has 23 or 25 hours).
    if (range === '24h') next.setHours(next.getHours() + 6);
    else next.setDate(next.getDate() + every / DAY);
    t = next.getTime();
  }
  return ticks;
}

/** Index of the point closest in time (`-1` without points). */
export function nearestIndex(times: readonly number[], t: number): number {
  if (times.length === 0) return -1;
  let lo = 0;
  let hi = times.length - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if ((times[mid] ?? 0) < t) lo = mid + 1;
    else hi = mid;
  }
  const prev = lo - 1;
  if (prev >= 0 && Math.abs((times[prev] ?? 0) - t) <= Math.abs((times[lo] ?? 0) - t)) return prev;
  return lo;
}
