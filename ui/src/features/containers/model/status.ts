/**
 * Presentation of the container states (SDD §14.8 "Estados de un contenedor"). The status
 * comes from the backend; the only live refinement is the one of the table: CPU above 90 %
 * for a minute or memory above 90 % of its limit makes a running container "degraded".
 */
import { CircleCheck, CircleDashed, CirclePause, CircleStop, CircleX, LoaderCircle, TriangleAlert, type LucideIcon } from 'lucide-react';
import type { LineState } from '@/lib/contracts';
import { STATUS_PRIORITY, type ContainerDto, type ContainerStatus } from '@/lib/contracts-containers';
import type { LiveSample } from '@/lib/ipc-containers';

export type Tone = 'ok' | 'warn' | 'err' | 'off';

export interface StatusMeta {
  icon: LucideIcon;
  tone: Tone;
  /** The tonality of the node card (the line states of the schematic). */
  line: LineState;
  /** Stroke of the line toward the container. */
  stroke: 'solid' | 'dashed' | 'dotted' | 'cut' | 'faint';
}

export const STATUS_META: Record<ContainerStatus, StatusMeta> = {
  running: { icon: CircleCheck, tone: 'ok', line: 'healthy', stroke: 'solid' },
  starting: { icon: LoaderCircle, tone: 'ok', line: 'pending', stroke: 'dashed' },
  degraded: { icon: TriangleAlert, tone: 'warn', line: 'warning', stroke: 'solid' },
  failed: { icon: CircleX, tone: 'err', line: 'error', stroke: 'cut' },
  stopped: { icon: CircleStop, tone: 'off', line: 'disabled', stroke: 'dotted' },
  paused: { icon: CirclePause, tone: 'off', line: 'disabled', stroke: 'dashed' },
  noData: { icon: CircleDashed, tone: 'off', line: 'offline', stroke: 'faint' },
};

export const TONE_TEXT: Record<Tone, string> = {
  ok: 'text-ok',
  warn: 'text-warn',
  err: 'text-err',
  off: 'text-fg-3',
};

/** CSS colour of a status line (state colours: the identity colour stays on the servers). */
export const TONE_STROKE: Record<Tone, string> = {
  ok: 'var(--line-active)',
  warn: 'var(--line-warn)',
  err: 'var(--line-err)',
  off: 'var(--line-off)',
};

export function worst(statuses: readonly ContainerStatus[]): ContainerStatus {
  for (const s of STATUS_PRIORITY) if (statuses.includes(s)) return s;
  return 'noData';
}

export const HOT_MS = 60_000;

/** Why a running container is degraded by its metrics, if it is. */
export function metricsProblem(sample: LiveSample | undefined, hotSince: number | undefined, now: number): 'hot' | 'memory' | null {
  if (!sample) return null;
  if (hotSince !== undefined && now - hotSince >= HOT_MS) return 'hot';
  if (sample.memoryLimitBytes && sample.memoryBytes > 0.9 * sample.memoryLimitBytes) return 'memory';
  return null;
}

/** The status with the live refinement of the table. */
export function effectiveStatus(c: Pick<ContainerDto, 'status'>, problem: 'hot' | 'memory' | null): ContainerStatus {
  if (problem && (c.status === 'running' || c.status === 'starting')) return 'degraded';
  return c.status;
}

export function isProblem(status: ContainerStatus): boolean {
  return status === 'degraded' || status === 'failed';
}
