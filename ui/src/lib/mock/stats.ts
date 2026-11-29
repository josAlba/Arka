/**
 * `GetPlanStats` and `GetStorageGrowth` in the browser (SDD §9.3, §14.3): computed from the
 * runs and versions of the mock world. The shaping is pure (`now` comes in) so it is tested with
 * fixed timestamps; only the facade at the bottom reads the live clock.
 */
import type { LocalNodeDto, PlanDto, RunPhaseDto, VersionDto } from '../contracts';
import { THIS_MAC_DESTINATION } from '../contracts-destinations';
import type { GrowthPointDto, PhaseDurationDto, PlanRunPointDto, PlanStatsDto, StatsBackend, StatsRangeDto, StorageGrowthDto, StorageSliceDto } from '../contracts-stats';
import type { MockDestinations } from './destinations';
import type { MockRun, MockWorld } from './world';
import { DAY } from './world';
import { BackendError } from '../errors';

export const RANGE_DAYS: Record<StatsRangeDto, number> = { days30: 30, days90: 90, year: 365 };

const FINISHED = new Set(['succeeded', 'failed', 'cancelled']);

/** The fields of a run the stats read. */
export type StatsRun = Pick<MockRun, 'runId' | 'planId' | 'state' | 'trigger' | 'startedAt' | 'endedAt' | 'phases' | 'versionId' | 'warnings'>;

function utcDay(t: number): number {
  return Math.floor(t / DAY) * DAY;
}

function phaseTotals(phases: readonly RunPhaseDto[]): PhaseDurationDto[] {
  const totals = new Map<string, number>();
  for (const p of phases) totals.set(p.phase, (totals.get(p.phase) ?? 0) + Math.max(0, p.durationMs));
  return [...totals.entries()].map(([phase, ms]) => ({ phase, ms }));
}

const mean = (values: readonly number[]) => (values.length > 0 ? values.reduce((a, b) => a + b, 0) / values.length : undefined);

/** `GetPlanStats`: the finished runs of `planId` whose end falls in the range. */
export function shapePlanStats(runs: readonly StatsRun[], versions: readonly VersionDto[], planId: string, range: StatsRangeDto, now: number): PlanStatsDto {
  const from = utcDay(now) - (RANGE_DAYS[range] - 1) * DAY;
  const byId = new Map(versions.map((v) => [v.id, v]));
  const points: PlanRunPointDto[] = runs
    .filter((r) => r.planId === planId && FINISHED.has(r.state) && r.endedAt !== undefined && r.endedAt >= from && r.endedAt <= now)
    .sort((a, b) => (a.endedAt ?? 0) - (b.endedAt ?? 0))
    .map((r) => {
      const endedAt = r.endedAt ?? now;
      const durationMs = Math.max(0, endedAt - r.startedAt);
      const v = r.state === 'succeeded' && r.versionId ? byId.get(r.versionId) : undefined;
      return {
        runId: r.runId,
        finishedAt: new Date(endedAt).toISOString(),
        outcome: r.state,
        trigger: r.trigger,
        durationMs,
        phases: phaseTotals(r.phases),
        ...(v
          ? {
              originalBytes: v.originalSize,
              storedBytes: v.storedSize,
              ...(durationMs > 0 ? { throughputBps: Math.round(v.originalSize / (durationMs / 1000)) } : {}),
            }
          : {}),
        warnings: r.warnings,
      };
    });

  const ok = points.filter((p) => p.outcome === 'succeeded');
  const failed = points.filter((p) => p.outcome === 'failed').length;
  const cancelled = points.filter((p) => p.outcome === 'cancelled').length;
  const lastSized = [...ok].reverse().find((p) => p.originalBytes !== undefined && p.storedBytes !== undefined);
  const avgDuration = mean(ok.map((p) => p.durationMs));
  const avgThroughput = mean(ok.flatMap((p) => (p.throughputBps !== undefined ? [p.throughputBps] : [])));
  const phaseSums = new Map<string, number>();
  for (const p of ok) for (const ph of p.phases) phaseSums.set(ph.phase, (phaseSums.get(ph.phase) ?? 0) + ph.ms);
  const original = lastSized?.originalBytes;
  const stored = lastSized?.storedBytes;

  return {
    planId,
    range,
    from: new Date(from).toISOString(),
    to: new Date(now).toISOString(),
    runs: points,
    summary: {
      runs: points.length,
      succeeded: ok.length,
      failed,
      cancelled,
      ...(points.length > 0 ? { successPercent: Math.round((ok.length / points.length) * 1000) / 10 } : {}),
      ...(avgDuration !== undefined ? { avgDurationMs: Math.round(avgDuration) } : {}),
      ...(avgThroughput !== undefined ? { avgThroughputBps: Math.round(avgThroughput) } : {}),
      ...(original !== undefined ? { lastOriginalBytes: original } : {}),
      ...(stored !== undefined ? { lastStoredBytes: stored } : {}),
      ...(original !== undefined && stored !== undefined && original > 0 ? { savingsPercent: Math.round((1 - stored / original) * 1000) / 10 } : {}),
      phaseAvgMs: [...phaseSums.entries()].map(([phase, ms]) => ({ phase, ms: Math.round(ms / ok.length) })),
    },
  };
}

