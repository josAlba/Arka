/**
 * Hooks of the space watch and the alerts (SDD §10.9, §10.10) over the `Backend` port (`lib/ipc.ts`): queries
 * under `['space']` and `['alerts']` (refetched by `readmodel://invalidated` after every
 * space or alert event), commands as mutations.
 */
import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { AlertFilterDto, LowSpacePolicyDto, SpaceSubjectDto, SpaceSubjectRef } from './contracts-alerts';
import { getBackend } from './ipc';

/** Alerts listed per page of the view. */
export const ALERT_PAGE = 100;
/** Alerts in the dropdown of the bell. */
export const RECENT_ALERTS = 20;

export const spaceKeys = {
  all: ['space'] as const,
  overview: ['space', 'overview'] as const,
};

export const alertKeys = {
  all: ['alerts'] as const,
  summary: ['alerts', 'summary'] as const,
  recent: ['alerts', 'recent'] as const,
  list: (filter: AlertFilterDto) => ['alerts', 'list', filter] as const,
};

/** Every server and this computer (one query shared by every node of the schematic). */
export function useSpaceOverview() {
  return useQuery({ queryKey: spaceKeys.overview, queryFn: () => getBackend().getSpaceOverview(), staleTime: Infinity });
}

/** The space of one subject, from the overview. */
export function useSpaceSubject(kind: SpaceSubjectRef['kind'], id: string | null): SpaceSubjectDto | undefined {
  const { data } = useSpaceOverview();
  return id === null ? undefined : data?.subjects.find((s) => s.kind === kind && s.id === id);
}

export function useCheckSpaceNow() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (subject: SpaceSubjectRef) => getBackend().checkSpaceNow(subject),
    onSettled: () => queryClient.invalidateQueries({ queryKey: spaceKeys.all }),
  });
}

export function useSetSpaceWatch() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ subject, enabled, policy }: { subject: SpaceSubjectRef; enabled: boolean; policy?: LowSpacePolicyDto }) =>
      getBackend().setSpaceWatch(subject, enabled, policy),
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: spaceKeys.all }),
        queryClient.invalidateQueries({ queryKey: alertKeys.all }),
      ]),
  });
}

/** The badge of the bell. */
export function useAlertSummary() {
  return useQuery({ queryKey: alertKeys.summary, queryFn: () => getBackend().getAlertSummary(), staleTime: Infinity });
}

/** The last 20 alerts (open or resolved): the dropdown. */
export function useRecentAlerts(enabled = true) {
  return useQuery({
    queryKey: alertKeys.recent,
    queryFn: () => getBackend().listAlerts({}, { page: 0, pageSize: RECENT_ALERTS }),
    staleTime: Infinity,
    enabled,
  });
}

/** The view, page by page (virtualised). */
export function useAlerts(filter: AlertFilterDto) {
  return useInfiniteQuery({
    queryKey: alertKeys.list(filter),
    queryFn: ({ pageParam }) => getBackend().listAlerts(filter, { page: pageParam, pageSize: ALERT_PAGE }),
    initialPageParam: 0,
    getNextPageParam: (last, pages) => (pages.length * ALERT_PAGE < last.total ? pages.length : undefined),
    staleTime: Infinity,
  });
}

function useInvalidateAlerts() {
  const queryClient = useQueryClient();
  return () => queryClient.invalidateQueries({ queryKey: alertKeys.all });
}

export function useMarkAlertsRead() {
  const invalidate = useInvalidateAlerts();
  return useMutation({ mutationFn: (alertIds?: string[]) => getBackend().markAlertsRead(alertIds), onSettled: invalidate });
}

export function useResolveAlert() {
  const invalidate = useInvalidateAlerts();
  return useMutation({ mutationFn: (alertId: string) => getBackend().resolveAlert(alertId), onSettled: invalidate });
}

export function useClearResolvedAlerts() {
  const invalidate = useInvalidateAlerts();
  return useMutation({ mutationFn: () => getBackend().clearResolvedAlerts(), onSettled: invalidate });
}
