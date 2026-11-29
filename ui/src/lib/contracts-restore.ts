/**
 * UI ⇄ backend contract of the restores (SDD §6.12, §10.7, §14.9). Same shapes as the
 * generated bindings (`GetRestorePlan`, `GetVersionContents`, `PreviewRestore`, `StartRestore`,
 * `ListRestores`, `GetRestoreDetail`, `restore://progress`, `restore://state`) with optional
 * fields instead of `null`, as in `contracts.ts`. Re-exported from there.
 */
import type { AccessKind, ResourceKind, RunLogLineDto, VersionStatus } from './contracts';

export type RestorePhase = 'preparing' | 'safetyBackup' | 'fetching' | 'verifying' | 'restoring' | 'validating' | 'cleanup';
export type RestoreState = 'queued' | 'running' | 'succeeded' | 'partiallySucceeded' | 'failed' | 'cancelled';
export type RestoreItemState = 'pending' | 'running' | 'succeeded' | 'failed' | 'skipped' | 'cancelled';
export type ConflictPolicy = 'skip' | 'overwrite' | 'keepBoth';
export type DbRestoreMode = 'createNew' | 'replaceExisting';

// --- Step "Cuándo": the lanes of a server ---------------------------------------------------

/** A version on the timeline (oldest first in its lane). */
export interface RestoreVersionPointDto {
  id: string;
  createdAt: string;
  storedSize: number;
  originalSize: number;
  pinned: boolean;
  status: VersionStatus;
  /** `available` versions only. */
  restorable: boolean;
  /** "42 tablas · 1,8 M filas" / "18.240 ficheros". */
  contents: string;
  warnings: number;
}

/** One lane: a resource (task) of the server. */
export interface RestoreLaneDto {
  planId: string;
  planName: string;
  kind: ResourceKind;
  access: AccessKind;
  /** Database name or root path. */
  title: string;
  versions: RestoreVersionPointDto[];
  /** What `PointInTimeResolver` picks at `at` (none before the first version). */
  selectedVersionId?: string;
}

export interface RestorePlanDto {
  serverId: string;
  serverName: string;
  at: string;
  lanes: RestoreLaneDto[];
  /** Seconds between the oldest and the newest picked versions. */
  gapSeconds?: number;
  /** More than one hour apart. */
  gapWarning: boolean;
}

// --- Contents of a version ------------------------------------------------------------------

export interface VersionTableDto { name: string; rows?: number; bytes?: number }

export interface VersionEntryDto {
  name: string;
  /** Relative to the root of the version (`src/app`). */
  path: string;
  isDir: boolean;
  /** Bytes (of every file below, for a folder). */
  size: number;
  /** Files below (1 for a file). */
  files: number;
  modifiedAt?: string;
}

/** Tables of a dump, or ONE folder of a files version (lazy, one level per call). */
export interface VersionContentsDto {
  versionId: string;
  kind: ResourceKind;
  database?: string;
  tables: VersionTableDto[];
  /** Folder listed (`""` = root). */
  dir: string;
  entries: VersionEntryDto[];
  totalFiles: number;
  totalBytes: number;
}

// --- Requests -------------------------------------------------------------------------------

/** Where an item writes (what the wizard sends). */
export type RestoreTargetInputDto =
  | {
      kind: 'database';
      serverId: string;
      access?: AccessKind;
      database: string;
      mode: DbRestoreMode;
      /** `replaceExisting`: the name the user typed. */
      confirmedName?: string;
      /** Only these tables (absent = all). */
      tables?: string[];
      /** A SQLite database file (`access: 'local' | 'sftp'`): the file written; `database` is its name. */
      file?: string;
    }
  | { kind: 'localFolder'; path: string; conflict: ConflictPolicy; subset: string[] }
  | { kind: 'serverFiles'; serverId: string; access: AccessKind; root: string; conflict: ConflictPolicy; subset: string[] };

export interface RestoreItemInputDto { versionId: string; target: RestoreTargetInputDto }

export interface RestorePreviewRequestDto { items: RestoreItemInputDto[]; safetyBackup: boolean }

export interface StartRestoreDto {
  items: RestoreItemInputDto[];
  /** "Restaurar el servidor a un momento": the instant of the cursor. */
  pointInTime?: string;
  safetyBackup: boolean;
}

export interface RestoreFilterDto { serverId?: string }

// --- Preview --------------------------------------------------------------------------------

