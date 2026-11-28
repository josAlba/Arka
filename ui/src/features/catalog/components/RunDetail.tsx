/**
 * Detail of a run (SDD §14.4): facts, a Gantt of the pipeline phases
 * (Preparing … Cleanup) and the detailed log (virtualized, filtered by level).
 */
import { useQueryClient } from '@tanstack/react-query';
import { useVirtualizer } from '@tanstack/react-virtual';
import { Check, Copy, LoaderCircle, Search, X } from 'lucide-react';
import { motion } from 'motion/react';
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { navigate } from '@/app/router';
import { cx } from '@/design-system/cx';
import { draw, reduced as reducedPreset, stagger } from '@/design-system/motion';
import { Badge, IconButton, Skeleton, TextInput } from '@/design-system/primitives';
import { TONE_COLOR, TONE_TINT } from '@/design-system/tone';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { LogLevel, RunDetailDto, RunState } from '@/lib/contracts';
import { formatDateTime, formatDuration } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { queryKeys, useRunDetail } from '@/lib/ipc';
import { LoadError } from '@/shell/LoadError';
import '../catalog.css';
import { useClipboard } from '../hooks/useClipboard';
import { useDebounced } from '../hooks/useDebounced';
import { rangeOf, toggle } from '../model/filters';
import { formatTick, ganttBars, ganttTicks, type GanttBar } from '../model/gantt';
import { LOG_TONE, PHASE_COLOR, STATE_TONE } from '../model/labels';
import { EMPTY_FILTERS, useCatalogUi } from '../store';
import { LogLevelIcon } from './icons';

/** Durations of a run: sub-second phases read "0,3 s" instead of "0 s". */
function runDuration(ms: number, locale: string): string {
  if (ms >= 1_000) return formatDuration(ms, locale);
  return new Intl.NumberFormat(locale, { style: 'unit', unit: 'second', unitDisplay: 'short', maximumFractionDigits: 1 }).format(ms / 1000);
}

const LIVE: ReadonlySet<RunState> = new Set(['queued', 'running', 'retrying', 'cancelling']);

/** Live runs refresh every second (phase durations grow). */
function useLiveRefresh(runId: string, live: boolean): void {
  const client = useQueryClient();
  useEffect(() => {
    if (!live) return;
    const id = setInterval(() => void client.invalidateQueries({ queryKey: queryKeys.run(runId) }), 1_000);
    return () => clearInterval(id);
  }, [client, runId, live]);
}

export function RunDetailBody({ runId }: { runId: string }) {
  const { t } = useTranslation();
  const q = useRunDetail(runId);
  const live = q.data ? LIVE.has(q.data.state) : false;
  useLiveRefresh(runId, live);
  if (q.isError && !q.data) return <LoadError error={q.error} onRetry={() => void q.refetch()} />;
  if (!q.data) {
    return (
      <div className="flex flex-col gap-3 py-2" aria-busy aria-label={t('catalog.run.loading')}>
        <Skeleton className="h-14 w-full" />
        <Skeleton className="h-48 w-full" />
        <Skeleton className="h-40 w-full" />
      </div>
    );
  }
  const run = q.data;
  return (
    <div className="flex flex-col gap-6">
      <Facts run={run} />
      {run.error && (
        <div className="rounded-sm border border-err/30 bg-tint-err px-3 py-2.5 text-sm leading-relaxed text-fg-1">
          <p className="mb-0.5 text-xs font-semibold text-err">{t('catalog.run.error')}</p>
          {run.error}
        </div>
      )}
      <Gantt run={run} />
      <RunLog run={run} />
    </div>
  );
}

