/**
 * Pure helpers of the maximum space of a destination (SDD §6.11.3): the ring "used / quota",
 * its level, the bounds of the slider and the default limit.
 */
import type { TFunction } from 'i18next';
import type { DestinationDto, DestinationQuotaDto } from '@/lib/contracts-destinations';

export const GB = 1_000_000_000;
/** The smallest maximum the domain accepts. */
export const MIN_QUOTA_GB = 1;
export const DEFAULT_WARN_AT = 90;

export type QuotaLevel = 'ok' | 'low' | 'critical';

/** `low` from the warning, `critical` once full (or refused). */
export function quotaLevel(used: number, quota: Pick<DestinationQuotaDto, 'maxBytes' | 'warnAtPercent'>, exceeded = false): QuotaLevel {
  if (exceeded || used >= quota.maxBytes) return 'critical';
  if (used >= (quota.maxBytes * quota.warnAtPercent) / 100) return 'low';
  return 'ok';
}

/** The fractions of the ring of a destination with a maximum: used and the warning mark. */
export function quotaFractions(d: Pick<DestinationDto, 'usedByArka' | 'quota'>): { used: number; warn: number } | null {
  if (!d.quota || d.quota.maxBytes <= 0) return null;
  return { used: Math.min(1, Math.max(0, d.usedByArka / d.quota.maxBytes)), warn: d.quota.warnAtPercent / 100 };
}

/** The slider of the limit, in whole GB: from 1 GB to the size of the disk (or 2× what Arka uses, 100 GB at least). */
export function sliderBounds(d: Pick<DestinationDto, 'totalBytes' | 'usedByArka'>, objectStorage = false): { min: number; max: number } {
  // Object storage (S3) has no disk: the slider goes up to 5 TB.
  const unknown = Math.max(objectStorage ? 5_000 : 100, Math.ceil((d.usedByArka * 2) / GB));
  const total = d.totalBytes !== undefined && d.totalBytes > 0 ? Math.floor(d.totalBytes / GB) : unknown;
  return { min: MIN_QUOTA_GB, max: Math.max(MIN_QUOTA_GB, total) };
}

/** A sensible first limit: what Arka uses plus 25 %, rounded up to 10 GB, within the slider. */
export function defaultQuota(d: Pick<DestinationDto, 'totalBytes' | 'usedByArka'>, objectStorage = false): DestinationQuotaDto {
  const { min, max } = sliderBounds(d, objectStorage);
  const wanted = Math.ceil((d.usedByArka * 1.25) / GB / 10) * 10;
  const gb = Math.min(max, Math.max(min, wanted || Math.min(max, 100)));
  return { maxBytes: gb * GB, whenFull: 'freeOldest', warnAtPercent: DEFAULT_WARN_AT };
}

/** GB of a limit (the slider and the field work in whole GB). */
export function quotaGb(q: Pick<DestinationQuotaDto, 'maxBytes'>): number {
  return Math.round(q.maxBytes / GB);
}

/** The disk bar under the slider: Arka, the rest and free, as fractions of the disk. */
export function diskBar(d: Pick<DestinationDto, 'totalBytes' | 'freeBytes' | 'usedByArka'>, limitBytes: number): { arka: number; others: number; free: number; limit: number } | null {
  const total = d.totalBytes ?? 0;
  if (total <= 0) return null;
  const free = Math.min(1, Math.max(0, (d.freeBytes ?? 0) / total));
  const arka = Math.min(1 - free, Math.max(0, d.usedByArka / total));
  return { arka, others: Math.max(0, 1 - free - arka), free, limit: Math.min(1, Math.max(0, limitBytes / total)) };
}

/** Lowering the limit under what it uses (the editor asks to confirm). */
export function lowersBelowUse(used: number, quota: Pick<DestinationQuotaDto, 'maxBytes'>): boolean {
  return quota.maxBytes < used;
}

/** "462 / 500 GB" with a maximum, else the free space of the disk (the text next to the ring). */
export function spaceText(
  d: Pick<DestinationDto, 'totalBytes' | 'freeBytes' | 'usedByArka' | 'quota'>,
  t: TFunction<'destinations'>,
  bytes: (n: number) => string,
): string {
  if (d.quota) return t('quota.ringText', { used: bytes(d.usedByArka), max: bytes(d.quota.maxBytes) });
  if (d.totalBytes !== undefined && d.freeBytes !== undefined) return t('card.space', { free: bytes(d.freeBytes), total: bytes(d.totalBytes) });
  return t('card.spaceUnknown');
}

/** The tooltip of a ring with a maximum: it adds the real space of the disk. */
export function spaceTitle(
  d: Pick<DestinationDto, 'totalBytes' | 'freeBytes' | 'usedByArka' | 'quota'>,
  t: TFunction<'destinations'>,
  bytes: (n: number) => string,
): string {
  const ring = spaceText(d, t, bytes);
  if (!d.quota || d.totalBytes === undefined || d.freeBytes === undefined) return ring;
  return `${ring} · ${t('card.space', { free: bytes(d.freeBytes), total: bytes(d.totalBytes) })}`;
}
