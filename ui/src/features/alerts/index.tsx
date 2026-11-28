/**
 * The notification centre (SDD §14.14): tabs Abiertas (default) / Todas, chips by kind,
 * severity, server and group, a search, "Marcar todo como leído", "Limpiar resueltas" and
 * a virtualised list grouped by day. Empty and calm: "Todo en orden". A toast's "Ver" lands
 * here focused on its alert. Acting on an alert (Ver, actions) marks it read.
 */
import { useVirtualizer } from '@tanstack/react-virtual';
import { CheckCheck, Search, Trash2 } from 'lucide-react';
import { motion } from 'motion/react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { Button, ConfirmDialog, Tabs, TextInput } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { AlertDto, AlertFilterDto } from '@/lib/contracts-alerts';
import { useNow } from '@/lib/hooks';
import { useAlerts, useAlertSummary, useClearResolvedAlerts, useMarkAlertsRead } from '@/lib/ipc-alerts';
import { LoadError } from '@/shell/LoadError';
import { Screen } from '@/shell/Screen';
import { useToasts } from '@/shell/toasts';
import { AlertItem } from './components/AlertItem';
import { AlertFilters } from './components/AlertFilters';
import { EMPTY_ALERT_FILTERS, type AlertChipFilters } from './model/filters';
import { AllClear } from './components/AllClear';
import { dayGroup, type DayGroup } from './model/text';
import { useAlertsUi } from './store';

type Tab = 'open' | 'all';
type Row = { kind: 'day'; key: string; group: DayGroup } | { kind: 'alert'; key: string; alert: AlertDto };

function useDebounced<T>(value: T, ms: number): T {
  const [v, setV] = useState(value);
  useEffect(() => {
    const id = setTimeout(() => setV(value), ms);
    return () => clearTimeout(id);
  }, [value, ms]);
  return v;
}

