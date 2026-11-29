/** `ListDatabases` (SDD §14.4) over the generated `commands.*`. */
import { commands, type PlanSummaryDto } from '@/bindings';
import type { CoveredDbAccess, CoveringPlanDto, DatabaseListDto, DatabasesBackend, DbEngineKind, DbServerAccess } from '@/lib/contracts-databases';
import { toBackendError } from './mappers';

async function call<T>(promise: Promise<T>): Promise<T> {
  try {
    return await promise;
  } catch (error) {
    throw toBackendError(error);
  }
}

export function coveringPlan(s: PlanSummaryDto): CoveringPlanDto {
  return {
    id: s.id,
    name: s.name,
    lineState: s.lineState,
    enabled: s.enabled,
    ...(s.lastRun
      ? { lastRun: { at: s.lastRun.at, outcome: s.lastRun.outcome, durationMs: s.lastRun.durationMs, ...(s.lastRun.error ? { error: s.lastRun.error } : {}) } }
      : {}),
    ...(s.nextRunAt ? { nextRunAt: s.nextRunAt } : {}),
    ...(s.activeRunId ? { activeRunId: s.activeRunId } : {}),
  };
}

const SERVER_ACCESSES: readonly DbServerAccess[] = ['mysql', 'postgres', 'mongo', 'redis'];
const COVERED_ACCESSES: readonly CoveredDbAccess[] = [...SERVER_ACCESSES, 'docker', 'local', 'sftp'];
const ENGINES: readonly DbEngineKind[] = ['mysql', 'postgres', 'sqlite', 'mongodb', 'redis'];

// Widening casts only: `includes` of a tuple of literals does not take a plain string.
const isServerAccess = (a: string): a is DbServerAccess => (SERVER_ACCESSES as readonly string[]).includes(a);
const isCoveredAccess = (a: string): a is CoveredDbAccess => (COVERED_ACCESSES as readonly string[]).includes(a);
const isEngine = (e: string): e is DbEngineKind => (ENGINES as readonly string[]).includes(e);
const engineOf = (e: string): DbEngineKind => (isEngine(e) ? e : 'mysql');

export function createTauriDatabases(): DatabasesBackend {
  return {
    listDatabases: async (): Promise<DatabaseListDto> => {
      const list = await call(commands.listDatabases());
      return {
        accesses: list.accesses.flatMap((a) => {
          const access = a.access;
          return isServerAccess(access)
            ? [{ serverId: a.serverId, access, engine: engineOf(a.engine), ...(a.engineVersion ? { engineVersion: a.engineVersion } : {}), tunnel: a.tunnel }]
            : [];
        }),
        covered: list.covered.flatMap((c) => {
          const access = c.access;
          return isCoveredAccess(access)
            ? [
                {
                  serverId: c.serverId,
                  access,
                  engine: engineOf(c.engine),
                  database: c.database,
                  ...(c.container ? { container: c.container } : {}),
                  ...(c.path ? { path: c.path } : {}),
                  ...(c.sizeBytes != null ? { sizeBytes: c.sizeBytes } : {}),
                  ...(c.itemCount != null ? { itemCount: c.itemCount } : {}),
                  plans: c.plans.map(coveringPlan),
                },
              ]
            : [];
        }),
      };
    },
  };
}
