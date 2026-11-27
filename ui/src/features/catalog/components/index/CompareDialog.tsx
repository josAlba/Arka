/**
 * "Comparar con…" (SDD §12.3): another version (same task by default) against this one, with
 * animated counters (added / modified / removed / unchanged), a proportional bar, the paged
 * list of changed files (filter by kind of change) and the tables that changed.
 */
import { ArrowRight, CircleDot, Database, Equal, FileText, GitCompareArrows, History, Minus, Plus } from 'lucide-react';
import { motion } from 'motion/react';
import { useMemo, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, smooth } from '@/design-system/motion';
import { CountUp, Dialog, IconButton, INPUT_CLASS, Segmented, Skeleton } from '@/design-system/primitives';
import { TONE_COLOR, TONE_TINT, type Tone } from '@/design-system/tone';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { CompareRequestDto, CompareSideDto, FileChange, VersionComparisonDto, VersionDto, VersionFilterDto } from '@/lib/contracts';
import { formatBytes, formatDateTime, formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useCompareVersions, useVersions } from '@/lib/ipc';
import { LoadError } from '@/shell/LoadError';
import { defaultOther, rowDelta, shares, tableCounts, type ChangeCounts } from '../../model/compare';
import { pageWindow } from '../../model/index-format';
import { shortHash } from '../../model/rows';
import { useCatalogUi } from '../../store';
import { ChangeBadge, EmptyNote, SectionTitle } from './bits';

const PAGE = 50;
type Filter = 'all' | FileChange;
type PickScope = 'plan' | 'all';

const COUNTERS: { key: keyof ChangeCounts; tone: Tone; icon: typeof Plus }[] = [
  { key: 'added', tone: 'ok', icon: Plus },
  { key: 'modified', tone: 'info', icon: CircleDot },
  { key: 'removed', tone: 'err', icon: Minus },
  { key: 'unchanged', tone: 'off', icon: Equal },
];

export function CompareDialog() {
  const { t } = useTranslation();
  const from = useCatalogUi((s) => s.compareFrom);
  const openCompare = useCatalogUi((s) => s.openCompare);
  return (
    <Dialog
      open={from !== null}
      onOpenChange={(o) => !o && openCompare(null)}
      size="sheet"
      icon={<GitCompareArrows size={17} />}
      title={t('catalog.index.compare.title')}
      description={from ? t('catalog.index.compare.description', { task: from.planName, server: from.serverName }) : undefined}
    >
      {from && <CompareBody key={from.id} from={from} />}
    </Dialog>
  );
}

