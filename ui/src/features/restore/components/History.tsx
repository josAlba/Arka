/**
 * History of restores (SDD §14.9), below the wizard: date, server (with its identity), what,
 * result and duration. A row opens the detail (Gantt of phases per item and log).
 */
import { ChevronRight, Database, Folder, History as HistoryIcon, LoaderCircle, ShieldCheck } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, smooth, stagger } from '@/design-system/motion';
import { Badge, Button, Skeleton } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { RestoreSummaryDto, ServerDto } from '@/lib/contracts';
import { formatDuration, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useRestores, useServers } from '@/lib/ipc';
import { TERMINAL_RESTORE } from '@/lib/restore-live';
import { IdentityMark } from '@/shell/IdentityMark';
import { formatMoment } from '../model/format';
import { RESTORE_STATE_TONE } from '../model/phases';
import { useRestoreUi } from '../store';

const GRID = 'grid grid-cols-[170px_minmax(150px,1fr)_minmax(220px,2fr)_200px_100px_24px] items-center gap-4';

export function History() {
  const { t } = useTranslation();
  const q = useRestores({});
  const servers = useServers();
  const rows = q.data?.pages.flatMap((p) => p.items) ?? [];

  return (
    <section aria-label={t('restore.history.title')} className="mt-10">
      <div className="mb-3 flex items-baseline gap-3">
        <h2 className="text-lg font-semibold tracking-[-0.02em] text-fg-1">{t('restore.history.title')}</h2>
        {q.data && <span className="num text-xs text-fg-3">{q.data.pages[0]?.total ?? 0}</span>}
      </div>
      {!q.data ? (
        <div className="flex flex-col gap-2">
          {[0, 1, 2].map((i) => (
            <Skeleton key={i} className="h-14" />
          ))}
        </div>
      ) : rows.length === 0 ? (
        <div className="flex items-center gap-3 rounded-lg border border-dashed border-border-2 px-5 py-6 text-sm text-fg-3">
          <HistoryIcon size={16} aria-hidden />
          {t('restore.history.empty')}
        </div>
      ) : (
        <div className="overflow-hidden rounded-lg border border-border-1 bg-bg-2/50">
          <div className={cx(GRID, 'h-9 border-b border-border-1 px-4 text-[11px] font-medium text-fg-3')}>
            <span>{t('restore.history.columns.date')}</span>
            <span>{t('restore.history.columns.server')}</span>
            <span>{t('restore.history.columns.what')}</span>
            <span>{t('restore.history.columns.result')}</span>
            <span className="text-right">{t('restore.history.columns.duration')}</span>
            <span />
          </div>
          <ul>
            {rows.map((r, i) => (
              <Row key={r.id} row={r} index={i} servers={servers.data ?? []} />
            ))}
          </ul>
        </div>
      )}
      {q.hasNextPage && (
        <div className="mt-3 flex justify-center">
          <Button size="sm" variant="ghost" disabled={q.isFetchingNextPage} onClick={() => void q.fetchNextPage()}>
            {t('restore.history.more')}
          </Button>
        </div>
      )}
    </section>
  );
}

function Row({ row: r, index, servers }: { row: RestoreSummaryDto; index: number; servers: readonly ServerDto[] }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow(60_000);
  const { reduced } = useMotionPreference();
  const openDetail = useRestoreUi((s) => s.openDetail);
  const live = !TERMINAL_RESTORE.has(r.state);
  const date = formatMoment(r.createdAt, locale, now);
  return (
    <motion.li
      initial={{ opacity: 0, y: reduced ? 0 : 4 }}
      animate={{ opacity: 1, y: 0 }}
      transition={reduced ? reducedPreset : { ...smooth, delay: Math.min(index, stagger.listMax) * stagger.list }}
      className="border-b border-border-1 last:border-b-0"
    >
      <button
        type="button"
        onClick={() => openDetail(r.id)}
        aria-label={t('restore.history.open', { date })}
        className={cx(GRID, 'group min-h-14 w-full px-4 py-2 text-left transition-colors duration-150 hover:bg-hover')}
        data-restore={r.id}
      >
        <span className="flex min-w-0 flex-col">
          <span className="num truncate text-sm text-fg-1">{date}</span>
          <span className="truncate text-[11px] text-fg-3">{formatRelative(r.createdAt, now, locale)}</span>
        </span>
        <span className="flex min-w-0 flex-col gap-1">
          {r.servers.length === 0 ? (
            <span className="text-xs text-fg-3">{t('restore.wizard.summary.local')}</span>
          ) : (
            r.servers.map((s) => {
              const server = servers.find((x) => x.id === s.id);
              return (
                <span key={s.id} className="flex min-w-0 items-center gap-2 text-sm text-fg-1">
                  <IdentityMark identity={server?.identity} accesses={server?.accesses} size={18} />
                  <span className="truncate">{s.name}</span>
                </span>
              );
            })
          )}
        </span>
        <span className="flex min-w-0 items-center gap-2">
          <span className="flex shrink-0 items-center gap-1 text-fg-3">
            {r.kinds.includes('database') && <Database size={13} aria-hidden />}
            {r.kinds.includes('files') && <Folder size={13} aria-hidden />}
          </span>
          <span className="flex min-w-0 flex-col">
            <span className="truncate text-sm text-fg-1" title={r.title}>
              {r.title}
            </span>
            <span className="flex items-center gap-2 truncate text-[11px] text-fg-3">
              {r.pointInTime && <span className="num">{t('restore.history.pointInTime', { date: formatMoment(r.pointInTime, locale, now) })}</span>}
              {r.safetyVersionIds.length > 0 && (
                <span className="inline-flex items-center gap-1">
                  <ShieldCheck size={11} className="text-ok" aria-hidden />
                  {t('restore.history.safety')}
                </span>
              )}
            </span>
          </span>
        </span>
        <span className="flex items-center gap-2">
          <Badge tone={RESTORE_STATE_TONE[r.state]} icon={live ? <LoaderCircle size={12} className="loop-spin" aria-hidden /> : undefined} className="h-[22px] whitespace-nowrap">
            {t(`restore.state.${r.state}`)}
          </Badge>
          {r.items > 1 && <span className="num text-[11px] text-fg-3">{t('restore.history.items', { ok: r.succeeded, total: r.items })}</span>}
        </span>
        <span className="num text-right text-xs text-fg-2">{r.durationMs !== undefined && !live ? formatDuration(r.durationMs, locale) : '—'}</span>
        <ChevronRight size={15} className="text-fg-3 opacity-0 transition-opacity group-hover:opacity-100" aria-hidden />
      </button>
    </motion.li>
  );
}
