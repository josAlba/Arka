/**
 * Hooks of the Containers tab (SDD §14.8) over the `Backend` port (`lib/ipc.ts`): queries
 * are react-query hooks (`['containers', …]`, invalidated by `readmodel://invalidated`),
 * commands are mutations, and the telemetry (`containers://metrics`, `containers://connection`)
 * feeds a small zustand store of ephemeral live state.
 */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useEffect, useState } from 'react';
import { create } from 'zustand';
import type { IconRef, IdentityColor } from './contracts';
import type {
  ContainerAction,
  ContainerConnectionEvent,
  ContainerDbEngine,
  ContainerLogsHandle,
  ContainerLogsOptions,
  ContainerMapDto,
  ContainerMetricsDto,
  ContainerTargetDto,
  MetricsHistoryRange,
  MonitoringMode,
  SelectorDto,
} from './contracts-containers';
import { getBackend } from './ipc';
import { LOG_RING_CAPACITY, LogRing, type LogLine } from './log-ring';

export const containerKeys = {
  all: ['containers'] as const,
  map: ['containers', 'map'] as const,
  detail: (serverId: string, containerId: string) => ['containers', 'detail', serverId, containerId] as const,
  preview: (groupId: string | null, selectors: SelectorDto[]) => ['containers', 'preview', groupId, selectors] as const,
  metrics: (serverId: string) => ['containers', 'metrics', serverId] as const,
  metricsHistory: (serverId: string, name: string, range: MetricsHistoryRange) => ['containers', 'metricsHistory', serverId, name, range] as const,
};

/** Samples kept per container in the browser: 10 minutes at 2 s. */
export const SERIES_LENGTH = 300;

// --- Live telemetry ----------------------------------------------------------------------

export interface LiveSample extends ContainerMetricsDto {
  at: number;
}

interface ContainerLive {
  /** Last sample of every container (by container id). */
  latest: Record<string, LiveSample>;
  /** The samples of the last 10 minutes (by container id), oldest first. */
  series: Record<string, LiveSample[]>;
  connection: Record<string, ContainerConnectionEvent>;
  /** CPU above 90 % since this instant (degraded after a minute, SDD §14.8). */
  hotSince: Record<string, number>;
  applyMetrics(serverId: string, sampledAt: string, containers: ContainerMetricsDto[]): void;
  applyConnection(event: ContainerConnectionEvent): void;
  seed(id: string, samples: LiveSample[]): void;
}

export const useContainerLive = create<ContainerLive>()((set) => ({
  latest: {},
  series: {},
  connection: {},
  hotSince: {},
  applyMetrics: (_serverId, sampledAt, containers) =>
    set((s) => {
      const at = Date.parse(sampledAt) || Date.now();
      const latest = { ...s.latest };
      const series = { ...s.series };
      const hotSince = { ...s.hotSince };
      for (const m of containers) {
        const sample = { ...m, at };
        latest[m.id] = sample;
        const list = [...(series[m.id] ?? []), sample];
        series[m.id] = list.length > SERIES_LENGTH ? list.slice(list.length - SERIES_LENGTH) : list;
        if (m.cpuPercent > 90) hotSince[m.id] ??= at;
        else delete hotSince[m.id];
      }
      return { latest, series, hotSince };
    }),
  applyConnection: (event) => set((s) => ({ connection: { ...s.connection, [event.serverId]: event } })),
  seed: (id, samples) =>
    set((s) => {
      if ((s.series[id]?.length ?? 0) >= samples.length) return s;
      const last = samples.at(-1);
      return { series: { ...s.series, [id]: samples.slice(-SERIES_LENGTH) }, latest: last ? { ...s.latest, [id]: last } : s.latest };
    }),
}));

/** Subscribes the live store to the telemetry (mounted by the Containers screen). */
export function useContainerEvents(): void {
  useEffect(() => {
    const backend = getBackend();
    const live = useContainerLive.getState();
    const offs = [
      backend.onContainerMetrics((e) => live.applyMetrics(e.serverId, e.sampledAt, e.containers)),
      backend.onContainerConnection((e) => live.applyConnection(e)),
    ];
    return () => offs.forEach((off) => off());
  }, []);
}

