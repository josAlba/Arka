/** Words for a bandwidth policy: "↑ 1 MB/s · 1 franja", "Ahora: ↑ 1 MB/s". */
import type { TFunction } from 'i18next';
import type { BandwidthNowDto, BandwidthPolicyDto } from '@/bindings';
import { formatRate, isUnlimited } from '../../model/bandwidth';

function rates(up: number | null | undefined, down: number | null | undefined, t: TFunction, locale: string): string[] {
  const out: string[] = [];
  if (up != null) out.push(t('settings.bandwidth.summaryUp', { rate: formatRate(up, locale) }));
  if (down != null) out.push(t('settings.bandwidth.summaryDown', { rate: formatRate(down, locale) }));
  return out;
}

export function describePolicy(policy: BandwidthPolicyDto | null | undefined, t: TFunction, locale: string): string {
  if (!policy || isUnlimited(policy)) return t('settings.network.unlimited');
  const parts = rates(policy.upload, policy.download, t, locale);
  const windows = policy.windows?.length ?? 0;
  if (windows > 0) parts.push(t('settings.bandwidth.summaryWindows', { count: windows }));
  return parts.join(' · ');
}

export function describeNow(now: BandwidthNowDto, t: TFunction, locale: string): string {
  const parts = rates(now.upload, now.download, t, locale);
  return parts.length === 0 ? t('settings.network.nowNone') : t('settings.network.now', { text: parts.join(' · ') });
}
