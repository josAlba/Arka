/**
 * The data explorer of the mock backend (SDD §14.13). A version is "converted" table by table
 * (progress on `explorer://progress`, cancellable) into a real SQLite database that runs in
 * the browser (sql.js, loaded lazily) and is opened read-only with `PRAGMA query_only`, so
 * the sheet, the filters, the SQL and the rejected writes behave like the app.
 *
 * - The tables, rows and sizes of the dialog come from the version index of the mock.
 * - Each table gets at most {@link MOCK_ROW_CAP} rows (a browser is not a Mac).
 */
import type { Database, SqlJsStatic, SqlValue } from 'sql.js';
import type {
  BrowseTableRequestDto,
  ExplorerCellDto,
  ExplorerCellRequestDto,
  ExplorerCellValueDto,
  ExplorerExportDto,
  ExplorerFilterDto,
  ExplorerPreviewDto,
  ExplorerProgressDto,
  ExplorerQueryResultDto,
  ExplorerResultColumnDto,
  ExplorerRowsDto,
  ExplorerSessionDto,
  ExplorerTableDto,
  ExplorerVersionDto,
  ExportResultRequestDto,
  OpenExplorerDto,
  RunQueryRequestDto,
} from '../contracts-explorer';
import type { VersionDto } from '../contracts';
import { Emitter } from './emitter';
import { EngineError } from './engine';
import { rowsOf, schemaOf, sqliteDdl, type MockTableSchema } from './explorer-data';
import type { MockVersionIndex } from './version-index';
import { storedBytes, type MockPlan, type MockWorld } from './world';

/** Rows per table in the browser. */
export const MOCK_ROW_CAP = 2_500;
const CELL_CHARS = 2_000;
const BLOB_HEAD = 64;
const LIMITS = { timeoutMs: 30_000, maxRows: 10_000, maxRowsCap: 100_000 };
/** Rows "converted" per 100 ms tick (a 1,2 M-row dump takes a few seconds). */
const ROWS_PER_TICK = 160_000;
/** 1.2 × the dump, like the backend's estimate. */
const SQLITE_FACTOR = 1.2;

export type SqlLoader = () => Promise<SqlJsStatic>;

/** sql.js in the browser: the wasm file is served by Vite. */
export const browserSqlLoader: SqlLoader = async () => {
  const [{ default: init }, { default: wasmUrl }] = await Promise.all([import('sql.js'), import('sql.js/dist/sql-wasm-browser.wasm?url')]);
  return init({ locateFile: () => wasmUrl });
};

interface Table {
  name: string;
  expected: number;
  rows: number;
  done: boolean;
  schema: MockTableSchema;
}

interface Session {
  id: string;
  version: ExplorerVersionDto;
  options: OpenExplorerDto;
  openedAt: string;
  state: ExplorerSessionDto['state'];
  tables: Table[];
  objects: ExplorerSessionDto['objects'];
  waitUntil: number;
  db?: Database;
  building: boolean;
  error?: string;
  queries: Map<string, () => void>;
}

function estimate(dumpBytes: number | undefined): number {
  return Math.round((dumpBytes ?? 0) * SQLITE_FACTOR);
}

const HEX = '0123456789abcdef';
export function toHex(bytes: Uint8Array): string {
  let out = '';
  for (const b of bytes) out += (HEX[b >> 4] ?? '') + (HEX[b & 15] ?? '');
  return out;
}

export function sniffImage(bytes: Uint8Array): string | undefined {
  const at = (i: number) => bytes[i] ?? -1;
  if (at(0) === 0x89 && at(1) === 0x50 && at(2) === 0x4e && at(3) === 0x47) return 'image/png';
  if (at(0) === 0xff && at(1) === 0xd8 && at(2) === 0xff) return 'image/jpeg';
  if (at(0) === 0x47 && at(1) === 0x49 && at(2) === 0x46) return 'image/gif';
  return undefined;
}

function toBase64(bytes: Uint8Array): string {
  let bin = '';
  for (const b of bytes) bin += String.fromCharCode(b);
  return btoa(bin);
}