/**
 * Tells the monitor which servers are being looked at while `active` (the tab is visible).
 * Hidden window or unmounted tab: the list empties (with `OnDemand` the connections close
 * 30 s later).
 */
export function useContainerWatch(serverIds: readonly string[], active: boolean): void {
  const key = serverIds.join(',');
  useEffect(() => {
    const backend = getBackend();
    const ids = key ? key.split(',') : [];
    const send = () => {
      const visible = typeof document === 'undefined' || document.visibilityState !== 'hidden';
      void backend.setContainerWatch(active && visible ? ids : []).catch(() => undefined);
    };
    send();
    document.addEventListener('visibilitychange', send);
    return () => {
      document.removeEventListener('visibilitychange', send);
      void backend.setContainerWatch([]).catch(() => undefined);
    };
  }, [key, active]);
}

// --- Queries -------------------------------------------------------------------------------

export function useContainerMap() {
  return useQuery({ queryKey: containerKeys.map, queryFn: () => getBackend().getContainerMap(), staleTime: Infinity });
}

export function useContainerDetail(serverId: string | null, containerId: string | null) {
  return useQuery({
    queryKey: containerKeys.detail(serverId ?? '', containerId ?? ''),
    queryFn: () => getBackend().getContainerDetail(serverId ?? '', containerId ?? ''),
    enabled: serverId !== null && containerId !== null,
    staleTime: 30_000,
    retry: false,
  });
}

export function useMembershipPreview(groupId: string | null, selectors: SelectorDto[] | null) {
  return useQuery({
    queryKey: containerKeys.preview(groupId, selectors ?? []),
    queryFn: () => getBackend().previewGroupMembership(groupId, selectors ?? []),
    enabled: selectors !== null,
    staleTime: 10_000,
    retry: false,
  });
}

/** The 10 minutes the monitor keeps of a server (seeds the sparklines of the panel). */
export function useContainerMetricsHistory(serverId: string | null) {
  const query = useQuery({
    queryKey: containerKeys.metrics(serverId ?? ''),
    queryFn: () => getBackend().getContainerMetrics(serverId ?? ''),
    enabled: serverId !== null,
    staleTime: 0,
  });
  useEffect(() => {
    for (const s of query.data ?? []) {
      useContainerLive.getState().seed(
        s.id,
        s.samples.map((m, i) => ({ ...m, at: Date.parse(s.sampledAt[i] ?? '') || Date.now() })),
      );
    }
  }, [query.data]);
  return query;
}

// --- Commands --------------------------------------------------------------------------

export function useCreateContainerGroup() {
  return useMutation({
    mutationFn: ({ name, color, icon }: { name: string; color?: IdentityColor; icon?: IconRef }) =>
      getBackend().createContainerGroup(name, color, icon),
  });
}

export function useRenameContainerGroup() {
  return useMutation({ mutationFn: ({ groupId, name }: { groupId: string; name: string }) => getBackend().renameContainerGroup(groupId, name) });
}

export function useChangeContainerGroupAppearance() {
  return useMutation({
    mutationFn: ({ groupId, color, icon }: { groupId: string; color: IdentityColor; icon?: IconRef }) =>
      getBackend().changeContainerGroupAppearance(groupId, color, icon),
  });
}

export function useSetContainerGroupSelectors() {
  return useMutation({
    mutationFn: ({ groupId, selectors }: { groupId: string; selectors: SelectorDto[] }) =>
      getBackend().setContainerGroupSelectors(groupId, selectors),
  });
}

export function useDeleteContainerGroup() {
  return useMutation({ mutationFn: (groupId: string) => getBackend().deleteContainerGroup(groupId) });
}

