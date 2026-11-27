/**
 * 12-week heatmap of the Registro (SDD §14.4): one cell per local day, columns
 * are ISO weeks (Monday on top), intensity = successful copies, failures are
 * counted apart so they can be marked. Pure.
 */
import type { RunOutcomeDto } from '@/lib/contracts';
import { addDays, dayKey, startOfDay, startOfIsoWeek } from './days';

export const HEATMAP_WEEKS = 12;

export interface HeatDay {
  key: string;
  /** Local midnight. */
  start: number;
  ok: number;
  failed: number;
  warnings: number;
  cancelled: number;
  /** 0 = no successful copy … 4 = busiest day. */
  level: 0 | 1 | 2 | 3 | 4;
  today: boolean;
  future: boolean;
}

export interface Heatmap {
  /** Columns (weeks, oldest first) of 7 days (Monday → Sunday). */
  weeks: HeatDay[][];
  from: number;
  maxOk: number;
  totals: { ok: number; failed: number; warnings: number; cancelled: number };
}

/** First day shown: the Monday `weeks - 1` weeks before the current one. */
export function heatmapStart(now: number, weeks = HEATMAP_WEEKS): number {
  return addDays(startOfIsoWeek(now), -7 * (weeks - 1));
}

export function levelOf(ok: number, max: number): HeatDay['level'] {
  if (ok <= 0 || max <= 0) return 0;
  const l = Math.ceil((ok / max) * 4);
  return Math.min(4, Math.max(1, l)) as HeatDay['level']; // clamped to 1..4 above
}

export function aggregateHeatmap(outcomes: readonly RunOutcomeDto[], now: number, weeks = HEATMAP_WEEKS): Heatmap {
  const from = heatmapStart(now, weeks);
  const today = startOfDay(now);
  const buckets = new Map<string, { ok: number; failed: number; warnings: number; cancelled: number }>();
  const totals = { ok: 0, failed: 0, warnings: 0, cancelled: 0 };
  for (const o of outcomes) {
    const at = Date.parse(o.endedAt);
    if (!(at >= from) || at >= addDays(today, 1)) continue;
    const key = dayKey(at);
    const b = buckets.get(key) ?? { ok: 0, failed: 0, warnings: 0, cancelled: 0 };
    if (o.outcome === 'succeeded') b.ok++;
    else if (o.outcome === 'warnings') {
      b.ok++;
      b.warnings++;
    } else if (o.outcome === 'failed') b.failed++;
    else b.cancelled++;
    buckets.set(key, b);
  }
  let maxOk = 0;
  for (const b of buckets.values()) {
    maxOk = Math.max(maxOk, b.ok);
    totals.ok += b.ok;
    totals.failed += b.failed;
    totals.warnings += b.warnings;
    totals.cancelled += b.cancelled;
  }
  const cols: HeatDay[][] = [];
  for (let w = 0; w < weeks; w++) {
    const col: HeatDay[] = [];
    for (let d = 0; d < 7; d++) {
      const start = addDays(from, w * 7 + d);
      const key = dayKey(start);
      const b = buckets.get(key) ?? { ok: 0, failed: 0, warnings: 0, cancelled: 0 };
      col.push({ key, start, ...b, level: levelOf(b.ok, maxOk), today: start === today, future: start > today });
    }
    cols.push(col);
  }
  return { weeks: cols, from, maxOk, totals };
}

/** Columns where a month label goes: the first column, and any week containing a 1st. */
export function monthStarts(map: Heatmap): { column: number; start: number }[] {
  const out: { column: number; start: number }[] = [];
  map.weeks.forEach((col, i) => {
    const first = col.find((d) => new Date(d.start).getDate() === 1);
    if (first) out.push({ column: i, start: first.start });
    else if (i === 0) out.push({ column: 0, start: col[0]?.start ?? map.from });
  });
  // The first label would collide with a month starting right after it.
  if (out.length > 1 && out[0]?.column === 0 && (out[1]?.column ?? 0) < 2 && new Date(map.weeks[0]?.[0]?.start ?? 0).getDate() !== 1) out.shift();
  return out;
}
