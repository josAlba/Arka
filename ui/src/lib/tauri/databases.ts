/** `ListDatabases` (SDD §14.4) over the generated `commands.*`. */
import { commands, type PlanSummaryDto } from '@/bindings';
import type { CoveringPlanDto, DatabaseListDto, DatabasesBackend } from '@/lib/contracts-databases';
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

export function createTauriDatabases(): DatabasesBackend {
  return {
    listDatabases: async (): Promise<DatabaseListDto> => {
      const list = await call(commands.listDatabases());
      return {
        accesses: list.accesses.flatMap((a) =>
          a.access === 'mysql' || a.access === 'postgres'
            ? [{ serverId: a.serverId, access: a.access, engine: a.engine === 'postgres' ? 'postgres' : 'mysql', ...(a.engineVersion ? { engineVersion: a.engineVersion } : {}), tunnel: a.tunnel } as const]
            : [],
        ),
        covered: list.covered.flatMap((c) =>
          c.access === 'mysql' || c.access === 'postgres' || c.access === 'docker'
            ? [
                {
                  serverId: c.serverId,
                  access: c.access,
                  engine: c.engine === 'postgres' ? ('postgres' as const) : ('mysql' as const),
                  database: c.database,
                  ...(c.container ? { container: c.container } : {}),
                  plans: c.plans.map(coveringPlan),
                },
              ]
            : [],
        ),
      };
    },
  };
}