function CompareBody({ from }: { from: VersionDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const openReport = useCatalogUi((s) => s.openReport);
  const [pickScope, setPickScope] = useState<PickScope>('plan');
  const filter = useMemo<VersionFilterDto>(
    () => (pickScope === 'plan' ? { planIds: [from.planId], statuses: ['available'] } : { kinds: [from.kind], statuses: ['available'] }),
    [pickScope, from.planId, from.kind],
  );
  const versions = useVersions(filter);
  const candidates = useMemo(() => (versions.data?.pages.flatMap((p) => p.items) ?? []).filter((v) => v.id !== from.id), [versions.data, from.id]);
  const [otherId, setOtherId] = useState<string | null>(null);
  const fallback = defaultOther(candidates, from);
  const other = otherId && candidates.some((v) => v.id === otherId) ? otherId : (fallback ?? null);
  const [change, setChangeRaw] = useState<Filter>('all');
  const [offset, setOffset] = useState(0);
  // A new version or a new filter starts at the first page.
  const setChange = (f: Filter) => {
    setChangeRaw(f);
    setOffset(0);
  };
  const pickOther = (id: string) => {
    setOtherId(id);
    setOffset(0);
  };

  const req = useMemo<CompareRequestDto | null>(
    () => (other ? { a: from.id, b: other, ...(change !== 'all' ? { change } : {}), page: { offset, limit: PAGE } } : null),
    [from.id, other, change, offset],
  );
  const q = useCompareVersions(req);

  return (
    <div className="flex flex-col gap-6">
      <div className="sticky top-0 z-10 -mx-6 flex flex-wrap items-center gap-3 border-b border-border-1 bg-bg-1 px-6 pb-4">
        <label className="text-xs font-medium text-fg-2" htmlFor="compare-with">
          {t('catalog.index.compare.with')}
        </label>
        <div className="w-[400px] max-w-full">
          <select
            id="compare-with"
            data-autofocus
            className={cx(INPUT_CLASS, 'num cursor-pointer text-xs')}
            value={other ?? ''}
            disabled={candidates.length === 0}
            onChange={(e) => pickOther(e.target.value)}
          >
            {candidates.map((v) => (
              <option key={v.id} value={v.id}>
                {formatDateTime(v.createdAt, locale)} · {v.planName} · {v.contents}
              </option>
            ))}
          </select>
        </div>
        <Segmented<PickScope>
          size="sm"
          value={pickScope}
          onChange={setPickScope}
          label={t('catalog.index.compare.pickScope')}
          options={[
            { value: 'plan', label: t('catalog.index.compare.scopePlan') },
            { value: 'all', label: t('catalog.index.compare.scopeAll') },
          ]}
        />
      </div>
      {versions.data && candidates.length === 0 ? (
        <EmptyNote icon={<GitCompareArrows size={16} aria-hidden />} body={t('catalog.index.compare.noOthers')} />
      ) : q.isError && !q.data ? (
        <LoadError error={q.error} onRetry={() => void q.refetch()} />
      ) : !q.data ? (
        <div className="flex flex-col gap-3" aria-busy aria-label={t('catalog.index.compare.loading')}>
          <Skeleton className="h-16 w-full" />
          <Skeleton className="h-24 w-full" />
          <Skeleton className="h-64 w-full" />
        </div>
      ) : (
        <Comparison
          res={q.data}
          fromId={from.id}
          kind={from.kind}
          change={change}
          onChange={setChange}
          offset={offset}
          onPage={setOffset}
          stale={q.isPlaceholderData}
          onOpen={(id) => openReport(id)}
        />
      )}
    </div>
  );
}

function Side({ side, label, isThis, onOpen }: { side: CompareSideDto; label: string; isThis: boolean; onOpen: () => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  return (
    <div className="flex min-w-0 flex-1 items-center gap-3 rounded-md border border-border-1 bg-bg-2 px-4 py-3" data-side={side.versionId}>
      <div className="min-w-0 flex-1">
        <p className="text-[11px] text-fg-3">
          {label}
          {isThis && <span className="ml-1.5 rounded-full bg-hover px-1.5 py-px text-[10px] text-fg-2">{t('catalog.index.compare.this')}</span>}
        </p>
        <p className="num mt-0.5 truncate text-sm font-medium text-fg-1">{formatDateTime(side.createdAt, locale)}</p>
        <p className="truncate text-xs text-fg-3">{side.planName}</p>
      </div>
      {!side.hasIndex && <History size={14} aria-label={t('catalog.index.report.noIndex.title')} className="shrink-0 text-fg-3" />}
      <IconButton size="sm" label={t('catalog.index.report.open')} icon={<FileText size={13} />} onClick={onOpen} />
    </div>
  );
}

interface ComparisonProps {
  res: VersionComparisonDto;
  fromId: string;
  kind: VersionDto['kind'];
  change: Filter;
  onChange: (f: Filter) => void;
  offset: number;
  onPage: (offset: number) => void;
  stale: boolean;
  onOpen: (versionId: string) => void;
}

function Comparison({ res, fromId, kind, change, onChange, offset, onPage, stale, onOpen }: ComparisonProps) {
  const { t } = useTranslation();
  const db = kind === 'database';
  const counts: ChangeCounts = db ? tableCounts(res.tables) : { added: res.added, modified: res.modified, removed: res.removed, unchanged: res.unchanged };
  return (
    <div className={cx('flex flex-col gap-6 transition-opacity duration-150', stale && 'opacity-60')} data-testid="comparison">
      <div className="flex items-center gap-3">
        <Side side={res.a} label={t('catalog.index.compare.older')} isThis={res.a.versionId === fromId} onOpen={() => onOpen(res.a.versionId)} />
        <ArrowRight size={16} aria-hidden className="shrink-0 text-fg-3" />
        <Side side={res.b} label={t('catalog.index.compare.newer')} isThis={res.b.versionId === fromId} onOpen={() => onOpen(res.b.versionId)} />
      </div>
      {!res.comparable ? (
        <EmptyNote icon={<History size={16} aria-hidden />} title={t('catalog.index.compare.notComparable.title')} body={t('catalog.index.compare.notComparable.body')} />
      ) : (
        <>
          <Counters counts={counts} db={db} addedBytes={db ? undefined : res.addedBytes} removedBytes={db ? undefined : res.removedBytes} />
          {!db && <FileList res={res} change={change} onChange={onChange} offset={offset} onPage={onPage} />}
          {(db || res.tables.length > 0) && <TableList res={res} />}
        </>
      )}
    </div>
  );
}

function Counters({ counts, db, addedBytes, removedBytes }: { counts: ChangeCounts; db: boolean; addedBytes: number | undefined; removedBytes: number | undefined }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const share = shares(counts);
  const bytes: Partial<Record<keyof ChangeCounts, ReactNode>> = {
    ...(addedBytes ? { added: `+${formatBytes(addedBytes, locale)}` } : {}),
    ...(removedBytes ? { removed: `−${formatBytes(removedBytes, locale)}` } : {}),
  };
  // Where each segment starts (cumulative shares, in the order of the counters).
  const starts = COUNTERS.map((_, i) => COUNTERS.slice(0, i).reduce((sum, c) => sum + share[c.key], 0));
  return (
    <section aria-label={t('catalog.index.compare.counters.label')} className="flex flex-col gap-3">
      <div className="grid grid-cols-4 gap-3">
        {COUNTERS.map(({ key, tone, icon: Icon }) => (
          <div key={key} className="rounded-md border border-border-1 bg-bg-2 px-4 py-3" data-counter={key} data-value={counts[key]}>
            <p className="flex items-center gap-1.5 text-xs text-fg-2">
              <span className="grid size-5 place-items-center rounded-full" style={{ background: TONE_TINT[tone], color: TONE_COLOR[tone] }}>
                <Icon size={11} strokeWidth={2.5} aria-hidden />
              </span>
              {db ? t(`catalog.index.compare.tableCounters.${key}`) : t(`catalog.index.compare.counters.${key}`)}
            </p>
            <p className="num mt-2 text-[26px] leading-none font-semibold tracking-[-0.02em]" style={{ color: key === 'unchanged' ? 'var(--fg-1)' : TONE_COLOR[tone] }}>
              <CountUp value={counts[key]} fromZero format={(n) => formatNumber(Math.round(n), locale)} />
            </p>
            <p className="num mt-1.5 h-4 text-[11px] text-fg-3">{bytes[key]}</p>
          </div>
        ))}
      </div>
      <div
        role="img"
        aria-label={t('catalog.index.compare.bar', {
          added: formatNumber(counts.added, locale),
          modified: formatNumber(counts.modified, locale),
          removed: formatNumber(counts.removed, locale),
          unchanged: formatNumber(counts.unchanged, locale),
        })}
        className="relative h-2 overflow-hidden rounded-full bg-[var(--ring-track)]"
      >
        {COUNTERS.map(({ key, tone }, i) => {
          const x = starts[i] ?? 0;
          return (
            <motion.span
              key={key}
              className="absolute inset-y-0 left-0 w-full origin-left"
              style={{ background: key === 'unchanged' ? 'var(--border-2)' : TONE_COLOR[tone], x: `${x * 100}%` }}
              initial={{ scaleX: reduced ? share[key] : 0 }}
              animate={{ scaleX: share[key] }}
              transition={reduced ? reducedPreset : smooth}
            />
          );
        })}
      </div>
    </section>
  );
}

function FileList({ res, change, onChange, offset, onPage }: Pick<ComparisonProps, 'res' | 'change' | 'onChange' | 'offset' | 'onPage'>) {
  const { t } = useTranslation();
  const locale = useLocale();
  const win = pageWindow(res.files.offset, res.files.items.length, res.files.total);
  const total = { all: res.added + res.modified + res.removed, added: res.added, modified: res.modified, removed: res.removed };
  const size = (n: number | undefined) => (n === undefined ? '—' : formatBytes(n, locale));
  return (
    <section aria-label={t('catalog.index.compare.files')}>
      <div className="mb-3 flex items-center gap-3">
        <h3 className="text-sm font-semibold text-fg-1">{t('catalog.index.compare.files')}</h3>
        <Segmented<Filter>
          size="sm"
          value={change}
          onChange={onChange}
          label={t('catalog.index.compare.filter.label')}
          options={(['all', 'added', 'modified', 'removed'] as const).map((f) => ({
            value: f,
            label: (
              <>
                {t(`catalog.index.compare.filter.${f}`)}
                <span className="num text-fg-3">{formatNumber(total[f], locale)}</span>
              </>
            ),
            disabled: f !== 'all' && total[f] === 0,
          }))}
        />
        <span className="num ml-auto text-xs text-fg-3">{t('catalog.index.compare.page', { from: win.from, to: win.to, total: res.files.total })}</span>
        <IconButton size="sm" label={t('catalog.index.compare.prev')} icon={<ArrowRight size={13} className="rotate-180" />} disabled={offset === 0} onClick={() => onPage(Math.max(0, offset - PAGE))} />
        <IconButton size="sm" label={t('catalog.index.compare.next')} icon={<ArrowRight size={13} />} disabled={offset + PAGE >= res.files.total} onClick={() => onPage(offset + PAGE)} />
      </div>
      {res.files.items.length === 0 ? (
        <EmptyNote icon={<Equal size={16} aria-hidden />} body={t('catalog.index.compare.empty')} />
      ) : (
        <ul className="overflow-hidden rounded-md border border-border-1" data-testid="diff-files">
          {res.files.items.map((d) => (
            <li
              key={d.path}
              data-diff={d.change}
              className="grid grid-cols-[112px_minmax(0,1fr)_170px_190px_116px] items-center gap-3 border-b border-border-1/60 px-3 py-1.5 last:border-b-0 hover:bg-hover"
            >
              <ChangeBadge change={d.change} />
              <span className="num truncate text-xs text-fg-1" title={d.path}>
                {d.path}
              </span>
              <span className="num text-right text-[11px] text-fg-2">
                {d.change === 'modified' ? (
                  <>
                    {size(d.sizeA)} <span className="text-fg-3">→</span> {size(d.sizeB)}
                  </>
                ) : (
                  size(d.sizeB ?? d.sizeA)
                )}
              </span>
              <span className="num truncate text-[11px] text-fg-3">
                {d.change === 'modified'
                  ? `${d.sha256A ? shortHash(d.sha256A) : '—'} → ${d.sha256B ? shortHash(d.sha256B) : '—'}`
                  : shortHash(d.sha256B ?? d.sha256A ?? '—')}
              </span>
              <span className="num truncate text-[11px] text-fg-3">{d.mtimeB ?? d.mtimeA ? formatDateTime(d.mtimeB ?? d.mtimeA ?? '', locale) : '—'}</span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

function TableList({ res }: { res: VersionComparisonDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const changed = res.tables.filter((tb) => tb.change !== undefined);
  return (
    <section aria-label={t('catalog.index.compare.tables')}>
      <SectionTitle aside={t('catalog.index.tables.count', { count: changed.length })}>{t('catalog.index.compare.tables')}</SectionTitle>
      {changed.length === 0 ? (
        <EmptyNote icon={<Database size={16} aria-hidden />} body={t('catalog.index.compare.tablesNone')} />
      ) : (
        <ul className="overflow-hidden rounded-md border border-border-1" data-testid="diff-tables">
          {changed.map((tb) => {
            const delta = rowDelta(tb.rowsA, tb.rowsB);
            return (
              <li key={tb.name} data-table-diff={tb.name} className="grid grid-cols-[112px_minmax(0,1fr)_260px_160px] items-center gap-3 border-b border-border-1/60 px-3 py-1.5 last:border-b-0">
                {tb.change && <ChangeBadge change={tb.change} />}
                <span className="num truncate text-xs text-fg-1">{tb.name}</span>
                <span className="num text-right text-[11px] text-fg-2">
                  {tb.rowsA === undefined ? '—' : formatNumber(tb.rowsA, locale)} <span className="text-fg-3">→</span>{' '}
                  {tb.rowsB === undefined ? '—' : formatNumber(tb.rowsB, locale)}
                  {delta.sign !== 'same' && (
                    <span className={cx('ml-2', delta.sign === 'up' ? 'text-ok' : 'text-err')}>
                      {delta.sign === 'up' ? '+' : '−'}
                      {formatNumber(delta.value, locale)}
                    </span>
                  )}
                </span>
                <span className={cx('inline-flex items-center gap-1 text-[11px]', tb.contentChanged ? 'text-info' : 'text-fg-3')}>
                  {tb.contentChanged ? <CircleDot size={11} aria-hidden /> : <Equal size={11} aria-hidden />}
                  {tb.contentChanged ? t('catalog.index.compare.contentChanged') : t('catalog.index.compare.contentSame')}
                </span>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
