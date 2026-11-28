/**
 * Speed and reliability of a destination in the UI (SDD §6.11.1): the line thickness and
 * the particle density of each tier, and the texts of the tooltip and of the estimates.
 * Measured by the backend (`DestinationDto.speed`): never computed here.
 */
import type { TFunction } from 'i18next';
import type { DestinationSpeedDto, SpeedTierDto } from '@/lib/contracts-destinations';

/** Base width of the line Mac → destination per tier; unmeasured = "Normal". */
export const TIER_STROKE_PX: Record<SpeedTierDto, number> = {
  turtle: 1.25,
  slow: 1.75,
  normal: 2.25,
  fast: 2.75,
  lightning: 3.25,
};

/** Particle density factor per tier (thicker lines carry more particles). */
export const TIER_DENSITY: Record<SpeedTierDto, number> = {
  turtle: 0.5,
  slow: 0.75,
  normal: 1,
  fast: 1.35,
  lightning: 1.7,
};

export const UNMEASURED_STROKE_PX = TIER_STROKE_PX.normal;

export function tierStroke(tier: SpeedTierDto | undefined): number {
  return tier ? TIER_STROKE_PX[tier] : UNMEASURED_STROKE_PX;
}

export function tierDensity(tier: SpeedTierDto | undefined): number {
  return tier ? TIER_DENSITY[tier] : 1;
}

/** MB/s (10⁶ bytes per second), rounded for reading. */
export function mbps(bps: number | undefined): number | undefined {
  if (bps === undefined) return undefined;
  const v = bps / 1_000_000;
  return v >= 100 ? Math.round(v) : v >= 10 ? Math.round(v) : Math.round(v * 10) / 10;
}

/** `‰` → `%` (one decimal only under 99,5 %). */
export function percent(permille: number | undefined): number | undefined {
  if (permille === undefined) return undefined;
  return Math.round(permille / 10);
}

type T = TFunction<'destinations'>;

/**
 * "Rápido · 184 MB/s escribiendo · 212 MB/s leyendo · disponible el 99 % · medido hace 2 h"
 * (`relative`: how long ago it was measured, already formatted).
 */
export function speedTooltip(t: T, speed: DestinationSpeedDto, relative: string | undefined): string {
  if (!speed.tier) return t('speed.unmeasuredTooltip');
  const parts = [t(`speed.tier.${speed.tier}`)];
  const write = mbps(speed.writeBps);
  const read = mbps(speed.readBps);
  if (write !== undefined) parts.push(t('speed.writing', { mbps: write }));
  if (read !== undefined) parts.push(t('speed.reading', { mbps: read }));
  const available = percent(speed.availabilityPermille);
  if (available !== undefined) parts.push(t('speed.available', { percent: available }));
  if (relative) parts.push(t('speed.measured', { when: relative }));
  return parts.join(' · ');
}

/** "~4 min", "~40 s", "~2 h" (a copy, its pending copies). */
export function estimateText(t: T, seconds: number, approximate: boolean): string {
  const text =
    seconds < 60
      ? t('speed.estimate.seconds', { count: Math.max(1, Math.round(seconds)) })
      : seconds < 3_600
        ? t('speed.estimate.minutes', { count: Math.round(seconds / 60) })
        : t('speed.estimate.hours', { count: Math.round((seconds / 3_600) * 10) / 10 });
  return approximate ? t('speed.estimate.approximate', { text }) : text;
}
