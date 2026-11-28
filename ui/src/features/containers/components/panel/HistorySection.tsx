/**
 * The metrics history of a container (phase 3): 24 h of minutes or 7 / 30 days of hours,
 * by name (it survives recreations). CPU and memory with their maxima, network and disk
 * with both directions. Gaps are the times nobody was watching (`OnDemand`).
 */
import { ChartLine as ChartIcon } from 'lucide-react';
import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Segmented } from '@/design-system/primitives';
import { METRICS_HISTORY_RANGES, type MetricsHistoryRange } from '@/lib/contracts-containers';
import { formatBytes } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useContainerMetricsHistoryQuery } from '@/lib/ipc-containers';
import { useContainerErrorText } from '../../hooks/useContainerErrorText';
import { percent, rate } from '../../model/format';
import { columnsOf } from '../../model/history';
import { HistoryChart } from './HistoryChart';
import { Section } from './Section';

export function HistorySection({ serverId, name }: { serverId: string; name: string }) {
  const { t } = useTranslation('containers');
  const locale = useLocale();
  const now = useNow(60_000);
  const errorText = useContainerErrorText();
  const [range, setRange] = useState<MetricsHistoryRange>('24h');
  const query = useContainerMetricsHistoryQuery(serverId, name, range);
  const data = query.data?.range === range ? query.data : undefined;
  const c = useMemo(() => columnsOf(data), [data]);
  const fmt = useMemo(
    () => ({
      cpu: (v: number) => percent(v, locale),
      mem: (v: number) => formatBytes(v, locale),
      // Below 1 MB/s the axis says KB/s (otherwise "0,1 MB/s" would repeat on small rates).
      rate: (v: number) =>
        v > 0 && v < 1_000_000
          ? new Intl.NumberFormat(locale, { style: 'unit', unit: 'kilobyte-per-second', unitDisplay: 'short', maximumFractionDigits: v < 10_000 ? 1 : 0 }).format(v / 1000)
          : rate(v, locale),
    }),
    [locale],
  );
  const lines = useMemo(
    () => ({
      cpu: [{ label: t('metricsHistory.avg'), token: '--line-active', values: c.cpuAvg, band: c.cpuMax }],
      mem: [{ label: t('metricsHistory.avg'), token: '--info', values: c.memAvg, band: c.memMax }],
      net: [
        { label: t('metricsHistory.rx'), token: '--line-active', values: c.rx },
        { label: t('metricsHistory.tx'), token: '--info', values: c.tx, dashed: true },
      ],
      disk: [
        { label: t('metricsHistory.read'), token: '--fg-2', values: c.read },
        { label: t('metricsHistory.write'), token: '--info', values: c.write, dashed: true },
      ],
    }),
    [c, t],
  );
  const common = { range, now, times: c.times, locale };

  return (
    <Section
      title={t('metricsHistory.title')}
      icon={<ChartIcon size={12} aria-hidden />}
      testId="container-history"
      aside={
        <Segmented
          size="sm"
          label={t('metricsHistory.range')}
          value={range}
          onChange={setRange}
          options={METRICS_HISTORY_RANGES.map((r) => ({ value: r, label: t(`metricsHistory.ranges.${r}`) }))}
        />
      }
    >
      {query.isError ? (
        <p className="text-sm text-err">{t('metricsHistory.failed', { reason: errorText(query.error) })}</p>
      ) : !data ? (
        <p className="text-sm text-fg-3" aria-busy="true">
          {t('metricsHistory.loading')}
        </p>
      ) : data.points.length === 0 ? (
        <p className="text-sm leading-relaxed text-fg-3" data-testid="container-history-empty">
          {t('metricsHistory.empty')}
        </p>
      ) : (
        <div className="flex flex-col gap-3" data-range={range} data-points={data.points.length}>
          <p className="text-[11px] text-fg-3">{t(`metricsHistory.resolution.${data.resolution}`)}</p>
          <HistoryChart {...common} title={t('metricsHistory.cpu')} lines={lines.cpu} format={fmt.cpu} testId="history-cpu" />
          <HistoryChart
            {...common}
            title={t('metricsHistory.memory')}
            lines={lines.mem}
            format={fmt.mem}
            {...(c.limit !== undefined ? { limit: c.limit } : {})}
            testId="history-memory"
          />
          <HistoryChart {...common} title={t('metricsHistory.network')} lines={lines.net} format={fmt.rate} testId="history-network" />
          <HistoryChart {...common} title={t('metricsHistory.disk')} lines={lines.disk} format={fmt.rate} testId="history-disk" />
        </div>
      )}
    </Section>
  );
}
