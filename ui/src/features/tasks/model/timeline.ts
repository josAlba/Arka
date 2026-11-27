/**
 * Geometry of the 90-day retention preview: time scale, density (one mark per
 * version or one column per day), the lanes that explain why a version is kept
 * and the calendar ticks. Pure functions over `RetentionPreviewDto`.
 */
import type { RetentionPolicyDto, RetentionPreviewPointDto, RetentionReason } from '@/lib/contracts';

const DAY_MS = 86_400_000;

/** Lanes shown under the main track, top to bottom. */
export type LaneId = 'pinned' | 'keepLast' | 'keepWithin' | 'daily' | 'weekly' | 'monthly' | 'yearly' | 'minKeep' | 'noRules';
export const LANE_ORDER: readonly LaneId[] = ['pinned', 'keepLast', 'keepWithin', 'daily', 'weekly', 'monthly', 'yearly', 'minKeep', 'noRules'];

export const LANE_COLOR: Record<LaneId, string> = {
  pinned: 'var(--rule-pinned)',
  keepLast: 'var(--rule-last)',
  keepWithin: 'var(--rule-within)',
  daily: 'var(--rule-daily)',
  weekly: 'var(--rule-weekly)',
  monthly: 'var(--rule-monthly)',
  yearly: 'var(--rule-yearly)',
  minKeep: 'var(--fg-2)',
  noRules: 'var(--rule-last)',
};

/** Color of a reason chip (reasons and lanes share ids; `latest` uses the accent). */
export const REASON_COLOR: Record<RetentionReason, string> = {
  pinned: LANE_COLOR.pinned,
  latest: 'var(--accent)',
  keepLast: LANE_COLOR.keepLast,
  keepWithin: LANE_COLOR.keepWithin,
  daily: LANE_COLOR.daily,
  weekly: LANE_COLOR.weekly,
  monthly: LANE_COLOR.monthly,
  yearly: LANE_COLOR.yearly,
  noRules: LANE_COLOR.noRules,
  minKeep: LANE_COLOR.minKeep,
};

/** Rules of the policy, plus the reasons that actually occur (pinned, min_keep). */
export function activeLanes(policy: RetentionPolicyDto, points: readonly Pick<RetentionPreviewPointDto, 'reasons'>[]): LaneId[] {
  const present = new Set<RetentionReason>();
  for (const p of points) for (const r of p.reasons) present.add(r);
  const lanes = new Set<LaneId>();
  if (present.has('pinned')) lanes.add('pinned');
  if (policy.keepLast !== undefined) lanes.add('keepLast');
  if (policy.keepWithinDays !== undefined) lanes.add('keepWithin');
  if (policy.gfs) {
    if (policy.gfs.daily > 0) lanes.add('daily');
    if (policy.gfs.weekly > 0) lanes.add('weekly');
    if (policy.gfs.monthly > 0) lanes.add('monthly');
    if (policy.gfs.yearly > 0) lanes.add('yearly');
  }
  if (present.has('minKeep')) lanes.add('minKeep');
  if (lanes.size === 0 || present.has('noRules')) lanes.add('noRules');
  return LANE_ORDER.filter((l) => lanes.has(l));
}

/** Linear time → x scale over [from, to] mapped to [x0, x1]. */
export function timeScale(from: number, to: number, x0: number, x1: number): (t: number) => number {
  const span = Math.max(1, to - from);
  return (t) => x0 + ((Math.min(to, Math.max(from, t)) - from) / span) * (x1 - x0);
}

/** One mark per version when it stays readable, else one column per day. */
export type Density = 'versions' | 'days';

export function chooseDensity(count: number, days: number, width: number): Density {
  if (count === 0) return 'versions';
  const perDay = count / Math.max(1, days);
  const spacing = width / Math.max(1, count);
  return perDay <= 2.5 && spacing >= 3 ? 'versions' : 'days';
}

export interface Mark {
  key: string;
  /** Start (ms) of the version or of the day. */
  at: number;
  x: number;
  total: number;
  kept: number;
  bytes: number;
  keptBytes: number;
  /** Union of the reasons that keep something in the mark. */
  reasons: RetentionReason[];
  /** Index range in the points array [first, last]. */
  first: number;
  last: number;
}

function startOfDay(t: number): number {
  const d = new Date(t);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

/** Marks to draw: one per version, or per local day (dense schedules). */
export function buildMarks(points: readonly RetentionPreviewPointDto[], density: Density, x: (t: number) => number): Mark[] {
  const marks: Mark[] = [];
  points.forEach((p, i) => {
    const at = Date.parse(p.at);
    const key = density === 'versions' ? `v${i}` : `d${startOfDay(at)}`;
    const last = marks.at(-1);
    if (density === 'days' && last && last.key === key) {
      last.total += 1;
      last.kept += p.kept ? 1 : 0;
      last.bytes += p.bytes;
      last.keptBytes += p.kept ? p.bytes : 0;
      for (const r of p.reasons) if (!last.reasons.includes(r)) last.reasons.push(r);
      last.last = i;
      return;
    }
    const dayStart = startOfDay(at);
    marks.push({
      key,
      at: density === 'versions' ? at : dayStart,
      x: density === 'versions' ? x(at) : x(dayStart + DAY_MS / 2),
      total: 1,
      kept: p.kept ? 1 : 0,
      bytes: p.bytes,
      keptBytes: p.kept ? p.bytes : 0,
      reasons: [...p.reasons],
      first: i,
      last: i,
    });
  });
  return marks;
}

/** Does a mark have at least one version kept by `lane`? */
export function markInLane(mark: Pick<Mark, 'reasons'>, lane: LaneId): boolean {
  return mark.reasons.includes(lane);
}

export interface Tick {
  at: number;
  kind: 'month' | 'week';
}

/** Month starts (labelled) and Monday week starts (minor) within [from, to]. */
export function calendarTicks(from: number, to: number): Tick[] {
  const ticks: Tick[] = [];
  const d = new Date(from);
  d.setHours(0, 0, 0, 0);
  while (d.getTime() <= to) {
    if (d.getTime() >= from) {
      if (d.getDate() === 1) ticks.push({ at: d.getTime(), kind: 'month' });
      else if (d.getDay() === 1) ticks.push({ at: d.getTime(), kind: 'week' });
    }
    d.setDate(d.getDate() + 1);
  }
  return ticks;
}

/** Index of the mark closest to `px` (pointer / keyboard navigation). */
export function nearestMark(marks: readonly Pick<Mark, 'x'>[], px: number): number {
  let best = -1;
  let dist = Infinity;
  marks.forEach((m, i) => {
    const d = Math.abs(m.x - px);
    if (d < dist) {
      dist = d;
      best = i;
    }
  });
  return best;
}
