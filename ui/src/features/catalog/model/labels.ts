/** Visual specification of a version status (icon + tone + text key, never color alone). */
import type { Tone } from '@/design-system/tone';
import type { ActivityCategory, ActivityLevel, LogLevel, RunState, VersionDto, VersionStatusFilter } from '@/lib/contracts';

export function statusOf(v: Pick<VersionDto, 'status' | 'pinned'>): VersionStatusFilter {
  return v.status === 'available' && v.pinned ? 'pinned' : v.status;
}

export const STATUS_TONE: Record<VersionStatusFilter, Tone> = {
  available: 'ok',
  pinned: 'info',
  deleted: 'off',
  corrupt: 'err',
  missing: 'warn',
};

export const LEVEL_TONE: Record<ActivityLevel, Tone> = { info: 'neutral', warn: 'warn', error: 'err' };
export const LOG_TONE: Record<LogLevel, Tone> = { debug: 'off', info: 'neutral', warn: 'warn', error: 'err' };

export const CATEGORY_TONE: Record<ActivityCategory, Tone> = {
  run: 'ok',
  retention: 'info',
  health: 'warn',
  config: 'neutral',
  system: 'off',
  restore: 'info',
  terminal: 'neutral',
  files: 'info',
  git: 'neutral',
  containers: 'info',
};

export const PHASE_COLOR = {
  preparing: 'var(--phase-preparing)',
  extracting: 'var(--phase-extracting)',
  compressing: 'var(--phase-compressing)',
  verifying: 'var(--phase-verifying)',
  storing: 'var(--phase-storing)',
  cataloging: 'var(--phase-cataloging)',
  retention: 'var(--phase-retention)',
  cleanup: 'var(--phase-cleanup)',
} as const;

export const STATE_TONE: Record<RunState, Tone> = {
  queued: 'neutral',
  running: 'ok',
  retrying: 'warn',
  succeeded: 'ok',
  failed: 'err',
  cancelling: 'warn',
  cancelled: 'off',
  skipped: 'off',
};
