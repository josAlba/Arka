/**
 * Activity journal (SDD §8.2): everything that happened, newest first, grouped
 * by day. Category icon + level (icon and text, never color alone); entries of
 * a run open its detail (Gantt + log).
 */
import { IdentityMark } from '@/shell/IdentityMark';
import { useServerIdentity } from '@/shell/identity';
import { useVirtualizer } from '@tanstack/react-virtual';
import { ChevronRight } from 'lucide-react';
import { useEffect, useMemo, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { Badge } from '@/design-system/primitives';
import type { ActivityDto } from '@/lib/contracts';
import { formatClock } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useActivity, usePlans, useServers } from '@/lib/ipc';
import { useActivityFilter } from '../hooks/useCatalogFilters';
import { LEVEL_TONE } from '../model/labels';
import { groupByDay } from '../model/rows';
import { useCatalogUi } from '../store';
import { DayHeader, DAY_HEADER_H } from './DayHeader';
import { CategoryIcon, LevelIcon } from './icons';
import { LoadError } from '@/shell/LoadError';
import { ListSkeleton } from './VersionsList';
import { useSticky } from '../hooks/useSticky';

const ROW_H = 52;

export function ActivityList() {
  const { t } = useTranslation();
  const filter = useActivityFilter();
  const query = useActivity(filter);
  const servers = useServers();
  const plans = usePlans();
  const items = useMemo(() => query.data?.pages.flatMap((p) => p.items) ?? [], [query.data]);
  const rows = useMemo(() => groupByDay(items, (a) => a.ts, (a) => `a${a.id}`), [items]);
  const names = useMemo(() => {
    const m = new Map<string, string>();
    for (const s of servers.data ?? []) m.set(s.id, s.name);
    for (const p of plans.data ?? []) m.set(p.id, p.name);
    return m;
  }, [servers.data, plans.data]);
  const scrollRef = useRef<HTMLDivElement>(null);

  // eslint-disable-next-line react-hooks/incompatible-library -- TanStack Virtual instance, read during render only
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: (i) => (rows[i]?.kind === 'day' ? DAY_HEADER_H : ROW_H),
    getItemKey: (i) => rows[i]?.key ?? i,
    overscan: 10,
  });
  const virtualItems = virtualizer.getVirtualItems();
  const lastIndex = virtualItems.at(-1)?.index ?? 0;
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = query;
  useEffect(() => {
    if (hasNextPage && !isFetchingNextPage && lastIndex >= rows.length - 20) void fetchNextPage();
  }, [lastIndex, rows.length, hasNextPage, isFetchingNextPage, fetchNextPage]);
  const sticky = useSticky(virtualizer.scrollOffset ?? 0, rows, virtualItems);

  if (query.isPending) return <ListSkeleton />;
  if (query.isError && !query.data) return <LoadError error={query.error} onRetry={() => void query.refetch()} />;
  if (rows.length === 0) {
    return <p className="grid flex-1 place-items-center py-16 text-sm text-fg-3">{t('catalog.activity.empty')}</p>;
  }

  return (
    <div ref={scrollRef} className="relative mt-1 min-h-0 flex-1 overflow-y-auto overscroll-contain" data-testid="activity-scroll">
      {sticky && (
        <div className="pointer-events-none sticky top-0 z-10 h-0">
          <div style={{ transform: `translateY(${sticky.push}px)` }}>
            <DayHeader row={sticky.row} unit="entries" floating />
          </div>
        </div>
      )}
      <ol aria-label={t('catalog.tabs.activity')} style={{ height: virtualizer.getTotalSize(), position: 'relative' }}>
        {virtualItems.map((vi) => {
          const row = rows[vi.index];
          if (!row) return null;
          return (
            <li
              key={vi.key}
              data-index={vi.index}
              ref={virtualizer.measureElement}
              className="absolute inset-x-0 top-0"
              style={{ transform: `translateY(${vi.start}px)` }}
            >
              {row.kind === 'day' ? <DayHeader row={row} unit="entries" /> : <ActivityRow entry={row.item} names={names} />}
            </li>
          );
        })}
      </ol>
      <p className="relative py-4 text-center text-xs text-fg-3">
        {isFetchingNextPage ? t('catalog.empty.loadingMore') : hasNextPage ? '' : t('catalog.empty.end')}
      </p>
    </div>
  );
}

function ActivityRow({ entry: a, names }: { entry: ActivityDto; names: Map<string, string> }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const openRun = useCatalogUi((s) => s.openRun);
  const server = a.serverId ? names.get(a.serverId) : undefined;
  const plan = a.planId ? names.get(a.planId) : undefined;
  const clickable = a.runId !== undefined;
  const body = (
    <>
      <span className="num w-12 shrink-0 pt-1.5 text-xs text-fg-3">{formatClock(a.ts, locale)}</span>
      <CategoryIcon category={a.category} level={a.level} />
      <span className="flex min-w-0 flex-1 flex-col gap-1 pt-1">
        <span className={cx('line-clamp-2 text-sm leading-snug', a.level === 'error' ? 'text-fg-1' : 'text-fg-1/90')}>{a.message}</span>
        <span className="flex flex-wrap items-center gap-1.5 text-[11px] text-fg-3">
          <span>{t(`catalog.categories.${a.category}`)}</span>
          {server && a.serverId && <ServerChip serverId={a.serverId} name={server} />}
          {plan && <Chip>{plan}</Chip>}
        </span>
      </span>
      {a.level !== 'info' && (
        <Badge tone={LEVEL_TONE[a.level]} icon={<LevelIcon level={a.level} />} className="mt-1 h-[22px] shrink-0">
          {t(`catalog.levels.${a.level}`)}
        </Badge>
      )}
      <span className="grid w-6 shrink-0 place-items-center pt-1.5 text-fg-3" aria-hidden>
        {clickable && <ChevronRight size={15} className="transition-transform duration-150 group-hover:translate-x-0.5" />}
      </span>
    </>
  );
  const cls = 'group flex w-full items-start gap-3 rounded-md px-4 py-2 text-left';
  return clickable ? (
    <button
      type="button"
      onClick={() => a.runId && openRun(a.runId)}
      aria-label={`${a.message} — ${t('catalog.activity.openRun')}`}
      data-activity={a.id}
      className={cx(cls, 'transition-colors duration-150 hover:bg-hover')}
    >
      {body}
    </button>
  ) : (
    <div className={cls} data-activity={a.id}>
      {body}
    </div>
  );
}

/** The server of an entry, with its identity (icon in its colour). */
function ServerChip({ serverId, name }: { serverId: string; name: string }) {
  const server = useServerIdentity(serverId);
  return (
    <span className="inline-flex max-w-48 items-center gap-1 rounded-[5px] border border-border-1 py-px pr-1.5 pl-0.5 text-fg-2">
      <IdentityMark identity={server?.identity} {...(server ? { accesses: server.accesses } : {})} size={13} />
      <span className="truncate">{name}</span>
    </span>
  );
}

function Chip({ children }: { children: string }) {
  return <span className="max-w-48 truncate rounded-[5px] border border-border-1 px-1.5 py-px text-fg-2">{children}</span>;
}
