/** Table view of the tasks: one row per task, state stripe on the left, actions on the right. */
import { IncrementalBadge } from '@/features/incremental/components/IncrementalBadge';
import { ServerName } from '@/shell/IdentityMark';
import { Container as ContainerIcon } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, smooth, stagger } from '@/design-system/motion';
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

const GRID = 'grid grid-cols-[104px_minmax(186px,1.5fr)_minmax(106px,0.9fr)_minmax(146px,1.2fr)_minmax(128px,160px)_minmax(96px,108px)_minmax(116px,124px)] items-center gap-x-4';

export function TaskTable({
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
    <div role="table" aria-label={t('tasks.title')} className="rounded-lg border border-border-1 bg-bg-1/60">
      <div role="row" className={cx(GRID, 'h-10 border-b border-border-1 px-5 text-xs text-fg-3')}>
        {(['state', 'task', 'schedule', 'retention', 'last', 'next'] as const).map((c) => (
          <span key={c} role="columnheader">
            {t(`tasks.columns.${c}`)}
          </span>
        ))}
        <span role="columnheader" className="sr-only">
          {t('tasks.columns.actions')}
        </span>
      </div>
      <div role="rowgroup">
        {plans.map((plan, i) => (
          <TaskRow key={plan.id} plan={plan} index={i} actions={actions} onDelete={() => onDelete(plan)} />
        ))}
      </div>
    </div>
  );
}

function TaskRow({ plan, index, actions, onDelete }: { plan: PlanDto; index: number; actions: ReturnType<typeof useTaskActions>; onDelete: () => void }) {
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
    <motion.div
      role="row"
      layout={reduced ? false : 'position'}
      initial={{ opacity: 0, y: reduced ? 0 : 6 }}
      animate={{ opacity: plan.lineState === 'disabled' ? 0.62 : 1, y: 0 }}
      transition={reduced ? reducedPreset : { ...smooth, delay: Math.min(index, stagger.listMax) * stagger.list }}
      tabIndex={0}
      data-testid="task-row"
      data-plan={plan.id}
      title={t('tasks.detail.open', { name: plan.name })}
      // The row opens the task detail; its own controls keep their behaviour (SDD §14.4).
      onClick={(e) => opensDetail(e.currentTarget, e.target) && navigate('tasks', plan.id)}
      onKeyDown={(e) => {
        if (e.key === 'Enter' && e.target === e.currentTarget) {
          e.preventDefault();
          navigate('tasks', plan.id);
        }
      }}
      className={cx(
        GRID,
        'relative min-h-[68px] cursor-pointer border-b border-border-1 px-5 py-3 transition-colors last:border-b-0 hover:bg-hover focus-visible:bg-hover focus-visible:-outline-offset-2',
      )}
    >
      <StateStripe plan={plan} />
      <div role="cell">
        <StateCell plan={plan} />
      </div>
      <div role="cell" className="min-w-0">
        <div className="flex min-w-0 items-center gap-2">
          <KindIcon plan={plan} />
          <span className={cx('truncate font-semibold text-fg-1', plan.source.kind === 'files' ? 'num text-sm' : 'text-md')} title={plan.name}>
            {planTitle(plan)}
          </span>
          {plan.options.format === 'dedup' && plan.source.kind === 'files' && <IncrementalBadge testId={`task-incremental-${plan.id}`} />}
        </div>
        <p className="mt-1 flex flex-wrap items-center gap-x-2 pl-[23px] text-xs leading-snug text-fg-3">
          <ServerName name={plan.serverName} identity={plan.serverIdentity} size={14} className="inline-flex items-center gap-1 align-[-3px] whitespace-nowrap text-fg-2" />
          {planContainer(plan) && (
            <span className="whitespace-nowrap" data-testid="task-container">
              <ContainerIcon size={11} aria-hidden className="inline align-[-1px]" /> <span className="sr-only">{t('access.docker')}</span>
              <span className="font-mono">{planContainer(plan)}</span>
            </span>
          )}
          {/* No separator before the facts: on a narrow window they wrap to their own line. */}
          {(items || plan.sizeBytes !== undefined) && (
            <span className="tnum min-w-0 truncate">{[items, plan.sizeBytes !== undefined ? formatBytes(plan.sizeBytes, locale) : null].filter(Boolean).join(' · ')}</span>
          )}
        </p>
      </div>
      <div role="cell" className="line-clamp-2 min-w-0 text-sm text-fg-2">
        {describeSchedule(plan.schedule, t, i18n.language)}
      </div>
      <div role="cell" className="flex min-w-0 flex-col gap-1.5">
        <span className="line-clamp-2 text-sm leading-snug text-fg-2">{describeRetention(plan.retention, t, locale)}</span>
        <VersionBar
          kept={plan.versionsKept}
          {...(plan.versionsMax !== undefined ? { max: plan.versionsMax } : {})}
          label={
            plan.versionsMax !== undefined
              ? t('tasks.row.versions', { kept: plan.versionsKept, max: plan.versionsMax })
              : t('tasks.row.versionsNoMax', { kept: plan.versionsKept })
          }
        />
      </div>
      <div role="cell" className="min-w-0">
        <LastRunCell plan={plan} />
      </div>
      <div role="cell" className="min-w-0">
        <NextRunCell plan={plan} />
      </div>
      <div role="cell">
        <TaskActions plan={plan} actions={actions} onDelete={onDelete} compact />
      </div>
    </motion.div>
  );
}
