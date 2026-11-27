/**
 * "Esperando corriente" / "Esperando otra red" (SDD §10.13): a scheduled copy of this task is
 * waiting for its run conditions. Icon and text, never only colour.
 */
import { BatteryLow, WifiOff } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { formatClock } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useDeferred } from '../useDeferred';

export function DeferredBadge({ planId, className }: { planId: string; className?: string }) {
  const { t } = useTranslation('daily');
  const locale = useLocale();
  const deferred = useDeferred(planId);
  if (!deferred) return null;
  const Icon = deferred.reason === 'onBattery' ? BatteryLow : WifiOff;
  return (
    <span
      data-testid="deferred-badge"
      title={t('conditions.deferredSince', { time: formatClock(deferred.since, locale) })}
      className={cx('inline-flex items-center gap-1 text-xs whitespace-nowrap text-warn', className)}
    >
      <Icon size={12} aria-hidden />
      {t(`conditions.unmet.${deferred.reason}`)}
    </span>
  );
}