export interface RestoreItemPreviewDto {
  index: number;
  /** i18n key of the problem (`errors.validation.restoreNotConfirmed`, `errors.connector`…). */
  problemKey?: string;
  problemDetails?: string;
  /** Database targets: whether the database exists now. */
  databaseExists?: boolean;
  /** Files that already exist at the target. */
  conflicts: number;
  conflictSamples: string[];
  /** Tables or files that will be written. */
  writes: number;
  bytes: number;
  /** Replaces a database or overwrites files ("Restaurar" in red). */
  destructive: boolean;
  /** The task the safety backup would run for this item. */
  safetyPlanId?: string;
  /** Free space where it writes (SDD §10.9), when it can be measured. */
  freeBytes?: number;
  /** The folder whose file system was measured (the target or its nearest parent). */
  spacePath?: string;
  /** `bytes` do not fit in `freeBytes`: the restore would fail in `Preparing`. */
  insufficientSpace?: boolean;
}

export interface RestorePreviewDto {
  items: RestoreItemPreviewDto[];
  /** The request as a whole is not valid (two items to the same place…). */
  problemKey?: string;
  /** A safety backup would run first. */
  safetyBackup: boolean;
  totalBytes: number;
}

// --- Jobs -----------------------------------------------------------------------------------

export interface RestoreServerDto { id: string; name: string }

/** A row of the history. */
export interface RestoreSummaryDto {
  id: string;
  createdAt: string;
  startedAt?: string;
  finishedAt?: string;
  durationMs?: number;
  state: RestoreState;
  pointInTime?: string;
  servers: RestoreServerDto[];
  kinds: ResourceKind[];
  items: number;
  succeeded: number;
  failed: number;
  /** "BD shop + ficheros /var/www". */
  title: string;
  /** Protected versions of the safety backup ("Deshacer"). */
  safetyVersionIds: string[];
}

/** Where an item wrote (the detail). */
export type RestoreTargetDto =
  | { kind: 'database'; serverId: string; serverName: string; access: AccessKind; database: string; mode: DbRestoreMode; tables?: string[]; file?: string }
  | { kind: 'localFolder'; path: string; conflict: ConflictPolicy; subset: string[] }
  | { kind: 'serverFiles'; serverId: string; serverName: string; access: AccessKind; root: string; conflict: ConflictPolicy; subset: string[] };

/** One phase of one item (a bar of the Gantt). Absent outcome = still running. */
export interface RestorePhaseRecordDto {
  phase: RestorePhase;
  startedAt: string;
  finishedAt?: string;
  bytes: number;
  items: number;
  outcome?: 'completed' | 'failed' | 'cancelled';
}

export interface RestoreItemErrorDto { kind: string; code: string; message: string }

/** An item with its result (a card of "Resultado"). */
export interface RestoreItemDto {
  id: string;
  versionId: string;
  versionFile: string;
  versionCreatedAt: string;
  kind: ResourceKind;
  planId: string;
  planName: string;
  target: RestoreTargetDto;
  /** The task of the target resource (its line shows "Restaurando"). */
  resourcePlanId?: string;
  state: RestoreItemState;
  phase?: RestorePhase;
  phases: RestorePhaseRecordDto[];
  error?: RestoreItemErrorDto;
  warnings: number;
  /** Rows (database) or files restored. */
  restoredItems: number;
  restoredBytes: number;
  /** Files left untouched by `skip`. */
  skipped: number;
  durationMs?: number;
}

export interface SafetyBackupDto { enabled: boolean; runIds: string[]; versionIds: string[] }

export interface RestoreDetailDto {
  summary: RestoreSummaryDto;
  items: RestoreItemDto[];
  safetyBackup: SafetyBackupDto;
  logPath: string;
  log: RunLogLineDto[];
}

// --- Events ---------------------------------------------------------------------------------

/** `restore://progress`: one active item (the payload carries every active one, ≤ 10 Hz). */
export interface RestoreProgressDto {
  restoreId: string;
  itemId: string;
  serverId?: string;
  /** The resource whose line shows "Restaurando". */
  planId?: string;
  phase: RestorePhase;
  bytesDone: number;
  bytesTotal?: number;
  itemsDone: number;
  itemsTotal?: number;
  throughputBps: number;
  etaS?: number;
  currentItem?: string;
}

/** `restore://state`: every transition of a job or of one of its items. */
export interface RestoreStateEvent {
  restoreId: string;
  state: RestoreState;
  itemId?: string;
  itemState?: RestoreItemState;
  phase?: RestorePhase;
  serverId?: string;
  planId?: string;
}
