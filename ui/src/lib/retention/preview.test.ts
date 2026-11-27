import { describe, expect, it } from 'vitest';
import { DEFAULT_VERSION_BYTES, simulateRetentionPreview } from './preview';

const NOW = new Date(2026, 10, 26, 12).getTime();

describe('simulateRetentionPreview', () => {
  it('fires the schedule over the span and keeps what the policy keeps', () => {
    const out = simulateRetentionPreview({ policy: { keepLast: 7, minKeep: 1 }, schedule: { kind: 'cron', expression: '0 3 * * *' }, now: NOW });
    expect(out.points.length).toBeGreaterThanOrEqual(89);
    expect(out.keptCount).toBe(7);
    expect(out.deletedCount).toBe(out.points.length - 7);
    expect(out.points.at(-1)?.kept).toBe(true);
    expect(out.to).toBe(new Date(NOW).toISOString());
    expect(out.current).toBeUndefined();
  });
  it('simulates a manual schedule as a weekly copy and sizes it', () => {
    const out = simulateRetentionPreview({ policy: { minKeep: 1 }, schedule: { kind: 'manual' }, now: NOW, days: 28, versionBytes: 1_000 });
    expect(out.points.length).toBe(4);
    expect(out.keptCount).toBe(4);
    expect(out.points.every((p) => p.bytes <= 1_000 && p.bytes > 900)).toBe(true);
    const sized = simulateRetentionPreview({ policy: { minKeep: 1 }, schedule: { kind: 'manual' }, now: NOW, days: 7 });
    expect(sized.points[0]?.bytes).toBeLessThanOrEqual(DEFAULT_VERSION_BYTES);
  });
});
