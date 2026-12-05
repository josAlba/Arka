/**
 * Live health of the servers (`server://health`, SDD §15): a per-server zustand store, not the
 * schematic read model. A probe arrives about every 60 s per server; keeping it out of the
 * `schematic` query cache means the graph is not rebuilt (nor its nodes re-tweened) on every
 * probe. Components that show health subscribe to their own server and re-render only when its
 * values really change.
 */
import { create } from 'zustand';
import type { Health } from './contracts';

export interface LiveHealth {
  health: Health;
  latencyMs?: number;
  offlineSince?: string;
  /** When the event arrived (ms since epoch). */
  checkedAt: number;
}

export interface HealthEvent {
  serverId: string;
  health: Health;
  latencyMs?: number;
  offlineSince?: string;
}

interface ServerHealthState {
  byServer: Record<string, LiveHealth>;
  apply: (event: HealthEvent) => void;
}

function sameHealth(a: LiveHealth | undefined, event: HealthEvent): boolean {
  return (
    a !== undefined &&
    a.health === event.health &&
    a.latencyMs === event.latencyMs &&
    a.offlineSince === event.offlineSince
  );
}

export const useServerHealth = create<ServerHealthState>((set) => ({
  byServer: {},
  apply: (event) =>
    set((state) => {
      // A repeated probe with the same values (the common case) does not notify subscribers.
      if (sameHealth(state.byServer[event.serverId], event)) return state;
      return {
        byServer: {
          ...state.byServer,
          [event.serverId]: {
            health: event.health,
            ...(event.latencyMs !== undefined ? { latencyMs: event.latencyMs } : {}),
            ...(event.offlineSince !== undefined ? { offlineSince: event.offlineSince } : {}),
            checkedAt: Date.now(),
          },
        },
      };
    }),
}));

/** The live values of one server (undefined until its first event). */
export function useLiveHealth(serverId: string): LiveHealth | undefined {
  return useServerHealth((state) => state.byServer[serverId]);
}

/** Overlays the live health on a server node of the read model. */
export function withLiveHealth<T extends { id: string; health: Health; latencyMs?: number; offlineSince?: string }>(
  server: T,
  live: LiveHealth | undefined,
): T {
  if (!live) return server;
  const merged = { ...server, health: live.health };
  if (live.latencyMs !== undefined) merged.latencyMs = live.latencyMs;
  else delete merged.latencyMs;
  if (live.offlineSince !== undefined) merged.offlineSince = live.offlineSince;
  else delete merged.offlineSince;
  return merged;
}
