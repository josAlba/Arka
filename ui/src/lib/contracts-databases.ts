/**
 * The Bases de datos tab (SDD §14.4): `ListDatabases` — every database access of every server and
 * every database a task copies (also inside a container), with the tasks that cover it. The live
 * list of an access's databases and their sizes is `BrowseSource` (`browseSource`).
 */
import type { LineState, PlanDto } from './contracts';

export type DbEngineKind = 'mysql' | 'postgres';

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
  access: 'mysql' | 'postgres';
  engine: DbEngineKind;
  /** The version its tasks last saw. */
  engineVersion?: string;
  tunnel: boolean;
}

export interface CoveredDatabaseDto {
  serverId: string;
  /** `docker` for a database inside a container (RF-33). */
  access: 'mysql' | 'postgres' | 'docker';
  engine: DbEngineKind;
  database: string;
  container?: string;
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
