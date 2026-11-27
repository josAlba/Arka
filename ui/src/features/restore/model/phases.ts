/** The restore pipeline (SDD §10.7) as the views draw it: order, colour token and state tones. Pure. */
import type { Tone } from '@/design-system/tone';
import type { RestoreItemState, RestorePhase, RestoreState } from '@/lib/contracts';

export const RESTORE_PHASES: readonly RestorePhase[] = ['preparing', 'safetyBackup', 'fetching', 'verifying', 'restoring', 'validating', 'cleanup'];

/** One hue per phase, never alone (label + icon). */
export const RESTORE_PHASE_COLOR: Record<RestorePhase, string> = {
  preparing: 'var(--phase-preparing)',
  safetyBackup: 'var(--phase-safety)',
  fetching: 'var(--phase-fetching)',
  verifying: 'var(--phase-verifying)',
  restoring: 'var(--phase-restoring)',
  validating: 'var(--phase-validating)',
  cleanup: 'var(--phase-cleanup)',
};

export const RESTORE_STATE_TONE: Record<RestoreState, Tone> = {
  queued: 'neutral',
  running: 'info',
  succeeded: 'ok',
  partiallySucceeded: 'warn',
  failed: 'err',
  cancelled: 'off',
};

export const ITEM_STATE_TONE: Record<RestoreItemState, Tone> = {
  pending: 'neutral',
  running: 'info',
  succeeded: 'ok',
  failed: 'err',
  skipped: 'off',
  cancelled: 'off',
};

/** The phases an item goes through (the safety backup only when the job has one). */
export function phasesOf(withSafety: boolean): RestorePhase[] {
  return RESTORE_PHASES.filter((p) => withSafety || p !== 'safetyBackup');
}

export interface RestoreGanttBar {
  phase: RestorePhase;
  outcome: 'completed' | 'failed' | 'cancelled' | 'running' | 'notReached';
  /** 0..1 from the start of the job. */
  offset: number;
  width: number;
  durationMs: number;
}

const MIN_BAR = 0.006;

/**
 * Bars of one item on the time axis of the whole job (items of different servers run in
 * parallel, of the same server one after the other: aligning them shows it).
 */
export function restoreGanttBars(
  phases: readonly { phase: RestorePhase; startedAt: string; finishedAt?: string; outcome?: 'completed' | 'failed' | 'cancelled' }[],
  jobStart: number,
  totalMs: number,
  withSafety: boolean,
  now: number,
): RestoreGanttBar[] {
  const total = Math.max(1, totalMs);
  return phasesOf(withSafety).map((phase) => {
    const p = [...phases].reverse().find((x) => x.phase === phase);
    if (!p) return { phase, outcome: 'notReached', offset: 0, width: 0, durationMs: 0 };
    const start = Date.parse(p.startedAt);
    const end = p.finishedAt ? Date.parse(p.finishedAt) : now;
    const offset = Math.min(1, Math.max(0, (start - jobStart) / total));
    const width = Math.min(1 - offset, Math.max(MIN_BAR, (end - start) / total));
    return { phase, outcome: p.outcome ?? 'running', offset, width, durationMs: Math.max(0, end - start) };
  });
}
