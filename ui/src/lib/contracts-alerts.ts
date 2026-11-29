/**
 * Space watch and alerts (SDD §10.9, §10.10, §14.14): the space watch of the servers and of this
 * computer, and the notification centre. Same shapes as the generated bindings, with absent
 * optional fields instead of `null`.
 */

// --- Space (SDD §10.9) --------------------------------------------------------------------

export type SpaceSubjectKind = 'server' | 'thisMac' | 'destination';
export type SpaceLevel = 'unknown' | 'ok' | 'low' | 'critical';

/** Who is measured: a server (its id), this computer (`this-mac`) or a destination. */
export interface SpaceSubjectRef {
  kind: SpaceSubjectKind;
  id: string;
}

/** `Low` below `lowPercent` % **or** `lowBytes`; `Critical` below the critical ones (0 disables a side). */
export interface LowSpacePolicyDto {
  lowPercent: number;
  lowBytes: number;
  criticalPercent: number;
  criticalBytes: number;
}

export const DEFAULT_SPACE_POLICY: LowSpacePolicyDto = {
  lowPercent: 10,
  lowBytes: 5_000_000_000,
  criticalPercent: 5,
  criticalBytes: 1_000_000_000,
};

/** Why a path cannot be measured. */
export type SpaceUnavailableCode = 'databaseOnly' | 'noFileAccess' | 'sftpNotReported' | 'ftpNotReported' | 'objectStorage' | 'webDavNotReported' | 'disconnected' | 'failed';

export interface SpaceUnavailableDto {
  code: string;
  message?: string;
}

/** The copies of the next 24 h do not fit: the biggest one is named. */
export interface ShortfallDto {
  planId: string;
  planName: string;
  needed: number;
  free: number;
}

export interface SpacePathDto {
  path: string;
  level: SpaceLevel;
  /** Absent: not reported (FTP `AVBL` gives only the free bytes). */
  total?: number;
  free?: number;
  /** Free space in tenths of a percent. */
  freePermille?: number;
  shortfall?: ShortfallDto;
  /** Why the last attempt could not measure it (the last measure is kept). */
  unavailable?: SpaceUnavailableDto;
  measuredAt?: string;
}

export interface SpaceSubjectDto {
  kind: SpaceSubjectKind;
  id: string;
  /** Server name; absent for this computer. */
  name?: string;
  enabled: boolean;
  /** Override of the global thresholds. */
  policy?: LowSpacePolicyDto;
  effective: LowSpacePolicyDto;
  /** Worst level of its paths. */
  level: SpaceLevel;
  paths: SpacePathDto[];
  observedAt?: string;
}

export interface SpaceOverviewDto {
  defaults: LowSpacePolicyDto;
  subjects: SpaceSubjectDto[];
}

// --- Notification centre (SDD §10.10) -----------------------------------------------------

export type AlertKind =
  | 'runFailed'
  | 'restoreFailed'
  | 'serverDown'
  | 'hostKeyChanged'
  | 'destinationDisconnected'
  | 'destinationError'
  | 'copiesPending'
  | 'copyFailed'
  | 'lowSpace'
  | 'versionDamaged'
  | 'retentionQuota'
  | 'containerProblem'
  | 'missedSchedule'
  | 'destinationQuota'
  | 'drillFailed';

export const ALERT_KINDS: readonly AlertKind[] = [
  'runFailed',
  'restoreFailed',
  'serverDown',
  'hostKeyChanged',
  'destinationDisconnected',
  'destinationError',
  'copiesPending',
  'copyFailed',
  'lowSpace',
  'versionDamaged',
  'retentionQuota',
  'containerProblem',
  'missedSchedule',
  'destinationQuota',
  'drillFailed',
];

export type Severity = 'info' | 'warning' | 'critical';
export const SEVERITIES: readonly Severity[] = ['critical', 'warning', 'info'];

export interface AlertDto {
  id: string;
  kind: AlertKind;
  severity: Severity;
  /** `server`, `plan`, `restore`, `version`, `container`, `space` or `destination`. */
  subjectKind: string;
  subjectId: string;
  serverId?: string;
  planId?: string;
  destinationId?: string;
  /** `alerts.kind.runFailed`. */
  titleKey: string;
  /** Names and values of its texts and the ids of its actions (`planName`, `runId`…). */
  params: Record<string, string>;
  firstAt: string;
  lastAt: string;
  /** How many times it happened while open. */
  count: number;
  state: 'open' | 'resolved';
  resolvedAt?: string;
  resolvedBy?: 'auto' | 'manual';
  read: boolean;
}

export interface AlertSummaryDto {
  unread: number;
  unreadCritical: number;
  open: number;
  openCritical: number;
  openWarning: number;
}

export interface AlertFilterDto {
  /** "Abiertas" (default tab). */
  openOnly?: boolean;
  unreadOnly?: boolean;
  kinds?: AlertKind[];
  severities?: Severity[];
  serverId?: string;
  /** A server group id or `ungrouped`. */
  groupId?: string;
  planId?: string;
  search?: string;
}

export interface AlertPageDto {
  items: AlertDto[];
  total: number;
}

/** The backend port of the space watch and the alerts (part of `Backend`). */
export interface AlertsBackend {
  /** `GetSpaceOverview` — every server and this computer, or one subject. */
  getSpaceOverview(subject?: SpaceSubjectRef): Promise<SpaceOverviewDto>;
  /** `SetSpaceWatch` — on/off and the thresholds of a subject (absent: the global ones). */
  setSpaceWatch(subject: SpaceSubjectRef, enabled: boolean, policy?: LowSpacePolicyDto): Promise<void>;
  /** `CheckSpaceNow` — measures now (`server_busy`, `server_offline`…). */
  checkSpaceNow(subject: SpaceSubjectRef): Promise<SpaceSubjectDto>;
  /** `ListAlerts` — newest first. */
  listAlerts(filter: AlertFilterDto, page: { page: number; pageSize: number }): Promise<AlertPageDto>;
  /** `GetAlertSummary` — the badge of the bell. */
  getAlertSummary(): Promise<AlertSummaryDto>;
  /** `MarkAlertsRead` — these, or every unread one. Resolves with how many. */
  markAlertsRead(alertIds?: string[]): Promise<number>;
  /** `ResolveAlert` — by hand. */
  resolveAlert(alertId: string): Promise<void>;
  /** `ClearResolvedAlerts` — resolves with how many were deleted. */
  clearResolvedAlerts(): Promise<number>;
}
