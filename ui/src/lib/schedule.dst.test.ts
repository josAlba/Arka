/**
 * Backend parity of the cron engine around DST (the backend uses `croner` with
 * the system time zone (`Europe/Madrid` in the app)). Pinned to Europe/Madrid: spring forward on 29 Mar 2026
 * (02:00 → 03:00), fall back on 25 Oct 2026 (03:00 → 02:00).
 */
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { nextFires } from './schedule';

const previousTz = process.env.TZ;
beforeAll(() => {
  process.env.TZ = 'Europe/Madrid';
});
afterAll(() => {
  process.env.TZ = previousTz;
});

describe('cron engine across DST (croner parity)', () => {
  it('a fixed-time job inside the spring-forward gap snaps to the end of the gap (croner), it is not skipped', () => {
    const after = Date.parse('2026-03-28T12:00:00+01:00');
    const fires = nextFires({ kind: 'cron', expression: '30 2 * * *' }, after, 3);
    expect(fires.map((f) => new Date(f).toISOString())).toEqual([
      '2026-03-29T01:00:00.000Z', // 03:00 CEST, first valid time after the gap
      '2026-03-30T00:30:00.000Z', // 02:30 CEST
      '2026-03-31T00:30:00.000Z',
    ]);
  });

  it('a fixed-time job in the gap on a day the pattern does not select is not moved', () => {
    const after = Date.parse('2026-03-28T12:00:00+01:00');
    // Mondays only: 29 Mar is a Sunday.
    expect(new Date(nextFires({ kind: 'cron', expression: '30 2 * * 1' }, after, 1)[0] ?? 0).toISOString()).toBe('2026-03-30T00:30:00.000Z');
  });

  it('a fixed-time job in the fall-back overlap fires once, at the first occurrence', () => {
    const after = Date.parse('2026-10-24T12:00:00+02:00');
    const fires = nextFires({ kind: 'cron', expression: '30 2 * * *' }, after, 2);
    expect(fires.map((f) => new Date(f).toISOString())).toEqual(['2026-10-25T00:30:00.000Z', '2026-10-26T01:30:00.000Z']);
  });
});
