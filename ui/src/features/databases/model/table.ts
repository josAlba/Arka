/**
 * The table of the Bases de datos tab (SDD §14.4): the databases of every server. A row is one
 * database: the live list of each access (`BrowseSource`, with its size and tables) joined with
 * what the tasks cover (`ListDatabases`), plus the databases inside containers and the SQLite files
 * that a task copies (with the size their last copy measured: they have no live list).
 * Presentation only: coverage, states and dates come from the backend; the UI joins and orders.
 */
import type { DatabaseEntryDto, IdentityDto } from '@/lib/contracts';
import type { CoveredDatabaseDto, CoveredDbAccess, CoveringPlanDto, DatabaseListDto, DbEngineKind } from '@/lib/contracts-databases';

/** The live list of one access: loading, its databases, or why it could not be read. */
export type AccessLive = { kind: 'loading' } | { kind: 'ok'; databases: DatabaseEntryDto[]; engineVersion?: string } | { kind: 'error'; message: string };

/** What the row knows live: its size and tables, still loading, the error, or nothing to ask (a container). */
export type RowLive =
  | { kind: 'loading' }
  | { kind: 'ok'; sizeBytes?: number; tableCount?: number }
  | { kind: 'error'; message: string }
  /** Not in the live list (a container, or a database a task names that the access no longer lists). */
  | { kind: 'none' };

export interface DbRowServer {
  id: string;
  name: string;
  identity: IdentityDto | undefined;
  groupId?: string;
}

export interface DbRow {
  key: string;
  server: DbRowServer;
  access: CoveredDbAccess;
  engine: DbEngineKind;
  engineVersion?: string;
  /** Empty while the access is still listing its databases (a placeholder row). */
  database: string;
  container?: string;
  /** The path of a SQLite file (`database` is its file name). */
  path?: string;
  live: RowLive;
  plans: CoveringPlanDto[];
}

export const accessKey = (serverId: string, access: string) => `${serverId}/${access}`;
export const rowKey = (serverId: string, access: string, database: string, container?: string) =>
  `${serverId}/${access}/${database}${container ? `@${container}` : ''}`;

/** What names a row in its key and route: the path of a SQLite file (two files may share a name), else the database. */
export const rowName = (r: Pick<DbRow, 'database' | 'path'>) => r.path ?? r.database;

/** What a task measured of a source with no live list (a container, a SQLite file). */
function measured(c: CoveredDatabaseDto): RowLive {
  return c.sizeBytes === undefined && c.itemCount === undefined
    ? { kind: 'none' }
    : { kind: 'ok', ...(c.sizeBytes !== undefined ? { sizeBytes: c.sizeBytes } : {}), ...(c.itemCount !== undefined ? { tableCount: c.itemCount } : {}) };
}

export function buildRows(list: DatabaseListDto, live: ReadonlyMap<string, AccessLive>, servers: ReadonlyMap<string, DbRowServer>): DbRow[] {
  const rows: DbRow[] = [];
  const server = (id: string): DbRowServer => servers.get(id) ?? { id, name: id, identity: undefined };
  const coveredOf = (serverId: string, access: string) => list.covered.filter((c) => c.serverId === serverId && c.access === access && !c.container && !c.path);
  const fromCovered = (c: CoveredDatabaseDto, rowLive: RowLive, engineVersion?: string): DbRow => ({
    key: rowKey(c.serverId, c.access, c.path ?? c.database, c.container),
    server: server(c.serverId),
    access: c.access,
    engine: c.engine,
    ...(engineVersion ? { engineVersion } : {}),
    database: c.database,
    ...(c.container ? { container: c.container } : {}),
    ...(c.path ? { path: c.path } : {}),
    live: rowLive,
    plans: c.plans,
  });
  for (const a of list.accesses) {
    const state = live.get(accessKey(a.serverId, a.access)) ?? { kind: 'loading' };
    const covered = coveredOf(a.serverId, a.access);
    const version = (state.kind === 'ok' ? state.engineVersion : undefined) ?? a.engineVersion;
    if (state.kind === 'ok') {
      const listed = new Set(state.databases.map((d) => d.name));
      for (const d of state.databases) {
        rows.push({
          key: rowKey(a.serverId, a.access, d.name),
          server: server(a.serverId),
          access: a.access,
          engine: a.engine,
          ...(version ? { engineVersion: version } : {}),
          database: d.name,
          live: { kind: 'ok', ...(d.sizeBytes !== undefined ? { sizeBytes: d.sizeBytes } : {}), ...(d.tableCount !== undefined ? { tableCount: d.tableCount } : {}) },
          plans: covered.find((c) => c.database === d.name)?.plans ?? [],
        });
      }
      for (const c of covered) if (!listed.has(c.database)) rows.push(fromCovered(c, { kind: 'none' }, version));
      continue;
    }
    const rowLive: RowLive = state.kind === 'error' ? { kind: 'error', message: state.message } : { kind: 'loading' };
    for (const c of covered) rows.push(fromCovered(c, rowLive, version));
    // Nothing known yet: one row stands for the access while it lists (or failed to).
    if (covered.length === 0) {
      rows.push({ key: accessKey(a.serverId, a.access), server: server(a.serverId), access: a.access, engine: a.engine, ...(version ? { engineVersion: version } : {}), database: '', live: rowLive, plans: [] });
    }
  }
  // No live list: a database in a container and a SQLite file show what their last copy measured.
  for (const c of list.covered) if (c.container || c.path) rows.push(fromCovered(c, measured(c)));
  return rows;
}

