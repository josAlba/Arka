/**
 * Pure helpers of the space watch (SDD §10.9) shared by the screens and the mock: the level
 * of a measure (the same rule as the domain's `SpaceAssessor`, without the hysteresis the
 * backend keeps), where the threshold sits on a bar, and the worst path of a subject.
 */
import type { LowSpacePolicyDto, SpaceLevel, SpacePathDto, SpaceSubjectDto } from './contracts-alerts';

const RANK: Record<SpaceLevel, number> = { unknown: 0, ok: 1, low: 2, critical: 3 };

/** Order of gravity (the worst path of a subject is shown). */
export function levelRank(level: SpaceLevel): number {
  return RANK[level];
}

function below(percent: number, bytes: number, free: number, total: number | undefined): boolean {
  if (bytes > 0 && free < bytes) return true;
  return total !== undefined && total > 0 && percent > 0 && free * 100 < total * percent;
}

/** The level of a measure: `Critical` below the critical rule, `Low` below the low one. */
export function levelOf(policy: LowSpacePolicyDto, free: number, total?: number): SpaceLevel {
  if (below(policy.criticalPercent, policy.criticalBytes, free, total)) return 'critical';
  if (below(policy.lowPercent, policy.lowBytes, free, total)) return 'low';
  return 'ok';
}

/** Free space in tenths of a percent (`undefined` without the size). */
export function freePermille(free: number, total?: number): number | undefined {
  if (total === undefined || total <= 0) return undefined;
  return Math.floor((free * 1000) / total);
}

/** "4 %" / "0,4 %" from tenths of a percent. */
export function permilleText(permille: number, locale: string): string {
  const pct = permille / 10;
  return `${new Intl.NumberFormat(locale, { maximumFractionDigits: pct < 10 ? 1 : 0 }).format(pct)} %`;
}

/**
 * Where the low threshold sits on a bar of the used space (0–1 from the left), i.e. the
 * used fraction at which the path turns `Low`: the stricter of the percent and the bytes
 * rule. `undefined` without the size.
 */
export function thresholdMark(policy: LowSpacePolicyDto, total?: number): number | undefined {
  if (total === undefined || total <= 0) return undefined;
  const byPercent = policy.lowPercent > 0 ? policy.lowPercent / 100 : 0;
  const byBytes = policy.lowBytes > 0 ? policy.lowBytes / total : 0;
  const freeLimit = Math.min(1, Math.max(byPercent, byBytes));
  return freeLimit > 0 ? 1 - freeLimit : undefined;
}

/** The used fraction of a measure (0–1); `undefined` without the size. */
export function usedFraction(path: Pick<SpacePathDto, 'total' | 'free'>): number | undefined {
  if (path.total === undefined || path.total <= 0 || path.free === undefined) return undefined;
  return Math.min(1, Math.max(0, 1 - path.free / path.total));
}

/** The worst measured path of a subject (the one its badge names). */
export function worstPath(subject: Pick<SpaceSubjectDto, 'paths'>): SpacePathDto | undefined {
  let worst: SpacePathDto | undefined;
  for (const p of subject.paths) {
    if (!worst || RANK[p.level] > RANK[worst.level] || (RANK[p.level] === RANK[worst.level] && (p.freePermille ?? 1000) < (worst.freePermille ?? 1000))) worst = p;
  }
  return worst;
}

/** `critical` is never laxer than `low` on either side. */
export function policyValid(p: LowSpacePolicyDto): boolean {
  return p.criticalPercent <= p.lowPercent && p.criticalBytes <= p.lowBytes && p.lowPercent <= 100;
}

/** The badge only speaks with `Low` or `Critical` (calm by default). */
export function isAlarm(level: SpaceLevel): boolean {
  return level === 'low' || level === 'critical';
}
