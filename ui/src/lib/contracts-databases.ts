/**
 * The Bases de datos tab (SDD §14.4): `ListDatabases` — every database access of every server
 * (MySQL/MariaDB, PostgreSQL, MongoDB and Redis) and every database a task copies (also inside a
 * container, and the SQLite files), with the tasks that cover it. The live list of an access's
 * databases and their sizes is `BrowseSource` (`browseSource`).
 */
import type { LineState, PlanDto } from './contracts';

export type DbEngineKind = 'mysql' | 'postgres' | 'sqlite' | 'mongodb' | 'redis';

/** The accesses of a database server (the ones `BrowseSource` lists live). */
export type DbServerAccess = 'mysql' | 'postgres' | 'mongo' | 'redis';

/** The access of a copied database: a server, a container (`docker`) or a SQLite file (`local`, `sftp`). */
export type CoveredDbAccess = DbServerAccess | 'docker' | 'local' | 'sftp';

/** A task that copies a database, as the table needs it. */
export interface CoveringPlanDto {
  id: string;
  name: string;
  lineState: LineState;
  enabled: boolean;
  lastRun?: PlanDto['lastRun'];
  nextRunAt?: string;
  activeRunId?: string;
}

export interface DatabaseAccessDto {
  serverId: string;
  access: DbServerAccess;
  engine: DbEngineKind;
  /** The version its tasks last saw. */
  engineVersion?: string;
  tunnel: boolean;
}

export interface CoveredDatabaseDto {
  serverId: string;
  /** `docker` for a database inside a container (RF-33); `local` / `sftp` for a SQLite file. */
  access: CoveredDbAccess;
  engine: DbEngineKind;
  database: string;
  container?: string;
  /** The path of a SQLite file (`database` is its file name). */
  path?: string;
  /** Size of the source at the newest copy of its tasks that measured it. */
  sizeBytes?: number;
  /** Tables (collections, Redis databases) at that copy. */
  itemCount?: number;
  plans: CoveringPlanDto[];
}

export interface DatabaseListDto {
  accesses: DatabaseAccessDto[];
  covered: CoveredDatabaseDto[];
}

export interface DatabasesBackend {
  /** `ListDatabases`. */
  listDatabases(): Promise<DatabaseListDto>;
}