export default function AlertsScreen() {
  const { t } = useTranslation('alerts');
  const now = useNow(60_000);
  const { reduced } = useMotionPreference();
  const [tab, setTab] = useState<Tab>('open');
  const [chips, setChips] = useState<AlertChipFilters>(EMPTY_ALERT_FILTERS);
  const [search, setSearch] = useState('');
  const [confirmClear, setConfirmClear] = useState(false);
  const debounced = useDebounced(search, 200);
  const focusId = useAlertsUi((s) => s.focusId);
  const focus = useAlertsUi((s) => s.focus);
  const toast = useToasts((s) => s.push);
  // A focused alert may be resolved: show every state then.
  const effectiveTab: Tab = focusId ? 'all' : tab;
  const filter = useMemo<AlertFilterDto>(
    () => ({
      ...(effectiveTab === 'open' ? { openOnly: true } : {}),
      ...(chips.kinds.length ? { kinds: chips.kinds } : {}),
      ...(chips.severities.length ? { severities: chips.severities } : {}),
      ...(chips.serverId ? { serverId: chips.serverId } : {}),
      ...(chips.groupId ? { groupId: chips.groupId } : {}),
      ...(debounced.trim() ? { search: debounced.trim() } : {}),
    }),
    [effectiveTab, chips, debounced],
  );
  const query = useAlerts(filter);
  const summary = useAlertSummary().data;
  const markRead = useMarkAlertsRead();
  const clear = useClearResolvedAlerts();
  const items = useMemo(() => query.data?.pages.flatMap((p) => p.items) ?? [], [query.data]);
  const total = query.data?.pages[0]?.total ?? 0;
  const rows = useMemo<Row[]>(() => {
    const out: Row[] = [];
    let last: DayGroup | null = null;
    for (const a of items) {
      const g = dayGroup(a.lastAt, now);
      if (g !== last) {
        out.push({ kind: 'day', key: `day-${g}`, group: g });
        last = g;
      }
      out.push({ kind: 'alert', key: a.id, alert: a });
    }
    return out;
  }, [items, now]);
  const scrollRef = useRef<HTMLDivElement>(null);
  // eslint-disable-next-line react-hooks/incompatible-library -- TanStack Virtual instance, read during render only
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: (i) => (rows[i]?.kind === 'day' ? 36 : 122),
    overscan: 6,
    getItemKey: (i) => rows[i]?.key ?? i,
  });
  const virtualItems = virtualizer.getVirtualItems();

  // More pages when the end is near.
  const lastIndex = virtualItems.at(-1)?.index ?? 0;
  useEffect(() => {
    if (lastIndex >= rows.length - 4 && query.hasNextPage && !query.isFetchingNextPage) void query.fetchNextPage();
  }, [lastIndex, rows.length, query]);

  // The focused alert: scrolled into view, highlighted for a few seconds.
  useEffect(() => {
    if (!focusId) return;
    const index = rows.findIndex((r) => r.kind === 'alert' && r.alert.id === focusId);
    if (index >= 0) virtualizer.scrollToIndex(index, { align: 'center' });
    const id = setTimeout(() => focus(null), 4_000);
    return () => clearTimeout(id);
  }, [focusId, rows, virtualizer, focus]);

  const filtered = chips.kinds.length + chips.severities.length > 0 || chips.serverId !== null || chips.groupId !== null || debounced.trim() !== '';
  const calm = !query.isLoading && total === 0 && effectiveTab === 'open' && !filtered;

  return (
    <Screen
      back="schematic"
      title={t('view.title')}
      summary={<span>{t('view.subtitle')}</span>}
      fixedBody
      actions={
        <>
          <Button
            variant="secondary"
            icon={<CheckCheck size={14} aria-hidden />}
            disabled={!summary || summary.unread === 0 || markRead.isPending}
            onClick={() => markRead.mutate(undefined, { onSuccess: (n) => n === 0 && toast({ tone: 'neutral', text: t('view.markedNone') }) })}
            data-testid="alerts-mark-all"
          >
            {t('view.markAll')}
          </Button>
          <Button variant="ghost" icon={<Trash2 size={14} aria-hidden />} onClick={() => setConfirmClear(true)} data-testid="alerts-clear-resolved">
            {t('view.clearResolved')}
          </Button>
        </>
      }
      toolbar={
        <div className="flex flex-col gap-1 pb-2">
          <Tabs
            label={t('view.title')}
            idPrefix="alerts"
            value={effectiveTab}
            onChange={(v) => {
              focus(null);
              setTab(v);
            }}
            items={[
              { value: 'open', label: t('view.tabs.open'), ...(summary ? { badge: <span className="num text-xs text-fg-3">{summary.open}</span> } : {}) },
              { value: 'all', label: t('view.tabs.all') },
            ]}
          />
          <div className="flex flex-wrap items-center gap-3 py-2">
            <AlertFilters value={chips} onChange={setChips} />
            <div className="relative ml-auto w-72">
              <Search size={14} className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-fg-3" aria-hidden />
              <TextInput
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder={t('view.search')}
                aria-label={t('view.search')}
                className="pl-8"
                data-testid="alerts-search"
              />
            </div>
          </div>
        </div>
      }
    >
      <div id={`alerts-${effectiveTab}`} role="tabpanel" className="flex min-h-0 flex-1 flex-col">
        {query.isError ? (
          <LoadError error={query.error} onRetry={() => void query.refetch()} />
        ) : calm ? (
          <AllClear />
        ) : !query.isLoading && total === 0 ? (
          <p className="py-16 text-center text-sm text-fg-3">{t('view.noMatch')}</p>
        ) : (
          <>
            <p className="pb-2 text-xs text-fg-3" aria-live="polite">
              {t('view.count', { count: total })}
            </p>
            <div ref={scrollRef} className="min-h-0 flex-1 overflow-y-auto overscroll-contain pr-1" data-testid="alerts-list">
              <div style={{ height: virtualizer.getTotalSize(), position: 'relative' }}>
                {virtualItems.map((v) => {
                  const row = rows[v.index];
                  if (!row) return null;
                  return (
                    <div
                      key={v.key}
                      data-index={v.index}
                      ref={virtualizer.measureElement}
                      className="absolute inset-x-0 top-0"
                      style={{ transform: `translateY(${v.start}px)` }}
                    >
                      {row.kind === 'day' ? (
                        <h2 className="px-1 pt-3 pb-2 text-xs font-semibold tracking-wide text-fg-3 uppercase">{t(`groups.${row.group}`)}</h2>
                      ) : (
                        <motion.div
                          className="pb-2"
                          initial={{ opacity: 0, y: reduced ? 0 : -6 }}
                          animate={{ opacity: 1, y: 0 }}
                          transition={reduced ? reducedPreset : spring.soft}
                        >
                          <AlertItem alert={row.alert} focused={row.alert.id === focusId} />
                        </motion.div>
                      )}
                    </div>
                  );
                })}
              </div>
            </div>
          </>
        )}
      </div>
      <ConfirmDialog
        open={confirmClear}
        onOpenChange={setConfirmClear}
        title={t('view.clearResolved')}
        confirmLabel={t('view.clearResolved')}
        pending={clear.isPending}
        onConfirm={() =>
          clear.mutate(undefined, {
            onSuccess: (n) => {
              setConfirmClear(false);
              toast({ tone: 'ok', text: t('view.cleared', { count: n }) });
            },
          })
        }
      >
        {t('view.clearConfirm')}
      </ConfirmDialog>
    </Screen>
  );
}
