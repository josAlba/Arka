/**
 * UI ⇄ backend contract of the data explorer of a dump (SDD §14.13). Same shapes as the
 * generated bindings (`PreviewDataExplorer`, `OpenDataExplorer`, `GetDataExplorer`,
 * `BrowseExplorerTable`, `GetExplorerCell`, `RunExplorerQuery`, `StopExplorerQuery`,
 * `ExportExplorerResult`, `CloseDataExplorer`, `explorer://progress`) with optional fields
 * instead of `null`, as in `contracts.ts`.
 */
import type { Unsubscribe } from './ipc';

/** MongoDB and Redis versions are never explored: the backend refuses them. */
export type ExplorerEngine = 'mysql' | 'postgres' | 'sqlite' | 'mongodb' | 'redis';
export type ExplorerState = 'queued' | 'preparing' | 'ready' | 'failed' | 'cancelled';
export type ExplorerTableState = 'pending' | 'converting' | 'done';
export type ColumnKind =
  | 'integer'
  | 'real'
  | 'decimal'
  | 'boolean'
  | 'text'
  | 'date'
  | 'dateTime'
  | 'time'
  | 'json'
  | 'enum'
  | 'binary'
  | 'bit'
  | 'uuid'
  | 'array'
  | 'other';

/** The version an explorer opens (header of the dialog and of the window). */
export interface ExplorerVersionDto {
  versionId: string;
  planId: string;
  planName: string;
  serverId: string;
  serverName: string;
  database?: string;
  engine: ExplorerEngine;
  createdAt: string;
  /** Size of the `.sql` (uncompressed). */
  dumpBytes: number;
}

// --- Dialog before opening ---------------------------------------------------------------------

export interface ExplorerPreviewTableDto {
  name: string;
  rows?: number;
  dumpBytes?: number;
  /** Estimated size in SQLite, converted whole. */
  estimatedBytes: number;
}

export type ExplorerUnsupportedReason = 'notDatabase' | 'engine' | 'unavailable';

export interface ExplorerPreviewDto {
  version: ExplorerVersionDto;
  supported: boolean;
  unsupportedReason?: ExplorerUnsupportedReason | string;
  hasIndex: boolean;
  tables: ExplorerPreviewTableDto[];
  views: number;
  routines: number;
  triggers: number;
  estimatedBytes: number;
  freeBytes?: number;
  /** An explorer of this version already open (reuse it). */
  openExplorerId?: string;
}

export interface OpenExplorerDto {
  versionId: string;
  /** Absent: every table. */
  tables?: string[];
  /** Only the first rows of each table. */
  sampleRows?: number;
  createIndexes: boolean;
}

// --- Session -----------------------------------------------------------------------------------

export interface ExplorerColumnDto {
  name: string;
  originalType: string;
  /** `INTEGER`, `REAL`, `TEXT`, `BLOB` or `""` (no affinity). */
  sqliteType: string;
  kind: ColumnKind;
  nullable: boolean;
  primaryKey: boolean;
}

export interface ExplorerIndexDto {
  name: string;
  columns: string[];
  unique: boolean;
  created: boolean;
}

export interface ExplorerTableDto {
  name: string;
  state: ExplorerTableState;
  rows: number;
  rowsExpected?: number;
  bytes?: number;
  sampled: boolean;
  columns: ExplorerColumnDto[];
  primaryKey: string[];
  indexes: ExplorerIndexDto[];
  createSql: string;
  warnings: string[];
}

export interface ExplorerObjectDto {
  /** `view`, `procedure`, `function`, `trigger`, `event`, `sequence`… */
  kind: string;
  name: string;
  sql: string;
}

export interface ExplorerTableProgressDto {
  name: string;
  state: ExplorerTableState;
  rows: number;
  rowsExpected?: number;
}

/** `explorer://progress`. */
export interface ExplorerProgressDto {
  explorerId: string;
  state: ExplorerState;
  currentTable?: string;
  tablesDone: number;
  tablesTotal: number;
  rowsDone: number;
  bytesDone: number;
  bytesTotal?: number;
  tables: ExplorerTableProgressDto[];
}

export interface ExplorerLimitsDto {
  timeoutMs: number;
  maxRows: number;
  maxRowsCap: number;
}

export interface ExplorerSessionDto {
  id: string;
  version: ExplorerVersionDto;
  state: ExplorerState;
  progress: ExplorerProgressDto;
  sampleRows?: number;
  createIndexes: boolean;
  tables: ExplorerTableDto[];
  objects: ExplorerObjectDto[];
  warnings: string[];
  error?: string;
  dbBytes?: number;
  openedAt: string;
  limits: ExplorerLimitsDto;
}

