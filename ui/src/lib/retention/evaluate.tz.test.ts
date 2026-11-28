/**
 * Backend parity of the client-side RetentionEvaluator: `crates/domain`
 * buckets GFS days, ISO weeks, months and years in the LOCAL time zone (the one
 * the scheduler fires in). Pinned to Europe/Madrid so local and UTC days differ.
 */
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { evaluateRetention, isoWeekKey, type RetentionItem } from './evaluate';

const previousTz = process.env.TZ;
beforeAll(() => {
  process.env.TZ = 'Europe/Madrid';
});
afterAll(() => {
  process.env.TZ = previousTz;
});

const item = (id: string, iso: string): RetentionItem => ({ id, at: Date.parse(iso), bytes: 1, pinned: false });

describe('GFS buckets in local time (crates/domain parity)', () => {
  it('daily: 00:30 local on the 26th belongs to the 26th, not to the 25th as in UTC', () => {
    const items = [item('a', '2026-11-25T23:30:00Z'), item('b', '2026-11-25T22:00:00Z'), item('c', '2026-11-25T12:00:00Z')];
    const out = evaluateRetention({ gfs: { daily: 2, weekly: 0, monthly: 0, yearly: 0 }, minKeep: 1 }, items, Date.parse('2026-11-26T12:00:00Z'));
    expect([...out.kept.keys()].sort()).toEqual(['a', 'b']);
  });
  it('monthly: 00:30 local on 1 Dec belongs to December', () => {
    const items = [item('dec', '2026-11-30T23:30:00Z'), item('nov', '2026-11-30T10:00:00Z'), item('oct', '2026-10-15T10:00:00Z')];
    const out = evaluateRetention({ gfs: { daily: 0, weekly: 0, monthly: 2, yearly: 0 }, minKeep: 1 }, items, Date.parse('2026-12-01T12:00:00Z'));
    expect([...out.kept.keys()].sort()).toEqual(['dec', 'nov']);
  });
  it('weekly: Monday 00:30 local starts a new ISO week', () => {
    // 2026-11-30 is a Monday; 23:30Z on Sunday the 29th is 00:30 Monday in Madrid.
    expect(isoWeekKey(new Date('2026-11-29T23:30:00Z'))).toBe('2026-W49');
    expect(isoWeekKey(new Date('2026-11-29T22:30:00Z'))).toBe('2026-W48');
  });
});
