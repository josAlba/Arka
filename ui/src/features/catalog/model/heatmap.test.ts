import { describe, expect, it } from 'vitest';
import type { RunOutcomeDto } from '@/lib/contracts';
import { aggregateHeatmap, heatmapStart, levelOf, monthStarts } from './heatmap';

/** Local time, so the test holds in any time zone. */
const at = (y: number, m: number, d: number, h = 12, min = 0) => new Date(y, m - 1, d, h, min).getTime();
const NOW = at(2026, 11, 26, 15); // Thursday

function outcome(ms: number, o: RunOutcomeDto['outcome'] = 'succeeded'): RunOutcomeDto {
  return { runId: `r${ms}`, planId: 'p', serverId: 's', endedAt: new Date(ms).toISOString(), outcome: o };
}

describe('heatmap', () => {
  it('spans 12 ISO weeks ending with the current one, Monday on top', () => {
    const map = aggregateHeatmap([], NOW);
    expect(map.weeks).toHaveLength(12);
    expect(map.weeks.every((w) => w.length === 7)).toBe(true);
    expect(new Date(map.from).getDay()).toBe(1);
    expect(map.from).toBe(heatmapStart(NOW));
    const last = map.weeks[11] ?? [];
    expect(new Date(last[0]?.start ?? 0).getDate()).toBe(23); // Monday 23 Nov
    expect(last[3]?.today).toBe(true);
    expect(last[4]?.future).toBe(true);
  });

  it('buckets by local day: 23:59 and 00:01 land on different days', () => {
    const map = aggregateHeatmap(
      [outcome(at(2026, 11, 24, 23, 59)), outcome(at(2026, 11, 25, 0, 1)), outcome(at(2026, 11, 25, 9))],
      NOW,
    );
    const week = map.weeks[11] ?? [];
    expect(week[1]?.ok).toBe(1); // Tuesday 24
    expect(week[2]?.ok).toBe(2); // Wednesday 25
    expect(map.maxOk).toBe(2);
    expect(week[2]?.level).toBe(4);
    expect(week[1]?.level).toBe(2);
  });

  it('counts failures apart and warnings as successful copies', () => {
    const day = at(2026, 11, 20, 3);
    const map = aggregateHeatmap(
      [outcome(day), outcome(day, 'failed'), outcome(day, 'failed'), outcome(day, 'warnings'), outcome(day, 'cancelled')],
      NOW,
    );
    const cell = map.weeks[10]?.[4]; // Friday 20
    expect(cell).toMatchObject({ ok: 2, failed: 2, warnings: 1, cancelled: 1 });
    expect(map.totals).toEqual({ ok: 2, failed: 2, warnings: 1, cancelled: 1 });
  });

  it('ignores outcomes outside the window', () => {
    const map = aggregateHeatmap([outcome(at(2026, 8, 1)), outcome(at(2026, 11, 27))], NOW);
    expect(map.totals.ok).toBe(0);
  });

  it('maps counts to 4 levels', () => {
    expect(levelOf(0, 10)).toBe(0);
    expect(levelOf(1, 10)).toBe(1);
    expect(levelOf(5, 10)).toBe(2);
    expect(levelOf(10, 10)).toBe(4);
  });

  it('labels months on the weeks that contain a 1st', () => {
    const map = aggregateHeatmap([], NOW);
    const labels = monthStarts(map).map((m) => new Date(m.start).getMonth() + 1);
    expect(labels).toEqual([9, 10, 11]);
  });
});
