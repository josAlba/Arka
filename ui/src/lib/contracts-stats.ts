/**
 * Charts of the history (SDD §9.3 `GetPlanStats`, §14.3 panels, §17 metrics): what a task took
 * run after run, and how the space Arka keeps in a destination grows. Same camelCase shapes as
 * the backend DTOs; like every contract of the UI, a `null` of the backend arrives as an absent
 * field (the Tauri adapter drops them with `dropNulls`). Hooks in `ipc-stats.ts`.
 */

/** The period a chart covers. */
export type StatsRangeDto = 'days30' | 'days90' | 'year';

/** The time spent in a phase of the pipeline (`preparing`, `extracting`… `cleanup`). */
export interface PhaseDurationDto {
  phase: string;
  ms: number;
}

/** One finished run of a task. */
export interface PlanRunPointDto {
  runId: string;
  /** RFC 3339. */
  finishedAt: string;
  /** `succeeded` | `failed` | `cancelled`. */
  outcome: string;
  /** `manual` | `scheduled` | `retry`. */
  trigger: string;
  durationMs: number;
  phases: PhaseDurationDto[];
  /** Only for runs that produced a version. */
  originalBytes?: number;
  storedBytes?: number;
  throughputBps?: number;
  warnings: number;
}

export interface PlanStatsSummaryDto {
  runs: number;
  succeeded: number;
  failed: number;
  cancelled: number;
  /** 0..100; absent without runs. */
  successPercent?: number;
  avgDurationMs?: number;
  avgThroughputBps?: number;
  lastOriginalBytes?: number;
  lastStoredBytes?: number;
  /** 0..100: what compression saved in the last version. */
  savingsPercent?: number;
  phaseAvgMs: PhaseDurationDto[];
}

/** `GetPlanStats(planId, range)`. */
export interface PlanStatsDto {
  planId: string;
  range: StatsRangeDto;
  from: string;
  to: string;
  /** Oldest first. */
  runs: PlanRunPointDto[];
  summary: PlanStatsSummaryDto;
}

/** The space Arka kept in a destination at the end of a day (UTC). */
export interface GrowthPointDto {
  /** `YYYY-MM-DD` (UTC). */
  day: string;
  bytes: number;
  versions: number;
}

/** What a task keeps in a destination now. */
export interface StorageSliceDto {
  serverId: string;
  planId: string;
  bytes: number;
  versions: number;
}

/** `GetStorageGrowth(destination, range)`. */
export interface StorageGrowthDto {
  destinationId: string;
  range: StatsRangeDto;
  from: string;
  to: string;
  /** One per day, oldest first. */
  points: GrowthPointDto[];
  usedBytes: number;
  versions: number;
  freeBytes?: number;
  totalBytes?: number;
  /** Average growth per day over the range (may be negative). */
  bytesPerDay?: number;
  /** At the current pace (only when it grows and the capacity is known). */
  daysUntilFull?: number;
  fullAt?: string;
  /** Biggest first. */
  breakdown: StorageSliceDto[];
}

export interface StatsBackend {
  /** `GetPlanStats` — the runs of a task in the period, with their sizes and phases. */
  getPlanStats(planId: string, range: StatsRangeDto): Promise<PlanStatsDto>;
  /** `GetStorageGrowth` — `destinationId = null`: *Este Mac*. */
  getStorageGrowth(destinationId: string | null, range: StatsRangeDto): Promise<StorageGrowthDto>;
}
