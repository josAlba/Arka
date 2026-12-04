/**
 * Ephemeral live state fed by `useBackendEvents()`: run progress (telemetry,
 * never persisted) and one-shot signals the schematic animates on
 * (a finished copy → celebrate, a failed copy → alarm).
 */
import { create } from 'zustand';
import type { RunProgressDto, RunStateEvent } from './contracts';

export interface RunSignal {
  seq: number;
  planId: string;
  serverId: string;
  runId: string;
  at: number;
}

interface LiveState {
  /** Active runs keyed by planId (a plan has at most one active run). */
  progressByPlan: Record<string, RunProgressDto>;
  /** Plans whose run is being cancelled (waiting for the terminal state). */
  cancelling: Record<string, true>;
  lastSuccess: RunSignal | null;
  lastFailure: RunSignal | null;
  applyProgress: (progress: RunProgressDto[]) => void;
  applyRunState: (event: RunStateEvent) => void;
}

const TERMINAL: ReadonlySet<RunStateEvent['state']> = new Set(['succeeded', 'failed', 'cancelled', 'skipped']);

let seq = 0;

/**
 * Runs that already reached a terminal state. The sampler may have taken a
 * sample before the run closed and deliver it after `run://state`: it must not
 * bring the finished run back to the dock. Bounded (only recent runs matter).
 */
const ended = new Set<string>();
const ENDED_MAX = 256;

function markEnded(runId: string): void {
  ended.add(runId);
  if (ended.size > ENDED_MAX) {
    const oldest = ended.values().next().value;
    if (oldest !== undefined) ended.delete(oldest);
  }
}

export const useLiveStore = create<LiveState>()((set) => ({
  progressByPlan: {},
  cancelling: {},
  lastSuccess: null,
  lastFailure: null,

  applyProgress: (progress) =>
    set(() => {
      // Each sample carries every active run, so it replaces the previous one.
      const next: Record<string, RunProgressDto> = {};
      for (const p of progress) if (!ended.has(p.runId)) next[p.planId] = p;
      return { progressByPlan: next };
    }),

  applyRunState: (event) =>
    set((state) => {
      if (event.state === 'cancelling') {
        return { cancelling: { ...state.cancelling, [event.planId]: true } };
      }
      if (!TERMINAL.has(event.state)) return state;
      markEnded(event.runId);
      const progressByPlan = { ...state.progressByPlan };
      delete progressByPlan[event.planId];
      const cancelling = { ...state.cancelling };
      delete cancelling[event.planId];
      const signal: RunSignal = {
        seq: ++seq,
        planId: event.planId,
        serverId: event.serverId,
        runId: event.runId,
        at: Date.now(),
      };
      return {
        progressByPlan,
        cancelling,
        lastSuccess: event.state === 'succeeded' ? signal : state.lastSuccess,
        lastFailure: event.state === 'failed' ? signal : state.lastFailure,
      };
    }),
}));

export function useRunProgress(planId: string | undefined): RunProgressDto | undefined {
  return useLiveStore((s) => (planId ? s.progressByPlan[planId] : undefined));
}

/** Fraction 0..1 of a run (the mock reports bytes over the whole pipeline). */
export function progressFraction(p: Pick<RunProgressDto, 'bytesDone' | 'bytesTotal' | 'completion'>): number {
  if (p.completion !== undefined && Number.isFinite(p.completion)) return Math.min(1, Math.max(0, p.completion / 10_000));
  if (!p.bytesTotal || p.bytesTotal <= 0) return 0;
  return Math.min(1, Math.max(0, p.bytesDone / p.bytesTotal));
}
