/**
 * UI ⇄ backend contract of the version index (SDD §12.3): the report of a version, its file
 * tree, the search of a file across versions, the comparison of two versions and the HTML
 * export. Same shapes as the generated bindings (`GetVersionReport`, `ListVersionFiles`,
 * `SearchFiles`, `CompareVersions`, `ExportVersionReport`) with optional fields instead of
 * `null`, as in `contracts.ts`. Re-exported from there.
 */
import type { BreakdownItemDto, DedupStatsDto, LogLevel, PageDto, PageRequestDto, ResourceKind, VersionStatus } from './contracts';

export type IndexFileKind = 'file' | 'dir' | 'symlink';
/** `stored` = in the zip; the rest are the reasons it is not (or not as listed). */
export type IndexFileStatus = 'stored' | 'skipped' | 'vanished' | 'unreadable' | 'changed';
export type FileChange = 'added' | 'removed' | 'modified';

/** One row of `files` in `index.sqlite`. Dates are RFC 3339, absent when the source does not give them. */
export interface IndexFileDto {
  path: string;
  kind: IndexFileKind;
  size: number;
  mode?: number;
  uid?: number;
  gid?: number;
  owner?: string;
  group?: string;
  mtime?: string;
  ctime?: string;
  btime?: string;
  atime?: string;
  symlinkTarget?: string;
  sha256?: string;
  storedSize?: number;
  status: IndexFileStatus;
  note?: string;
}

// --- Report ---------------------------------------------------------------------------------

export interface ReportSummaryDto {
  versionId: string;
  runId: string;
  planId: string;
  planName: string;
  serverId: string;
  serverName: string;
  kind: ResourceKind;
  status: VersionStatus;
  createdAt: string;
  finishedAt?: string;
  trigger: string;
  /** Relative to the repository root. */
  file: string;
  appVersion?: string;
  compression?: string;
  encryption?: string;
  originalBytes: number;
  storedBytes: number;
  sha256: string;
  sha256OfContent?: string;
  /** "42 tablas · 1,8 M filas" (already formatted). */
  contents: string;
  warnings: number;
  durationMs: number;
}

export interface ReportHostDto { name: string; os: string; osVersion?: string; model?: string }

export interface ReportServerDto {
  name: string;
  host: string;
  groupName?: string;
  accessKind: string;
  serverVersion?: string;
  latencyMs?: number;
}

export interface ReportPlanDto {
  name: string;
  sourceJson: string;
  scheduleJson?: string;
  retentionJson: string;
  optionsJson: string;
}

export interface ReportPhaseDto {
  /** A `RunPhase` (`preparing` … `cleanup`); free text in the index. */
  phase: string;
  attempt: number;
  startedAt: string;
  finishedAt?: string;
  durationMs: number;
  bytes: number;
  items: number;
  outcome?: string;
}

export interface ReportTableDto {
  name: string;
  /** `table` or `view`. */
  kind: string;
  engine?: string;
  collation?: string;
  rows?: number;
  dataBytes?: number;
  indexBytes?: number;
  dumpBytes?: number;
  /** Fingerprint of the section of this table in the `.sql`. */
  dumpSha256?: string;
  createSql?: string;
}

/** Views, routines, triggers and events. */
export interface ReportObjectDto { kind: string; name: string; definitionSha256?: string; definer?: string }

export interface ReportWarningDto { at: string; code: string; path?: string; message: string }

export interface ReportLogLineDto { at: string; level: Exclude<LogLevel, 'debug'>; message: string }

export interface ReportStatusCountDto { status: IndexFileStatus; count: number }

/** An ignore file applied to the copy (`.arkaignore`, `.gitignore`, SDD §6.3.2). */
export interface ReportIgnoreFileDto {
  /** Relative to the root of the source. */
  path: string;
  sha256?: string;
  rules: string[];
}

/** What the ignore files excluded (a folder counts once: it is not walked). */
export interface ReportIgnoreDto {
  files: ReportIgnoreFileDto[];
  ignoredFiles: number;
  ignoredBytes: number;
  ignoredDirs: number;
}

