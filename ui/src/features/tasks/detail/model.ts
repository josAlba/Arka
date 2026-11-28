/**
 * Pure helpers of the task detail view (SDD §14.4): which runs and versions it lists, the size and
 * duration trend and the destinations of the task. Presentation only — every state comes from the
 * backend (`ListPlans`, `GetPlanDetail`, `ListRunOutcomes`, `ListDestinations`).
 */
import type { PlanDto, PlanTargetDto, RunOutcomeDto, VersionDto } from '@/lib/contracts';
import type { DestinationDto } from '@/lib/contracts-destinations';

/** How far back the recent runs are asked for. */
export const RUNS_WINDOW_DAYS = 90;
export const RECENT_RUNS = 10;
export const LATEST_VERSIONS = 8;
export const TREND_POINTS = 24;

/** The newest `n` finished runs (`ListRunOutcomes` returns them oldest first). */
export function recentRuns(runs: readonly RunOutcomeDto[], n = RECENT_RUNS): RunOutcomeDto[] {
  return [...runs].sort((a, b) => b.endedAt.localeCompare(a.endedAt) || b.runId.localeCompare(a.runId)).slice(0, n);
}

/** The newest `n` versions that still exist (deleted ones live in the timeline as ghosts). */
export function latestVersions(versions: readonly VersionDto[], n = LATEST_VERSIONS): VersionDto[] {
  return versions.filter((v) => v.status !== 'deleted').slice(0, n);
}

export interface TrendPoint {
  at: string;
  storedBytes: number;
  durationMs: number;
}

/** Size and duration of the last `n` versions, oldest first (the newest on the right). */
export function trend(versions: readonly VersionDto[], n = TREND_POINTS): TrendPoint[] {
  return [...versions]
    .sort((a, b) => a.createdAt.localeCompare(b.createdAt))
    .slice(-n)
    .map((v) => ({ at: v.createdAt, storedBytes: v.storedSize, durationMs: v.durationMs }));
}

/** Heights in [0, 1] of a series against its own maximum (a flat series sits at the top). */
export function normalise(values: readonly number[]): number[] {
  const max = Math.max(0, ...values);
  return values.map((v) => (max > 0 ? v / max : 0));
}

export interface TaskTarget {
  target: PlanTargetDto;
  destination: DestinationDto | undefined;
  /** Copies of this task waiting for that destination (`pending`), and failed ones. */
  pending: number;
  failed: number;
  /** Copies of this task available there. */
  available: number;
}

/**
 * The destinations of a task, the primary first. A task without targets (old data, or only the
 * default) keeps its copies on *Este Mac*, the default destination.
 */
export function taskTargets(plan: Pick<PlanDto, 'targets'>, destinations: readonly DestinationDto[], versions: readonly VersionDto[]): TaskTarget[] {
  const fallback = destinations.find((d) => d.isDefault);
  const targets: PlanTargetDto[] =
    plan.targets && plan.targets.length > 0 ? plan.targets : fallback ? [{ destinationId: fallback.id, role: 'primary' }] : [];
  return [...targets]
    .sort((a, b) => (a.role === b.role ? 0 : a.role === 'primary' ? -1 : 1))
    .map((target) => {
      let pending = 0;
      let failed = 0;
      let available = 0;
      for (const v of versions) {
        if (v.status === 'deleted') continue;
        if (!v.copies) {
          // A version without its copies (data from before the destinations): it is on the primary.
          if (target.role === 'primary' && v.status === 'available') available += 1;
          continue;
        }
        const copy = v.copies.find((c) => c.destinationId === target.destinationId);
        if (!copy) continue;
        if (copy.state === 'pending') pending += 1;
        else if (copy.state === 'failed') failed += 1;
        else if (copy.state === 'available') available += 1;
      }
      return { target, destination: destinations.find((d) => d.id === target.destinationId), pending, failed, available };
    });
}
