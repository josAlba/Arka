/**
 * Copies log (SDD §8.1): every version, deleted ones included as ghosts,
 * grouped by day in a virtualized list with a sticky day header. A row opens
 * in place to show location, full hash and actions.
 */
import { ServerName } from '@/shell/IdentityMark';
import { useServerIdentity } from '@/shell/identity';
import { useVirtualizer } from '@tanstack/react-virtual';
import {
  CalendarClock,
  Check,
  Copy,
  Database,
  FileArchive,
  FileSearch,
  FileText,
  FlaskConical,
  Folder,
  FolderOpen,
  GitCompareArrows,
  Hand,
  Lock,
  MoreHorizontal,
  Pin,
  PinOff,
  RotateCcw,
  ScrollText,
  ShieldCheck,
  Telescope,
  Trash2,
  Wrench,
} from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useDismissOnOutside } from '@/lib/useDismissOnOutside';
import { useEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset, smooth } from '@/design-system/motion';
import { Badge, Button, IconButton, Menu, Skeleton, Tooltip } from '@/design-system/primitives';
import { TONE_TEXT } from '@/design-system/tone';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { VersionDto, VersionTrigger } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { formatBytes, formatClock, formatDateTime, formatDuration, formatNumber, formatPercent } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useActivity, useCapabilities, usePinVersion, useRevealInFinder, useVersions } from '@/lib/ipc';
import { useVerifyNow } from '../hooks/useVerifyNow';
import { useRepairVersion } from '../hooks/useRepairVersion';
import { useExportZip } from '../hooks/useExportZip';
import { DrillBadge } from '@/features/drill/components/DrillBadge';
import { DrillPanel } from '@/features/drill/components/DrillPanel';
import { activeDrillOf } from '@/features/drill/model/drill';
import type { ActiveDrillDto } from '@/lib/contracts-drill';
import { useDrillStatus, useStartDrill } from '@/lib/ipc-drill';
import { restoreVersion } from '@/features/restore/entry';
import { ExploreButton } from '@/features/data-explorer/components/ExploreButton';
import { exploreBlock, exploreVersion } from '@/features/data-explorer/entry';
import { LoadError } from '@/shell/LoadError';
import { useToasts } from '@/shell/toasts';
import { useClipboard } from '../hooks/useClipboard';
import { useVersionFilter } from '../hooks/useCatalogFilters';
import { STATUS_TONE, statusOf } from '../model/labels';
import { CopiesList, CopiesStrip } from '@/features/destinations/components/VersionCopies';
import { showsCopies } from '@/features/destinations/model/copies';
import { groupByDay, isIncremental, savings, shortHash } from '../model/rows';
import { IncrementalBadge } from '@/features/incremental/components/IncrementalBadge';
import { DedupStatsList } from '@/features/incremental/components/DedupStatsList';
import { reusedShare } from '@/features/incremental/model';
import type { DedupStatsDto } from '@/lib/contracts';
import { useSticky } from '../hooks/useSticky';
import { useCatalogUi } from '../store';
import { DayHeader, DAY_HEADER_H } from './DayHeader';
import { DeleteVersionDialog } from './DeleteVersionDialog';
import { RepairButton } from './RepairButton';
import { StatusIcon } from './icons';

const ROW_H = 56;
export const VERSION_GRID =
  'grid grid-cols-[44px_minmax(148px,1.4fr)_minmax(150px,188px)_72px_minmax(92px,1fr)_minmax(104px,112px)_minmax(98px,102px)_minmax(124px,170px)_minmax(76px,92px)] items-center gap-x-4';

const TRIGGER_ICON: Record<VersionTrigger, typeof Hand> = { scheduled: CalendarClock, manual: Hand, retry: RotateCcw };

