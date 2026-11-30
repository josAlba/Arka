/** Bandwidth limits over the generated `commands.*` (SDD §10.17, §15). */
import { commands } from '@/bindings';
import type { BandwidthBackend } from '@/lib/contracts-bandwidth';
import { toBackendError } from './mappers';

async function call<T>(promise: Promise<T>): Promise<T> {
  try {
    return await promise;
  } catch (error) {
    throw toBackendError(error);
  }
}

export function createTauriBandwidth(): BandwidthBackend {
  return {
    getBandwidth: () => call(commands.getBandwidth()),
    setGlobalBandwidth: async (policy) => {
      await call(commands.setGlobalBandwidth(policy));
    },
    setDestinationBandwidth: async (destinationId, policy) => {
      await call(commands.setDestinationBandwidth(destinationId, policy));
    },
    setServerBandwidth: async (serverId, policy, applyToDatabases) => {
      await call(commands.setServerBandwidth(serverId, policy, applyToDatabases));
    },
  };
}
