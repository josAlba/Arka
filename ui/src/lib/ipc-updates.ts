/**
 * Hooks of the updates (SDD §16.3): the status lives under `['updates']`, written by
 * `update://status` (`useBackendEvents`), and the actions are mutations.
 */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { getBackend } from './ipc';

export const updatesKey = ['updates'] as const;

export function useUpdateStatus() {
  return useQuery({ queryKey: updatesKey, queryFn: () => getBackend().getUpdateStatus(), staleTime: Infinity });
}

export function useCheckForUpdates() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => getBackend().checkForUpdates(),
    onSuccess: (status) => queryClient.setQueryData(updatesKey, status),
  });
}

export function useInstallUpdate() {
  return useMutation({ mutationFn: () => getBackend().installUpdate() });
}

export function useCancelUpdate() {
  return useMutation({ mutationFn: () => getBackend().cancelUpdate() });
}

export function useSetAutomaticUpdates() {
  return useMutation({ mutationFn: (enabled: boolean) => getBackend().setAutomaticUpdates(enabled) });
}

export function useOpenReleaseNotes() {
  return useMutation({ mutationFn: () => getBackend().openReleaseNotes() });
}