export function VersionsList() {
  const { t } = useTranslation();
  const filter = useVersionFilter();
  const query = useVersions(filter);
  const items = useMemo(() => query.data?.pages.flatMap((p) => p.items) ?? [], [query.data]);
  const rows = useMemo(
    () => groupByDay(items, (v) => v.createdAt, (v) => v.id, (v) => (v.status === 'deleted' ? 0 : v.storedSize)),
    [items],
  );
  const [expanded, setExpanded] = useState<string | null>(null);
  // A click outside the expanded row (or Escape) folds it; its own menu, dialogs and toasts do not.
  useDismissOnOutside(
    expanded !== null,
    (target) => expanded !== null && target.closest(`[data-version-item="${CSS.escape(expanded)}"]`) !== null,
    () => setExpanded(null),
  );
  const [toDelete, setToDelete] = useState<VersionDto | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  // Restore drills (SDD §10.11): "Probando restauración…" on the rows being tested.
  const drills = useDrillStatus();

  // TanStack Virtual returns a mutable instance; it is used only during render here.
  // eslint-disable-next-line react-hooks/incompatible-library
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

  const stickyHeader = useSticky(virtualizer.scrollOffset ?? 0, rows, virtualItems);

  if (query.isPending) return <ListSkeleton />;
  if (query.isError && !query.data) return <LoadError error={query.error} onRetry={() => void query.refetch()} />;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div
        role="row"
        className={cx(VERSION_GRID, 'h-8 shrink-0 border-b border-border-1 px-4 text-2xs font-medium text-fg-3')}
      >
        <span>{t('catalog.columns.time')}</span>
        <span>{t('catalog.columns.task')}</span>
        <span>{t('catalog.columns.size')}</span>
        <span>{t('catalog.columns.duration')}</span>
        <span>{t('catalog.columns.contents')}</span>
        <span>{t('catalog.columns.sha')}</span>
        <span>{t('catalog.columns.origin')}</span>
        <span>{t('catalog.columns.status')}</span>
        <span />
      </div>
      {rows.length === 0 ? (
        <EmptyList />
      ) : (
        <div ref={scrollRef} className="relative min-h-0 flex-1 overflow-y-auto overscroll-contain" data-testid="versions-scroll">
          {stickyHeader && (
            <div className="pointer-events-none sticky top-0 z-10 h-0">
              <div style={{ transform: `translateY(${stickyHeader.push}px)` }}>
                <DayHeader row={stickyHeader.row} unit="copies" floating />
              </div>
            </div>
          )}
          <div role="list" aria-label={t('catalog.tabs.versions')} style={{ height: virtualizer.getTotalSize(), position: 'relative' }}>
            {virtualItems.map((vi) => {
              const row = rows[vi.index];
              if (!row) return null;
              return (
                <div
                  key={vi.key}
                  data-index={vi.index}
                  ref={virtualizer.measureElement}
                  className="absolute inset-x-0 top-0"
                  style={{ transform: `translateY(${vi.start}px)` }}
                >
                  {row.kind === 'day' ? (
                    <DayHeader row={row} unit="copies" />
                  ) : (
                    <VersionRow
                      version={row.item}
                      drill={activeDrillOf(drills.data, row.item.id)}
                      expanded={expanded === row.item.id}
                      onToggle={() => setExpanded((cur) => (cur === row.item.id ? null : row.item.id))}
                      onDelete={() => setToDelete(row.item)}
                    />
                  )}
                </div>
              );
            })}
          </div>
          <p className="py-4 text-center text-xs text-fg-3" style={{ position: 'relative' }}>
            {isFetchingNextPage ? t('catalog.empty.loadingMore') : hasNextPage ? '' : t('catalog.empty.end')}
          </p>
        </div>
      )}
      <DeleteVersionDialog version={toDelete} onClose={() => setToDelete(null)} />
    </div>
  );
}

