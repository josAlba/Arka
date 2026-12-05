/**
 * Daily operations (SDD §10.12–§10.14, §14.4, §14.16): scripts before and after a copy,
 * run conditions and the wake-up, the periodic report and e-mail, the calendar of copies and
 * the import of `~/.ssh/config`. Hooks in `ipc-daily.ts`.
 */
import type { ReportDrillsDto } from './contracts-drill';
import type { IdentityDto } from './contracts';

// --- Scripts (SDD §10.12) ---------------------------------------------------------------

export type HookFailure = 'abortRun' | 'warnAndContinue';
export type HookStage = 'before' | 'after';

/** A program and its arguments, apart (never a command line). */
export interface HookInput {
  program: string;
  args: string[];
  /** 1..=600 s (60 by default). */
  timeoutSecs?: number;
  onFailure: HookFailure;
}

export interface HooksInput {
  before?: HookInput;
  after?: HookInput;
}

/** What "Probar" did. */
export interface HookTestDto {
  ok: boolean;
  exitCode?: number;
  output: string;
  truncated: boolean;
  timedOut: boolean;
  durationMs: number;
  error?: string;
}

export interface TestHookRequest {
  serverId: string;
  stage: HookStage;
  hook: HookInput;
  planName?: string;
}

// --- Run conditions (SDD §10.13) --------------------------------------------------------

export interface RunConditionsInput {
  acPowerOnly: boolean;
  avoidMetered: boolean;
  ssids: string[];
}

export type UnmetCondition = 'onBattery' | 'meteredNetwork' | 'otherNetwork';
export type NetworkCost = 'unknown' | 'unmetered' | 'metered';
export type WakeSupport = 'unknown' | 'supported' | 'needsPermission' | 'unsupported';

export interface PowerStateDto {
  /** Absent: no battery or unknown. */
  onBattery?: boolean;
  network: NetworkCost;
  ssid?: string;
}

export interface PowerCapabilitiesDto {
  battery: boolean;
  networkCost: boolean;
  ssid: boolean;
  wake: WakeSupport;
  wakeMessage?: string;
}

/** `CheckRunConditions`. */
export interface RunConditionsCheckDto {
  met: boolean;
  unmet?: UnmetCondition;
  conditions: RunConditionsInput;
  own: boolean;
  power: PowerStateDto;
}

/** A scheduled copy waiting for its conditions. */
export interface DeferredRunDto {
  planId: string;
  fireTime: string;
  reason: UnmetCondition;
  since: string;
  nextCheckAt: string;
  until?: string;
}

// --- Settings ----------------------------------------------------------------------------

export type ReportFrequency = 'daily' | 'weekly' | 'monthly';
export type EmailSecurity = 'starttls' | 'tls' | 'none';

export interface ReportScheduleDto {
  enabled: boolean;
  frequency: ReportFrequency;
  /** 1 = Monday … 7 = Sunday. */
  weekday: number;
  /** 1..=28. */
  dayOfMonth: number;
  hour: number;
  minute: number;
  notify: boolean;
  email: boolean;
  webhook: boolean;
}

export interface EmailServerInput {
  host: string;
  port: number;
  security: EmailSecurity;
  user?: string;
  from: string;
  to: string[];
}

export interface EmailServerDto extends EmailServerInput {
  passwordSet: boolean;
}

export interface EmailAlertPrefsDto {
  runFailed: boolean;
  restoreFailed: boolean;
  lowSpace: boolean;
  hostKeyChanged: boolean;
  verificationFailed: boolean;
  runSucceeded: boolean;
}

/** `GetDailySettings`. */
export interface DailySettingsDto {
  conditions: RunConditionsInput;
  wakeForCopies: boolean;
  report: ReportScheduleDto;
  email?: EmailServerDto;
  emailAlerts: EmailAlertPrefsDto;
  capabilities: PowerCapabilitiesDto;
  power: PowerStateDto;
  nextReportAt?: string;
  lastReportAt?: string;
}

/** `UpdateDailySettings`: each part optional. */
export interface UpdateDailySettingsInput {
  conditions?: RunConditionsInput;
  wakeForCopies?: boolean;
  report?: ReportScheduleDto;
  email?: EmailServerInput;
  clearEmail?: boolean;
  emailAlerts?: EmailAlertPrefsDto;
}

// --- Report (SDD §10.14) -----------------------------------------------------------------

export interface ReportRunsDto {
  succeeded: number;
  warnings: number;
  failed: number;
  cancelled: number;
  storedBytes: number;
}

export interface ReportFailureDto {
  planId: string;
  planName: string;
  serverName: string;
  failures: number;
  lastAt: string;
}

export interface ReportStaleDto {
  planId: string;
  planName: string;
  serverName: string;
  lastSuccessAt?: string;
  everySecs: number;
}

export interface ReportStorageDto {
  name: string;
  usedBytes: number;
  growthBytes: number;
  freeBytes?: number;
  totalBytes?: number;
  level: string;
}

export interface ReportSpaceDto {
  subject: string;
  path: string;
  freeBytes?: number;
  totalBytes?: number;
  level: string;
}

export interface ReportAlertDto {
  title: string;
  severity: string;
  count: number;
}