/** Reorders optimistically (the column moves at once; rolled back on failure). */
export function useReorderContainerGroups() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (groupIds: string[]) => getBackend().reorderContainerGroups(groupIds),
    onMutate: (groupIds) => {
      const previous = queryClient.getQueryData<ContainerMapDto>(containerKeys.map);
      queryClient.setQueryData<ContainerMapDto>(containerKeys.map, (map) =>
        map
          ? {
              ...map,
              groups: map.groups
                .map((g) => ({ ...g, position: Math.max(0, groupIds.indexOf(g.id)) }))
                .sort((a, b) => a.position - b.position),
            }
          : map,
      );
      return { previous };
    },
    onError: (_e, _ids, ctx) => {
      if (ctx?.previous) queryClient.setQueryData(containerKeys.map, ctx.previous);
    },
  });
}

/** Moves optimistically (the dragged node lands at once); the read models confirm it. */
export function useMoveContainerToGroup() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ target, groupId }: { target: ContainerTargetDto; groupId: string | null }) =>
      getBackend().moveContainerToGroup(target, groupId),
    onMutate: ({ target, groupId }) => {
      const previous = queryClient.getQueryData<ContainerMapDto>(containerKeys.map);
      queryClient.setQueryData<ContainerMapDto>(containerKeys.map, (map) => {
        if (!map) return map;
        const moved = (c: ContainerMapDto['containers'][number]) =>
          c.serverId === target.serverId && (target.kind === 'container' ? c.name === target.name : c.project === target.project);
        return {
          ...map,
          containers: map.containers.map((c) => {
            if (!moved(c)) return c;
            const next = { ...c, membership: 'exact' as const };
            if (groupId) next.groupId = groupId;
            else delete next.groupId;
            return next;
          }),
        };
      });
      return { previous };
    },
    onError: (_e, _vars, ctx) => {
      if (ctx?.previous) queryClient.setQueryData(containerKeys.map, ctx.previous);
    },
    onSettled: () => queryClient.invalidateQueries({ queryKey: containerKeys.all }),
  });
}

/** The switch of a server, optimistic. */
export function useSetContainerMonitoring() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ serverId, mode }: { serverId: string; mode: MonitoringMode }) => getBackend().setContainerMonitoring(serverId, mode),
    onMutate: ({ serverId, mode }) => {
      const previous = queryClient.getQueryData<ContainerMapDto>(containerKeys.map);
      queryClient.setQueryData<ContainerMapDto>(containerKeys.map, (map) =>
        map ? { ...map, servers: map.servers.map((s) => (s.id === serverId ? { ...s, monitoring: mode } : s)) } : map,
      );
      return { previous };
    },
    onError: (_e, _vars, ctx) => {
      if (ctx?.previous) queryClient.setQueryData(containerKeys.map, ctx.previous);
    },
  });
}

/** The global pause (a setting: refetches the tab when it settles). */
export function useSetContainerMonitoringPaused() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (paused: boolean) => getBackend().setContainerMonitoringPaused(paused),
    onSettled: () => queryClient.invalidateQueries({ queryKey: containerKeys.all }),
  });
}

// --- Phase 3: actions, logs, metrics history and database containers (RF-32, RF-33) ---------

/** `RunContainerAction` (restart, stop, start) confirmed with the container name. */
export function useContainerActionMutation() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ serverId, containerId, action, confirmation }: { serverId: string; containerId: string; action: ContainerAction; confirmation: string }) =>
      getBackend().runContainerAction(serverId, containerId, action, confirmation),
    onSettled: async () => {
      await Promise.all([queryClient.invalidateQueries({ queryKey: containerKeys.all }), queryClient.invalidateQueries({ queryKey: ['activity'] })]);
    },
  });
}

/** The aggregated history of a container (by name: it survives recreations). */
export function useContainerMetricsHistoryQuery(serverId: string | null, name: string | null, range: MetricsHistoryRange) {
  return useQuery({
    queryKey: containerKeys.metricsHistory(serverId ?? '', name ?? '', range),
    queryFn: () => getBackend().getContainerMetricsHistory(serverId ?? '', name ?? '', range),
    enabled: serverId !== null && name !== null,
    staleTime: 60_000,
    refetchInterval: range === '24h' ? 60_000 : false,
    placeholderData: (previous) => (previous?.range === range ? previous : undefined),
    retry: false,
  });
}

