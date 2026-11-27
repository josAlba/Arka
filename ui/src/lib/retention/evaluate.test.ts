/** RetentionEvaluator semantics — SDD §7.2, rule by rule, plus the §7.2 invariants. */
import { describe, expect, it } from 'vitest';
import type { RetentionPolicyDto } from '../contracts';
import { evaluateRetention, isoWeekKey, simulateRetention, type RetentionItem } from './evaluate';

const DAY = 86_400_000;
const NOW = new Date(2026, 10, 26, 12).getTime();
const GB = 1e9;

/** One copy a day at 03:00 for `n` days, newest = today; ids "d0" (today) … */
function daily(n: number, bytes = 1 * GB): RetentionItem[] {
  return Array.from({ length: n }, (_, i) => ({ id: `d${i}`, at: new Date(2026, 10, 26 - i, 3).getTime(), bytes, pinned: false }));
}
const keptIds = (policy: RetentionPolicyDto, items: RetentionItem[]) => [...evaluateRetention(policy, items, NOW).kept.keys()].sort();

describe('evaluateRetention (SDD §7.2)', () => {
  it('1 · no keep rule and no GFS keeps everything', () => {
    const out = evaluateRetention({ minKeep: 1 }, daily(30), NOW);
    expect(out.kept.size).toBe(30);
    expect(out.deleted.size).toBe(0);
  });

  it('2 · keepLast keeps the N newest', () => {
    const out = evaluateRetention({ keepLast: 7, minKeep: 1 }, daily(20), NOW);
    expect([...out.kept.keys()]).toEqual(['d0', 'd1', 'd2', 'd3', 'd4', 'd5', 'd6']);
    expect(out.deleted.get('d7')).toBe('rules');
  });

  it('2 · pinned versions survive any rule and are kept on top of keepLast', () => {
    const items = daily(20);
    const old = items[15];
    if (!old) throw new Error('fixture');
    old.pinned = true;
    const out = evaluateRetention({ keepLast: 3, minKeep: 1 }, items, NOW);
    expect(out.kept.get('d15')).toEqual(['pinned']);
    expect(out.kept.size).toBe(4);
  });

  it('2 · keepWithinDays keeps everything younger than D days', () => {
    expect(keptIds({ keepWithinDays: 5, minKeep: 1 }, daily(20))).toEqual(['d0', 'd1', 'd2', 'd3', 'd4']);
  });

  it('2 · GFS keeps the newest of each day/week/month/year within quotas', () => {
    // Two copies a day for 120 days.
    const items: RetentionItem[] = [];
    for (let i = 0; i < 120; i++) {
      for (const h of [3, 15]) items.push({ id: `${i}-${h}`, at: new Date(2026, 10, 26 - i, h).getTime(), bytes: GB, pinned: false });
    }
    const out = evaluateRetention({ gfs: { daily: 3, weekly: 2, monthly: 3, yearly: 1 }, minKeep: 1 }, items, NOW);
    const reasons = (id: string) => out.kept.get(id) ?? [];
    // Today: newest (15:00) is latest + daily + weekly + monthly + yearly; 03:00 is not.
    expect(reasons('0-15')).toEqual(expect.arrayContaining(['latest', 'daily', 'weekly', 'monthly', 'yearly']));
    expect(out.kept.has('0-3')).toBe(false);
    expect(reasons('1-15')).toContain('daily');
    expect(reasons('2-15')).toContain('daily');
    expect(out.kept.has('3-15')).toBe(false); // daily quota of 3 is spent (26, 25, 24)
    // Previous ISO week ends on Sunday 22 Nov.
    expect(reasons('4-15')).toContain('weekly');
    // Previous months end on 31 Oct and 30 Sep.
    expect(reasons('26-15')).toContain('monthly');
    expect(reasons('57-15')).toContain('monthly');
    expect(out.kept.size).toBe(1 + 2 + 1 + 2); // today + 2 dailies + 1 weekly + 2 monthlies
  });

  it('4 · maxTotalBytes deletes the oldest unprotected survivors, never below minKeep', () => {
    const items = daily(10, 10 * GB);
    const quota = evaluateRetention({ keepLast: 5, maxTotalBytes: 30 * GB, minKeep: 1 }, items, NOW);
    expect([...quota.kept.keys()]).toEqual(['d0', 'd1', 'd2']);
    expect(quota.deleted.get('d4')).toBe('quota');
    expect(quota.deleted.get('d9')).toBe('rules');
    expect(quota.quotaExceeded).toBe(false);

    const floor = evaluateRetention({ keepLast: 5, maxTotalBytes: 25 * GB, minKeep: 3 }, items, NOW);
    expect(floor.kept.size).toBe(3);
    expect(floor.quotaExceeded).toBe(true);
  });

  it('4 · the quota never deletes pinned versions or the newest one', () => {
    const items = daily(4, 10 * GB);
    const pinned = items[3];
    if (!pinned) throw new Error('fixture');
    pinned.pinned = true;
    const out = evaluateRetention({ maxTotalBytes: 5 * GB, minKeep: 1 }, items, NOW);
    expect(out.kept.has('d0')).toBe(true);
    expect(out.kept.has('d3')).toBe(true);
    expect(out.quotaExceeded).toBe(true);
  });

  it('minKeep is a floor for the rules too', () => {
    expect(keptIds({ keepWithinDays: 1, minKeep: 3 }, daily(10))).toEqual(['d0', 'd1', 'd2']);
  });

  it('invariants hold for many random policies', () => {
    let seed = 42;
    const rnd = () => ((seed = (seed * 1103515245 + 12345) % 2 ** 31) / 2 ** 31);
    for (let n = 0; n < 300; n++) {
      const items: RetentionItem[] = Array.from({ length: 1 + Math.floor(rnd() * 40) }, (_, i) => ({
        id: `v${i}`,
        at: NOW - Math.floor(rnd() * 120 * DAY),
        bytes: Math.floor(rnd() * 5 * GB),
        pinned: rnd() < 0.1,
      }));
      const policy: RetentionPolicyDto = {
        ...(rnd() < 0.5 ? { keepLast: 1 + Math.floor(rnd() * 10) } : {}),
        ...(rnd() < 0.3 ? { keepWithinDays: 1 + Math.floor(rnd() * 30) } : {}),
        ...(rnd() < 0.3 ? { gfs: { daily: Math.floor(rnd() * 8), weekly: Math.floor(rnd() * 5), monthly: Math.floor(rnd() * 7), yearly: Math.floor(rnd() * 2) } } : {}),
        ...(rnd() < 0.4 ? { maxTotalBytes: Math.floor(rnd() * 40 * GB) + 1 } : {}),
        minKeep: 1 + Math.floor(rnd() * 4),
      };
      const out = evaluateRetention(policy, items, NOW);
      const newest = [...items].sort((a, b) => b.at - a.at)[0];
      expect(out.kept.size + out.deleted.size).toBe(items.length);
      for (const v of items) if (v.pinned) expect(out.kept.has(v.id)).toBe(true);
      expect(out.kept.has(newest?.id ?? '')).toBe(true);
      expect(out.kept.size).toBeGreaterThanOrEqual(Math.min(policy.minKeep, items.length));
    }
  });
});

