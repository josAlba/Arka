/**
 * Charts of the history (SDD §9.3 `GetPlanStats`, §14.3) over the `Backend` port. The backend
 * invalidates the prefixes `['planStats', planId]` and `['storageGrowth']` through
 * `readmodel://invalidated` (react-query matches query keys by prefix).
 */
import { useQuery } from '@tanstack/react-query';
import { THIS_MAC_DESTINATION } from './contracts-destinations';
import type { StatsRangeDto } from './contracts-stats';
import { getBackend } from './ipc';

export const statsKeys = {
  plan: (planId: string, range: StatsRangeDto) => ['planStats', planId, range] as const,
  growth: (destinationId: string | null, range: StatsRangeDto) => ['storageGrowth', destinationId ?? 'thisMac', range] as const,
};

/** The runs of a task in the period. Changing the range keeps the previous chart meanwhile. */
export function usePlanStats(planId: string, range: StatsRangeDto) {
  return useQuery({
    queryKey: statsKeys.plan(planId, range),
    queryFn: () => getBackend().getPlanStats(planId, range),
    // Only the previous range of the same task: another task's chart would mislead.
    placeholderData: (previous) => (previous?.planId === planId ? previous : undefined),
    staleTime: 60_000,
  });
}

/** How the space of a destination grows (`null`: *Este Mac*). */
export function useStorageGrowth(destinationId: string | null, range: StatsRangeDto) {
  return useQuery({
    queryKey: statsKeys.growth(destinationId, range),
    queryFn: () => getBackend().getStorageGrowth(destinationId, range),
    placeholderData: (previous) => (previous?.destinationId === (destinationId ?? THIS_MAC_DESTINATION) ? previous : undefined),
    staleTime: 60_000,
  });
}