function VersionRow({
  version: v,
  drill,
  expanded,
  onToggle,
  onDelete,
}: {
  version: VersionDto;
  drill: ActiveDrillDto | undefined;
  expanded: boolean;
  onToggle: () => void;
  onDelete: () => void;
}) {
  const { t } = useTranslation();
  const { t: td } = useTranslation('destinations');
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const status = statusOf(v);
  const ghost = v.status === 'deleted';
  const save = savings(v.originalSize, v.storedSize);
  const dedup = isIncremental(v) ? v.dedup : undefined;
  const KindIcon = v.kind === 'database' ? Database : Folder;
  const TriggerIcon = TRIGGER_ICON[v.trigger];
  const pin = usePinTool(v);
  const verify = useVerifyNow(v);
  const repair = useRepairVersion(v);
  const finder = useFinderTool(v);
  const openReport = useCatalogUi((s) => s.openReport);
  const startDrill = useDrillTool(v);
  const exportZip = useExportZip(v);

  const onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.target !== e.currentTarget) return;
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      onToggle();
    }
  };

  return (
    <div role="listitem" className="px-0" data-version-item={v.id}>
      <div
        role="button"
        tabIndex={0}
        aria-expanded={expanded}
        aria-label={t('catalog.version.expand', { file: v.file })}
        data-version={v.id}
        data-status={status}
        onClick={onToggle}
        onKeyDown={onKey}
        className={cx(
          VERSION_GRID,
          'group relative min-h-14 rounded-md px-4 py-2 transition-colors hover:bg-hover',
          expanded && 'bg-hover',
        )}
      >
        <span className={cx('num text-sm text-fg-2', ghost && 'text-fg-3 line-through decoration-fg-3/60')}>{formatClock(v.createdAt, locale)}</span>

        <span className={cx('flex min-w-0 items-center gap-2.5', ghost && 'opacity-55')}>
          <span className="grid size-7 shrink-0 place-items-center rounded-sm bg-hover text-fg-2">
            <KindIcon size={14} aria-hidden />
          </span>
          <span className="flex min-w-0 flex-col">
            <span className="truncate text-sm font-medium text-fg-1">{v.planName}</span>
            <ServerChip serverId={v.serverId} name={v.serverName} />
          </span>
        </span>

        {dedup ? (
          <IncrementalSize version={v} stats={dedup} ghost={ghost} />
        ) : (
          <span className={cx('flex min-w-0 flex-col gap-1', ghost && 'opacity-55')}>
            <span className={cx('num truncate text-xs text-fg-1', ghost && 'line-through decoration-fg-3/60')}>
              {formatBytes(v.originalSize, locale)} <span className="text-fg-3">→</span> {formatBytes(v.storedSize, locale)}
              {v.copies?.some((c) => c.encrypted) && (
                <span className="ml-1 inline-flex align-[-1px] text-fg-2" data-testid="version-encrypted" role="img" aria-label={td('card.encrypted')} title={td('card.encrypted')}>
                  <Lock size={11} aria-hidden />
                </span>
              )}
            </span>
            <span className="flex items-center gap-2">
              <span className="h-1 w-14 overflow-hidden rounded-full bg-[var(--ring-track)]" aria-hidden>
                <motion.span
                  className="block h-full origin-left rounded-full bg-ok"
                  initial={false}
                  animate={{ scaleX: save }}
                  transition={reduced ? reducedPreset : smooth}
                />
              </span>
              <span className="tnum text-2xs text-fg-3">{t('catalog.version.saving', { percent: formatPercent(save, locale) })}</span>
            </span>
          </span>
        )}

        <span className={cx('num text-xs text-fg-2', ghost && 'opacity-55')}>{formatDuration(v.durationMs, locale)}</span>

        <span className={cx('truncate text-xs text-fg-2', ghost && 'opacity-55')} title={v.contents}>
          {v.contents}
        </span>

        <HashButton sha={v.sha256} dim={ghost} />

        <span className={cx('flex items-center gap-1.5 text-xs text-fg-2', ghost && 'opacity-55')}>
          <TriggerIcon size={12} aria-hidden className="shrink-0 text-fg-3" />
          {t(`panel.version.trigger.${v.trigger}`)}
        </span>

        <span className="flex min-w-0 flex-col items-start gap-0.5">
          <Badge tone={STATUS_TONE[status]} icon={<StatusIcon status={status} />} className="h-[22px]">
            {t(`catalog.filters.statuses.${status}`)}
          </Badge>
          {ghost && v.deletedReason && (
            <span className="max-w-full truncate text-2xs text-fg-3" title={v.deletedReason}>
              {v.deletedReason}
            </span>
          )}
          {!ghost && showsCopies(v.copies) && <CopiesStrip copies={v.copies} />}
          {!ghost && <DrillBadge version={v} active={drill} />}
        </span>

        <span className="flex items-center justify-end gap-0.5" onClick={(e) => e.stopPropagation()}>
          {v.status === 'available' && (
            <IconButton
              size="sm"
              label={t('restore.entry.restoreVersion')}
              icon={<RotateCcw size={14} />}
              onClick={() => restoreVersion(v)}
              className="opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
            />
          )}
          {v.status === 'available' && (
            <IconButton
              size="sm"
              label={v.pinned ? t('catalog.version.unpin') : t('catalog.version.pin')}
              aria-pressed={v.pinned}
              icon={v.pinned ? <Pin size={14} className="text-info" fill="currentColor" /> : <Pin size={14} />}
              disabled={pin.pending}
              onClick={pin.toggle}
              className={cx(!v.pinned && 'opacity-0 group-hover:opacity-100 focus-visible:opacity-100')}
            />
          )}
          <Menu
            trigger={<IconButton size="sm" label={t('catalog.version.actions', { file: v.file })} icon={<MoreHorizontal size={15} />} tooltip={false} />}
            items={[
              ...(v.status === 'available'
                ? [
                    {
                      key: 'pin',
                      label: v.pinned ? t('catalog.version.unpin') : t('catalog.version.pin'),
                      icon: v.pinned ? <PinOff size={14} /> : <Pin size={14} />,
                      onSelect: pin.toggle,
                    },
                  ]
                : []),
              ...(v.status === 'available' ? [{ key: 'restore', label: t('restore.entry.restoreVersion'), icon: <RotateCcw size={14} />, onSelect: () => restoreVersion(v) }] : []),
              { key: 'report', label: t('catalog.index.report.open'), icon: <FileText size={14} />, onSelect: () => openReport(v.id) },
              ...(v.kind === 'database'
                ? [{ key: 'explore', label: t('explorer.entry.open'), icon: <Telescope size={14} />, onSelect: () => exploreVersion(v.id), disabled: exploreBlock(v) !== null }]
                : []),
              ...(v.status === 'available'
                ? [{ key: 'drill', label: startDrill.label, icon: <FlaskConical size={14} />, onSelect: startDrill.start, disabled: startDrill.pending || drill !== undefined }]
                : []),
              ...(verify.available
                ? [{ key: 'verify', label: verify.pending ? t('ops.verify.running') : t('ops.verify.now'), icon: <ShieldCheck size={14} />, onSelect: verify.verify, disabled: verify.pending }]
                : []),
              ...(repair.available
                ? [{ key: 'repair', label: repair.pending ? t('ops.repair.running') : t('ops.repair.now'), icon: <Wrench size={14} />, onSelect: repair.repair, disabled: repair.pending }]
                : []),
              ...(exportZip.available
                ? [
                    {
                      key: 'exportZip',
                      label: exportZip.pending ? t('catalog.version.exportZipRunning') : t('catalog.version.exportZip'),
                      icon: <FileArchive size={14} />,
                      onSelect: exportZip.exportZip,
                      disabled: exportZip.pending,
                    },
                  ]
                : []),
              { key: 'finder', label: t('catalog.version.showInFinder'), icon: <FolderOpen size={14} />, onSelect: finder.reveal, disabled: !finder.available },
              ...(!ghost
                ? [{ key: 'delete', label: t('catalog.version.delete'), icon: <Trash2 size={14} />, onSelect: onDelete, danger: true, separatorBefore: true }]
                : []),
            ]}
          />
        </span>
      </div>
      <AnimatePresence initial={false}>
        {expanded && (
          <motion.div
            initial={{ opacity: 0, y: reduced ? 0 : -4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : quick}
          >
            <VersionDetails version={v} onDelete={onDelete} pin={pin} />
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}

/** "Mostrar en Finder": only with the desktop backend (the folder opens if the file is gone). */
function useFinderTool(v: VersionDto) {
  const { t } = useTranslation();
  const supported = useCapabilities().revealInFinder;
  const mutation = useRevealInFinder();
  const toast = useToasts((s) => s.push);
  return {
    supported,
    available: supported && v.status !== 'deleted' && !mutation.isPending,
    reveal: () =>
      mutation.mutate(v.id, { onError: (e) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }) }),
  };
}

/** "Probar restauración" from the menu of a row (SDD §10.11). */
function useDrillTool(v: VersionDto) {
  const { t } = useTranslation('drill');
  const { t: tApp } = useTranslation();
  const mutation = useStartDrill();
  const toast = useToasts((s) => s.push);
  return {
    label: t('action.start'),
    pending: mutation.isPending,
    start: () =>
      mutation.mutate(v.id, {
        onSuccess: () => toast({ tone: 'info', text: t('action.started', { plan: v.planName }) }),
        onError: (e) => toast({ tone: 'err', text: t('action.failed', { message: errorText(tApp, e) }) }),
      }),
  };
}

function usePinTool(v: VersionDto) {
  const { t } = useTranslation();
  const mutation = usePinVersion();
  const toast = useToasts((s) => s.push);
  return {
    pending: mutation.isPending,
    toggle: () =>
      mutation.mutate(
        { versionId: v.id, pinned: !v.pinned },
        {
          onSuccess: () => toast({ tone: v.pinned ? 'neutral' : 'info', text: v.pinned ? t('catalog.version.unpinned') : t('catalog.version.pinned') }),
          onError: (e) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }),
        },
      ),
  };
}

