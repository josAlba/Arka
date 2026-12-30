/**
 * Detail view of one task (`#/tasks/<planId>`, SDD §14.4): what it copies, when, how many versions
 * it keeps and where, its versions and recent runs, with the actions of the task. Everything comes
 * from queries (`ListPlans`, `GetPlanDetail`, `PreviewSchedule`, `PreviewRetention`,
 * `ListRunOutcomes`, `ListDestinations`); the pieces are the ones of the schematic's resource panel.
 */
import { DeferredBadge } from '@/features/daily/components/DeferredBadge';
import {
  Ban,
  Check,
  Copy,
  Database,
  Folder,
  Pause,
  PencilLine,
  Play,
  RotateCcw,
  Trash2,
  TriangleAlert,
  X,
} from 'lucide-react';
import { useMemo, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { navigate } from '@/app/router';
import { cx } from '@/design-system/cx';
import { Badge, Button, ConfirmDialog, Skeleton } from '@/design-system/primitives';
import { RepairButton } from '@/features/catalog/components/RepairButton';
import { needsRepair } from '@/features/catalog/model/repair';
import { useCatalogUi } from '@/features/catalog/store';
import { DestinationIcon } from '@/features/destinations/components/DestinationIcon';
import { StatusLabel } from '@/features/destinations/components/DestinationCard';
import { SpaceRing } from '@/features/destinations/components/SpaceRing';
import { spaceText } from '@/features/destinations/model/quota';
import { useDestinationsUi } from '@/features/destinations/store';
import { restoreResource } from '@/features/restore/entry';
import { StateBadge } from '@/features/schematic/components/StateBadge';
import { Breakdown } from '@/features/schematic/components/panel/Breakdown';
import { LiveRun } from '@/features/schematic/components/panel/LiveRun';
import { VersionTimeline } from '@/features/schematic/components/panel/VersionTimeline';
import type { PlanDto, RunOutcomeDto, VersionDto } from '@/lib/contracts';
import { formatBytes, formatDateTime, formatDuration, formatNextRun, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { usePlanDetail, usePlans, useRetentionPreview, useRunOutcomes, useSchedulePreview } from '@/lib/ipc';
import { useDestinations } from '@/lib/ipc-destinations';
import { useLiveStore, useRunProgress } from '@/lib/live-store';
import { describeRetention } from '@/lib/retention-format';
import { describeSchedule } from '@/lib/schedule';
import { DetailRow, DetailSection, DetailView, Fact } from '@/shell/DetailView';
import { IdentityMark } from '@/shell/IdentityMark';
import { RetentionTimeline } from '../components/wizard/RetentionTimeline';
import { useTaskActions } from '../hooks/useTaskActions';
import { planContainer, planTitle } from '../model/list';
import { latestVersions, normalise, recentRuns, RUNS_WINDOW_DAYS, taskTargets, trend } from './model';

export default function TaskDetail({ planId }: { planId: string }) {
  const { t } = useTranslation();
  const plans = usePlans();
  const plan = plans.data?.find((p) => p.id === planId);

  if (!plan) {
    return (
      <DetailView fallback="tasks" backLabel={t('tasks.title')} title={plans.data ? t('tasks.detail.notFound') : <Skeleton className="h-8 w-64" />} testId="task-detail">
        {plans.data ? (
          <p className="text-sm text-fg-2 lg:col-span-2">{t('tasks.detail.notFoundBody')}</p>
        ) : (
          Array.from({ length: 4 }, (_, i) => <Skeleton key={i} className="h-40" />)
        )}
      </DetailView>
    );
  }
  return <Loaded plan={plan} />;
}

function Loaded({ plan }: { plan: PlanDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow();
  const actions = useTaskActions();
  const [confirmDelete, setConfirmDelete] = useState(false);
  const detail = usePlanDetail(plan.id);
  const versions = useMemo(() => detail.data?.versions ?? [], [detail.data]);
  const progress = useRunProgress(plan.lineState === 'copying' ? plan.id : undefined);
  const Kind = plan.source.kind === 'database' ? Database : Folder;

  return (
    <DetailView
      fallback="tasks"
      backLabel={t('tasks.title')}
      testId="task-detail"
      leading={
        <span className="relative grid size-12 shrink-0 place-items-center rounded-lg bg-hover text-fg-2">
          <Kind size={22} aria-hidden />
          <IdentityMark identity={plan.serverIdentity} size={20} className="absolute -right-1.5 -bottom-1.5" label={plan.serverName} />
        </span>
      }
      title={<span className={plan.source.kind === 'files' ? 'num' : undefined}>{planTitle(plan)}</span>}
      status={<StateBadge state={plan.lineState} />}
      subtitle={
        <>
          <button
            type="button"
            onClick={() => navigate('servers', plan.serverId)}
            className="inline-flex items-center gap-1.5 rounded-sm text-fg-1 underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-accent"
            aria-label={t('tasks.detail.openServer', { name: plan.serverName })}
          >
            <IdentityMark identity={plan.serverIdentity} size={16} />
            {plan.serverName}
          </button>
          <span className="text-fg-3">{t(`access.${plan.source.access}`)}</span>
          {planContainer(plan) && <span className="font-mono text-fg-3">{planContainer(plan)}</span>}
          {plan.name !== planTitle(plan) && <span className="text-fg-3">{plan.name}</span>}
        </>
      }
      actions={
        <>
          {plan.lineState === 'copying' && plan.activeRunId ? (
            <CancelButton plan={plan} onCancel={() => actions.cancel(plan)} />
          ) : (
            <Button variant="primary" icon={<Play size={14} aria-hidden />} disabled={!plan.enabled} onClick={() => actions.runNow(plan)}>
              {t('tasks.actions.copyNow')}
            </Button>
          )}
          <Button icon={plan.enabled ? <Pause size={14} aria-hidden /> : <Play size={14} aria-hidden />} onClick={() => actions.toggle(plan, !plan.enabled)}>
            {plan.enabled ? t('panel.pause') : t('panel.activate')}
          </Button>
          <Button icon={<PencilLine size={14} aria-hidden />} onClick={() => actions.edit(plan)}>
            {t('tasks.actions.edit')}
          </Button>
          <Button icon={<Copy size={14} aria-hidden />} onClick={() => actions.duplicate(plan)}>
            {t('tasks.actions.duplicate')}
          </Button>
          <Button icon={<RotateCcw size={14} aria-hidden />} onClick={() => restoreResource(plan.serverId, plan.id)}>
            {t('tasks.detail.restore')}
          </Button>
          <Button variant="danger" icon={<Trash2 size={14} aria-hidden />} onClick={() => setConfirmDelete(true)}>
            {t('tasks.actions.delete')}
          </Button>
        </>
      }
    >
      <DetailSection title={t('panel.status')} index={0} testId="task-status">
        {progress ? (
          <LiveRun progress={progress} />
        ) : (
          <dl className="grid grid-cols-2 gap-x-4 gap-y-3">
            <Fact label={t('panel.last')}>
              {plan.lastRun ? (
                <span className={cx('num', plan.lastRun.outcome === 'failed' && 'text-err')}>
                  {formatRelative(plan.lastRun.at, now, locale)} · {formatDuration(plan.lastRun.durationMs, locale)}
                </span>
              ) : (
                <span className="text-fg-3">{t('tasks.row.never')}</span>
              )}
            </Fact>
            <Fact label={t('panel.next')}>
              {!plan.enabled ? (
                <span className="text-fg-3">{t('tasks.row.paused')}</span>
              ) : plan.nextRunAt ? (
                <span className="flex flex-col gap-0.5">
                  <span className="num">{formatNextRun(plan.nextRunAt, now, locale)}</span>
                  <DeferredBadge planId={plan.id} />
                </span>
              ) : (
                <span className="text-fg-3">{t('tasks.row.manual')}</span>
              )}
            </Fact>
            <Fact label={t('panel.size')}>
              <span className="num">{plan.sizeBytes !== undefined ? formatBytes(plan.sizeBytes, locale) : '—'}</span>
            </Fact>
            <Fact label={t('panel.stored')}>
              <span className="num">{formatBytes(plan.storedBytes, locale)}</span>
            </Fact>
            {plan.lastRun?.outcome === 'failed' && plan.lastRun.error && (
              <div className="col-span-2 rounded-sm border border-err/30 bg-tint-err px-3 py-2.5 text-xs leading-relaxed text-fg-1">
                <p className="mb-1 font-semibold text-err">{t('panel.lastError')}</p>
                {plan.lastRun.error}
              </div>
            )}
          </dl>
        )}
      </DetailSection>

      <ScheduleSection plan={plan} index={1} />
      <RetentionSection plan={plan} index={2} label={detail.data?.retentionLabel ?? describeRetention(plan.retention, t, locale)} />
      <DestinationsSection plan={plan} versions={versions} index={3} />
      <RunsSection plan={plan} index={4} />

      <DetailSection
        title={t('panel.versions')}
        index={5}
        wide
        testId="task-versions"
        aside={
          <LinkButton
            onClick={() => {
              useCatalogUi.getState().showPlanLog(plan.id);
              navigate('catalog');
            }}
          >
            {t('tasks.detail.allInRegistry')}
          </LinkButton>
        }
      >
        {detail.data ? <VersionTimeline versions={versions} /> : <Skeleton className="h-24" />}
        <VersionsList plan={plan} versions={versions} />
      </DetailSection>

      <TrendSection versions={versions} index={6} />
      <SourceSection plan={plan} index={7} breakdown={detail.data?.breakdown ?? []} />

      <ConfirmDialog
        open={confirmDelete}
        onOpenChange={setConfirmDelete}
        title={t('tasks.delete.title', { name: plan.name })}
        icon={<Trash2 size={18} className="text-err" aria-hidden />}
        confirmLabel={t('tasks.delete.confirm')}
        pending={actions.removing}
        onConfirm={() =>
          actions.remove(plan, () => {
            setConfirmDelete(false);
            navigate('tasks', null, { replace: true });
          })
        }
      >
        {t('tasks.delete.body')}
      </ConfirmDialog>
    </DetailView>
  );
}

function CancelButton({ plan, onCancel }: { plan: PlanDto; onCancel: () => void }) {
  const { t } = useTranslation();
  const cancelling = useLiveStore((s) => s.cancelling[plan.id] === true);
  return (
    <Button variant="danger" icon={<X size={14} aria-hidden />} disabled={cancelling} onClick={onCancel}>
      {cancelling ? t('dock.cancelling') : t('tasks.actions.cancel')}
    </Button>
  );
}

function LinkButton({ onClick, children }: { onClick: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="rounded-sm text-xs font-medium text-info underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-accent"
    >
      {children}
    </button>
  );
}

function ScheduleSection({ plan, index }: { plan: PlanDto; index: number }) {
  const { t, i18n } = useTranslation();
  const locale = useLocale();
  const next = useSchedulePreview(plan.enabled ? plan.schedule : null);
  const runs = plan.enabled && plan.schedule.kind !== 'manual' && plan.schedule.kind !== 'whenConnected' ? (next.data ?? []) : [];
  return (
    <DetailSection title={t('tasks.columns.schedule')} index={index} testId="task-schedule">
      <p className="text-sm text-fg-1">{describeSchedule(plan.schedule, t, i18n.language)}</p>
      {plan.schedule.kind === 'cron' && <p className="num mt-1 text-xs text-fg-3">{plan.schedule.expression}</p>}
      <h3 className="mt-4 mb-2 text-xs text-fg-3">{t('tasks.detail.nextRuns')}</h3>
      {!plan.enabled ? (
        <p className="text-sm text-fg-3">{t('tasks.row.paused')}</p>
      ) : runs.length === 0 ? (
        <p className="text-sm text-fg-3">{plan.schedule.kind === 'whenConnected' ? t('tasks.detail.whenConnected') : t('tasks.row.manual')}</p>
      ) : (
        <ol className="flex flex-col gap-1" aria-label={t('tasks.detail.nextRuns')}>
          {runs.slice(0, 5).map((at) => (
            <li key={at} className="num text-sm text-fg-2">
              {formatDateTime(at, locale)}
            </li>
          ))}
        </ol>
      )}
    </DetailSection>
  );
}

function RetentionSection({ plan, index, label }: { plan: PlanDto; index: number; label: string }) {
  const { t } = useTranslation();
  const preview = useRetentionPreview({ policy: plan.retention, schedule: plan.schedule, planId: plan.id });
  return (
    <DetailSection
      title={t('tasks.columns.retention')}
      index={index}
      wide
      testId="task-retention"
      aside={
        <span className="num text-xs text-fg-3">
          {plan.versionsMax !== undefined
            ? t('tasks.row.versions', { kept: plan.versionsKept, max: plan.versionsMax })
            : t('tasks.row.versionsNoMax', { kept: plan.versionsKept })}
        </span>
      }
    >
      <p className="mb-3 text-sm text-fg-1">{label}</p>
      <RetentionTimeline preview={preview.data} policy={plan.retention} loading={preview.isFetching} />
    </DetailSection>
  );
}

function DestinationsSection({ plan, versions, index }: { plan: PlanDto; versions: VersionDto[]; index: number }) {
  const { t } = useTranslation();
  const { t: td } = useTranslation('destinations');
  const locale = useLocale();
  const destinations = useDestinations();
  const openDetail = useDestinationsUi((s) => s.openDetail);
  const rows = taskTargets(plan, destinations.data ?? [], versions);
  const bytes = (n: number) => formatBytes(n, locale);
  return (
    <DetailSection title={t('tasks.detail.destinations')} index={index} testId="task-destinations">
      {!destinations.data ? (
        <Skeleton className="h-16" />
      ) : (
        <ul className="flex flex-col gap-1">
          {rows.map(({ target, destination: d, pending, failed, available }) => (
            <DetailRow
              key={target.destinationId}
              label={t('tasks.detail.openDestination', { name: d?.name ?? target.destinationId })}
              onOpen={() => openDetail(target.destinationId)}
              testId="task-destination"
            >
              {d ? <SpaceRing destination={d} size={30} label={spaceText(d, td, bytes)} /> : <span className="size-[30px]" />}
              {d && <DestinationIcon kind={d.kind} size={16} className="shrink-0 text-fg-2" />}
              <span className="flex min-w-0 flex-1 flex-col">
                <span className="flex items-center gap-2">
                  <span className="truncate font-medium text-fg-1">{d?.name ?? t('tasks.detail.unknownDestination')}</span>
                  <Badge tone={target.role === 'primary' ? 'info' : 'neutral'}>{t(`tasks.detail.role.${target.role}`)}</Badge>
                </span>
                <span className="num truncate text-xs text-fg-3">
                  {t('tasks.detail.copiesHere', { count: available })}
                  {target.retention && ` · ${t('tasks.detail.ownRetention')}`}
                </span>
              </span>
              <span className="flex shrink-0 flex-col items-end gap-0.5">
                {d && <StatusLabel destination={d} />}
                {pending > 0 && <span className="text-xs text-warn">{t('tasks.detail.pending', { count: pending })}</span>}
                {failed > 0 && <span className="text-xs text-err">{t('tasks.detail.failed', { count: failed })}</span>}
              </span>
            </DetailRow>
          ))}
        </ul>
      )}
    </DetailSection>
  );
}

function VersionsList({ plan, versions }: { plan: PlanDto; versions: VersionDto[] }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const latest = latestVersions(versions);
  if (latest.length === 0) return <p className="mt-3 text-sm text-fg-3">{t('panel.noVersions')}</p>;
  const openInRegistry = (v: VersionDto) => {
    const ui = useCatalogUi.getState();
    ui.showPlanLog(plan.id);
    ui.setFilters({ search: v.file.split('/').at(-1) ?? v.file });
    navigate('catalog');
  };
  return (
    <ul className="mt-4 grid grid-cols-1 gap-x-6 gap-y-0.5 md:grid-cols-2" aria-label={t('tasks.detail.latestVersions')}>
      {latest.map((v) => (
        <DetailRow key={v.id} label={t('tasks.detail.openVersion', { when: formatDateTime(v.createdAt, locale) })} onOpen={() => openInRegistry(v)} testId="task-version" action={needsRepair(v) ? <RepairButton version={v} className="shrink-0" /> : undefined}>
          <span className="num w-36 shrink-0 text-fg-2">{formatDateTime(v.createdAt, locale)}</span>
          <span className="num min-w-0 flex-1 truncate text-fg-1">{formatBytes(v.storedSize, locale)}</span>
          {v.pinned && <Badge tone="info">{t('catalog.filters.statuses.pinned')}</Badge>}
          {v.status !== 'available' && <Badge tone="err">{t(`catalog.filters.statuses.${v.status}`)}</Badge>}
          {v.warnings > 0 && <TriangleAlert size={13} className="text-warn" aria-label={t('tasks.detail.withWarnings')} />}
        </DetailRow>
      ))}
    </ul>
  );
}

const OUTCOME_ICON: Record<RunOutcomeDto['outcome'], typeof Check> = { succeeded: Check, warnings: TriangleAlert, failed: X, cancelled: Ban };
const OUTCOME_CLASS: Record<RunOutcomeDto['outcome'], string> = { succeeded: 'text-ok', warnings: 'text-warn', failed: 'text-err', cancelled: 'text-fg-3' };

function RunsSection({ plan, index }: { plan: PlanDto; index: number }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow(60_000);
  // Rounded to the hour so the query key stays stable while the view is open.
  const from = useMemo(() => new Date(Math.floor(now / 3_600_000) * 3_600_000 - RUNS_WINDOW_DAYS * 86_400_000).toISOString(), [now]);
  const outcomes = useRunOutcomes({ from, planIds: [plan.id] });
  const runs = recentRuns(outcomes.data ?? []);
  const openRun = useCatalogUi((s) => s.openRun);
  return (
    <DetailSection
      title={t('tasks.detail.recentRuns')}
      index={index}
      testId="task-runs"
      aside={
        <LinkButton
          onClick={() => {
            useCatalogUi.getState().showPlanLog(plan.id, 'activity');
            navigate('catalog');
          }}
        >
          {t('tasks.actions.viewLog')}
        </LinkButton>
      }
    >
      {!outcomes.data ? (
        <Skeleton className="h-24" />
      ) : runs.length === 0 ? (
        <p className="text-sm text-fg-3">{t('tasks.detail.noRuns')}</p>
      ) : (
        <ul className="flex flex-col gap-0.5">
          {runs.map((r) => {
            const Icon = OUTCOME_ICON[r.outcome];
            return (
              <DetailRow key={r.runId} label={t('tasks.detail.openRun', { when: formatDateTime(r.endedAt, locale) })} onOpen={() => openRun(r.runId)} testId="task-run">
                <Icon size={14} strokeWidth={2.4} className={cx('shrink-0', OUTCOME_CLASS[r.outcome])} aria-hidden />
                <span className="w-24 shrink-0 text-fg-1">{t(`tasks.detail.outcome.${r.outcome}`)}</span>
                <span className="num min-w-0 flex-1 truncate text-fg-2">{formatRelative(r.startedAt ?? r.endedAt, now, locale)}</span>
                <span className="num shrink-0 text-fg-3">{r.durationMs !== undefined ? formatDuration(r.durationMs, locale) : '—'}</span>
              </DetailRow>
            );
          })}
        </ul>
      )}
    </DetailSection>
  );
}

function TrendSection({ versions, index }: { versions: VersionDto[]; index: number }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const points = trend(versions);
  if (points.length < 2) {
    return (
      <DetailSection title={t('tasks.detail.trend')} index={index} testId="task-trend">
        <p className="text-sm text-fg-3">{t('tasks.detail.noTrend')}</p>
      </DetailSection>
    );
  }
  const last = points.at(-1);
  return (
    <DetailSection title={t('tasks.detail.trend')} index={index} testId="task-trend">
      <div className="grid grid-cols-2 gap-4">
        <Bars
          label={t('tasks.detail.trendSize')}
          values={points.map((p) => p.storedBytes)}
          latest={last ? formatBytes(last.storedBytes, locale) : ''}
          color="var(--accent)"
        />
        <Bars
          label={t('tasks.detail.trendDuration')}
          values={points.map((p) => p.durationMs)}
          latest={last ? formatDuration(last.durationMs, locale) : ''}
          color="var(--info)"
        />
      </div>
    </DetailSection>
  );
}

/** A tiny bar chart (static SVG): the newest on the right, the latest value as text. */
function Bars({ label, values, latest, color }: { label: string; values: number[]; latest: string; color: string }) {
  const heights = normalise(values);
  const w = 6;
  const gap = 2;
  const h = 44;
  return (
    <figure className="min-w-0">
      <figcaption className="flex items-baseline justify-between gap-2 text-xs text-fg-3">
        {label}
        <span className="num text-sm text-fg-1">{latest}</span>
      </figcaption>
      <svg viewBox={`0 0 ${heights.length * (w + gap)} ${h}`} className="mt-2 h-11 w-full" preserveAspectRatio="none" role="img" aria-label={`${label}: ${latest}`}>
        {heights.map((v, i) => (
          <rect key={i} x={i * (w + gap)} y={h - Math.max(1.5, v * h)} width={w} height={Math.max(1.5, v * h)} rx={1.5} fill={color} opacity={i === heights.length - 1 ? 1 : 0.55} />
        ))}
      </svg>
    </figure>
  );
}

function SourceSection({ plan, index, breakdown }: { plan: PlanDto; index: number; breakdown: { label: string; bytes: number; items?: number }[] }) {
  const { t } = useTranslation();
  const s = plan.source;
  const list = (items: readonly string[]) => (items.length === 0 ? <span className="text-fg-3">—</span> : <span className="num break-all">{items.join(', ')}</span>);
  return (
    <DetailSection title={t('tasks.detail.source')} index={index} testId="task-source">
      <dl className="grid grid-cols-1 gap-x-6 gap-y-3 md:grid-cols-2">
        {s.kind === 'database' ? (
          <>
            <Fact label={t('tasks.detail.database')}>
              <span className="num">{s.database}</span>
            </Fact>
            <Fact label={t('tasks.detail.tables')}>{s.selection.all ? t('tasks.detail.allTables') : list(s.selection.tables)}</Fact>
            <Fact label={t('tasks.detail.structureOnly')}>{list(s.selection.structureOnly)}</Fact>
          </>
        ) : (
          <>
            <Fact label={t('tasks.detail.root')}>
              <span className="num break-all">{s.root}</span>
              {s.volume && <span className="block text-xs text-fg-3">{s.volume.label}</span>}
            </Fact>
            <Fact label={t('tasks.detail.include')}>{list(s.include)}</Fact>
            <Fact label={t('tasks.detail.exclude')}>{list(s.exclude)}</Fact>
            <Fact label={t('tasks.detail.ignoreFiles')}>
              {[s.respectArkaignore !== false ? '.arkaignore' : null, s.respectGitignore === true ? '.gitignore' : null].filter(Boolean).join(' · ') ||
                t('tasks.detail.noIgnoreFiles')}
            </Fact>
          </>
        )}
      </dl>
      {breakdown.length > 0 && (
        <div className="mt-4 border-t border-border-1 pt-4">
          <h3 className="mb-2 text-xs text-fg-3">{s.kind === 'database' ? t('panel.tables') : t('panel.fileTypes')}</h3>
          <Breakdown items={breakdown} />
        </div>
      )}
    </DetailSection>
  );
}