function Facts({ run }: { run: RunDetailDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const openRun = useCatalogUi((s) => s.openRun);
  const setTab = useCatalogUi((s) => s.setTab);
  const setFilters = useCatalogUi((s) => s.setFilters);
  const items: [string, ReactNode][] = [
    [
      t('catalog.columns.status'),
      <Badge
        tone={STATE_TONE[run.state]}
        className="font-sans"
        icon={LIVE.has(run.state) ? <LoaderCircle size={12} className="loop-spin" aria-hidden /> : undefined}
      >
        {t(`catalog.run.states.${run.state}`)}
      </Badge>,
    ],
    [t('catalog.run.started'), formatDateTime(run.startedAt, locale)],
    [t('catalog.run.ended'), run.endedAt ? formatDateTime(run.endedAt, locale) : '—'],
    [t('catalog.run.duration'), runDuration(run.durationMs, locale)],
    [
      t('catalog.run.trigger'),
      <span className="font-sans">
        {t(`panel.version.trigger.${run.trigger}`)} · {t('catalog.run.attempt', { count: run.attempt })}
      </span>,
    ],
    [
      t('catalog.run.version'),
      run.versionId ? (
        <button
          type="button"
          className="truncate font-sans text-info hover:underline"
          onClick={() => {
            openRun(null);
            setTab('versions');
            setFilters({ ...EMPTY_FILTERS, planIds: [run.planId], range: rangeOf('day', Date.now(), Date.parse(run.endedAt ?? run.startedAt)) });
            navigate('catalog');
          }}
        >
          {t('catalog.run.openVersion')}
        </button>
      ) : (
        <span className="font-sans text-fg-3">{t('catalog.run.noVersion')}</span>
      ),
    ],
  ];
  return (
    <dl className="grid grid-cols-6 gap-x-5 rounded-md border border-border-1 bg-bg-2 px-4 py-3">
      {items.map(([k, v]) => (
        <div key={k} className="min-w-0">
          <dt className="text-[11px] text-fg-3">{k}</dt>
          <dd className="num mt-1 truncate text-sm text-fg-1">{v}</dd>
        </div>
      ))}
    </dl>
  );
}

function Gantt({ run }: { run: RunDetailDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const bars = useMemo(() => ganttBars(run.phases, run.startedAt, run.durationMs), [run.phases, run.startedAt, run.durationMs]);
  const total = Math.max(run.durationMs, ...bars.map((b) => 0 + b.durationMs));
  const ticks = useMemo(() => ganttTicks(total), [total]);
  return (
    <section aria-label={t('catalog.run.phases')}>
      <div className="mb-3 flex items-baseline justify-between">
        <h3 className="text-sm font-semibold text-fg-1">{t('catalog.run.phases')}</h3>
        <span className="num text-xs text-fg-3">{runDuration(run.durationMs, locale)}</span>
      </div>
      <div className="grid grid-cols-[132px_1fr_88px] gap-x-3">
        <div />
        <div className="relative h-5 text-[10px] text-fg-3" aria-hidden>
          {ticks.map((tick) => (
            <span key={tick} className="num absolute -translate-x-1/2" style={{ left: `${(tick / total) * 100}%` }}>
              {formatTick(tick)}
            </span>
          ))}
        </div>
        <div />
        {bars.map((bar, i) => (
          <GanttRow key={bar.phase} bar={bar} index={i} reduced={reduced} ticks={ticks} total={total} />
        ))}
      </div>
    </section>
  );
}

function GanttRow({ bar, index, reduced, ticks, total }: { bar: GanttBar; index: number; reduced: boolean; ticks: number[]; total: number }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const color = bar.outcome === 'failed' ? 'var(--line-err)' : PHASE_COLOR[bar.phase];
  const missing = bar.outcome === 'notReached';
  const label = t(`phase.${bar.phase}`);
  return (
    <>
      <span className={cx('flex h-8 items-center gap-2 text-xs', missing ? 'text-fg-3' : 'text-fg-1')}>
        <span className="size-2 shrink-0 rounded-full" style={{ background: missing ? 'var(--ring-track)' : color }} aria-hidden />
        <span className="truncate">{label}</span>
      </span>
      <div
        className="relative h-8"
        role="img"
        aria-label={
          missing
            ? `${label}: ${t('catalog.run.notReached')}`
            : t('catalog.run.phaseAria', { phase: label, duration: runDuration(bar.durationMs, locale) })
        }
      >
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
            transition={reduced ? reducedPreset : { ...draw, delay: 0.1 + index * stagger.nodes * 2 }}
          >
            {bar.outcome === 'running' && <span className="catalog-stripes" />}
            {bar.outcome === 'failed' && <X size={12} strokeWidth={3} className="relative mr-1 text-accent-fg" />}
          </motion.span>
        )}
      </div>
      <span className={cx('num flex h-8 items-center justify-end text-xs', missing ? 'text-fg-3' : bar.outcome === 'failed' ? 'text-err' : 'text-fg-2')}>
        {missing
          ? t('catalog.run.notReached')
          : bar.outcome === 'failed'
            ? t('catalog.run.phaseFailed')
            : bar.outcome === 'running'
              ? t('catalog.run.running')
              : runDuration(bar.durationMs, locale)}
      </span>
    </>
  );
}

const LEVELS: LogLevel[] = ['debug', 'info', 'warn', 'error'];
const LINE_H = 24;

