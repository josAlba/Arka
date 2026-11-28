/**
 * The text of the ⟲ badge of a line that a restore writes into (SDD §14.3): "Restaurando 41 % ·
 * 30 MB/s" from `restore://progress`, or just "Restaurando" until the first sample.
 */
import { useTranslation } from 'react-i18next';
import { formatPercent, formatThroughput } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { restoreFraction, restoreProgressOfPlans, useRestoreLive } from '@/lib/restore-live';

export function RestoringText({ planIds }: { planIds: readonly string[] }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const p = useRestoreLive((s) => restoreProgressOfPlans(s.progressByItem, planIds));
  if (!p || p.throughputBps <= 0) return <span>{t('appearance.line.restoringShort')}</span>;
  return (
    <span className="num">
      {t('appearance.line.restoring', { percent: formatPercent(restoreFraction(p), locale), speed: formatThroughput(p.throughputBps, locale) })}
    </span>
  );
}