// --- Sheet, inspector and SQL ------------------------------------------------------------------

export type ExplorerCellDto =
  | { kind: 'null' }
  /** 64-bit integers travel as text. */
  | { kind: 'integer'; value: string }
  | { kind: 'real'; value: string }
  | { kind: 'text'; value: string; fullLength?: number }
  | { kind: 'blob'; size: number; head: string; mime?: string };

export interface ExplorerRowDto {
  rowid?: string;
  cells: ExplorerCellDto[];
}

export interface ExplorerResultColumnDto {
  name: string;
  sqliteType?: string;
  kind?: ColumnKind;
}

export type ExplorerFilterOp =
  | 'contains'
  | 'notContains'
  | 'equals'
  | 'notEquals'
  | 'startsWith'
  | 'endsWith'
  | 'gt'
  | 'gte'
  | 'lt'
  | 'lte'
  | 'isNull'
  | 'isNotNull';

export interface ExplorerFilterDto {
  column: string;
  op: ExplorerFilterOp;
  value?: string;
}

export interface ExplorerSortDto {
  column: string;
  desc: boolean;
}

export interface BrowseTableRequestDto {
  explorerId: string;
  table: string;
  sort: ExplorerSortDto[];
  filters: ExplorerFilterDto[];
  offset: number;
  limit: number;
}

export interface ExplorerRowsDto {
  columns: ExplorerResultColumnDto[];
  rows: ExplorerRowDto[];
  /** Rows that match the filters. */
  total: number;
  offset: number;
}

export interface ExplorerCellRequestDto {
  explorerId: string;
  table: string;
  rowid: string;
  column: string;
}

/** A whole cell (the inspector). */
export interface ExplorerCellValueDto {
  kind: 'null' | 'integer' | 'real' | 'text' | 'blob' | string;
  text?: string;
  base64?: string;
  size: number;
  mime?: string;
  truncated: boolean;
}

export type ExplorerQueryStatus = 'ok' | 'readOnly' | 'error' | 'timeout' | 'stopped';

export interface RunQueryRequestDto {
  explorerId: string;
  queryId: string;
  sql: string;
  maxRows?: number;
}

export interface ExplorerQueryResultDto {
  status: ExplorerQueryStatus;
  message?: string;
  columns: ExplorerResultColumnDto[];
  rows: ExplorerRowDto[];
  truncated: boolean;
  maxRows: number;
  elapsedMs: number;
}

export type ExportFormat = 'csv' | 'json';

export interface ExportResultRequestDto {
  explorerId: string;
  queryId: string;
  sql: string;
  format: ExportFormat;
}

export interface ExplorerExportDto {
  fileName: string;
  mime: string;
  content: string;
  rows: number;
  truncated: boolean;
  status: ExplorerQueryStatus;
  message?: string;
}

/** The explorer part of the `Backend` port (`lib/ipc.ts`). */
export interface ExplorerBackend {
  /** `PreviewDataExplorer` — header, tables from the index, estimate and free space. */
  previewDataExplorer(versionId: string): Promise<ExplorerPreviewDto>;
  /** `OpenDataExplorer` — resolves with the explorer id; progress on `explorer://progress`. */
  openDataExplorer(req: OpenExplorerDto): Promise<string>;
  /** `GetDataExplorer` — state, progress and (ready) tables, structure and objects. */
  getDataExplorer(explorerId: string): Promise<ExplorerSessionDto>;
  /** `BrowseExplorerTable` — a page of a table (sort and filters). */
  browseExplorerTable(req: BrowseTableRequestDto): Promise<ExplorerRowsDto>;
  /** `GetExplorerCell` — a whole cell. */
  getExplorerCell(req: ExplorerCellRequestDto): Promise<ExplorerCellValueDto>;
  /** `RunExplorerQuery` — one read-only statement. */
  runExplorerQuery(req: RunQueryRequestDto): Promise<ExplorerQueryResultDto>;
  /** `StopExplorerQuery` ("Detener"). */
  stopExplorerQuery(explorerId: string, queryId: string): Promise<boolean>;
  /** `ExportExplorerResult` — the whole result as CSV or JSON. */
  exportExplorerResult(req: ExportResultRequestDto): Promise<ExplorerExportDto>;
  /** `CloseDataExplorer` — cancels, stops and deletes the temporary database. */
  closeDataExplorer(explorerId: string): Promise<void>;
  /** `explorer://progress` — conversions that advanced (≤ 10 Hz) or ended. */
  onExplorerProgress(listener: (progress: ExplorerProgressDto[]) => void): Unsubscribe;
}