/**
 * `ListContainerDatabases`: a mutation (a button), so the password never lands in a query
 * key nor in the cache.
 */
export function useListContainerDatabases() {
  return useMutation({
    mutationFn: ({ serverId, name, engine, user, password }: { serverId: string; name: string; engine: ContainerDbEngine; user: string; password: string }) =>
      getBackend().listContainerDatabases(serverId, name, engine, user, password),
  });
}

/** `ListDockerVolumes` (RF-58): the volumes a task can copy, live (the task wizard). */
export function useDockerVolumesQuery(serverId: string | null) {
  return useQuery({
    queryKey: ['containers', 'volumes', serverId ?? ''],
    queryFn: () => getBackend().listDockerVolumes(serverId ?? ''),
    enabled: serverId !== null,
    staleTime: 30_000,
    retry: false,
  });
}

/** `SetContainerDbCredentials`: the password goes to the keychain. */
export function useSetContainerDbCredentials() {
  return useMutation({
    mutationFn: ({ serverId, name, user, password }: { serverId: string; name: string; user: string; password: string }) =>
      getBackend().setContainerDbCredentials(serverId, name, user, password),
  });
}

export type LogsStatus = 'opening' | 'streaming' | 'finished' | 'closed' | 'error';

export interface ContainerLogsState {
  /** Oldest first, at most `LOG_RING_CAPACITY` (the oldest fall off). */
  lines: LogLine[];
  status: LogsStatus;
  /** Why it failed to open (`error` thrown) or why the stream ended (`message`). */
  error?: unknown;
  message?: string;
}

const LOGS_OPENING: ContainerLogsState = { lines: [], status: 'opening' };

/**
 * Opens a log stream while mounted and `enabled`, and closes it on unmount or when the
 * options change (which reopen it, clearing the lines). The lines live only in memory, in a
 * ring of `LOG_RING_CAPACITY`, and are published at most once per frame.
 */
export function useContainerLogs(serverId: string, containerId: string, options: ContainerLogsOptions, enabled = true): ContainerLogsState {
  const { tail, follow, timestamps } = options;
  // The state belongs to one opening: other options (a reopen) read as "opening" until it answers.
  const key = `${serverId}|${containerId}|${tail}|${follow}|${timestamps}|${enabled}`;
  const [state, setState] = useState<ContainerLogsState & { key: string }>({ ...LOGS_OPENING, key: '' });
  useEffect(() => {
    if (!enabled) return;
    const ring = new LogRing(LOG_RING_CAPACITY, timestamps);
    let disposed = false;
    let frame = 0;
    let handle: ContainerLogsHandle | null = null;
    let status: LogsStatus = 'opening';
    const publish = () => {
      frame = 0;
      if (!disposed) setState({ key, lines: ring.snapshot(), status });
    };
    const schedule = () => {
      if (!frame) frame = requestAnimationFrame(publish);
    };
    getBackend()
      .openContainerLogs(
        serverId,
        containerId,
        { tail, follow, timestamps },
        (chunk) => {
          if (!disposed && ring.push(chunk)) schedule();
        },
        (end) => {
          if (disposed) return;
          ring.flush();
          if (frame) cancelAnimationFrame(frame);
          frame = 0;
          status = end.reason;
          setState({ key, lines: ring.snapshot(), status, ...(end.message ? { message: end.message } : {}) });
        },
      )
      .then(
        (h) => {
          if (disposed) {
            void h.close().catch(() => undefined);
            return;
          }
          handle = h;
          if (status === 'opening') {
            status = 'streaming';
            setState({ key, lines: ring.snapshot(), status });
          }
        },
        (error: unknown) => {
          status = 'error';
          if (!disposed) setState({ key, lines: [], status, error });
        },
      );
    return () => {
      disposed = true;
      if (frame) cancelAnimationFrame(frame);
      void handle?.close().catch(() => undefined);
    };
  }, [key, serverId, containerId, tail, follow, timestamps, enabled]);
  if (state.key !== key) return LOGS_OPENING;
  const { key: _key, ...current } = state;
  void _key;
  return current;
}