/** A copy of a version in a destination, with when it arrived and (if gone) when it left. */
export interface StoredCopy {
  serverId: string;
  planId: string;
  bytes: number;
  storedAt: number;
  deletedAt?: number;
}

/**
 * When each deleted version of a task left its destinations, for a story that only says
 * "deleted": a keep-last retention deletes a version when the K-th newer one arrives (K = the
 * versions it still keeps). Versions of `versions` must belong to one task.
 */
export function estimateDeletions(versions: readonly VersionDto[], now: number): Map<string, number> {
  const sorted = [...versions].sort((a, b) => a.createdAt.localeCompare(b.createdAt));
  const keep = Math.max(1, sorted.filter((v) => v.status !== 'deleted').length);
  const out = new Map<string, number>();
  sorted.forEach((v, i) => {
    if (v.status !== 'deleted') return;
    const successor = sorted[i + keep];
    out.set(v.id, successor ? Date.parse(successor.createdAt) : now);
  });
  return out;
}

/** `GetStorageGrowth`: one point per UTC day of the range, the current breakdown and the forecast. */
export function shapeStorageGrowth(
  copies: readonly StoredCopy[],
  destinationId: string,
  range: StatsRangeDto,
  now: number,
  space: { freeBytes?: number; totalBytes?: number },
): StorageGrowthDto {
  const days = RANGE_DAYS[range];
  const first = utcDay(now) - (days - 1) * DAY;
  const alive = (c: StoredCopy, at: number) => c.storedAt <= at && (c.deletedAt === undefined || c.deletedAt > at);
  const points: GrowthPointDto[] = [];
  for (let d = first; d <= utcDay(now); d += DAY) {
    const at = Math.min(d + DAY - 1, now);
    let bytes = 0;
    let versions = 0;
    for (const c of copies) {
      if (!alive(c, at)) continue;
      bytes += c.bytes;
      versions += 1;
    }
    points.push({ day: new Date(d).toISOString().slice(0, 10), bytes, versions });
  }
  const current = copies.filter((c) => alive(c, now));
  const slices = new Map<string, StorageSliceDto>();
  for (const c of current) {
    const s = slices.get(c.planId) ?? { serverId: c.serverId, planId: c.planId, bytes: 0, versions: 0 };
    s.bytes += c.bytes;
    s.versions += 1;
    slices.set(c.planId, s);
  }
  const usedBytes = current.reduce((sum, c) => sum + c.bytes, 0);
  // The pace since the first day that had anything (an empty start is not growth).
  const firstUsed = points.findIndex((p) => p.bytes > 0);
  const lastPoint = points[points.length - 1];
  const span = points.length - 1 - firstUsed;
  const bytesPerDay = firstUsed >= 0 && span >= 1 && lastPoint ? ((lastPoint.bytes - (points[firstUsed]?.bytes ?? 0)) / span) : undefined;
  const daysUntilFull = bytesPerDay !== undefined && bytesPerDay > 0 && space.freeBytes !== undefined ? space.freeBytes / bytesPerDay : undefined;
  return {
    destinationId,
    range,
    from: new Date(first).toISOString(),
    to: new Date(now).toISOString(),
    points,
    usedBytes,
    versions: current.length,
    ...(space.freeBytes !== undefined ? { freeBytes: space.freeBytes } : {}),
    ...(space.totalBytes !== undefined ? { totalBytes: space.totalBytes } : {}),
    ...(bytesPerDay !== undefined ? { bytesPerDay: Math.round(bytesPerDay) } : {}),
    ...(daysUntilFull !== undefined ? { daysUntilFull: Math.round(daysUntilFull * 10) / 10, fullAt: new Date(now + daysUntilFull * DAY).toISOString() } : {}),
    breakdown: [...slices.values()].sort((a, b) => b.bytes - a.bytes || a.planId.localeCompare(b.planId)),
  };
}

