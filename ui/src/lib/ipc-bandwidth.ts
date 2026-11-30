/**
 * Bandwidth limits (SDD §10.17) over the `Backend` port: `GetBandwidth` under `['bandwidth']`
 * and the three commands as mutations (they refetch it).
 */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { BandwidthPolicyDto } from './contracts-bandwidth';
import { getBackend } from './ipc';

export const bandwidthKeys = {
  all: ['bandwidth'] as const,
};

/** Every limit, and the ones in force now (refreshed every minute: the windows move). */
export function useBandwidth() {
  return useQuery({
    queryKey: bandwidthKeys.all,
    queryFn: () => getBackend().getBandwidth(),
    refetchInterval: 60_000,
  });
}

function useInvalidate() {
  const queryClient = useQueryClient();
  return () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: bandwidthKeys.all }),
      queryClient.invalidateQueries({ queryKey: ['activity'] }),
    ]);
}

export function useSetGlobalBandwidth() {
  const invalidate = useInvalidate();
  return useMutation({ mutationFn: (policy: BandwidthPolicyDto | null) => getBackend().setGlobalBandwidth(policy), onSettled: invalidate });
}

export function useSetDestinationBandwidth() {
  const invalidate = useInvalidate();
  return useMutation({
    mutationFn: (v: { destinationId: string; policy: BandwidthPolicyDto | null }) => getBackend().setDestinationBandwidth(v.destinationId, v.policy),
    onSettled: invalidate,
  });
}

export function useSetServerBandwidth() {
  const invalidate = useInvalidate();
  return useMutation({
    mutationFn: (v: { serverId: string; policy: BandwidthPolicyDto | null; applyToDatabases: boolean }) =>
      getBackend().setServerBandwidth(v.serverId, v.policy, v.applyToDatabases),
    onSettled: invalidate,
  });
}