export interface ReportTreeDto {
  files: number;
  directories: number;
  symlinks: number;
  bytes: number;
  /** Files by extension (`.php`, `sin extensión`), most bytes first. */
  byType: BreakdownItemDto[];
  byStatus: ReportStatusCountDto[];
  largest: IndexFileDto[];
  /** The source gave the change time (`ctime`) / creation time (`btime`). */
  hasCtime: boolean;
  hasBtime: boolean;
}

/** `hasIndex = false`: a version from before the index (only `summary` is filled). */
export interface VersionReportDto {
  hasIndex: boolean;
  formatVersion?: number;
  summary: ReportSummaryDto;
  host?: ReportHostDto;
  server?: ReportServerDto;
  plan?: ReportPlanDto;
  phases: ReportPhaseDto[];
  tables: ReportTableDto[];
  objects: ReportObjectDto[];
  warnings: ReportWarningDto[];
  log: ReportLogLineDto[];
  tree?: ReportTreeDto;
  /** The ignore files applied (absent: none, or an index of format 1). */
  ignore?: ReportIgnoreDto;
  /** An incremental version (ADR-013): what it read, reused and added. */
  dedup?: DedupStatsDto;
}

// --- File tree --------------------------------------------------------------------------------

export interface IndexEntryDto {
  name: string;
  /** Relative to the root of the version. */
  path: string;
  isDir: boolean;
  /** Bytes (of every file below, for a folder). */
  size: number;
  /** Files below (1 for a file). */
  files: number;
  file?: IndexFileDto;
}

/** ONE folder of the index (lazy tree, one call per opened folder). Folders first. */
export interface VersionFilesDto {
  versionId: string;
  hasIndex: boolean;
  dir: string;
  entries: IndexEntryDto[];
}

// --- Search across versions -------------------------------------------------------------------

/** Exactly one of `query` (text in the path) and `glob`. */
export interface SearchFilesRequestDto {
  query?: string;
  glob?: string;
  planId?: string;
  serverId?: string;
  from?: string;
  to?: string;
  limit?: number;
}

export interface SearchMatchDto {
  path: string;
  size: number;
  sha256?: string;
  mtime?: string;
  status: IndexFileStatus;
  /** The fingerprint differs from the previous appearance (or it is the oldest one). */
  changed: boolean;
}

export interface SearchGroupDto {
  versionId: string;
  planId: string;
  planName: string;
  serverName: string;
  createdAt: string;
  matches: SearchMatchDto[];
}

export interface SearchTimelinePointDto { versionId: string; createdAt: string; sha256?: string; size: number; changed: boolean }

/** Points oldest first. */
export interface SearchTimelineDto { path: string; points: SearchTimelinePointDto[]; changes: number }

export interface SearchFilesDto {
  /** Per version, newest first. */
  groups: SearchGroupDto[];
  timelines: SearchTimelineDto[];
  totalMatches: number;
  truncated: boolean;
  versionsScanned: number;
  versionsWithoutIndex: number;
}

// --- Comparison -------------------------------------------------------------------------------

export interface CompareRequestDto {
  a: string;
  b: string;
  /** Only this kind of change in `files` (the counters always cover everything). */
  change?: FileChange;
  page: PageRequestDto;
}

export interface CompareSideDto { versionId: string; createdAt: string; planName: string; hasIndex: boolean }

export interface FileDiffDto {
  path: string;
  change: FileChange;
  sizeA?: number;
  sizeB?: number;
  sha256A?: string;
  sha256B?: string;
  mtimeA?: string;
  mtimeB?: string;
}

export interface TableDiffDto {
  name: string;
  /** Absent = same rows and same content. */
  change?: FileChange;
  rowsA?: number;
  rowsB?: number;
  contentChanged: boolean;
}

/** The older version is always `a`. */
export interface VersionComparisonDto {
  a: CompareSideDto;
  b: CompareSideDto;
  /** Both versions have an index (otherwise only the sides are filled). */
  comparable: boolean;
  added: number;
  removed: number;
  modified: number;
  unchanged: number;
  addedBytes: number;
  removedBytes: number;
  files: PageDto<FileDiffDto>;
  tables: TableDiffDto[];
}

/** A self-contained HTML page. */
export interface ExportedReportDto { fileName: string; html: string }