export interface DbFilters {
  engines: DbEngineKind[];
  serverIds: string[];
  groupIds: string[];
  /** Only the databases no task copies. */
  uncovered: boolean;
  search: string;
}

export const NO_DB_FILTERS: DbFilters = { engines: [], serverIds: [], groupIds: [], uncovered: false, search: '' };

const norm = (s: string) => s.normalize('NFD').replace(/\p{Diacritic}/gu, '').toLowerCase();

export function filterDbRows(rows: readonly DbRow[], f: DbFilters, ungrouped = 'ungrouped'): DbRow[] {
  const q = norm(f.search.trim());
  return rows.filter((r) => {
    if (f.engines.length > 0 && !f.engines.includes(r.engine)) return false;
    if (f.serverIds.length > 0 && !f.serverIds.includes(r.server.id)) return false;
    if (f.groupIds.length > 0 && !f.groupIds.includes(r.server.groupId ?? ungrouped)) return false;
    if (f.uncovered && (r.plans.length > 0 || !r.database)) return false;
    return !q || norm(`${r.database} ${r.path ?? ''} ${r.server.name} ${r.container ?? ''}`).includes(q);
  });
}

export type DbSortKey = 'engine' | 'server' | 'database' | 'size' | 'tables' | 'coverage' | 'last' | 'next';
export interface DbSort {
  key: DbSortKey;
  desc: boolean;
}

/** The newest last copy and the soonest next copy of its tasks (ISO strings sort by time). */
export function lastCopy(r: Pick<DbRow, 'plans'>): string | undefined {
  return r.plans.map((p) => p.lastRun?.at).filter((x): x is string => x !== undefined).sort().at(-1);
}
export function nextCopy(r: Pick<DbRow, 'plans'>): string | undefined {
  return r.plans.map((p) => p.nextRunAt).filter((x): x is string => x !== undefined).sort()[0];
}

function value(r: DbRow, key: DbSortKey): string | number | null {
  switch (key) {
    case 'engine':
      return r.engine;
    case 'server':
      return norm(r.server.name);
    case 'database':
      return norm(r.database);
    case 'size':
      return r.live.kind === 'ok' ? (r.live.sizeBytes ?? null) : null;
    case 'tables':
      return r.live.kind === 'ok' ? (r.live.tableCount ?? null) : null;
    case 'coverage':
      return r.plans.length;
    case 'last':
      return lastCopy(r) ?? null;
    case 'next':
      return nextCopy(r) ?? null;
  }
}

/** Unknown values go last whatever the direction. */
export function sortDbRows(rows: readonly DbRow[], sort: DbSort): DbRow[] {
  return [...rows].sort((a, b) => {
    const va = value(a, sort.key);
    const vb = value(b, sort.key);
    if (va === null || vb === null) return va === vb ? a.key.localeCompare(b.key) : va === null ? 1 : -1;
    const c = typeof va === 'number' && typeof vb === 'number' ? va - vb : String(va).localeCompare(String(vb));
    const tie = c === 0 ? a.key.localeCompare(b.key) : c;
    return sort.desc ? -tie : tie;
  });
}

/** At most this many accesses list their databases at once (each one connects to a server). */
export const LIVE_CONCURRENCY = 3;
