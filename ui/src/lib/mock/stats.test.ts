import { describe, expect, it } from 'vitest';
import type { VersionDto } from '../contracts';
import { estimateDeletions, shapePlanStats, shapeStorageGrowth, type StatsRun, type StoredCopy } from './stats';

const DAY = 86_400_000;
const NOW = Date.UTC(2026, 10, 26, 12, 0);

function run(i: number, state: StatsRun['state'], extra: Partial<StatsRun> = {}): StatsRun {
  const startedAt = NOW - (10 - i) * DAY;
  return {
    runId: `r${i}`,
    planId: 'shop',
    state,
    trigger: 'scheduled',
    startedAt,
    endedAt: startedAt + 100_000,
    phases: [
      { phase: 'extracting', startedAt: '', durationMs: 60_000, outcome: 'succeeded' },
      { phase: 'compressing', startedAt: '', durationMs: 40_000, outcome: 'succeeded' },
    ],
    warnings: 0,
    ...extra,
  };
}

function version(id: string, createdAt: number, status: VersionDto['status'] = 'available', size = 100): VersionDto {
  return {
    id,
    planId: 'shop',
    planName: 'shop',
    serverId: 'web',
    serverName: 'web-01',
    kind: 'database',
    createdAt: new Date(createdAt).toISOString(),
    file: `${id}.zip`,
    absolutePath: '',
    originalSize: size * 10,
    storedSize: size,
    sha256: '',
    durationMs: 100_000,
    contents: '',
    pinned: false,
    status,
    trigger: 'scheduled',
    warnings: 0,
  };
}

describe('shapePlanStats', () => {
  const runs = [
    run(1, 'succeeded', { versionId: 'v1' }),
    run(2, 'failed'),
    run(3, 'succeeded', { versionId: 'v3' }),
    run(4, 'cancelled'),
    run(5, 'running', { endedAt: undefined }),
    { ...run(6, 'succeeded'), planId: 'other' },
    run(-40, 'succeeded'), // before the 30 days
  ];
  const versions = [version('v1', NOW - 9 * DAY, 'available', 100), version('v3', NOW - 7 * DAY, 'available', 200)];
  const stats = shapePlanStats(runs, versions, 'shop', 'days30', NOW);

  it('keeps the finished runs of the task inside the range, oldest first', () => {
    expect(stats.runs.map((r) => r.runId)).toEqual(['r1', 'r2', 'r3', 'r4']);
    expect(stats.from).toBe(new Date(Date.UTC(2026, 9, 28)).toISOString());
    expect(stats.to).toBe(new Date(NOW).toISOString());
  });

  it('adds the sizes of the version a run made', () => {
    expect(stats.runs[0]).toMatchObject({ originalBytes: 1000, storedBytes: 100, durationMs: 100_000, throughputBps: 10 });
    expect(stats.runs[1]?.originalBytes).toBeUndefined();
  });

  it('summarises the period', () => {
    expect(stats.summary).toMatchObject({
      runs: 4,
      succeeded: 2,
      failed: 1,
      cancelled: 1,
      successPercent: 50,
      avgDurationMs: 100_000,
      lastOriginalBytes: 2000,
      lastStoredBytes: 200,
      savingsPercent: 90,
    });
    expect(stats.summary.phaseAvgMs).toEqual([
      { phase: 'extracting', ms: 60_000 },
      { phase: 'compressing', ms: 40_000 },
    ]);
  });

  it('is empty without runs', () => {
    const empty = shapePlanStats([], [], 'shop', 'year', NOW);
    expect(empty.summary).toEqual({ runs: 0, succeeded: 0, failed: 0, cancelled: 0, phaseAvgMs: [] });
  });
});

describe('estimateDeletions', () => {
  it('deletes a version when the K-th newer one arrives', () => {
    const vs = [
      version('a', NOW - 4 * DAY, 'deleted'),
      version('b', NOW - 3 * DAY, 'deleted'),
      version('c', NOW - 2 * DAY),
      version('d', NOW - DAY),
    ];
    const out = estimateDeletions(vs, NOW);
    expect(out.get('a')).toBe(NOW - 2 * DAY);
    expect(out.get('b')).toBe(NOW - DAY);
    expect(out.has('c')).toBe(false);
  });
});

describe('shapeStorageGrowth', () => {
  const copies: StoredCopy[] = [
    { serverId: 'web', planId: 'shop', bytes: 100, storedAt: NOW - 5 * DAY, deletedAt: NOW - 2 * DAY },
    { serverId: 'web', planId: 'shop', bytes: 100, storedAt: NOW - 3 * DAY },
    { serverId: 'web', planId: 'www', bytes: 300, storedAt: NOW - 2 * DAY },
    { serverId: 'crm', planId: 'crm', bytes: 50, storedAt: NOW - DAY },
  ];
  const g = shapeStorageGrowth(copies, 'mac', 'days30', NOW, { freeBytes: 1000, totalBytes: 5000 });

  it('has one point per day, the last one today', () => {
    expect(g.points).toHaveLength(30);
    expect(g.points[29]).toEqual({ day: '2026-11-26', bytes: 450, versions: 3 });
    expect(g.points[29 - 5]).toEqual({ day: '2026-11-21', bytes: 100, versions: 1 });
    expect(g.points[29 - 3]?.bytes).toBe(200);
    expect(g.points[0]?.bytes).toBe(0);
  });

  it('breaks down what each task keeps now, biggest first', () => {
    expect(g.usedBytes).toBe(450);
    expect(g.versions).toBe(3);
    expect(g.breakdown).toEqual([
      { serverId: 'web', planId: 'www', bytes: 300, versions: 1 },
      { serverId: 'web', planId: 'shop', bytes: 100, versions: 1 },
      { serverId: 'crm', planId: 'crm', bytes: 50, versions: 1 },
    ]);
  });

  it('forecasts from the first day with copies', () => {
    // From 100 B five days ago to 450 B today: 70 B a day; 1000 B free → ~14.3 days.
    expect(g.bytesPerDay).toBe(70);
    expect(g.daysUntilFull).toBe(14.3);
    expect(g.fullAt).toBeDefined();
    expect(g.freeBytes).toBe(1000);
  });

  it('cannot forecast an unknown capacity or an empty destination', () => {
    expect(shapeStorageGrowth(copies, 'x', 'days30', NOW, {}).daysUntilFull).toBeUndefined();
    const empty = shapeStorageGrowth([], 'x', 'days90', NOW, { freeBytes: 1 });
    expect(empty.points).toHaveLength(90);
    expect(empty.bytesPerDay).toBeUndefined();
    expect(empty.breakdown).toEqual([]);
  });
});