/** The detailed log (also of a restore: same lines and path). */
export function RunLog({ run }: { run: Pick<RunDetailDto, 'log' | 'logPath'> }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const [levels, setLevels] = useState<LogLevel[]>([]);
  const [search, setSearch] = useState('');
  const query = useDebounced(search, 150).trim().toLowerCase();
  const pathCopy = useClipboard();
  const counts = useMemo(() => {
    const c: Record<LogLevel, number> = { debug: 0, info: 0, warn: 0, error: 0 };
    for (const l of run.log) c[l.level]++;
    return c;
  }, [run.log]);
  const lines = useMemo(
    () => run.log.filter((l) => (levels.length === 0 || levels.includes(l.level)) && (!query || l.message.toLowerCase().includes(query))),
    [run.log, levels, query],
  );
  const scrollRef = useRef<HTMLDivElement>(null);
  // eslint-disable-next-line react-hooks/incompatible-library -- TanStack Virtual instance, read during render only
  const virtualizer = useVirtualizer({ count: lines.length, getScrollElement: () => scrollRef.current, estimateSize: () => LINE_H, overscan: 12 });
  const time = new Intl.DateTimeFormat(locale, { hour: '2-digit', minute: '2-digit', second: '2-digit' });

  return (
    <section aria-label={t('catalog.run.log')} className="flex flex-col gap-3">
      <div className="flex items-center gap-3">
        <h3 className="text-sm font-semibold text-fg-1">{t('catalog.run.log')}</h3>
        <span className="text-xs text-fg-3">{t('catalog.run.logLines', { count: run.log.length })}</span>
        <div className="ml-2 flex items-center gap-1.5" role="group" aria-label={t('catalog.filters.level')}>
          {LEVELS.map((level) => {
            const on = levels.includes(level);
            const tone = LOG_TONE[level];
            return (
              <button
                key={level}
                type="button"
                aria-pressed={on}
                disabled={counts[level] === 0}
                onClick={() => setLevels((cur) => toggle(cur, level))}
                className={cx(
                  'inline-flex h-6 items-center gap-1.5 rounded-full border px-2 text-[11px] font-medium transition-colors duration-150 disabled:opacity-35',
                  on ? 'border-transparent text-fg-1' : 'border-border-1 text-fg-2 hover:border-border-2',
                )}
                style={on ? { background: TONE_TINT[tone], color: TONE_COLOR[tone] } : undefined}
              >
                <LogLevelIcon level={level} />
                {t(`catalog.run.levels.${level}`)}
                <span className="num text-fg-3">{counts[level]}</span>
              </button>
            );
          })}
        </div>
        <TextInput
          className="ml-auto w-56"
          type="search"
          aria-label={t('catalog.run.logSearch')}
          placeholder={t('catalog.run.logSearch')}
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          leading={<Search size={13} />}
        />
      </div>
      <div className="overflow-hidden rounded-md border border-border-1 bg-bg-0/70">
        <div className="flex items-center gap-2 border-b border-border-1 px-3 py-1.5">
          <code className="num min-w-0 flex-1 truncate text-[11px] text-fg-3">{run.logPath}</code>
          <IconButton
            size="sm"
            label={pathCopy.copied ? t('common.copied') : t('catalog.run.copyPath')}
            icon={pathCopy.copied ? <Check size={12} className="text-ok" /> : <Copy size={12} />}
            onClick={() => pathCopy.copy(run.logPath)}
          />
        </div>
        <div ref={scrollRef} className="h-56 overflow-y-auto overscroll-contain py-1" data-testid="run-log">
          {lines.length === 0 ? (
            <p className="py-8 text-center text-xs text-fg-3">{t('catalog.run.logEmpty')}</p>
          ) : (
            <ol style={{ height: virtualizer.getTotalSize(), position: 'relative' }}>
              {virtualizer.getVirtualItems().map((vi) => {
                const line = lines[vi.index];
                if (!line) return null;
                const tone = LOG_TONE[line.level];
                return (
                  <li
                    key={vi.key}
                    className={cx('num absolute inset-x-0 top-0 flex items-center gap-3 px-3 text-[11.5px]')}
                    style={{
                      height: LINE_H,
                      transform: `translateY(${vi.start}px)`,
                      background: line.level === 'error' || line.level === 'warn' ? TONE_TINT[tone] : undefined,
                    }}
                  >
                    <span className="shrink-0 text-fg-3">{time.format(Date.parse(line.ts))}</span>
                    <span className="flex w-[84px] shrink-0 items-center gap-1 font-sans text-[11px]" style={{ color: TONE_COLOR[tone] }}>
                      <LogLevelIcon level={line.level} />
                      {t(`catalog.run.levels.${line.level}`)}
                    </span>
                    <span className={cx('truncate', line.level === 'debug' ? 'text-fg-3' : 'text-fg-1')} title={line.message}>
                      {line.message}
                    </span>
                  </li>
                );
              })}
            </ol>
          )}
        </div>
      </div>
    </section>
  );
}
