/**
 * Operations (SDD §9.5, §10.8, RF-21, RF-22, RF-25): notifications and the webhook, periodic
 * verification of versions, `RebuildCatalog` and the export / import of the
 * configuration in XML. Same shapes as the generated bindings (camelCase).
 */
import type { AccessKind, VersionStatus } from './contracts';

// --- Notifications (RF-21) --------------------------------------------------------------

/** What Arka notifies. All on by default except `runSucceeded`. */
export type NotificationKind = 'runFailed' | 'restoreFailed' | 'lowSpace' | 'hostKeyChanged' | 'verificationFailed' | 'runSucceeded';
export const NOTIFICATION_KINDS: readonly NotificationKind[] = ['runFailed', 'restoreFailed', 'lowSpace', 'hostKeyChanged', 'verificationFailed', 'runSucceeded'];

export type NotificationPrefsDto = Record<NotificationKind, boolean>;

export interface NotificationSettingsDto extends NotificationPrefsDto {
  /** Redacted display of the stored webhook URL ("https://hooks.example.com/…"); `null` = none. */
  webhook: string | null;
}

/** `TestWebhook`: what the endpoint answered. */
export interface WebhookTestDto {
  ok: boolean;
  status: number | null;
  error: string | null;
}

/** Where a notification leads when clicked. */
export type NotificationTargetDto =
  | { kind: 'alert'; alertId: string }
  | { kind: 'run'; runId: string }
  | { kind: 'restore'; restoreId: string }
  | { kind: 'version'; versionId: string }
  | { kind: 'server'; serverId: string }
  | { kind: 'settings' }
  /** Ajustes → Actualizaciones (SDD §16.3). */
  | { kind: 'updates' }
  /** The notification centre ("Ver todas" in the quick panel). */
  | { kind: 'alerts' }
  /** «Ya puedes expulsarlo» (SDD §6.3.1): the plan whose removable source can be ejected. */
  | { kind: 'ejectSource'; planId: string };

/** `app://notification`: a system notification was shown (the UI also toasts it). */
export interface AppNotificationPayload {
  kind: NotificationKind;
  level: 'info' | 'warn' | 'error';
  title: string;
  body: string;
  target: NotificationTargetDto | null;
}

/** `app://navigate`: the user clicked a system notification. */
export interface AppNavigatePayload {
  target: NotificationTargetDto;
}

// --- Verification (RF-22) ---------------------------------------------------------------

export interface VerificationScheduleDto {
  enabled: boolean;
  /** 1–90 (default 7). */
  everyDays: number;
  /** Quiet hours, local time 0–23 (default 1 → 6). `end == start`: any hour; `end < start` wraps midnight. */
  windowStartHour: number;
  windowEndHour: number;
}

export interface VerificationStatusDto extends VerificationScheduleDto {
  lastPassAt: string | null;
  nextPassAt: string | null;
  /** A pass is in flight: `checked` of `total` versions. */
  running: boolean;
  checked: number;
  total: number;
}

export type IndexIntegrity = 'absent' | 'ok' | 'repaired' | 'unrepairable';

/** `VerifyVersion`: the SHA-256 recomputed now. */
export interface VersionIntegrityDto {
  versionId: string;
  status: VersionStatus;
  index: IndexIntegrity;
  checkedAt: string;
}

// --- RebuildCatalog (RF-25) -------------------------------------------------------------

export interface RebuildEntryDto {
  file: string;
  planName: string | null;
  serverName: string | null;
  createdAt: string | null;
  storedBytes: number;
  /** What it was read from: the sidecar index, the manifest + `.sha256`, or the registry. */
  source: 'index' | 'manifest' | 'catalog';
}

export interface RebuildPreviewDto {
  scanned: number;
  unchanged: number;
  toAdd: RebuildEntryDto[];
  toMarkMissing: RebuildEntryDto[];
  toRecover: RebuildEntryDto[];
  /** Versions on disk with no task to attach them to. */
  unassigned: RebuildEntryDto[];
  unreadable: { file: string; reason: string; locked: boolean }[];
}

export interface RebuildResultDto {
  added: number;
  markedMissing: number;
  recovered: number;
}

// --- Configuration XML (SDD §9.5) -------------------------------------------------------

export interface ConfigSelectionDto {
  all: boolean;
  groupIds: string[];
  serverIds: string[];
  planIds: string[];
  /** Destinations no chosen task uses (SDD §6.11). */
  destinationIds?: string[];
  settings: boolean;
}

export type SecretsModeDto = { mode: 'exclude' } | { mode: 'encrypt'; password: string };

export interface ExportConfigRequestDto {
  selection: ConfigSelectionDto;
  secrets: SecretsModeDto;
}

export interface ConfigCountsDto {
  groups: number;
  servers: number;
  tasks: number;
  destinations: number;
  images: number;
  secrets: number;
  settings: boolean;
}

export interface ExportConfigResultDto {
  /** Where it was saved; `null` = the save dialog was cancelled. */
  path: string | null;
  counts: ConfigCountsDto;
}

export type ImportItemKind = 'group' | 'server' | 'destination' | 'task' | 'settings';
export type ImportItemStatus = 'new' | 'conflict' | 'invalid';

export interface ImportItemDto {
  /** `group:<id>` | `server:<id>` | `destination:<id>` | `task:<id>` | `settings`. */
  key: string;
  kind: ImportItemKind;
  name: string;
  /** Server of a task, group of a server. */
  parent: string | null;
  status: ImportItemStatus;
  /** Name of the existing item it collides with. */
  existing: string | null;
  /** Why it is invalid. */
  reason: string | null;
  secrets: number;
}

export interface ImportPreviewDto {
  formatVersion: number;
  exportedAt: string | null;
  appVersion: string | null;
  /** The file carries encrypted secrets. */
  encrypted: boolean;
  /** Encrypted and no password given yet. */
  needsPassword: boolean;
  items: ImportItemDto[];
  counts: { new: number; conflicts: number; invalid: number };
}

export type ImportActionDto = 'skip' | 'replace' | 'copy';

export interface ImportRequestDto {
  xml: string;
  password: string | null;
  decisions: { key: string; action: ImportActionDto }[];
  defaultAction: ImportActionDto;
}

export interface ImportTallyDto {
  created: number;
  replaced: number;
  copied: number;
  skipped: number;
}

export interface ImportResultDto {
  groups: ImportTallyDto;
  servers: ImportTallyDto;
  destinations: ImportTallyDto;
  tasks: ImportTallyDto;
  settings: boolean;
  images: number;
  pausedTasks: number;
  missingSecrets: { server: string; access: AccessKind }[];
  /** Imported destinations whose password or key did not travel. */
  missingDestinationSecrets: string[];
}

/** Largest configuration XML the backend reads (SDD §9.5). */
export const MAX_CONFIG_BYTES = 20 * 1024 * 1024;

/** Error codes of the configuration commands (`BackendError.code`). */
export const CONFIG_ERRORS = ['config_too_large', 'config_malformed', 'config_unsupported_version', 'password_required', 'wrong_password'] as const;
export type ConfigErrorCode = (typeof CONFIG_ERRORS)[number];