/**
 * The size column of an incremental version (SDD §8.1): "incremental · 120 MB nuevos de 4,2 GB",
 * with the share that was reused instead of the compression saving.
 */
function IncrementalSize({ version: v, stats, ghost }: { version: VersionDto; stats: DedupStatsDto; ghost: boolean }) {
  const { t } = useTranslation('incremental');
  const { t: td } = useTranslation('destinations');
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const share = reusedShare(stats);
  const unchanged = formatPercent(share, locale);
  const sizes = { new: formatBytes(stats.newStoredBytes, locale), total: formatBytes(stats.logicalBytes, locale) };
  const title = `${t('badge.version', sizes)} · ${t('badge.versionTitle', { read: formatNumber(stats.filesRead, locale), reused: formatNumber(stats.filesReused, locale), unchanged })}`;
  return (
    <span className={cx('flex min-w-0 flex-col gap-1', ghost && 'opacity-55')} title={title} data-testid="version-incremental">
      <span className={cx('num flex min-w-0 items-center gap-1.5 text-xs text-fg-1', ghost && 'line-through decoration-fg-3/60')}>
        <IncrementalBadge iconOnly title={title} />
        <span className="truncate">{t('badge.versionShort', sizes)}</span>
        {v.copies?.some((c) => c.encrypted) && (
          <span className="inline-flex shrink-0 text-fg-2" data-testid="version-encrypted" role="img" aria-label={td('card.encrypted')} title={td('card.encrypted')}>
            <Lock size={11} aria-hidden />
          </span>
        )}
      </span>
      <span className="flex items-center gap-2">
        <span className="h-1 w-14 overflow-hidden rounded-full bg-[var(--ring-track)]" aria-hidden>
          <motion.span className="block h-full origin-left rounded-full bg-info" initial={false} animate={{ scaleX: share }} transition={reduced ? reducedPreset : smooth} />
        </span>
        <span className="tnum text-2xs text-fg-3">{stats.fullRead ? t('badge.fullRead') : t('badge.versionUnchanged', { percent: unchanged })}</span>
      </span>
    </span>
  );
}

