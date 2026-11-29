/** Charts (SDD §9.3 `GetPlanStats`, `GetStorageGrowth`) over the generated `commands.*`. */
import { commands } from '@/bindings';
import type { StatsBackend } from '@/lib/contracts-stats';
import { dropNulls } from './mappers/common';
import { toBackendError } from './mappers';

async function call<T>(promise: Promise<T>): Promise<T> {
  try {
    return await promise;
  } catch (error) {
    throw toBackendError(error);
  }
}

/** The backend sends `null` for what the contract leaves absent (`dropNulls`). */
export function createTauriStats(): StatsBackend {
  return {
    getPlanStats: async (planId, range) => dropNulls(await call(commands.getPlanStats(planId, range))),
    getStorageGrowth: async (destinationId, range) => dropNulls(await call(commands.getStorageGrowth(destinationId, range))),
  };
}
