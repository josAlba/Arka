/** Pieces shared by the table rows and the cards of the Tasks screen. */
import { DeferredBadge } from '@/features/daily/components/DeferredBadge';
import { Check, CirclePause, Database, Folder, MoreHorizontal, Pencil, Play, ScrollText, Copy, Trash2, TriangleAlert, X } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { Button, IconButton, Menu, ProgressRing, Switch, Tooltip } from '@/design-system/primitives';
import { lineColor } from '@/features/schematic/model/lineStates';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { StateBadge } from '@/features/schematic/components/StateBadge';
import type { PlanDto } from '@/lib/contracts';
import { formatNextRun, formatPercent, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { progressFraction, useLiveStore, useRunProgress } from '@/lib/live-store';
import { isPreparing, preparingFound, preparingLabel } from '@/lib/preparing';
import type { useTaskActions } from '../hooks/useTaskActions';

type Actions = ReturnType<typeof useTaskActions>;

export function KindIcon({ plan, size = 15 }: { plan: PlanDto; size?: number }) {
  const Icon = plan.source.kind === 'database' ? Database : Folder;
  return <Icon size={size} aria-hidden className="shrink-0 text-fg-3" />;
}

/** State badge, or the live phase + ring while copying. */
export function StateCell({ plan }: { plan: PlanDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const progress = useRunProgress(plan.lineState === 'copying' ? plan.id : undefined);
  if (progress) {
    const f = progressFraction(progress);
    return (
      <span className="inline-flex items-center gap-2 text-xs font-medium text-ok">
        <ProgressRing value={f} size={18} stroke={2.5} label={t('tasks.row.copying', { phase: t(`phase.${progress.phase}`), percent: formatPercent(f, locale) })} />
        <span className="flex flex-col leading-tight">
          <span>{isPreparing(progress) ? preparingLabel(t, progress) : t(`phase.${progress.phase}`)}</span>
          <span className="num text-2xs text-fg-3">
            {isPreparing(progress) ? (preparingFound(t, progress, locale) ?? t(`phase.${progress.phase}`)) : formatPercent(f, locale)}
          </span>
        </span>
      </span>
    );
  }
  return <StateBadge state={plan.lineState} />;
}

export function LastRunCell({ plan }: { plan: PlanDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow();
  const last = plan.lastRun;
  if (!last) return <span className="text-xs text-fg-3">{t('tasks.row.never')}</span>;
  const when = formatRelative(last.at, now, locale);
  const content =
    last.outcome === 'failed' ? (
      <span className="inline-flex items-center gap-1.5 text-xs text-err">
        <X size={13} strokeWidth={2.4} aria-hidden />
        {t('tasks.row.lastFailed', { when })}
      </span>
    ) : last.outcome === 'warnings' ? (
      <span className="inline-flex items-center gap-1.5 text-xs text-warn">
        <TriangleAlert size={13} aria-hidden />
        {t('tasks.row.lastWarn', { when })}
      </span>
    ) : (
      <span className="inline-flex items-center gap-1.5 text-xs text-fg-2">
        <Check size={13} strokeWidth={2.4} aria-hidden className="text-ok" />
        {t('tasks.row.lastOk', { when })}
      </span>
    );
  return last.error ? (
    <Tooltip content={last.error}>
      <span tabIndex={0} className="inline-flex max-w-full truncate rounded-sm">
        {content}
      </span>
    </Tooltip>
  ) : (
    content
  );
}

export function NextRunCell({ plan }: { plan: PlanDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow();
  if (!plan.enabled) {
    return (
      <span className="inline-flex items-center gap-1.5 text-xs text-fg-3">
        <CirclePause size={13} aria-hidden />
        {t('tasks.row.paused')}
      </span>
    );
  }
  if (!plan.nextRunAt) return <span className="text-xs text-fg-3">{t('tasks.row.manual')}</span>;
  return (
    <span className="flex flex-col gap-0.5">
      <span className="tnum text-xs whitespace-nowrap text-fg-2">{formatNextRun(plan.nextRunAt, now, locale)}</span>
      <DeferredBadge planId={plan.id} />
    </span>
  );
}

/** Copy now / cancel, enable switch and the ⋯ menu. */
export function TaskActions({ plan, actions, onDelete, compact }: { plan: PlanDto; actions: Actions; onDelete: () => void; compact?: boolean }) {
  const { t } = useTranslation();
  const cancelling = useLiveStore((s) => s.cancelling[plan.id] === true);
  const copying = plan.lineState === 'copying' && plan.activeRunId;
  const primary = copying ? (
    compact ? (
      <IconButton label={t('tasks.actions.cancel')} icon={<X size={15} />} disabled={cancelling} onClick={() => actions.cancel(plan)} size="sm" />
    ) : (
      <Button variant="danger" size="sm" icon={<X size={13} aria-hidden />} disabled={cancelling} onClick={() => actions.cancel(plan)}>
        {t('tasks.actions.cancel')}
      </Button>
    )
  ) : compact ? (
    <IconButton
      label={t('tasks.actions.copyNow')}
      icon={<Play size={14} />}
      disabled={!plan.enabled}
      onClick={() => actions.runNow(plan)}
      size="sm"
      className="text-fg-1"
    />
  ) : (
    <Button size="sm" icon={<Play size={13} aria-hidden />} disabled={!plan.enabled} onClick={() => actions.runNow(plan)}>
      {t('tasks.actions.copyNow')}
    </Button>
  );
  return (
    <div className="flex items-center justify-end gap-1.5">
      {primary}
      <span className="px-1.5">
        <Switch checked={plan.enabled} onCheckedChange={(v) => actions.toggle(plan, v)} label={t('tasks.row.enable', { name: plan.name })} />
      </span>
      <Menu
        trigger={<IconButton label={t('tasks.actions.more', { name: plan.name })} icon={<MoreHorizontal size={16} />} size="sm" tooltip={false} />}
        items={[
          { key: 'edit', label: t('tasks.actions.edit'), icon: <Pencil size={14} />, onSelect: () => actions.edit(plan) },
          { key: 'dup', label: t('tasks.actions.duplicate'), icon: <Copy size={14} />, onSelect: () => actions.duplicate(plan) },
          { key: 'log', label: t('tasks.actions.viewLog'), icon: <ScrollText size={14} />, onSelect: () => actions.viewLog(plan) },
          { key: 'del', label: t('tasks.actions.delete'), icon: <Trash2 size={14} />, onSelect: onDelete, danger: true, separatorBefore: true },
        ]}
      />
    </div>
  );
}

/** 3 px state stripe on the left edge (SDD §14.5: state lives in the border, never as a fill). */
export function StateStripe({ plan, className }: { plan: PlanDto; className?: string }) {
  // The identity colour of its server in the tonality of its state (SDD §14.3).
  const tones = useIdentityTones(plan.serverIdentity?.hue);
  const calm = plan.lineState === 'healthy' || plan.lineState === 'pending';
  return (
    <span
      aria-hidden
      className={cx('absolute top-2 bottom-2 left-0 w-[3px] rounded-full transition-colors duration-smooth', className)}
      style={{ background: lineColor(plan.lineState, tones), opacity: plan.lineState === 'disabled' ? 0.6 : calm ? 0.7 : 1 }}
    />
  );
}