function HashButton({ sha, dim }: { sha: string; dim?: boolean }) {
  const { t } = useTranslation();
  const { copied, copy } = useClipboard();
  return (
    <Tooltip content={copied ? t('common.copied') : t('catalog.version.copyHash')}>
      <button
        type="button"
        onClick={(e) => {
          e.stopPropagation();
          copy(sha);
        }}
        aria-label={t('catalog.version.copyHash')}
        className={cx('num inline-flex w-fit items-center gap-1.5 rounded-sm px-1 py-0.5 text-xs text-fg-2 hover:bg-hover hover:text-fg-1', dim && 'opacity-55')}
      >
        {shortHash(sha)}
        {copied ? <Check size={11} className="text-ok" aria-hidden /> : <Copy size={11} className="text-fg-3" aria-hidden />}
      </button>
    </Tooltip>
  );
}

function VersionDetails({ version: v, onDelete, pin }: { version: VersionDto; onDelete: () => void; pin: ReturnType<typeof usePinTool> }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const path = useClipboard();
  const hash = useClipboard();
  const openRun = useCatalogUi((s) => s.openRun);
  const runId = useRunIdOf(v);
  const finder = useFinderTool(v);
  const ghost = v.status === 'deleted';
  const verify = useVerifyNow(v);
  const status = statusOf(v);

  const facts: [string, ReactNode][] = [
    [t('catalog.version.created'), formatDateTime(v.createdAt, locale)],
    [t('catalog.version.original'), formatBytes(v.originalSize, locale)],
    [t('catalog.version.stored'), formatBytes(v.storedSize, locale)],
    [t('catalog.columns.duration'), formatDuration(v.durationMs, locale)],
    [t('catalog.columns.contents'), <span className="font-sans">{v.contents}</span>],
    [
      t('catalog.columns.origin'),
      <span className="font-sans">
        {t(`panel.version.trigger.${v.trigger}`)} · {v.warnings > 0 ? t('catalog.version.warnings', { count: v.warnings }) : t('catalog.version.noWarnings')}
      </span>,
    ],
  ];

  return (
    <div className="mx-4 mb-3 grid grid-cols-[1fr_auto] gap-x-8 gap-y-4 rounded-md border border-border-1 bg-bg-1 px-5 py-4" onClick={(e) => e.stopPropagation()}>
      <div className="flex min-w-0 flex-col gap-4">
        {(ghost || status === 'corrupt' || status === 'missing') && (
          <p className="flex items-center gap-2 text-xs" style={{ color: TONE_TEXT[STATUS_TONE[status]] }}>
            <StatusIcon status={status} />
            <span className="text-fg-2">
              {ghost ? t('catalog.version.ghost') : status === 'missing' ? t('ops.verify.missing', { file: v.file }) : t('catalog.version.corrupt')}
              {ghost && v.deletedReason && <span className="text-fg-3"> · {v.deletedReason}</span>}
            </span>
          </p>
        )}
        <div className="min-w-0">
          <p className="text-2xs text-fg-3">{t('catalog.version.location')}</p>
          <div className="mt-1 flex min-w-0 items-center gap-2">
            <code className={cx('num min-w-0 truncate text-xs text-fg-1', ghost && 'text-fg-3 line-through')} title={v.absolutePath}>
              {v.absolutePath}
            </code>
            <IconButton
              size="sm"
              label={path.copied ? t('common.copied') : t('catalog.version.copyPath')}
              icon={path.copied ? <Check size={13} className="text-ok" /> : <Copy size={13} />}
              onClick={() => path.copy(v.absolutePath)}
            />
          </div>
        </div>
        {showsCopies(v.copies) && <CopiesList copies={v.copies} />}
        <div className="min-w-0">
          <p className="text-2xs text-fg-3">{t('catalog.columns.sha')}</p>
          <div className="mt-1 flex min-w-0 items-center gap-2">
            <code className="num min-w-0 text-2xs break-all text-fg-2">{v.sha256}</code>
            <IconButton
              size="sm"
              label={hash.copied ? t('common.copied') : t('catalog.version.copyHash')}
              icon={hash.copied ? <Check size={13} className="text-ok" /> : <Copy size={13} />}
              onClick={() => hash.copy(v.sha256)}
            />
          </div>
        </div>
        <dl className="grid grid-cols-3 gap-x-6 gap-y-3 xl:grid-cols-6">
          {facts.map(([k, val]) => (
            <div key={k} className="min-w-0">
              <dt className="text-2xs text-fg-3">{k}</dt>
              <dd className="num mt-0.5 truncate text-xs text-fg-1">{val}</dd>
            </div>
          ))}
        </dl>
        {v.dedup && <DedupStatsList stats={v.dedup} />}
        <IndexActions version={v} />
        {!ghost && <DrillPanel version={v} />}
      </div>
      <div className="flex flex-col items-stretch gap-2">
        {v.status === 'available' && (
          <Button size="sm" variant="primary" icon={<RotateCcw size={13} aria-hidden />} onClick={() => restoreVersion(v)}>
            {t('restore.entry.restoreVersion')}
          </Button>
        )}
        {v.status === 'available' && (
          <Button size="sm" icon={v.pinned ? <PinOff size={13} aria-hidden /> : <Pin size={13} aria-hidden />} disabled={pin.pending} onClick={pin.toggle}>
            {v.pinned ? t('catalog.version.unpin') : t('catalog.version.pin')}
          </Button>
        )}
        <RepairButton version={v} />
        {verify.available && (
          <Button size="sm" icon={<ShieldCheck size={13} aria-hidden />} disabled={verify.pending} onClick={verify.verify}>
            {verify.pending ? t('ops.verify.running') : t('ops.verify.now')}
          </Button>
        )}
        <Tooltip content={runId ? t('catalog.version.viewRun') : t('catalog.version.runNotFound')}>
          <span className="inline-flex">
            <Button size="sm" className="w-full" icon={<ScrollText size={13} aria-hidden />} disabled={!runId} onClick={() => runId && openRun(runId)}>
              {t('catalog.version.viewRun')}
            </Button>
          </span>
        </Tooltip>
        {finder.supported ? (
          <Button size="sm" className="w-full" icon={<FolderOpen size={13} aria-hidden />} disabled={!finder.available} onClick={finder.reveal}>
            {t('catalog.version.showInFinder')}
          </Button>
        ) : (
          <Tooltip content={t('common.desktopOnly')}>
            <span className="inline-flex" tabIndex={0}>
              <Button size="sm" className="w-full" icon={<FolderOpen size={13} aria-hidden />} disabled>
                {t('catalog.version.showInFinder')}
              </Button>
            </span>
          </Tooltip>
        )}
        {!ghost && (
          <Button size="sm" variant="danger" icon={<Trash2 size={13} aria-hidden />} onClick={onDelete}>
            {t('catalog.version.delete')}
          </Button>
        )}
      </div>
    </div>
  );
}

