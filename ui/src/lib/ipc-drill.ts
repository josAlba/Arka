/**
 * Hooks of the restore drills (SDD §10.11) over the `Backend` port. The backend
 * invalidates `['drills']` when a drill is queued, changes phase or ends, and `['versions']`
 * / `['plan', id]` when it is recorded (`VersionDrilled`).
 */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { ListDrillsQuery, SetPlanDrillInput, UpdateDrillSettingsInput } from './contracts-drill';
import { getBackend } from './ipc';

export const drillKeys = {
  status: ['drills', 'status'] as const,
  settings: ['drills', 'settings'] as const,
  list: (q: ListDrillsQuery) => ['drills', 'list', q] as const,
};

/** The drills queued and running ("Probando restauración…"). */
export function useDrillStatus() {
  return useQuery({
    queryKey: drillKeys.status,
    queryFn: () => getBackend().getDrillStatus(),
    // While a drill runs its phase changes: a light poll on top of the invalidations.
    refetchInterval: (q) => ((q.state.data?.drills.length ?? 0) > 0 ? 1_500 : false),
  });
}

export function useDrillHistory(query: ListDrillsQuery, enabled = true) {
  return useQuery({ queryKey: drillKeys.list(query), queryFn: () => getBackend().listDrills(query), enabled });
}

export function useDrillSettings() {
  return useQuery({ queryKey: drillKeys.settings, queryFn: () => getBackend().getDrillSettings(), staleTime: 30_000 });
}

/** "Probar restauración". */
export function useStartDrill() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (versionId: string) => getBackend().startDrill(versionId),
    onSettled: () => qc.invalidateQueries({ queryKey: drillKeys.status }),
  });
}

export function useCancelDrill() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (drillId: string) => getBackend().cancelDrill(drillId),
    onSettled: () => qc.invalidateQueries({ queryKey: drillKeys.status }),
  });
}

export function useUpdateDrillSettings() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (input: UpdateDrillSettingsInput) => getBackend().updateDrillSettings(input),
    onSettled: () => Promise.all([qc.invalidateQueries({ queryKey: ['drills'] }), qc.invalidateQueries({ queryKey: ['activity'] })]),
  });
}

export function useSetPlanDrill() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (input: SetPlanDrillInput) => getBackend().setPlanDrill(input),
    onSettled: () => Promise.all([qc.invalidateQueries({ queryKey: ['drills'] }), qc.invalidateQueries({ queryKey: ['activity'] })]),
  });
}
