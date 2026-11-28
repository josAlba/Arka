/**
 * KPI strip (SDD §14.2) with count-up figures. Icon + text on every figure, and each one is a
 * shortcut: the tasks behind it (Tareas filtered by state), the copying task, the Este Mac panel
 * or the Destinos screen.
 */
import { CircleCheck, CircleX, HardDrive, LoaderCircle, Lock, TriangleAlert } from 'lucide-react';
import { motion } from 'motion/react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { navigate } from '@/app/router';
import { cx } from '@/design-system/cx';
import { instant, reduced as reducedPreset } from '@/design-system/motion';
import { CountUp } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useSchematicUi } from '@/features/schematic/store';
import { useTasksUi } from '@/features/tasks/store';
import type { StateFilter } from '@/features/tasks/model/list';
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
  const tasks = (filter: StateFilter) => () => {
    useTasksUi.setState({ stateFilter: filter, serverFilter: null, groupFilter: [] });
    navigate('tasks');
  };
  // "copiando": the detail of the task being copied (the first one); none, the list.
  const copyingPlan = data.resources.find((r) => r.lineState === 'copying');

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
        action={t('kpi.open.upToDate')}
        onClick={tasks('upToDate')}
        testId="kpi-up-to-date"
      />
      <Kpi
        icon={<LoaderCircle size={16} className={cx(k.copying > 0 ? 'loop-spin text-ok' : 'text-fg-3')} aria-hidden />}
        value={<CountUp value={k.copying} format={int} fromZero />}
        label={t('kpi.copying', { count: k.copying })}
        muted={k.copying === 0}
        action={copyingPlan ? t('kpi.open.copying', { name: copyingPlan.title }) : t('kpi.open.copyingNone')}
        onClick={copyingPlan ? () => navigate('tasks', copyingPlan.id) : tasks('copying')}
        testId="kpi-copying"
      />
      <Kpi
        icon={<CircleX size={16} className={k.errors > 0 ? 'text-err' : 'text-fg-3'} aria-hidden />}
        value={<CountUp value={k.errors} format={int} fromZero />}
        label={t('kpi.errors', { count: k.errors })}
        muted={k.errors === 0}
        action={t('kpi.open.errors')}
        onClick={tasks('errors')}
        testId="kpi-errors"
      />
      <Kpi
        icon={<TriangleAlert size={16} className={k.warnings > 0 ? 'text-warn' : 'text-fg-3'} aria-hidden />}
        value={<CountUp value={k.warnings} format={int} fromZero />}
        label={t('kpi.warnings', { count: k.warnings })}
        muted={k.warnings === 0}
        action={t('kpi.open.warnings')}
        onClick={tasks('warnings')}
        testId="kpi-warnings"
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
        action={t('kpi.open.free')}
        onClick={() => useSchematicUi.getState().select({ kind: 'mac', origin: null })}
        testId="kpi-free"
      />
      {destinations.length > 1 && (
        <Kpi
          testId="kpi-encrypted"
          icon={<Lock size={16} className={encrypted > 0 ? 'text-fg-1' : 'text-fg-3'} aria-hidden />}
          value={<CountUp value={encrypted} format={int} fromZero />}
          label={td('crypto.kpi', { total: destinations.length })}
          muted={encrypted === 0}
          action={t('kpi.open.destinations')}
          onClick={() => navigate('destinations')}
        />
      )}
    </section>
  );
}

function Kpi({
  icon,
  value,
  extra,
  label,
  muted,
  testId,
  action,
  onClick,
}: {
  icon: ReactNode;
  value: ReactNode;
  extra?: ReactNode;
  label: string;
  muted?: boolean;
  testId?: string;
  /** What the click opens, for the accessible name ("Ver las tareas con error"). */
  action: string;
  onClick: () => void;
}) {
  const { reduced } = useMotionPreference();
  return (
    <motion.button
      type="button"
      data-testid={testId}
      onClick={onClick}
      title={action}
      whileHover={reduced ? {} : { y: -1 }}
      whileTap={reduced ? {} : { y: 0 }}
      transition={reduced ? reducedPreset : instant}
      className={cx(
        '-mx-2 flex items-center gap-2.5 rounded-md px-2 py-1 whitespace-nowrap transition-[opacity,background-color] duration-300 hover:bg-hover hover:opacity-100 focus-visible:outline-2 focus-visible:outline-accent',
        muted && 'opacity-60',
      )}
    >
      {icon}
      <span className="num text-xl font-semibold tracking-[-0.03em] text-fg-1">{value}</span>
      {extra && <span className="text-sm">{extra}</span>}
      <span className="text-sm text-fg-2">{label}</span>
      {/* The figure and its label stay in the accessible name; this says where it leads. */}
      <span className="sr-only">. {action}</span>
    </motion.button>
  );
}
