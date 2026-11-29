/**
 * Pure helpers of the restore drills (SDD §10.11): the tone and texts of the last drill of a
 * version, the drill running for a version and its progress, and the cadence of a task.
 * Tests in `drill.test.ts`.
 */
import type { TFunction } from 'i18next';
import type { Tone } from '@/design-system/tone';
import type { ActiveDrillDto, DrillMethod, DrillSkipReason, DrillStatusDto, PlanDrillDto, VersionDrillDto } from '@/lib/contracts-drill';
import { formatRelative } from '@/lib/format';

type T = TFunction<'drill'>;

const SKIPS: readonly DrillSkipReason[] = ['destinationLocked', 'insufficientSpace', 'versionUnavailable'];

/** The colour of a result: correct, failed or not done (a skip is never a failure). */
export function drillTone(d: Pick<VersionDrillDto, 'outcome'>): Tone {
  switch (d.outcome) {
    case 'passed':
      return 'ok';
    case 'failed':
      return 'err';
    case 'skipped':
      return 'warn';
  }
}

/** "42 tablas comprobadas", "60 de 1.204 ficheros extraídos y comprobados"… */
export function checkedText(t: T, d: { method: DrillMethod; checked: number; total: number }, locale: string): string {
  const n = (v: number) => new Intl.NumberFormat(locale).format(v);
  if (d.method === 'fileSample') return t('checked.fileSample', { checked: n(d.checked), total: n(d.total) });
  return t(`checked.${d.method}`, { count: d.checked });
}

/** Why a drill was skipped, or the failure itself. */
export function reasonText(t: T, d: Pick<VersionDrillDto, 'outcome' | 'reason'>): string {
  if (d.outcome === 'skipped') {
    const skip = SKIPS.find((s) => s === d.reason);
    return skip ? t(`skip.${skip}`) : (d.reason ?? '');
  }
  return d.reason ?? '';
}

/** The short label of the badge ("Probada hace 3 d", "Prueba fallida"…). */
export function badgeText(t: T, d: VersionDrillDto, now: number, locale: string): string {
  switch (d.outcome) {
    case 'passed':
      return d.reduced ? t('badge.reduced') : t('badge.passedAgo', { ago: formatRelative(d.finishedAt, now, locale) });
    case 'failed':
      return t('badge.failed');
    case 'skipped':
      return t('badge.skipped');
  }
}

/** The full sentence ("Restauración probada hace 3 días ✓ · 42 tablas comprobadas"). */
export function drillSentence(t: T, d: VersionDrillDto, now: number, locale: string): string {
  const ago = formatRelative(d.finishedAt, now, locale);
  switch (d.outcome) {
    case 'passed':
      return d.reduced ? t('tooltip.reduced', { ago }) : t('tooltip.passed', { ago, checked: checkedText(t, d, locale) });
    case 'failed':
      return t('tooltip.failed', { ago, reason: reasonText(t, d) });
    case 'skipped':
      return t('tooltip.skipped', { ago, reason: reasonText(t, d) });
  }
}

/** The drill queued or running for a version. */
export function activeDrillOf(status: DrillStatusDto | undefined, versionId: string): ActiveDrillDto | undefined {
  return status?.drills.find((d) => d.versionId === versionId);
}

/** Progress of the current phase (0..1), when it is known. */
export function phaseFraction(active: ActiveDrillDto): number | undefined {
  if (!active.total || active.total <= 0) return undefined;
  return Math.max(0, Math.min(1, active.done / active.total));
}

/** "Cada 30 días", "Nunca", "Como en general (cada 30 días)". */
export function cadenceText(t: T, plan: Pick<PlanDrillDto, 'cadence' | 'effectiveEveryDays'>): string {
  if (plan.cadence.mode === 'off' || plan.effectiveEveryDays === undefined) return t('settings.cadence.off');
  return t('settings.cadence.every', { days: plan.effectiveEveryDays });
}