/** The copies of every version kept (or once kept) in `destinationId`. */
function copiesIn(destinationId: string, versions: readonly VersionDto[], decorated: readonly VersionDto[], now: number): StoredCopy[] {
  const byPlan = new Map<string, VersionDto[]>();
  for (const v of versions) byPlan.set(v.planId, [...(byPlan.get(v.planId) ?? []), v]);
  const deletions = new Map<string, number>();
  for (const list of byPlan.values()) for (const [id, at] of estimateDeletions(list, now)) deletions.set(id, at);
  const out: StoredCopy[] = [];
  for (const v of decorated) {
    const copy = v.copies?.find((c) => c.destinationId === destinationId);
    if (!copy) continue;
    const deletedAt = deletions.get(v.id);
    const kept = v.status === 'deleted' ? copy.state !== 'pending' && copy.state !== 'failed' : copy.state === 'available';
    if (!kept) continue;
    const storedAt = Date.parse(copy.storedAt ?? v.createdAt);
    out.push({ serverId: v.serverId, planId: v.planId, bytes: copy.storedBytes ?? v.storedSize, storedAt, ...(deletedAt !== undefined ? { deletedAt } : {}) });
  }
  return out;
}

export function createMockStats(
  delay: <T>(value: () => T) => Promise<T>,
  world: MockWorld,
  destinations: MockDestinations,
  local: () => LocalNodeDto,
  plans: () => PlanDto[],
): StatsBackend {
  const versions = () => [...world.plans, ...world.deletedPlans].flatMap((p) => p.versions);
  return {
    getPlanStats: (planId, range) => delay(() => shapePlanStats(world.runs, versions(), planId, range, Date.now())),
    getStorageGrowth: (destinationId, range) =>
      delay(() => {
        const now = Date.now();
        const id = destinationId ?? THIS_MAC_DESTINATION;
        const all = versions();
        const decorated = destinations.decorateVersions({ items: all, total: all.length, offset: 0 }, all).items;
        const node = local();
        const dest = destinations.list(all, plans(), node).find((d) => d.id === id);
        if (!dest) throw new BackendError('not_found');
        const space =
          id === THIS_MAC_DESTINATION
            ? { freeBytes: node.freeBytes, totalBytes: node.totalBytes }
            : { ...(dest.freeBytes !== undefined ? { freeBytes: dest.freeBytes } : {}), ...(dest.totalBytes !== undefined ? { totalBytes: dest.totalBytes } : {}) };
        return shapeStorageGrowth(copiesIn(id, all, decorated, now), id, range, now, space);
      }),
  };
}
