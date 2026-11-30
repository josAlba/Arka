/**
 * The *Deduplicación* section of an incremental version (SDD §8.1, §12.3): what it read from
 * the server, what it reused and what it added to its destination. Used by the detail of a row
 * of the Registro and by the report of the version.
 */
import { useTranslation } from 'react-i18next';
import type { DedupStatsDto } from '@/lib/contracts';
import { formatBytes, formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';

export function DedupStatsList({ stats, columns = 4, showTitle = true }: { stats: DedupStatsDto; columns?: 3 | 4; showTitle?: boolean }) {
  const { t } = useTranslation('incremental');
  const locale = useLocale();
  const rows: [string, string][] = [
    [t('report.logical'), formatBytes(stats.logicalBytes, locale)],
    [t('report.newStored'), formatBytes(stats.newStoredBytes, locale)],
    [t('report.reused'), formatBytes(stats.reusedBytes, locale)],
    [t('report.filesRead'), formatNumber(stats.filesRead, locale)],
    [t('report.filesReused'), formatNumber(stats.filesReused, locale)],
    [t('report.chunks'), t('report.chunksValue', { new: formatNumber(stats.chunksNew, locale), total: formatNumber(stats.chunksTotal, locale) })],
  ];
  return (
    <section aria-label={t('report.title')} data-testid="dedup-stats">
      {showTitle && <h4 className="text-[11px] text-fg-3">{t('report.title')}</h4>}
      <dl className={columns === 3 ? 'mt-1 grid grid-cols-3 gap-x-6 gap-y-3' : 'mt-1 grid grid-cols-3 gap-x-6 gap-y-3 xl:grid-cols-6'}>
        {rows.map(([k, v]) => (
          <div key={k} className="min-w-0">
            <dt className="text-[11px] text-fg-3">{k}</dt>
            <dd className="num mt-0.5 truncate text-xs text-fg-1">{v}</dd>
          </div>
        ))}
      </dl>
      {stats.fullRead && <p className="mt-2 text-[11px] text-fg-3">{t('report.fullRead')}</p>}
    </section>
  );
}
