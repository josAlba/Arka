/**
 * The 90-day retention simulation of the task wizard (`PreviewRetention`).
 *
 * Pure and client-side with both backends: the real `PreviewRetention` only
 * evaluates the versions a task already has, so the timeline of "what this
 * policy would keep over the next months" is simulated here, firing the
 * schedule over the span and replaying retention after every copy.
 */
import type { RetentionPolicyDto, RetentionPreviewDto, ScheduleDto } from '../contracts';
import { firesBetween, validateSchedule } from '../schedule';
import { simulateRetention } from './evaluate';

const DAY = 86_400_000;
/** Size of one version when nothing better is known. */
export const DEFAULT_VERSION_BYTES = 250e6;
/** A manual (or invalid) schedule is simulated as one copy a week. */
const FALLBACK_SCHEDULE: ScheduleDto = { kind: 'cron', expression: '0 3 * * 1' };
const MAX_POINTS = 2_200;

export interface RetentionSimulationInput {
  policy: RetentionPolicyDto;
  schedule: ScheduleDto;
  now: number;
  /** Simulated span (default 90 days). */
  days?: number | undefined;
  /** Size of the newest version (shrinks slightly into the past). */
  versionBytes?: number | undefined;
  /** Anchor of interval schedules (default: `now`). */
  anchor?: number | undefined;
}

/** Simulates `days` of copies with `schedule`, applying `policy` after each one. */
export function simulateRetentionPreview(input: RetentionSimulationInput): RetentionPreviewDto {
  const { policy, now } = input;
  const days = input.days ?? 90;
  const from = now - days * DAY;
  const schedule =
    input.schedule.kind === 'manual' || validateSchedule(input.schedule, now) !== null ? FALLBACK_SCHEDULE : input.schedule;
  let fires = firesBetween(schedule, from, now, 60_000, input.anchor ?? now);
  if (fires.length > MAX_POINTS) fires = fires.slice(-MAX_POINTS);
  const bytes = input.versionBytes ?? DEFAULT_VERSION_BYTES;
  const copies = fires.map((at) => ({ at, bytes: Math.round(bytes * (1 - Math.min(0.35, ((now - at) / DAY) * 0.0016))) }));
  const sim = simulateRetention(policy, copies);
  const kept = sim.versions.filter((v) => v.kept);
  return {
    from: new Date(from).toISOString(),
    to: new Date(now).toISOString(),
    points: sim.versions.map((v) => ({
      at: new Date(v.at).toISOString(),
      bytes: v.bytes,
      kept: v.kept,
      reasons: v.reasons,
      ...(v.cause ? { cause: v.cause } : {}),
    })),
    keptCount: kept.length,
    deletedCount: sim.versions.length - kept.length,
    keptBytes: kept.reduce((s, v) => s + v.bytes, 0),
    quotaExceeded: sim.quotaExceeded,
  };
}
