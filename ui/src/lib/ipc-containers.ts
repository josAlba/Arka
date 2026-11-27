/**
 * Hooks of the Containers tab (SDD §14.8) over the `Backend` port (`lib/ipc.ts`): queries
 * are react-query hooks (`['containers', …]`, invalidated by `readmodel://invalidated`),
 * commands are mutations, and the telemetry (`containers://metrics`, `containers://connection`)
 * feeds a small zustand store of ephemeral live state.
 */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useEffect } from 'react';
import { create } from 'zustand';
import type { IconRef, IdentityColor } from './contracts';
import type {
  ContainerConnectionEvent,
  ContainerMapDto,
  ContainerMetricsDto,
  ContainerTargetDto,
  MonitoringMode,
  SelectorDto,
} from './contracts-containers';
import { getBackend } from './ipc';

export const containerKeys = {
  all: ['containers'] as const,
  map: ['containers', 'map'] as const,
  detail: (serverId: string, containerId: string) => ['containers', 'detail', serverId, containerId] as const,
  preview: (groupId: string | null, selectors: SelectorDto[]) => ['containers', 'preview', groupId, selectors] as const,
  metrics: (serverId: string) => ['containers', 'metrics', serverId] as const,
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