/** A value of sql.js as a cell of the sheet (cut to the cell limit). */
export function cellOf(value: SqlValue, cellChars = CELL_CHARS): ExplorerCellDto {
  if (value === null) return { kind: 'null' };
  if (typeof value === 'number') return Number.isInteger(value) ? { kind: 'integer', value: String(value) } : { kind: 'real', value: String(value) };
  if (typeof value === 'string') {
    const chars = [...value];
    return chars.length > cellChars ? { kind: 'text', value: chars.slice(0, cellChars).join(''), fullLength: chars.length } : { kind: 'text', value };
  }
  const mime = sniffImage(value);
  return { kind: 'blob', size: value.length, head: toHex(value.slice(0, BLOB_HEAD)), ...(mime ? { mime } : {}) };
}

const ident = (name: string) => `"${name.replace(/"/g, '""')}"`;

/** `WHERE` of the sheet: filters combined with AND (numbers compared as numbers). */
export function whereOf(filters: ExplorerFilterDto[], numeric: (column: string) => boolean): { sql: string; params: SqlValue[] } {
  const parts: string[] = [];
  const params: SqlValue[] = [];
  for (const f of filters) {
    const c = ident(f.column);
    const text = `CAST(${c} AS TEXT)`;
    const num = numeric(f.column);
    const value = f.value ?? '';
    const like = (pattern: string) => {
      params.push(pattern);
      return `${text} LIKE ? ESCAPE '\\'`;
    };
    const esc = value.replace(/[\\%_]/g, (m) => `\\${m}`);
    const cmp = (op: string) => {
      if (num && Number.isFinite(Number(value))) {
        params.push(Number(value));
        return `CAST(${c} AS REAL) ${op} ?`;
      }
      params.push(value);
      return `${text} ${op} ?`;
    };
    switch (f.op) {
      case 'isNull':
        parts.push(`${c} IS NULL`);
        break;
      case 'isNotNull':
        parts.push(`${c} IS NOT NULL`);
        break;
      case 'contains':
        if (value) parts.push(like(`%${esc}%`));
        break;
      case 'notContains':
        if (value) parts.push(`(${c} IS NULL OR NOT ${like(`%${esc}%`)})`);
        break;
      case 'startsWith':
        if (value) parts.push(like(`${esc}%`));
        break;
      case 'endsWith':
        if (value) parts.push(like(`%${esc}`));
        break;
      case 'equals':
        parts.push(cmp('='));
        break;
      case 'notEquals':
        parts.push(`(${c} IS NULL OR ${cmp('<>')})`);
        break;
      case 'gt':
        parts.push(cmp('>'));
        break;
      case 'gte':
        parts.push(cmp('>='));
        break;
      case 'lt':
        parts.push(cmp('<'));
        break;
      case 'lte':
        parts.push(cmp('<='));
        break;
    }
  }
  return { sql: parts.length ? ` WHERE ${parts.join(' AND ')}` : '', params };
}

