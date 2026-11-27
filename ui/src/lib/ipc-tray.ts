/**
 * Hooks of Arka in the background (SDD §14.15) over the `Backend` port: `GetTrayStatus` under
 * `['tray']` (refetched by `readmodel://invalidated` after a pause and, in the panel, after
 * any invalidation) and the commands as mutations.
 */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { getBackend } from './ipc';

export const trayKeys = {
  all: ['tray'] as const,
  status: ['tray', 'status'] as const,
};

/** The quick panel, and the pause band of the schematic. */
export function useTrayStatus(options: { refetchIntervalMs?: number } = {}) {
  return useQuery({
    queryKey: trayKeys.status,
    queryFn: () => getBackend().getTrayStatus(),
    staleTime: Infinity,
    ...(options.refetchIntervalMs ? { refetchInterval: options.refetchIntervalMs } : {}),
  });
}

function useInvalidateTray() {
  const queryClient = useQueryClient();
  return () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: trayKeys.all }),
      queryClient.invalidateQueries({ queryKey: ['activity'] }),
    ]);
}

export function usePauseSchedule() {
  const invalidate = useInvalidateTray();
  return useMutation({ mutationFn: (until: string | null) => getBackend().pauseSchedule(until), onSettled: invalidate });
}

export function useResumeSchedule() {
  const invalidate = useInvalidateTray();
  return useMutation({ mutationFn: () => getBackend().resumeSchedule(), onSettled: invalidate });
}

export function useRunAllPlansNow() {
  const invalidate = useInvalidateTray();
  return useMutation({ mutationFn: () => getBackend().runAllPlansNow(), onSettled: invalidate });
}
