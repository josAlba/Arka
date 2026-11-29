/**
 * The series of the per-task charts (SDD §9.3 `GetPlanStats`): pure shaping of `PlanStatsDto`.
 */
import type { PhaseDurationDto, PlanStatsDto, StatsRangeDto } from '@/lib/contracts-stats';

export const RANGES: readonly StatsRangeDto[] = ['days30', 'days90', 'year'];

/** The phases in pipeline order (SDD §10.2). */
export const PHASE_ORDER = ['preparing', 'extracting', 'compressing', 'verifying', 'storing', 'cataloging', 'retention', 'cleanup'] as const;
export type KnownPhase = (typeof PHASE_ORDER)[number];

export function isKnownPhase(phase: string): phase is KnownPhase {
  return PHASE_ORDER.some((p) => p === phase);
}

export type RunOutcome = 'succeeded' | 'failed' | 'cancelled' | 'other';

export function outcomeOf(value: string): RunOutcome {
  return value === 'succeeded' || value === 'failed' || value === 'cancelled' ? value : 'other';
}

export interface SizePoint {
  runId: string;
  t: number;
  original: number;
  stored: number;
}

/** Original vs compressed size of every run that produced a version, oldest first. */
export function sizePoints(stats: Pick<PlanStatsDto, 'runs'>): SizePoint[] {
  const out: SizePoint[] = [];
  for (const run of stats.runs) {
    const t = Date.parse(run.finishedAt);
    if (outcomeOf(run.outcome) !== 'succeeded' || run.originalBytes === undefined || run.storedBytes === undefined || Number.isNaN(t)) continue;
    out.push({ runId: run.runId, t, original: run.originalBytes, stored: run.storedBytes });
  }
  return out.sort((a, b) => a.t - b.t);
}

export interface DurationBar {
  runId: string;
  t: number;
  ms: number;
  outcome: RunOutcome;
  warnings: number;
}

/** One bar per finished run, oldest first. */
export function durationBars(stats: Pick<PlanStatsDto, 'runs'>): DurationBar[] {
  return stats.runs
    .map((run) => ({ runId: run.runId, t: Date.parse(run.finishedAt), ms: Math.max(0, run.durationMs), outcome: outcomeOf(run.outcome), warnings: run.warnings }))
    .filter((b) => !Number.isNaN(b.t))
    .sort((a, b) => a.t - b.t);
}

export interface PhaseSegment {
  phase: string;
  ms: number;
  /** 0..1 of the whole bar. */
  start: number;
  fraction: number;
}

/**
 * The average time of each phase as consecutive segments of one bar: pipeline order (unknown
 * phases last), phases without time left out. Fractions add up to 1 (or nothing at all).
 */
export function phaseStack(phases: readonly PhaseDurationDto[]): PhaseSegment[] {
  const rank = (p: string) => {
    const i = PHASE_ORDER.findIndex((x) => x === p);
    return i < 0 ? PHASE_ORDER.length : i;
  };
  const kept = phases.filter((p) => p.ms > 0).sort((a, b) => rank(a.phase) - rank(b.phase));
  const total = kept.reduce((sum, p) => sum + p.ms, 0);
  if (total <= 0) return [];
  let start = 0;
  return kept.map((p) => {
    const segment = { phase: p.phase, ms: p.ms, start, fraction: p.ms / total };
    start += segment.fraction;
    return segment;
  });
}

/** The longest run (for the summary of the chart). */
export function longest(bars: readonly DurationBar[]): DurationBar | undefined {
  return bars.reduce<DurationBar | undefined>((best, b) => (!best || b.ms > best.ms ? b : best), undefined);
}