/** The run that produced a version: its "succeeded" journal entry carries both ids. */
function useRunIdOf(v: VersionDto): string | undefined {
  const filter = useMemo(() => {
    const at = Date.parse(v.createdAt);
    return {
      planIds: [v.planId],
      categories: ['run' as const],
      from: new Date(at - 12 * 3_600_000).toISOString(),
      to: new Date(at + 60_000).toISOString(),
    };
  }, [v.createdAt, v.planId]);
  const q = useActivity(filter);
  // The real backend sends it with the version; the journal is the fallback (mock).
  return v.runId ?? q.data?.pages[0]?.items.find((a) => a.versionId === v.id)?.runId;
}

function EmptyList() {
  const { t } = useTranslation();
  return (
    <div className="grid flex-1 place-items-center py-16 text-center">
      <div>
        <p className="text-md font-medium text-fg-1">{t('catalog.empty.title')}</p>
        <p className="mt-1 text-sm text-fg-3">{t('catalog.empty.body')}</p>
      </div>
    </div>
  );
}

export function ListSkeleton() {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-2 pt-4" aria-busy aria-label={t('catalog.empty.loading')}>
      {Array.from({ length: 7 }, (_, i) => (
        <Skeleton key={i} className="h-12 w-full" />
      ))}
    </div>
  );
}

