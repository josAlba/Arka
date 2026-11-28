/** KPI strip (SDD §14.2) with count-up figures. Icon + text on every figure. */
import { CircleCheck, CircleX, HardDrive, LoaderCircle, Lock, TriangleAlert } from 'lucide-react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { CountUp } from '@/design-system/primitives';
import { computeKpis } from '@/features/schematic/model/kpis';
import { formatNumber, splitBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useSchematic } from '@/lib/ipc';

export function KpiBar() {
  const { t } = useTranslation();
  const { t: td } = useTranslation('destinations');
  const locale = useLocale();
  const { data } = useSchematic();
  if (!data || data.servers.length === 0) return <div className="h-14 shrink-0" />;
  const k = computeKpis(data);
  const free = splitBytes(k.freeBytes, locale);
  const int = (n: number) => formatNumber(n, locale);
  // "🔒 4 de 5 destinos cifrados" (SDD §14.3), once there is more than Este Mac.
  const destinations = (data.destinations ?? []).filter((d) => d.enabled);
  const encrypted = destinations.filter((d) => d.encrypted).length;

  return (
    <section aria-label={t('kpi.label')} className="relative z-20 flex h-14 shrink-0 items-center gap-8 px-6">
      <Kpi
        icon={<CircleCheck size={16} className="text-ok" aria-hidden />}
        value={<CountUp value={k.upToDate} format={int} fromZero />}
        extra={
          <span className="text-fg-3">
            {t('kpi.of')} <span className="num">{k.enabled}</span>
          </span>
        }
        label={t('kpi.upToDate')}
      />
      <Kpi
        icon={<LoaderCircle size={16} className={cx(k.copying > 0 ? 'loop-spin text-ok' : 'text-fg-3')} aria-hidden />}
        value={<CountUp value={k.copying} format={int} fromZero />}
        label={t('kpi.copying', { count: k.copying })}
        muted={k.copying === 0}
      />
      <Kpi
        icon={<CircleX size={16} className={k.errors > 0 ? 'text-err' : 'text-fg-3'} aria-hidden />}
        value={<CountUp value={k.errors} format={int} fromZero />}
        label={t('kpi.errors', { count: k.errors })}
        muted={k.errors === 0}
      />
      <Kpi
        icon={<TriangleAlert size={16} className={k.warnings > 0 ? 'text-warn' : 'text-fg-3'} aria-hidden />}
        value={<CountUp value={k.warnings} format={int} fromZero />}
        label={t('kpi.warnings', { count: k.warnings })}
        muted={k.warnings === 0}
      />
      <Kpi
        icon={<HardDrive size={16} className="text-fg-2" aria-hidden />}
        value={
          <>
            <CountUp value={free.value} format={(n) => formatNumber(n, locale, free.digits === 0 ? 0 : 1)} fromZero />
            <span className="ml-1 text-sm font-medium text-fg-2">{free.unit}</span>
          </>
        }
        label={t('kpi.free')}
      />
      {destinations.length > 1 && (
        <Kpi
          testId="kpi-encrypted"
          icon={<Lock size={16} className={encrypted > 0 ? 'text-fg-1' : 'text-fg-3'} aria-hidden />}
          value={<CountUp value={encrypted} format={int} fromZero />}
          label={td('crypto.kpi', { total: destinations.length })}
          muted={encrypted === 0}
        />
      )}
    </section>
  );
}

function Kpi({ icon, value, extra, label, muted, testId }: { icon: ReactNode; value: ReactNode; extra?: ReactNode; label: string; muted?: boolean; testId?: string }) {
  return (
    <div data-testid={testId} className={cx('flex items-center gap-2.5 whitespace-nowrap transition-opacity duration-300', muted && 'opacity-60')}>
      {icon}
      <span className="num text-xl font-semibold tracking-[-0.03em] text-fg-1">{value}</span>
      {extra && <span className="text-sm">{extra}</span>}
      <span className="text-sm text-fg-2">{label}</span>
    </div>
  );
}
