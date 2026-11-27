/** `GetRunDetail`: phases of every attempt (Gantt), the error and the detailed log. */
import type { PhaseDto, RunDetailDto as BRunDetailDto } from '@/bindings';
import type { PhaseOutcome, RunDetailDto, RunPhaseDto, RunState } from '@/lib/contracts';
import { some } from './common';

const LIVE: ReadonlySet<RunState> = new Set(['queued', 'running', 'retrying', 'cancelling']);

const ms = (iso: string) => Date.parse(iso);

/** `'completed' | 'failed' | 'cancelled'`; absent while the phase runs (or if the run died). */
export function phaseOutcomeFromBackend(outcome: string | null | undefined, runState: RunState): PhaseOutcome {
  switch (outcome) {
    case 'completed':
      return 'succeeded';
    case 'failed':
      return 'failed';
    case 'cancelled':
      return 'cancelled';
    default:
      return LIVE.has(runState) ? 'running' : runState === 'cancelled' ? 'cancelled' : 'failed';
  }
}

export function phaseFromBackend(p: PhaseDto, runState: RunState, now: number): RunPhaseDto {
  const end = p.finishedAt ? ms(p.finishedAt) : now;
  return {
    phase: p.phase,
    startedAt: p.startedAt,
    durationMs: Math.max(0, end - ms(p.startedAt)),
    outcome: phaseOutcomeFromBackend(p.outcome, runState),
    bytes: p.bytes,
    items: p.items,
  };
}

/**
 * A run that never started uses `queuedAt`; a live one measures up to `now`.
 * `kind` is not part of the backend detail (no screen needs it).
 */
export function runDetailFromBackend(d: BRunDetailDto, now: number): RunDetailDto {
  const startedAt = d.startedAt ?? d.queuedAt;
  const durationMs = d.durationMs ?? Math.max(0, (d.finishedAt ? ms(d.finishedAt) : now) - ms(startedAt));
  const phases = [...d.phases].sort((a, b) => ms(a.startedAt) - ms(b.startedAt)).map((p) => phaseFromBackend(p, d.state, now));
  return {
    runId: d.runId,
    planId: d.planId,
    planName: d.planName,
    serverId: d.serverId,
    serverName: d.serverName,
    trigger: d.trigger,
    state: d.state,
    attempt: d.attempt,
    startedAt,
    ...some('endedAt', d.finishedAt),
    durationMs,
    phases,
    ...some('versionId', d.versionId),
    ...(d.error ? { error: d.error.message } : {}),
    logPath: d.logPath,
    log: d.log.map((l) => ({ ts: l.ts, level: l.level, message: l.message })),
  };
}