/** The server of a version, with its identity (icon in its colour). */
function ServerChip({ serverId, name }: { serverId: string; name: string }) {
  const server = useServerIdentity(serverId);
  return <ServerName name={name} identity={server?.identity} {...(server ? { accesses: server.accesses } : {})} size={13} className="inline-flex min-w-0 items-center gap-1 truncate text-2xs text-fg-3" />;
}

/** Version index (SDD §12.3): the report, a comparison and the search across versions. */
function IndexActions({ version: v }: { version: VersionDto }) {
  const { t } = useTranslation();
  const openReport = useCatalogUi((s) => s.openReport);
  const openCompare = useCatalogUi((s) => s.openCompare);
  const openFileSearch = useCatalogUi((s) => s.openFileSearch);
  return (
    <div className="flex flex-wrap items-center gap-2 border-t border-border-1 pt-3">
      <Button size="sm" icon={<FileText size={13} aria-hidden />} onClick={() => openReport(v.id)}>
        {t('catalog.index.report.open')}
      </Button>
      {v.kind === 'database' && <ExploreButton versionId={v.id} block={exploreBlock(v)} />}
      {v.status !== 'deleted' && (
        <Button size="sm" icon={<GitCompareArrows size={13} aria-hidden />} onClick={() => openCompare(v)}>
          {t('catalog.index.compare.open')}
        </Button>
      )}
      {v.kind === 'files' && (
        <Button
          size="sm"
          variant="ghost"
          icon={<FileSearch size={13} aria-hidden />}
          onClick={() => openFileSearch({ planId: v.planId, planName: v.planName, serverId: v.serverId, serverName: v.serverName })}
        >
          {t('catalog.index.search.openLong')}
        </Button>
      )}
    </div>
  );
}
