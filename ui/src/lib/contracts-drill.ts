/**
 * Restore drills (SDD §10.11, RF-50): periodically, or with "Probar restauración",
 * Arka really restores a version in a temporary place of this computer (or on a test server)
 * and checks the result against its index. Hooks in `ipc-drill.ts`.
 */
import type { PageDto } from './contracts';

export type DrillOutcome = 'passed' | 'failed' | 'skipped';
export type DrillMethod = 'sqlite' | 'testServer' | 'fileSample' | 'archive';
export type DrillTrigger = 'scheduled' | 'manual';
/** Why a drill tested nothing (never a failure of the copy). */
export type DrillSkipReason = 'destinationLocked' | 'insufficientSpace' | 'versionUnavailable';
export type DrillPhase = 'queued' | 'waiting' | 'fetching' | 'restoring' | 'checking' | 'cleanup';

/** The last drill of a version (on its row of the Registro and on the timeline). */
export interface VersionDrillDto {
  drillId: string;
  outcome: DrillOutcome;
  /** The failure (a sentence) or the skip reason. */
  reason?: string;
  method: DrillMethod;
  /** Only the archive was checked: "comprobación reducida". */
  reduced: boolean;
  checked: number;
  total: number;
  finishedAt: string;
}

/** A finished drill (`ListDrills`). */
export interface DrillDto {
  id: string;
  versionId: string;
  planId: string;
  planName: string;
  serverName: string;
  trigger: DrillTrigger;
  method: DrillMethod;
  outcome: DrillOutcome;
  reason?: string;
  checked: number;
  total: number;
  reduced: boolean;
  findings: string[];
  startedAt: string;
  finishedAt: string;
  durationMs: number;
}

/** A drill queued or running. */
export interface ActiveDrillDto {
  drillId: string;
  versionId: string;
  planId: string;
  trigger: DrillTrigger;
  phase: DrillPhase;
  done: number;
  total?: number;
  startedAt?: string;
}

export interface DrillStatusDto {
  drills: ActiveDrillDto[];
}

export type CadenceMode = 'inherit' | 'off' | 'every';
export interface PlanCadenceDto {
  mode: CadenceMode;
  everyDays?: number;
}

export type TestServerMode = 'inherit' | 'none' | 'server';
export interface TestServerChoiceDto {
  mode: TestServerMode;
  serverId?: string;
}

/** One task in Ajustes → Prueba de restauración. */
export interface PlanDrillDto {
  planId: string;
  planName: string;
  serverId: string;
  serverName: string;
  kind: 'database' | 'files';
  cadence: PlanCadenceDto;
  testServer: TestServerChoiceDto;
  /** The cadence that applies (absent: off). */
  effectiveEveryDays?: number;
  lastDrillAt?: string;
  nextDueAt?: string;
}

/** A server that can be a test server. */
export interface TestServerCandidateDto {
  serverId: string;
  name: string;
  engines: ('mysql' | 'postgres')[];
}

export interface DrillSettingsDto {
  enabled: boolean;
  everyDays: number;
  testServerId?: string;
  /** The quiet hours of the verification, where the scheduled drills run. */
  windowStartHour: number;
  windowEndHour: number;
  plans: PlanDrillDto[];
  testServers: TestServerCandidateDto[];
}

export interface UpdateDrillSettingsInput {
  enabled: boolean;
  everyDays: number;
  testServerId?: string;
}

export interface SetPlanDrillInput {
  planId: string;
  cadence: PlanCadenceDto;
  testServer: TestServerChoiceDto;
}

export interface ListDrillsQuery {
  planId?: string;
  versionId?: string;
  page?: number;
  pageSize?: number;
}

/** A restore drill that failed in the period of the report. */
export interface ReportDrillFailureDto {
  planId: string;
  planName: string;
  serverName: string;
  versionCreatedAt: string;
  reason: string;
  at: string;
}

/** The drills of the period of the report (SDD §10.14). */
export interface ReportDrillsDto {
  passed: number;
  failed: number;
  skipped: number;
  reduced: number;
  failures: ReportDrillFailureDto[];
}

export interface DrillBackend {
  /** "Probar restauración": answers the id of the drill (the one already queued, if any). */
  startDrill(versionId: string): Promise<string>;
  cancelDrill(drillId: string): Promise<void>;
  getDrillStatus(): Promise<DrillStatusDto>;
  listDrills(query: ListDrillsQuery): Promise<PageDto<DrillDto>>;
  getDrillSettings(): Promise<DrillSettingsDto>;
  updateDrillSettings(input: UpdateDrillSettingsInput): Promise<void>;
  setPlanDrill(input: SetPlanDrillInput): Promise<void>;
}
