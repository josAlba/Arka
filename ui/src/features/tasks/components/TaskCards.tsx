/** Cards view of the tasks — echoes the resource nodes of the schematic. */
import { IncrementalBadge } from '@/features/incremental/components/IncrementalBadge';
import { ServerName } from '@/shell/IdentityMark';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset, spring, stagger } from '@/design-system/motion';
import { VersionBar } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { PlanDto } from '@/lib/contracts';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { describeRetention } from '@/lib/retention-format';
import { describeSchedule } from '@/lib/schedule';
import type { useTaskActions } from '../hooks/useTaskActions';
import { planContainer, planTitle } from '../model/list';
import { opensDetail } from '@/lib/openRow';
import { navigate } from '@/app/router';
import { KindIcon, LastRunCell, NextRunCell, StateCell, StateStripe, TaskActions } from './TaskParts';

export function TaskCards({
  plans,
  actions,
  onDelete,
}: {
  plans: PlanDto[];
  actions: ReturnType<typeof useTaskActions>;
  onDelete: (plan: PlanDto) => void;
}) {
  const { t } = useTranslation();
  return (
    <ul aria-label={t('tasks.title')} className="grid grid-cols-[repeat(auto-fill,minmax(360px,1fr))] gap-4">
      {plans.map((plan, i) => (
        <TaskCard key={plan.id} plan={plan} index={i} actions={actions} onDelete={() => onDelete(plan)} />
      ))}
    </ul>
  );
}

function TaskCard({ plan, index, actions, onDelete }: { plan: PlanDto; index: number; actions: ReturnType<typeof useTaskActions>; onDelete: () => void }) {
  const { t, i18n } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const items =
    plan.itemCount === undefined
      ? null
      : plan.source.kind === 'database'
        ? t('tasks.row.tables', { count: plan.itemCount })
        : t('tasks.row.files', { count: plan.itemCount });
  return (
    <motion.li
      layout={reduced ? false : 'position'}
      initial={reduced ? { opacity: 0 } : { opacity: 0, y: 10, scale: 0.98 }}
      animate={{ opacity: 1, y: 0, scale: 1 }}
      transition={reduced ? reducedPreset : { ...spring.soft, delay: Math.min(index, stagger.listMax) * stagger.list }}
      tabIndex={0}
      data-testid="task-card"
      data-plan={plan.id}
      title={t('tasks.detail.open', { name: plan.name })}
      // The card opens the task detail; its own controls keep their behaviour (SDD §14.4).
      onClick={(e) => opensDetail(e.currentTarget, e.target) && navigate('tasks', plan.id)}
      onKeyDown={(e) => {
        if (e.key === 'Enter' && e.target === e.currentTarget) {
          e.preventDefault();
          navigate('tasks', plan.id);
        }
      }}
      whileHover={reduced ? {} : { y: -2, transition: quick }}
      className={cx(
        'relative flex cursor-pointer flex-col gap-3 overflow-hidden rounded-node border border-border-1 bg-bg-2 py-4 pr-4 pl-5 shadow-node transition-colors hover:border-border-2 focus-visible:outline-2 focus-visible:outline-accent',
        plan.lineState === 'copying' && 'border-ok/40',
      )}
    >
      <StateStripe plan={plan} className="top-0 bottom-0 rounded-none" />
      <div className={cx('flex items-start gap-3', plan.lineState === 'disabled' && 'opacity-60')}>
        <span className="grid size-9 shrink-0 place-items-center rounded-md bg-hover">
          <KindIcon plan={plan} size={17} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="flex items-baseline justify-between gap-2">
            <h3 className={cx('truncate font-semibold text-fg-1', plan.source.kind === 'files' ? 'num text-[13.5px]' : 'text-[15px]')} title={plan.name}>
              {planTitle(plan)}
            </h3>
            {plan.options.format === 'dedup' && plan.source.kind === 'files' && <IncrementalBadge iconOnly testId={`task-incremental-${plan.id}`} />}
            <span className="min-w-0 shrink truncate text-xs text-fg-3" data-testid="task-access">
              {t(`access.${plan.source.access}`)}
              {planContainer(plan) && <span className="font-mono"> · {planContainer(plan)}</span>}
            </span>
          </div>
          <p className="num mt-0.5 truncate text-xs text-fg-3">
            <ServerName name={plan.serverName} identity={plan.serverIdentity} size={14} className="inline-flex max-w-[60%] items-center gap-1 align-[-3px] font-sans text-fg-2" />
            {items && ` · ${items}`}
            {plan.sizeBytes !== undefined && ` · ${formatBytes(plan.sizeBytes, locale)}`}
          </p>
        </div>
      </div>
      <div className="flex items-center justify-between gap-3">
        <StateCell plan={plan} />
        <LastRunCell plan={plan} />
      </div>
      <dl className="grid grid-cols-2 gap-x-4 gap-y-2 border-t border-border-1 pt-3 text-xs">
        <div className="min-w-0">
          <dt className="text-fg-3">{t('tasks.columns.schedule')}</dt>
          <dd className="mt-0.5 truncate text-fg-1">{describeSchedule(plan.schedule, t, i18n.language)}</dd>
        </div>
        <div className="min-w-0">
          <dt className="text-fg-3">{t('tasks.columns.next')}</dt>
          <dd className="mt-0.5 truncate">
            <NextRunCell plan={plan} />
          </dd>
        </div>
        <div className="col-span-2 min-w-0">
          <dt className="text-fg-3">{t('tasks.columns.retention')}</dt>
          <dd className="mt-1 flex items-center justify-between gap-3">
            <span className="truncate text-fg-1">{describeRetention(plan.retention, t, locale)}</span>
            <VersionBar
              kept={plan.versionsKept}
              {...(plan.versionsMax !== undefined ? { max: plan.versionsMax } : {})}
              label={
                plan.versionsMax !== undefined
                  ? t('tasks.row.versions', { kept: plan.versionsKept, max: plan.versionsMax })
                  : t('tasks.row.versionsNoMax', { kept: plan.versionsKept })
              }
            />
          </dd>
        </div>
      </dl>
      <div className="flex items-center justify-between gap-2 border-t border-border-1 pt-3">
        <span className="num text-xs text-fg-3">{t('tasks.row.stored', { size: formatBytes(plan.storedBytes, locale) })}</span>
        <TaskActions plan={plan} actions={actions} onDelete={onDelete} />
      </div>
    </motion.li>
  );
}