export interface ReportVerificationDto {
  passes: number;
  damaged: number;
  damagedNow: number;
}

/** `GetWeeklyReport`. */
export interface WeeklyReportDto {
  from: string;
  to: string;
  host: string;
  plans: number;
  allGood: boolean;
  runs: ReportRunsDto;
  failures: ReportFailureDto[];
  stale: ReportStaleDto[];
  storage: ReportStorageDto[];
  lowSpace: ReportSpaceDto[];
  alerts: ReportAlertDto[];
  verification: ReportVerificationDto;
  /** The restore drills of the period (SDD §10.11). */
  drills: ReportDrillsDto;
}

export interface ReportPeriod {
  from?: string;
  to?: string;
}

// --- Calendar (SDD §14.16) ----------------------------------------------------------------

export type CalendarBlockKind = 'scheduled' | 'running' | 'succeeded' | 'warning' | 'failed' | 'cancelled';
export type CalendarLane = 'scheduled' | 'onConnect' | 'manual';
export type RetimeSupport = 'drag' | 'editor' | 'none';

export interface CalendarBlockDto {
  planId: string;
  start: string;
  end: string;
  kind: CalendarBlockKind;
  runId?: string;
}

export interface CalendarPlanDto {
  planId: string;
  planName: string;
  serverId: string;
  serverName: string;
  groupId?: string;
  groupName?: string;
  identity: IdentityDto;
  enabled: boolean;
  lane: CalendarLane;
  scheduleLabel: string;
  cron?: string;
  retime: RetimeSupport;
  averageSecs: number;
  estimated: boolean;
}

export interface CalendarOverlapDto {
  kind: 'server' | 'concurrency' | 'destination' | string;
  start: string;
  end: string;
  planIds: string[];
  serverId?: string;
  destination?: string;
  limit: number;
}

export interface CalendarBandDto {
  kind: 'pause' | 'verification' | string;
  start: string;
  end: string;
}

/** `GetCalendar`. */
export interface CalendarDto {
  from: string;
  to: string;
  now: string;
  plans: CalendarPlanDto[];
  blocks: CalendarBlockDto[];
  overlaps: CalendarOverlapDto[];
  bands: CalendarBandDto[];
  maxConcurrentRuns: number;
}

export interface RetimeRequest {
  planId: string;
  /** The occurrence dragged (RFC 3339). */
  from: string;
  /** Where it was dropped (RFC 3339). */
  to: string;
}

/** `PreviewRetime`. */
export interface RetimePreviewDto {
  supported: boolean;
  cron?: string;
  scheduleLabel?: string;
  next: string[];
  reason?: string;
}

// --- ~/.ssh/config (SDD §14.4) ------------------------------------------------------------

export type SshHostStatus = 'new' | 'existsByName' | 'existsByHost';

export interface SshJumpPreviewDto {
  host: string;
  port: number;
  user?: string;
  identityFile?: string;
}

export interface SshHostPreviewDto {
  alias: string;
  host: string;
  user?: string;
  port: number;
  identityFile?: string;
  proxyJump?: string;
  /** The bastion `ProxyJump` resolves to (imported with the SFTP access). */
  jump?: SshJumpPreviewDto;
  status: SshHostStatus;
  existingServerId?: string;
  suggestedName: string;
  /** `defaultUser`, `proxyJumpUnresolved`, `keyMissing`, `invalid`. */
  warnings: string[];
  importable: boolean;
  file: string;
  line: number;
}

export interface SshSkippedDto {
  pattern: string;
  reason: string;
}

export interface SshImportPreviewDto {
  path: string;
  found: boolean;
  hosts: SshHostPreviewDto[];
  skipped: SshSkippedDto[];
  agentAvailable: boolean;
}

export interface SshImportItem {
  alias: string;
  name: string;
  groupId?: string;
}

export interface SshImportResultDto {
  created: { alias: string; serverId: string; name: string }[];
  skipped: SshSkippedDto[];
}

// --- Backend ------------------------------------------------------------------------------

export interface DailyBackend {
  getDailySettings(): Promise<DailySettingsDto>;
  updateDailySettings(input: UpdateDailySettingsInput): Promise<void>;
  /** `null` or empty: forget it. */
  setEmailPassword(password: string | null): Promise<void>;
  /** The recipients the test went to. */
  testEmail(): Promise<string[]>;
  testHook(req: TestHookRequest): Promise<HookTestDto>;
  checkRunConditions(planId: string): Promise<RunConditionsCheckDto>;
  listDeferredRuns(): Promise<DeferredRunDto[]>;
  getWeeklyReport(period: ReportPeriod): Promise<WeeklyReportDto>;
  /** The channels that failed. */
  sendReportNow(): Promise<string[]>;
  /** Where it was saved (`null`: cancelled; the mock answers a fake path). */
  exportReportHtml(period: ReportPeriod): Promise<string | null>;
  getCalendar(from: string, to: string): Promise<CalendarDto>;
  previewRetime(req: RetimeRequest): Promise<RetimePreviewDto>;
  previewSshImport(): Promise<SshImportPreviewDto>;
  importSshHosts(hosts: SshImportItem[]): Promise<SshImportResultDto>;
}
