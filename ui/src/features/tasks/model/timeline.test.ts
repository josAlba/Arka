import { describe, expect, it } from 'vitest';
import type { RetentionPreviewPointDto } from '@/lib/contracts';
import { activeLanes, buildMarks, calendarTicks, chooseDensity, markInLane, nearestMark, timeScale } from './timeline';

const DAY = 86_400_000;
const T0 = new Date(2026, 8, 1, 3, 0).getTime(); // 1 Sep 2026, local

function point(at: number, kept: boolean, reasons: RetentionPreviewPointDto['reasons'] = []): RetentionPreviewPointDto {
  return { at: new Date(at).toISOString(), bytes: 100, kept, reasons };
}

describe('time scale', () => {
  it('maps [from, to] linearly and clamps', () => {
    const x = timeScale(0, 100, 10, 210);
    expect(x(0)).toBe(10);
    expect(x(50)).toBe(110);
    expect(x(100)).toBe(210);
    expect(x(-5)).toBe(10);
    expect(x(500)).toBe(210);
  });
});

describe('density', () => {
  it('one mark per version for daily schedules, day columns for dense ones', () => {
    expect(chooseDensity(90, 90, 900)).toBe('versions');
    expect(chooseDensity(180, 90, 900)).toBe('versions');
    expect(chooseDensity(2160, 90, 900)).toBe('days');
    // Readable spacing matters too.
    expect(chooseDensity(200, 90, 300)).toBe('days');
  });
});

describe('marks', () => {
  it('buckets dense versions by local day, keeping counts and reasons', () => {
    const pts = [point(T0, false), point(T0 + 3_600_000, true, ['keepLast']), point(T0 + DAY, true, ['daily', 'latest'])];
    const marks = buildMarks(pts, 'days', (t) => t / 1e6);
    expect(marks).toHaveLength(2);
    expect(marks[0]).toMatchObject({ total: 2, kept: 1, keptBytes: 100, reasons: ['keepLast'], first: 0, last: 1 });
    expect(marks[1]).toMatchObject({ total: 1, kept: 1, reasons: ['daily', 'latest'] });
    expect(markInLane(marks[1] ?? { reasons: [] }, 'daily')).toBe(true);
    expect(markInLane(marks[0] ?? { reasons: [] }, 'daily')).toBe(false);
  });
  it('one mark per version otherwise', () => {
    const pts = [point(T0, false), point(T0 + 3_600_000, true)];
    expect(buildMarks(pts, 'versions', (t) => t)).toHaveLength(2);
  });
  it('finds the nearest mark to the pointer', () => {
    expect(nearestMark([{ x: 10 }, { x: 50 }, { x: 90 }], 62)).toBe(1);
    expect(nearestMark([], 3)).toBe(-1);
  });
});

describe('lanes', () => {
  it('one lane per active rule (GFS quotas > 0), plus pinned / min_keep when they occur', () => {
    expect(activeLanes({ keepLast: 7, minKeep: 1 }, [])).toEqual(['keepLast']);
    expect(activeLanes({ gfs: { daily: 7, weekly: 4, monthly: 0, yearly: 1 }, minKeep: 1 }, [])).toEqual(['daily', 'weekly', 'yearly']);
    expect(activeLanes({ keepLast: 2, minKeep: 3 }, [{ reasons: ['minKeep'] }, { reasons: ['pinned'] }])).toEqual(['pinned', 'keepLast', 'minKeep']);
    expect(activeLanes({ minKeep: 1 }, [{ reasons: ['noRules'] }])).toEqual(['noRules']);
  });
});

describe('calendar ticks', () => {
  it('marks month starts and Mondays', () => {
    const ticks = calendarTicks(new Date(2026, 8, 28).getTime(), new Date(2026, 9, 13).getTime());
    expect(ticks.filter((t) => t.kind === 'month').map((t) => new Date(t.at).getDate())).toEqual([1]);
    expect(ticks.filter((t) => t.kind === 'week').every((t) => new Date(t.at).getDay() === 1)).toBe(true);
    expect(ticks.filter((t) => t.kind === 'week')).toHaveLength(3); // Mondays 28 Sep, 5 and 12 Oct
  });
});
