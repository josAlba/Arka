/**
 * Ephemeral live state of the restores, fed by `useBackendEvents()` from `restore://progress`
 * (telemetry, never persisted) and `restore://state`: the active jobs with the state and phase
 * of each item (the dock), the progress of each item (sub-bars, the "Restaurando 41 %" label
 * of a line) and a one-shot signal per finished job (the wave of the server node).
 */
import { create } from 'zustand';
import type { RestoreItemState, RestorePhase, RestoreProgressDto, RestoreState, RestoreStateEvent } from './contracts';

export interface LiveRestoreItem {
  state: RestoreItemState;
  phase?: RestorePhase;
  serverId?: string;
  planId?: string;
}

export interface LiveRestore {
  restoreId: string;
  state: RestoreState;
  items: Record<string, LiveRestoreItem>;
  cancelling: boolean;
  /** Order of arrival (the dock lists the oldest first). */
  seq: number;
}

/** A job that finished with something restored: its servers celebrate. */
export interface RestoreSignal {
  seq: number;
  restoreId: string;
  serverIds: string[];
  state: RestoreState;
  at: number;
}

interface RestoreLiveState {
  jobs: Record<string, LiveRestore>;
  /** Active items keyed by item id. */
  progressByItem: Record<string, RestoreProgressDto>;
  lastFinished: RestoreSignal | null;
  applyProgress: (progress: RestoreProgressDto[]) => void;
  applyState: (event: RestoreStateEvent) => void;
  markCancelling: (restoreId: string) => void;
}

export const TERMINAL_RESTORE: ReadonlySet<RestoreState> = new Set(['succeeded', 'partiallySucceeded', 'failed', 'cancelled']);

let seq = 0;
/** Finished jobs: a late sample must not bring them back. Bounded. */
const ended = new Set<string>();

function markEnded(id: string): void {
  ended.add(id);
  if (ended.size > 256) {
    const oldest = ended.values().next().value;
    if (oldest !== undefined) ended.delete(oldest);
  }
}

function emptyJob(restoreId: string, state: RestoreState = 'running'): LiveRestore {
  return { restoreId, state, items: {}, cancelling: false, seq: ++seq };
}

export const useRestoreLive = create<RestoreLiveState>()((set) => ({
  jobs: {},
  progressByItem: {},
  lastFinished: null,

  applyProgress: (progress) =>
    set((s) => {
      // Each sample carries every active item, so it replaces the previous one.
      const next: Record<string, RestoreProgressDto> = {};
      let jobs = s.jobs;
      for (const p of progress) {
        if (ended.has(p.restoreId)) continue;
        next[p.itemId] = p;
        const job = jobs[p.restoreId] ?? emptyJob(p.restoreId);
        const item = job.items[p.itemId];
        if (!item || item.phase !== p.phase || !jobs[p.restoreId]) {
          jobs = {
            ...jobs,
            [p.restoreId]: {
              ...job,
              items: {
                ...job.items,
                [p.itemId]: { ...item, state: 'running', phase: p.phase, ...(p.serverId ? { serverId: p.serverId } : {}), ...(p.planId ? { planId: p.planId } : {}) },
              },
            },
          };
        }
      }
      return { progressByItem: next, jobs };
    }),

  applyState: (event) =>
    set((s) => {
      if (ended.has(event.restoreId)) return s;
      const job = s.jobs[event.restoreId] ?? emptyJob(event.restoreId, event.state);
      const items = { ...job.items };
      if (event.itemId) {
        const prev = items[event.itemId];
        items[event.itemId] = {
          state: event.itemState ?? prev?.state ?? 'pending',
          ...(event.phase ? { phase: event.phase } : prev?.phase ? { phase: prev.phase } : {}),
          ...(event.serverId ? { serverId: event.serverId } : prev?.serverId ? { serverId: prev.serverId } : {}),
          ...(event.planId ? { planId: event.planId } : prev?.planId ? { planId: prev.planId } : {}),
        };
      }
      if (!TERMINAL_RESTORE.has(event.state)) {
        return { jobs: { ...s.jobs, [event.restoreId]: { ...job, state: event.state, items } } };
      }
      markEnded(event.restoreId);
      const jobs = { ...s.jobs };
      delete jobs[event.restoreId];
      const progressByItem = { ...s.progressByItem };
      for (const id of Object.keys(items)) delete progressByItem[id];
      const serverIds = [
        ...new Set(
          Object.values(items)
            .filter((i) => i.state === 'succeeded' && i.serverId)
            .map((i) => i.serverId ?? ''),
        ),
      ];
      const signal: RestoreSignal = { seq: ++seq, restoreId: event.restoreId, serverIds, state: event.state, at: Date.now() };
      return { jobs, progressByItem, lastFinished: signal };
    }),

  markCancelling: (restoreId) =>
    set((s) => {
      const job = s.jobs[restoreId];
      return job ? { jobs: { ...s.jobs, [restoreId]: { ...job, cancelling: true } } } : s;
    }),
}));

/** Fraction 0..1 of an item. */
export function restoreFraction(p: Pick<RestoreProgressDto, 'bytesDone' | 'bytesTotal' | 'itemsDone' | 'itemsTotal'>): number {
  if (p.bytesTotal && p.bytesTotal > 0) return Math.min(1, Math.max(0, p.bytesDone / p.bytesTotal));
  if (p.itemsTotal && p.itemsTotal > 0) return Math.min(1, Math.max(0, p.itemsDone / p.itemsTotal));
  return 0;
}

/** Progress of the item writing into a resource (its line shows "Restaurando 41 % · 30 MB/s"). */
export function restoreProgressOfPlans(progress: Record<string, RestoreProgressDto>, planIds: readonly string[]): RestoreProgressDto | undefined {
  for (const p of Object.values(progress)) if (p.planId && planIds.includes(p.planId)) return p;
  return undefined;
}

/** Test seam. */
export function resetRestoreLive(): void {
  ended.clear();
  useRestoreLive.setState({ jobs: {}, progressByItem: {}, lastFinished: null });
}
