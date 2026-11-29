/**
 * The Containers tab (ADR-010) over the generated `commands.*` / `events.*`. The DTOs of
 * the backend have the shapes of `contracts-containers.ts`; the only difference is that
 * absent optional fields come as `null`, which [`withoutNulls`] removes.
 */
import { Channel } from '@tauri-apps/api/core';
import { commands, events, type ContainerMetricsDto as BindingsMetrics, type ContainerLogsEndDto as BindingsLogsEnd } from '@/bindings';
import type { DockerVolumeDto, IconRef, IdentityColor } from '@/lib/contracts';
import type {
  ContainerMetricsDto,
  ContainerConnectionEvent,
  ContainerActionResultDto,
  ContainerDatabaseDto,
  ContainerDetailDto,
  ContainerLogChunk,
  ContainerLogsHandle,
  MetricsHistoryDto,
  ContainerMapDto,
  ContainerMetricsEvent,
  ContainersBackend,
  MembershipPreviewDto,
  MetricsSeriesDto,
  MoveOutcomeDto,
} from '@/lib/contracts-containers';
import type { Unsubscribe } from '@/lib/ipc';
import { toBackendError } from './mappers';

async function call<T>(promise: Promise<T>): Promise<T> {
  try {
    return await promise;
  } catch (error) {
    throw toBackendError(error);
  }
}

/** `T` with every `null` of its fields turned into an absent field (deep). */
export type WithoutNulls<T> = T extends null
  ? undefined
  : T extends readonly (infer U)[]
    ? WithoutNulls<U>[]
    : T extends object
      ? { [K in keyof T as null extends T[K] ? never : K]: WithoutNulls<T[K]> } & {
          [K in keyof T as null extends T[K] ? K : never]?: WithoutNulls<Exclude<T[K], null>>;
        }
      : T;

/** Removes the `null`s of a backend DTO (absent optional fields), recursively. */
export function withoutNulls<T>(value: T): WithoutNulls<T> {
  const strip = (v: unknown): unknown => {
    if (Array.isArray(v)) return v.map(strip);
    if (v !== null && typeof v === 'object') {
      const out: Record<string, unknown> = {};
      for (const [k, x] of Object.entries(v)) if (x !== null && x !== undefined) out[k] = strip(x);
      return out;
    }
    return v;
  };
  // The runtime value is exactly the type computed above (`strip` mirrors `WithoutNulls`).
  return strip(value) as WithoutNulls<T>;
}

