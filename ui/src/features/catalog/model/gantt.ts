/**
 * Geometry of the run Gantt (SDD §14.4): each phase as a bar placed by its
 * start and duration over the whole run, plus readable time ticks. Pure.
 */
import type { RunPhase, RunPhaseDto } from '@/lib/contracts';

export const PHASES: readonly RunPhase[] = ['preparing', 'extracting', 'compressing', 'verifying', 'storing', 'cataloging', 'retention', 'cleanup'];

export interface GanttBar {
  phase: RunPhase;
  outcome: RunPhaseDto['outcome'] | 'notReached';
  /** 0..1 from the start of the run. */
  offset: number;
  /** 0..1 of the run (a minimum so a 50 ms phase stays visible). */
  width: number;
  durationMs: number;
}

export const MIN_BAR = 0.006;

export function ganttBars(phases: readonly RunPhaseDto[], runStart: string, totalMs: number): GanttBar[] {
  const start = Date.parse(runStart);
  const total = Math.max(1, totalMs, ...phases.map((p) => Date.parse(p.startedAt) - start + p.durationMs));
  return PHASES.map((phase) => {
    const p = phases.find((x) => x.phase === phase);
    if (!p) return { phase, outcome: 'notReached', offset: 0, width: 0, durationMs: 0 };
    const offset = Math.min(1, Math.max(0, (Date.parse(p.startedAt) - start) / total));
    const width = Math.min(1 - offset, Math.max(MIN_BAR, p.durationMs / total));
    return { phase, outcome: p.outcome, offset, width, durationMs: p.durationMs };
  });
}

const STEPS_MS = [0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200].map((s) => s * 1000);

/** Tick positions (ms from the start) — about `target` of them, on round values. */
export function ganttTicks(totalMs: number, target = 5): number[] {
  if (!(totalMs > 0)) return [0];
  const step = STEPS_MS.find((s) => totalMs / s <= target) ?? STEPS_MS[STEPS_MS.length - 1] ?? 3_600_000;
  const out: number[] = [];
  for (let t = 0; t <= totalMs + 1; t += step) out.push(t);
  return out;
}

/** "0:00", "2:30", "1:02:00" for axis ticks. */
export function formatTick(ms: number): string {
  if (ms > 0 && ms < 1_000) return `0.${Math.round(ms / 100)}s`;
  const s = Math.round(ms / 1000);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  const pad = (n: number) => String(n).padStart(2, '0');
  return h > 0 ? `${h}:${pad(m)}:${pad(sec)}` : `${m}:${pad(sec)}`;
}