/** The CSV of a result (RFC 4180): NULL is an empty field, BLOBs `0x…`. */
export function toCsv(columns: string[], rows: SqlValue[][]): string {
  const field = (v: string) => (/[",\n\r]/.test(v) || /^\s|\s$/.test(v) ? `"${v.replace(/"/g, '""')}"` : v);
  const text = (v: SqlValue) => (v === null ? '' : v instanceof Uint8Array ? `0x${toHex(v)}` : String(v));
  return [columns.map(field).join(','), ...rows.map((r) => r.map((v) => (v === null ? '' : field(text(v)))).join(','))].join('\r\n') + '\r\n';
}

export function toJson(columns: string[], rows: SqlValue[][]): string {
  const out = rows.map((r) => Object.fromEntries(columns.map((c, i) => {
    const v = r[i] ?? null;
    return [c, v instanceof Uint8Array ? `0x${toHex(v)}` : v];
  })));
  return `${JSON.stringify(out, null, 2)}\n`;
}

function sqlError(error: unknown): { status: ExplorerQueryResultDto['status']; message: string } {
  const message = error instanceof Error ? error.message : String(error);
  return { status: /readonly|read-only|query_only/i.test(message) ? 'readOnly' : 'error', message };
}

export class MockExplorer {
  readonly progress = new Emitter<ExplorerProgressDto[]>();
  private readonly sessions = new Map<string, Session>();
  private sql: Promise<SqlJsStatic> | null = null;
  private seq = 0;

  constructor(
    private readonly world: MockWorld,
    private readonly index: MockVersionIndex,
    private readonly loader: SqlLoader = browserSqlLoader,
  ) {}

  private locate(versionId: string): { plan: MockPlan; version: VersionDto } {
    for (const plan of [...this.world.plans, ...this.world.deletedPlans]) {
      const version = plan.versions.find((v) => v.id === versionId);
      if (version) return { plan, version };
    }
    throw new EngineError('version_not_found');
  }

  private header(plan: MockPlan, version: VersionDto): ExplorerVersionDto {
    return {
      versionId: version.id,
      planId: plan.resource.id,
      planName: version.planName,
      serverId: version.serverId,
      serverName: version.serverName,
      ...(plan.source.kind === 'database' ? { database: plan.source.database } : {}),
      engine: plan.source.access === 'postgres' ? 'postgres' : 'mysql',
      createdAt: version.createdAt,
      dumpBytes: version.originalSize,
    };
  }

  private session(id: string): Session {
    const s = this.sessions.get(id);
    if (!s) throw new EngineError('not_found');
    return s;
  }

  preview(versionId: string, now: number): ExplorerPreviewDto {
    const { plan, version } = this.locate(versionId);
    const report = this.index.report(versionId, now);
    const tables = report.tables
      .filter((t) => t.kind !== 'view')
      .map((t) => ({ name: t.name, ...(t.rows !== undefined ? { rows: t.rows } : {}), ...(t.dumpBytes !== undefined ? { dumpBytes: t.dumpBytes } : {}), estimatedBytes: estimate(t.dumpBytes) }));
    const unsupportedReason = version.kind !== 'database' ? 'notDatabase' : version.status !== 'available' ? 'unavailable' : undefined;
    const count = (kinds: string[]) => report.objects.filter((o) => kinds.includes(o.kind)).length;
    const open = [...this.sessions.values()].find((s) => s.version.versionId === versionId && s.state !== 'failed' && s.state !== 'cancelled');
    return {
      version: this.header(plan, version),
      supported: unsupportedReason === undefined,
      ...(unsupportedReason ? { unsupportedReason } : {}),
      hasIndex: report.hasIndex,
      tables,
      views: count(['view']),
      routines: count(['procedure', 'function']),
      triggers: count(['trigger']),
      estimatedBytes: tables.length ? tables.reduce((s, t) => s + t.estimatedBytes, 0) : estimate(version.originalSize),
      freeBytes: Math.max(0, this.world.local.totalBytes - this.world.local.otherBytes - this.world.plans.reduce((a, p) => a + storedBytes(p), 0)),
      ...(open ? { openExplorerId: open.id } : {}),
    };
  }

  open(req: OpenExplorerDto, now: number): string {
    const preview = this.preview(req.versionId, now);
    if (!preview.supported) throw new EngineError('unsupported');
    const { plan, version } = this.locate(req.versionId);
    const report = this.index.report(req.versionId, now);
    const names = preview.tables.length
      ? preview.tables.filter((t) => !req.tables || req.tables.includes(t.name))
      : // Without an index: the tables of the database, as the dump would list them.
        ['customers', 'orders', 'order_items', 'products', 'payments'].map((name) => ({ name, rows: 4_000 }));
    if (names.length === 0) throw new EngineError('invalid_input');
    const id = `exp-${(++this.seq).toString(36)}-${req.versionId.slice(-6)}`;
    const objects = report.objects.map((o) => ({ kind: o.kind, name: o.name, sql: objectSql(o.kind, o.name, plan) }));
    this.sessions.set(id, {
      id,
      version: this.header(plan, version),
      options: req,
      openedAt: new Date(now).toISOString(),
      state: 'queued',
      tables: names.map((t) => {
        const expected = Math.min(t.rows ?? 0, req.sampleRows ?? Number.POSITIVE_INFINITY);
        return { name: t.name, expected, rows: 0, done: false, schema: schemaOf(t.name) };
      }),
      objects,
      waitUntil: now + 400,
      building: false,
      queries: new Map(),
    });
    this.sql ??= this.loader();
    return id;
  }

  private progressOf(s: Session): ExplorerProgressDto {
    const current = s.tables.find((t) => !t.done && t.rows > 0) ?? (s.state === 'preparing' ? s.tables.find((t) => !t.done) : undefined);
    return {
      explorerId: s.id,
      state: s.state,
      ...(current && s.state === 'preparing' ? { currentTable: current.name } : {}),
      tablesDone: s.tables.filter((t) => t.done).length,
      tablesTotal: s.tables.length,
      rowsDone: s.tables.reduce((a, t) => a + t.rows, 0),
      bytesDone: Math.round(s.version.dumpBytes * (s.tables.reduce((a, t) => a + t.rows, 0) / Math.max(1, s.tables.reduce((a, t) => a + t.expected, 0)))),
      bytesTotal: s.version.dumpBytes,
      tables: s.tables.map((t) => ({ name: t.name, state: t.done ? 'done' : t.rows > 0 ? 'converting' : 'pending', rows: t.rows, rowsExpected: t.expected })),
    };
  }

  /** Advances the conversions (10 Hz, driven with the engine). */
  tick(now: number): void {
    const changed: ExplorerProgressDto[] = [];
    for (const s of this.sessions.values()) {
      if (s.state === 'queued' && now >= s.waitUntil && ![...this.sessions.values()].some((o) => o.state === 'preparing')) s.state = 'preparing';
      if (s.state !== 'preparing' || s.building) continue;
      let budget = ROWS_PER_TICK;
      for (const t of s.tables) {
        if (t.done) continue;
        const step = Math.min(budget, t.expected - t.rows);
        t.rows += step;
        budget -= step;
        if (t.rows >= t.expected) t.done = true;
        if (budget <= 0) break;
      }
      if (s.tables.every((t) => t.done)) {
        s.building = true;
        void this.build(s);
      }
      changed.push(this.progressOf(s));
    }
    if (changed.length) this.progress.emit(changed);
  }

  /** Builds the SQLite database of a converted session, then opens it read-only. */
  private async build(s: Session): Promise<void> {
    try {
      const SQL = await (this.sql ??= this.loader());
      if (!this.sessions.has(s.id) || s.state !== 'preparing') return;
      const db = new SQL.Database();
      const seed = [...s.version.versionId].reduce((h, c) => Math.imul(h ^ c.charCodeAt(0), 16_777_619), 2_166_136_261) >>> 0;
      db.exec('BEGIN');
      for (const t of s.tables) {
        db.exec(sqliteDdl(t.schema));
        const stmt = db.prepare(`INSERT INTO ${ident(t.name)} VALUES (${t.schema.columns.map(() => '?').join(',')})`);
        const n = Math.min(t.expected, MOCK_ROW_CAP);
        for (const row of rowsOf(t.schema, n, seed ^ t.name.length)) stmt.run(row);
        stmt.free();
        t.rows = n;
        if (s.options.createIndexes) {
          for (const i of t.schema.indexes) {
            db.exec(`CREATE ${i.unique ? 'UNIQUE ' : ''}INDEX ${ident(i.name)} ON ${ident(t.name)} (${i.columns.map(ident).join(', ')})`);
            i.created = true;
          }
        }
      }
      db.exec('COMMIT');
      db.exec('PRAGMA query_only = 1');
      s.db = db;
      s.state = 'ready';
    } catch (error) {
      s.state = 'failed';
      s.error = error instanceof Error ? error.message : String(error);
    }
    s.building = false;
    this.progress.emit([this.progressOf(s)]);
  }

  get(id: string): ExplorerSessionDto {
    const s = this.session(id);
    const ready = s.state === 'ready' && s.db;
    const tables: ExplorerTableDto[] = s.tables.map((t) => ({
      name: t.name,
      state: t.done ? 'done' : t.rows > 0 ? 'converting' : 'pending',
      rows: t.rows,
      rowsExpected: t.expected,
      ...(ready ? { bytes: Math.round(t.rows * (t.schema.columns.length * 22 + 24) + 4_096) } : {}),
      sampled: ready ? t.rows < t.expected || (s.options.sampleRows !== undefined && t.rows >= s.options.sampleRows) : false,
      columns: ready ? t.schema.columns.map(({ make: _make, ...c }) => c) : [],
      primaryKey: ready ? t.schema.columns.filter((c) => c.primaryKey).map((c) => c.name) : [],
      indexes: ready ? t.schema.indexes.map((i) => ({ ...i })) : [],
      createSql: ready ? t.schema.createSql : '',
      warnings: ready ? t.schema.warnings : [],
    }));
    return {
      id: s.id,
      version: s.version,
      state: s.state,
      progress: this.progressOf(s),
      ...(s.options.sampleRows !== undefined ? { sampleRows: s.options.sampleRows } : {}),
      createIndexes: s.options.createIndexes,
      tables,
      objects: ready ? s.objects : [],
      warnings: ready && s.tables.some((t) => t.expected > MOCK_ROW_CAP) ? [`Demostración: como mucho ${MOCK_ROW_CAP.toLocaleString('es-ES')} filas por tabla.`] : [],
      ...(s.error ? { error: s.error } : {}),
      ...(ready ? { dbBytes: tables.reduce((a, t) => a + (t.bytes ?? 0), 0) } : {}),
      openedAt: s.openedAt,
      limits: LIMITS,
    };
  }

  private ready(id: string): { s: Session; db: Database } {
    const s = this.session(id);
    if (s.state !== 'ready' || !s.db) throw new EngineError('unavailable');
    return { s, db: s.db };
  }

  browse(req: BrowseTableRequestDto): ExplorerRowsDto {
    const { s, db } = this.ready(req.explorerId);
    const table = s.tables.find((t) => t.name === req.table);
    if (!table) throw new EngineError('not_found');
    const numeric = (c: string) => ['integer', 'real', 'decimal', 'bit', 'boolean'].includes(table.schema.columns.find((x) => x.name === c)?.kind ?? '');
    const where = whereOf(req.filters, numeric);
    const order = req.sort.length
      ? ` ORDER BY ${req.sort.map((o) => `${numeric(o.column) ? `CAST(${ident(o.column)} AS REAL)` : ident(o.column)} ${o.desc ? 'DESC' : 'ASC'}`).join(', ')}, rowid`
      : ' ORDER BY rowid';
    const countStmt = db.prepare(`SELECT COUNT(*) FROM ${ident(req.table)}${where.sql}`);
    countStmt.bind(where.params);
    countStmt.step();
    const total = Number(countStmt.get()[0] ?? 0);
    countStmt.free();
    const stmt = db.prepare(`SELECT rowid AS __rowid, * FROM ${ident(req.table)}${where.sql}${order} LIMIT ? OFFSET ?`);
    stmt.bind([...where.params, req.limit, req.offset]);
    const rows: ExplorerRowsDto['rows'] = [];
    while (stmt.step()) {
      const [rowid, ...cells] = stmt.get();
      rows.push({ rowid: String(rowid), cells: cells.map((c) => cellOf(c)) });
    }
    stmt.free();
    const columns: ExplorerResultColumnDto[] = table.schema.columns.map((c) => ({ name: c.name, sqliteType: c.sqliteType, kind: c.kind }));
    return { columns, rows, total, offset: req.offset };
  }

  cell(req: ExplorerCellRequestDto): ExplorerCellValueDto {
    const { db } = this.ready(req.explorerId);
    const stmt = db.prepare(`SELECT ${ident(req.column)} FROM ${ident(req.table)} WHERE rowid = ?`);
    stmt.bind([Number(req.rowid)]);
    const found = stmt.step();
    const value = found ? (stmt.get()[0] ?? null) : null;
    stmt.free();
    if (!found) throw new EngineError('not_found');
    if (value instanceof Uint8Array) {
      const mime = sniffImage(value);
      return { kind: 'blob', base64: toBase64(value), size: value.length, ...(mime ? { mime } : {}), truncated: false };
    }
    if (value === null) return { kind: 'null', size: 0, truncated: false };
    if (typeof value === 'number') return { kind: Number.isInteger(value) ? 'integer' : 'real', text: String(value), size: String(value).length, truncated: false };
    return { kind: 'text', text: value, size: new TextEncoder().encode(value).length, truncated: false };
  }

  /** One statement (sql.js runs synchronously: "Detener" works while it waits its turn). */
  async run(req: RunQueryRequestDto, delayMs: number): Promise<ExplorerQueryResultDto> {
    const { s, db } = this.ready(req.explorerId);
    const started = performance.now();
    const maxRows = Math.min(Math.max(1, req.maxRows ?? LIMITS.maxRows), LIMITS.maxRowsCap);
    const stopped = await new Promise<boolean>((resolve) => {
      const timer = setTimeout(() => resolve(false), delayMs);
      s.queries.set(req.queryId, () => {
        clearTimeout(timer);
        resolve(true);
      });
    });
    s.queries.delete(req.queryId);
    const empty = { columns: [], rows: [], truncated: false, maxRows };
    if (stopped) return { status: 'stopped', ...empty, elapsedMs: Math.round(performance.now() - started) };
    const out = this.execute(db, req.sql, maxRows, CELL_CHARS);
    if ('error' in out) return { ...out.error, ...empty, elapsedMs: Math.round(performance.now() - started) };
    return {
      status: 'ok',
      columns: out.columns.map((name) => ({ name })),
      rows: out.rows.map((r) => ({ cells: r.map((v) => cellOf(v)) })),
      truncated: out.truncated,
      maxRows,
      elapsedMs: Math.round(performance.now() - started),
    };
  }

  private execute(db: Database, sql: string, maxRows: number, _cell: number): { columns: string[]; rows: SqlValue[][]; truncated: boolean } | { error: { status: ExplorerQueryResultDto['status']; message: string } } {
    try {
      const stmt = db.prepare(sql);
      const columns = stmt.getColumnNames();
      const rows: SqlValue[][] = [];
      let truncated = false;
      while (stmt.step()) {
        if (rows.length >= maxRows) {
          truncated = true;
          break;
        }
        rows.push(stmt.get());
      }
      stmt.free();
      return { columns, rows, truncated };
    } catch (error) {
      return { error: sqlError(error) };
    }
  }

  stop(explorerId: string, queryId: string): boolean {
    const stop = this.sessions.get(explorerId)?.queries.get(queryId);
    stop?.();
    return stop !== undefined;
  }

  export(req: ExportResultRequestDto): ExplorerExportDto {
    const { s, db } = this.ready(req.explorerId);
    const out = this.execute(db, req.sql, 1_000_000, Number.POSITIVE_INFINITY);
    const stem = (s.version.database ?? 'datos').toLowerCase().replace(/[^a-z0-9_-]+/g, '-');
    const mime = req.format === 'csv' ? 'text/csv' : 'application/json';
    const fileName = `${stem}-consulta.${req.format}`;
    if ('error' in out) return { fileName, mime, content: '', rows: 0, truncated: false, ...out.error };
    return {
      fileName,
      mime,
      content: req.format === 'csv' ? toCsv(out.columns, out.rows) : toJson(out.columns, out.rows),
      rows: out.rows.length,
      truncated: out.truncated,
      status: 'ok',
    };
  }

  close(explorerId: string): void {
    const s = this.sessions.get(explorerId);
    if (!s) return;
    for (const stop of s.queries.values()) stop();
    s.db?.close();
    if (s.state === 'queued' || s.state === 'preparing') {
      s.state = 'cancelled';
      this.progress.emit([this.progressOf(s)]);
    }
    this.sessions.delete(explorerId);
  }
}

function objectSql(kind: string, name: string, plan: MockPlan): string {
  const db = plan.source.kind === 'database' ? plan.source.database : 'app';
  switch (kind) {
    case 'view':
      return name === 'v_daily_totals'
        ? `CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW \`${name}\` AS\nSELECT CAST(\`placed_at\` AS DATE) AS \`day\`, COUNT(*) AS \`orders\`, SUM(\`total\`) AS \`revenue\`\nFROM \`orders\` WHERE \`status\` <> 'cancelled'\nGROUP BY CAST(\`placed_at\` AS DATE)`
        : `CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW \`${name}\` AS\nSELECT \`c\`.* FROM \`customers\` \`c\`\nWHERE EXISTS (SELECT 1 FROM \`orders\` \`o\` WHERE \`o\`.\`customer_id\` = \`c\`.\`id\` AND \`o\`.\`placed_at\` > NOW() - INTERVAL 90 DAY)`;
    case 'procedure':
      return `CREATE PROCEDURE \`${name}\`(IN p_day DATE)\nBEGIN\n  INSERT INTO \`daily_close\` (\`day\`, \`revenue\`)\n  SELECT p_day, COALESCE(SUM(\`total\`), 0) FROM \`orders\` WHERE DATE(\`placed_at\`) = p_day;\nEND`;
    case 'function':
      return `CREATE FUNCTION \`${name}\`(amount DECIMAL(12,2)) RETURNS decimal(12,2)\n    DETERMINISTIC\nRETURN ROUND(amount * 1.21, 2)`;
    case 'trigger':
      return `CREATE TRIGGER \`${name}\` AFTER UPDATE ON \`orders\` FOR EACH ROW\nINSERT INTO \`audit_log\` (\`action\`, \`subject\`, \`changes\`, \`created_at\`)\nVALUES ('order.updated', CONCAT('order#', NEW.id), JSON_OBJECT('before', OLD.status, 'after', NEW.status), NOW())`;
    default:
      return `CREATE EVENT \`${name}\` ON SCHEDULE EVERY 1 DAY DO\n  DELETE FROM \`${db}\`.\`sessions\` WHERE \`last_activity\` < UNIX_TIMESTAMP() - 86400`;
  }
}