describe('simulateRetention (preview of the wizard)', () => {
  it('replays the policy after every copy: keep-last leaves exactly N', () => {
    const copies = Array.from({ length: 90 }, (_, i) => ({ at: NOW - (89 - i) * DAY, bytes: GB }));
    const sim = simulateRetention({ keepLast: 7, minKeep: 1 }, copies);
    expect(sim.versions.filter((v) => v.kept)).toHaveLength(7);
    expect(sim.versions.at(-1)?.kept).toBe(true);
    expect(sim.versions[0]?.cause).toBe('rules');
  });
  it('flags an unreachable quota', () => {
    const copies = Array.from({ length: 10 }, (_, i) => ({ at: NOW - (9 - i) * DAY, bytes: 50 * GB }));
    const sim = simulateRetention({ keepLast: 5, maxTotalBytes: 120 * GB, minKeep: 3 }, copies);
    expect(sim.versions.filter((v) => v.kept)).toHaveLength(3);
    expect(sim.quotaExceeded).toBe(true);
  });
});

describe('isoWeekKey', () => {
  it('follows ISO-8601 (Monday start, Thursday decides the year), in UTC like the backend', () => {
    const utc = (y: number, m: number, d: number) => new Date(Date.UTC(y, m, d));
    expect(isoWeekKey(utc(2026, 10, 23))).toBe(isoWeekKey(utc(2026, 10, 29)));
    expect(isoWeekKey(utc(2026, 10, 22))).not.toBe(isoWeekKey(utc(2026, 10, 23)));
    expect(isoWeekKey(utc(2021, 0, 3))).toBe('2020-W53');
    expect(isoWeekKey(utc(2024, 11, 30))).toBe('2025-W1');
  });
});

describe('simulateRetention — retention only runs after a successful copy (SDD §7.2.5)', () => {
  it('does not age out keepWithin versions between the last copy and now', () => {
    // Mon 23 and Thu 26 Nov at 03:00; "now" is Sun 29 at 12:00 (no copy since Thursday).
    const copies = [new Date(2026, 10, 23, 3).getTime(), new Date(2026, 10, 26, 3).getTime()].map((at) => ({ at, bytes: GB }));
    const sim = simulateRetention({ keepWithinDays: 5, minKeep: 1 }, copies);
    expect(sim.versions.map((v) => v.kept)).toEqual([true, true]);
  });
});