export function createTauriContainers(subscribe: (listen: () => Promise<() => void>) => Unsubscribe): ContainersBackend {
  return {
    getContainerMap: async (): Promise<ContainerMapDto> => withoutNulls(await call(commands.getContainerMap())),
    previewGroupMembership: async (groupId, selectors): Promise<MembershipPreviewDto> =>
      withoutNulls(await call(commands.previewGroupMembership(groupId, selectors))),
    getContainerDetail: async (serverId, containerId): Promise<ContainerDetailDto> =>
      withoutNulls(await call(commands.getContainerDetail(serverId, containerId))),
    createContainerGroup: (name: string, color?: IdentityColor, icon?: IconRef) =>
      call(commands.createContainerGroup(name.trim(), color ?? null, icon ?? null)),
    renameContainerGroup: async (groupId, name) => {
      await call(commands.renameContainerGroup(groupId, name.trim()));
    },
    changeContainerGroupAppearance: async (groupId, color, icon) => {
      await call(commands.changeContainerGroupAppearance(groupId, color, icon ?? null));
    },
    reorderContainerGroups: async (groupIds) => {
      await call(commands.reorderContainerGroups(groupIds));
    },
    setContainerGroupSelectors: async (groupId, selectors) => {
      await call(commands.setContainerGroupSelectors(groupId, selectors));
    },
    moveContainerToGroup: async (target, groupId): Promise<MoveOutcomeDto> =>
      withoutNulls(await call(commands.moveContainerToGroup(target, groupId))),
    deleteContainerGroup: async (groupId) => {
      await call(commands.deleteContainerGroup(groupId));
    },
    setContainerMonitoring: async (serverId, mode) => {
      await call(commands.setContainerMonitoring(serverId, mode));
    },
    setContainerMonitoringPaused: async (paused) => {
      await call(commands.setContainerMonitoringPaused(paused));
    },
    setContainerWatch: async (serverIds) => {
      await call(commands.setContainerWatch(serverIds));
    },
    getContainerMetrics: async (serverId): Promise<MetricsSeriesDto[]> =>
      (await call(commands.getContainerMetrics(serverId))).map((s) => ({ ...withoutNulls(s), samples: s.samples.map(sampleOf) })),
    onContainerMetrics: (listener: (event: ContainerMetricsEvent) => void) =>
      subscribe(() =>
        events.containersMetrics.listen((e) => listener({ ...withoutNulls(e.payload), containers: e.payload.containers.map(sampleOf) })),
      ),
    onContainerConnection: (listener: (event: ContainerConnectionEvent) => void) =>
      subscribe(() => events.containersConnection.listen((e) => listener(withoutNulls(e.payload)))),
    runContainerAction: async (serverId, containerId, action, confirmation): Promise<ContainerActionResultDto> =>
      call(commands.runContainerAction(serverId, containerId, action, confirmation)),
    openContainerLogs: async (serverId, containerId, options, onChunk, onEnd): Promise<ContainerLogsHandle> => {
      const chunks = new Channel<ContainerLogChunk>();
      chunks.onmessage = (chunk) => onChunk(chunk);
      const ended = new Channel<BindingsLogsEnd>();
      ended.onmessage = (end) => onEnd(withoutNulls(end));
      const opened = await call(
        commands.openContainerLogs(serverId, containerId, options.tail, options.follow, options.timestamps, chunks, ended),
      );
      return {
        logsId: opened.logsId,
        close: async () => {
          await call(commands.closeContainerLogs(opened.logsId));
        },
      };
    },
    getContainerMetricsHistory: async (serverId, containerName, range): Promise<MetricsHistoryDto> => {
      const history = await call(commands.getContainerMetricsHistory(serverId, containerName, range));
      // A float is `number | null` in the bindings (NaN travels as null): read it as 0.
      return {
        range: history.range,
        resolution: history.resolution,
        points: history.points.map((p) => ({
          at: p.at,
          samples: p.samples,
          cpuAvg: p.cpuAvg ?? 0,
          cpuMax: p.cpuMax ?? 0,
          memoryAvg: p.memoryAvg ?? 0,
          memoryMax: p.memoryMax ?? 0,
          ...(p.memoryLimit != null ? { memoryLimit: p.memoryLimit } : {}),
          netRxBps: p.netRxBps ?? 0,
          netTxBps: p.netTxBps ?? 0,
          blockReadBps: p.blockReadBps ?? 0,
          blockWriteBps: p.blockWriteBps ?? 0,
        })),
      };
    },
    listContainerDatabases: async (serverId, containerName, engine, user, password): Promise<ContainerDatabaseDto[]> =>
      withoutNulls(await call(commands.listContainerDatabases(serverId, containerName, engine, user, password))),
    setContainerDbCredentials: async (serverId, containerName, user, password) => {
      await call(commands.setContainerDbCredentials(serverId, containerName, user, password));
    },
    listDockerVolumes: async (serverId): Promise<DockerVolumeDto[]> => withoutNulls(await call(commands.listDockerVolumes(serverId))),
  };
}

/** Rates are `f64` in Rust: the bindings type them `number | null` (a non-finite value). */
function sampleOf(m: BindingsMetrics): ContainerMetricsDto {
  return {
    id: m.id,
    cpuPercent: m.cpuPercent ?? 0,
    memoryBytes: m.memoryBytes,
    ...(m.memoryLimitBytes != null ? { memoryLimitBytes: m.memoryLimitBytes } : {}),
    netRxBps: m.netRxBps ?? 0,
    netTxBps: m.netTxBps ?? 0,
    blockReadBps: m.blockReadBps ?? 0,
    blockWriteBps: m.blockWriteBps ?? 0,
  };
}

