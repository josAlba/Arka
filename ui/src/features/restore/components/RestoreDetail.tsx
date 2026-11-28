/**
 * Detail of a restore (history and "Ver el log"): its facts, a Gantt of phases PER ITEM on the
 * time axis of the whole job (the database first, then the files; servers in parallel) with the
 * restore phase tokens, and the detailed log (the Registro's virtualized log).
 */
import { useQueryClient } from '@tanstack/react-query';
import { Database, Folder, LoaderCircle, RotateCcw, X } from 'lucide-react';
import { motion } from 'motion/react';
import { useEffect, useMemo, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { draw, reduced as reducedPreset, stagger } from '@/design-system/motion';
import { Badge, Button, Skeleton } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { RunLog } from '@/features/catalog/components/RunDetail';
import { formatTick, ganttTicks } from '@/features/catalog/model/gantt';
import type { RestoreDetailDto, RestoreItemDto } from '@/lib/contracts';
import { formatDateTime, formatDuration } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { queryKeys, useRestoreDetail } from '@/lib/ipc';
import { TERMINAL_RESTORE } from '@/lib/restore-live';
import { LoadError } from '@/shell/LoadError';
import '@/features/catalog/catalog.css';
import { RESTORE_PHASE_COLOR, RESTORE_STATE_TONE, restoreGanttBars, type RestoreGanttBar } from '../model/phases';
import { useRestoreUi } from '../store';
import { itemTitle, targetText } from './labels';

/** Live jobs refresh every second (the bars grow). */
function useLiveRefresh(restoreId: string, live: boolean): void {
  const client = useQueryClient();
  useEffect(() => {
    if (!live) return;
    const id = setInterval(() => void client.invalidateQueries({ queryKey: queryKeys.restore(restoreId) }), 1_000);
    return () => clearInterval(id);
  }, [client, restoreId, live]);
}

export function RestoreDetailBody({ restoreId }: { restoreId: string }) {
  const { t } = useTranslation();
  const q = useRestoreDetail(restoreId);
  const live = q.data ? !TERMINAL_RESTORE.has(q.data.summary.state) : false;
  useLiveRefresh(restoreId, live);
  if (q.isError && !q.data) return <LoadError error={q.error} onRetry={() => void q.refetch()} />;
  if (!q.data) {
    return (
      <div className="flex flex-col gap-3 py-2" aria-busy aria-label={t('restore.history.loading')}>
        <Skeleton className="h-14 w-full" />
        <Skeleton className="h-48 w-full" />
        <Skeleton className="h-40 w-full" />
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-6">
      <Facts detail={q.data} />
      <Gantt detail={q.data} />
      <RunLog run={q.data} />
    </div>
  );
}

function Facts({ detail }: { detail: RestoreDetailDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const open = useRestoreUi((s) => s.open);
  const openDetail = useRestoreUi((s) => s.openDetail);
  const s = detail.summary;
  const live = !TERMINAL_RESTORE.has(s.state);
  const items: [string, ReactNode][] = [
    [
      t('restore.history.columns.result'),
      <Badge tone={RESTORE_STATE_TONE[s.state]} className="font-sans" icon={live ? <LoaderCircle size={12} className="loop-spin" aria-hidden /> : undefined}>
        {t(`restore.state.${s.state}`)}
      </Badge>,
    ],
    [t('restore.history.columns.date'), formatDateTime(s.createdAt, locale)],
    [t('restore.history.columns.duration'), s.durationMs !== undefined ? formatDuration(s.durationMs, locale) : '—'],
    [t('restore.history.columns.what'), <span className="font-sans">{t('restore.history.items', { ok: s.succeeded, total: s.items })}</span>],
    [t('restore.wizard.summary.safety'), <span className="font-sans">{detail.safetyBackup.enabled ? t('restore.wizard.summary.safetyOn') : t('restore.wizard.summary.safetyOff')}</span>],
  ];
  const server = s.servers[0];
  return (
    <div className="flex items-center gap-4 rounded-md border border-border-1 bg-bg-2 px-4 py-3">
      <dl className="grid flex-1 grid-cols-5 gap-x-5">
        {items.map(([k, v]) => (
          <div key={k} className="min-w-0">
            <dt className="text-[11px] text-fg-3">{k}</dt>
            <dd className="num mt-1 truncate text-sm text-fg-1">{v}</dd>
          </div>
        ))}
      </dl>
      {!live && detail.safetyBackup.versionIds.length > 0 && server && (
        <Button
          size="sm"
          icon={<RotateCcw size={13} aria-hidden />}
          onClick={() => {
            openDetail(null);
            open({ serverId: server.id, versionIds: detail.safetyBackup.versionIds, undo: true });
          }}
        >
          {t('restore.job.undo')}
        </Button>
      )}
    </div>
  );
}

function Gantt({ detail }: { detail: RestoreDetailDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow(1_000);
  const { reduced } = useMotionPreference();
  const s = detail.summary;
  const jobStart = Date.parse(s.startedAt ?? s.createdAt);
  const firstPhase = Math.min(jobStart, ...detail.items.flatMap((i) => i.phases.map((p) => Date.parse(p.startedAt))));
  const end = s.finishedAt ? Date.parse(s.finishedAt) : now;
  const lastPhase = Math.max(end, ...detail.items.flatMap((i) => i.phases.map((p) => (p.finishedAt ? Date.parse(p.finishedAt) : now))));
  const total = Math.max(1, lastPhase - firstPhase);
  const ticks = useMemo(() => ganttTicks(total), [total]);
  return (
    <section aria-label={t('restore.job.phases')} className="flex flex-col gap-5">
      <div className="flex items-baseline justify-between">
        <h3 className="text-sm font-semibold text-fg-1">{t('restore.job.phases')}</h3>
        <span className="num text-xs text-fg-3">{formatDuration(total, locale)}</span>
      </div>
      {detail.items.map((item, k) => (
        <ItemGantt key={item.id} item={item} start={firstPhase} total={total} ticks={ticks} withSafety={detail.safetyBackup.enabled} now={now} reduced={reduced} index={k} />
      ))}
    </section>
  );
}

function ItemGantt({
  item,
  start,
  total,
  ticks,
  withSafety,
  now,
  reduced,
  index,
}: {
  item: RestoreItemDto;
  start: number;
  total: number;
  ticks: number[];
  withSafety: boolean;
  now: number;
  reduced: boolean;
  index: number;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const bars = restoreGanttBars(item.phases, start, total, withSafety && item.phases.some((p) => p.phase === 'safetyBackup'), now);
  const Icon = item.kind === 'database' ? Database : Folder;
  return (
    <div className="rounded-md border border-border-1 bg-bg-2/60 px-4 pt-3 pb-2" data-gantt-item={item.id}>
      <div className="mb-2 flex items-center gap-2.5">
        <Icon size={14} className="text-fg-3" aria-hidden />
        <span className={cx('truncate text-sm font-semibold text-fg-1', item.kind === 'files' && 'num text-[12.5px]')}>{itemTitle(item)}</span>
        <span className="num truncate text-xs text-fg-3">{targetText(t, item.target)}</span>
        <span className="ml-auto">
          <Badge tone={item.state === 'succeeded' ? 'ok' : item.state === 'failed' ? 'err' : item.state === 'running' ? 'info' : 'off'} className="h-[22px]">
            {t(`restore.itemState.${item.state}`)}
          </Badge>
        </span>
      </div>
      <div className="grid grid-cols-[132px_1fr_88px] gap-x-3">
        {index === 0 && (
          <>
            <div />
            <div className="relative h-5 text-[10px] text-fg-3" aria-hidden>
              {ticks.map((tick) => (
                <span key={tick} className="num absolute -translate-x-1/2" style={{ left: `${(tick / total) * 100}%` }}>
                  {formatTick(tick)}
                </span>
              ))}
            </div>
            <div />
          </>
        )}
        {bars.map((bar, i) => (
          <Row key={bar.phase} bar={bar} ticks={ticks} total={total} delay={0.1 + (index * 6 + i) * stagger.nodes} reduced={reduced} locale={locale} />
        ))}
      </div>
      {item.error && (
        <p className="mt-2 mb-1 rounded-sm border border-err/30 bg-tint-err px-3 py-2 text-xs leading-relaxed text-fg-1">
          <span className="font-semibold text-err">{t('restore.job.error')}: </span>
          {item.error.message}
        </p>
      )}
    </div>
  );
}

function Row({ bar, ticks, total, delay, reduced, locale }: { bar: RestoreGanttBar; ticks: number[]; total: number; delay: number; reduced: boolean; locale: string }) {
  const { t } = useTranslation();
  const missing = bar.outcome === 'notReached';
  const color = bar.outcome === 'failed' ? 'var(--line-err)' : bar.outcome === 'cancelled' ? 'var(--fg-3)' : RESTORE_PHASE_COLOR[bar.phase];
  const label = t(`restore.phase.${bar.phase}`);
  return (
    <>
      <span className={cx('flex h-7 items-center gap-2 text-xs', missing ? 'text-fg-3' : 'text-fg-1')}>
        <span className="size-2 shrink-0 rounded-full" style={{ background: missing ? 'var(--ring-track)' : color }} aria-hidden />
        <span className="truncate">{label}</span>
      </span>
      <div className="relative h-7" role="img" aria-label={missing ? `${label}: ${t('catalog.run.notReached')}` : t('catalog.run.phaseAria', { phase: label, duration: formatDuration(bar.durationMs, locale) })}>
        {ticks.map((tick) => (
          <span key={tick} aria-hidden className="absolute inset-y-0 w-px bg-border-1" style={{ left: `${(tick / total) * 100}%` }} />
        ))}
        {missing ? (
          <span className="absolute inset-x-0 top-1/2 h-px -translate-y-1/2 border-t border-dashed border-border-2" aria-hidden />
        ) : (
          <motion.span
            aria-hidden
            className="absolute top-1.5 bottom-1.5 flex items-center justify-end overflow-hidden rounded-[5px]"
            style={{ left: `${bar.offset * 100}%`, width: `max(4px, ${bar.width * 100}%)`, background: color, originX: 0 }}
            initial={reduced ? { opacity: 0 } : { scaleX: 0, opacity: 0.6 }}
            animate={{ scaleX: 1, opacity: 1 }}
            transition={reduced ? reducedPreset : { ...draw, delay }}
          >
            {bar.outcome === 'running' && <span className="catalog-stripes" />}
            {bar.outcome === 'failed' && <X size={12} strokeWidth={3} className="relative mr-1 text-accent-fg" />}
          </motion.span>
        )}
      </div>
      <span className={cx('num flex h-7 items-center justify-end text-xs', missing ? 'text-fg-3' : bar.outcome === 'failed' ? 'text-err' : 'text-fg-2')}>
        {missing
          ? t('catalog.run.notReached')
          : bar.outcome === 'failed'
            ? t('catalog.run.phaseFailed')
            : bar.outcome === 'running'
              ? t('catalog.run.running')
              : bar.outcome === 'cancelled'
                ? t('restore.itemState.cancelled')
                : formatDuration(bar.durationMs, locale)}
      </span>
    </>
  );
}
