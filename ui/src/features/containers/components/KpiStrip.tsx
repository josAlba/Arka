/** KPIs of the tab with count-up (SDD §14.8): running, restarting, failed, unmonitored. */
import { CircleCheck, CircleOff, CircleX, RotateCcw } from 'lucide-react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { CountUp } from '@/design-system/primitives';
import { formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import type { ContainerMapDto } from '@/lib/contracts-containers';
import { kpis } from '../model/graph';

function Kpi({ icon, value, extra, label, muted }: { icon: ReactNode; value: ReactNode; extra?: ReactNode; label: string; muted?: boolean }) {
  return (
    <div className={cx('flex items-center gap-2.5 whitespace-nowrap transition-opacity duration-300', muted && 'opacity-60')}>
      {icon}
      <span className="num text-xl font-semibold tracking-[-0.03em] text-fg-1">{value}</span>
      {extra && <span className="text-sm">{extra}</span>}
      <span className="text-sm text-fg-2">{label}</span>
    </div>
  );
}

export function KpiStrip({ map }: { map: ContainerMapDto }) {
  const { t } = useTranslation('containers');
  const locale = useLocale();
  const k = kpis(map);
  const int = (n: number) => formatNumber(n, locale);
  return (
    <section aria-label={t('kpi.label')} className="flex h-12 shrink-0 items-center gap-8" data-testid="containers-kpis">
      <Kpi
        icon={<CircleCheck size={16} className="text-ok" aria-hidden />}
        value={<CountUp value={k.running} format={int} fromZero />}
        extra={
          <span className="text-fg-3">
            {t('kpi.of')} <span className="num">{k.total}</span>
          </span>
        }
        label={t('kpi.running')}
      />
      <Kpi
        icon={<RotateCcw size={16} className={k.restarting > 0 ? 'text-warn' : 'text-fg-3'} aria-hidden />}
        value={<CountUp value={k.restarting} format={int} fromZero />}
        label={t('kpi.restarting', { count: k.restarting })}
        muted={k.restarting === 0}
      />
      <Kpi
        icon={<CircleX size={16} className={k.failed > 0 ? 'text-err' : 'text-fg-3'} aria-hidden />}
        value={<CountUp value={k.failed} format={int} fromZero />}
        label={t('kpi.failed', { count: k.failed })}
        muted={k.failed === 0}
      />
      <Kpi
        icon={<CircleOff size={16} className="text-fg-3" aria-hidden />}
        value={<CountUp value={k.unmonitored} format={int} fromZero />}
        label={t('kpi.unmonitored', { count: k.unmonitored })}
        muted={k.unmonitored === 0}
      />
    </section>
  );
}
