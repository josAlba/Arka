/**
 * "Historial" of a resource (SDD §9.3 `GetPlanStats`, §14.3 side panel, §17): the figures of
 * the period, the size of each copy (original vs compressed), the duration of each run (failed
 * and cancelled runs carry a mark and a label, not only a colour) and the time per phase.
 */
import { Ban, X } from 'lucide-react';
import { motion } from 'motion/react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { draw, reduced as reducedPreset, spring, stagger } from '@/design-system/motion';
import { Segmented } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { PlanStatsDto, StatsRangeDto } from '@/lib/contracts-stats';
import { formatBytes, formatDuration, formatNumber, formatShortDate, formatThroughput } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { usePlanStats } from '@/lib/ipc-stats';
import { durationBars, isKnownPhase, longest, phaseStack, RANGES, sizePoints, type RunOutcome } from '../model/planSeries';
import { linePath, linear, niceMax } from '../model/scale';
import { ChartFrame, DataTable, LegendItem } from './ChartFrame';

const W = 380;
const H = 96;
const PAD = 4;

const OUTCOME_COLOR: Record<RunOutcome, string> = {
  succeeded: 'var(--line-active)',
  failed: 'var(--line-err)',
  cancelled: 'var(--line-off)',
  other: 'var(--line-off)',
};

export function PlanHistory({ planId }: { planId: string }) {
  const { t } = useTranslation('charts');
  const [range, setRange] = useState<StatsRangeDto>('days30');
  const stats = usePlanStats(planId, range);
  return (
    <div className="flex flex-col gap-4" data-testid="plan-stats">
      <Segmented
        label={t('range.label')}
        size="sm"
        value={range}
        onChange={setRange}
        options={RANGES.map((r) => ({ value: r, label: t(`range.${r}`) }))}
        className="self-start"
      />
      {stats.isError ? (
        <p className="text-xs text-err">{t('plan.error')}</p>
      ) : !stats.data ? (
        <div className="h-40" aria-busy />
      ) : stats.data.runs.length === 0 ? (
        <p className="text-xs text-fg-3">{t('plan.empty')}</p>
      ) : (
        <Charts stats={stats.data} />
      )}
    </div>
  );
}

function Figures({ stats }: { stats: PlanStatsDto }) {
  const { t } = useTranslation('charts');
  const locale = useLocale();
  const s = stats.summary;
  const none = t('plan.figures.none');
  const items: [string, string][] = [
    [t('plan.figures.runs'), String(s.runs)],
    [t('plan.figures.success'), s.successPercent !== undefined ? `${formatNumber(s.successPercent, locale, s.successPercent % 1 === 0 ? 0 : 1)} %` : none],
    [t('plan.figures.duration'), s.avgDurationMs !== undefined ? formatDuration(s.avgDurationMs, locale) : none],
    [t('plan.figures.savings'), s.savingsPercent !== undefined ? `${formatNumber(s.savingsPercent, locale, s.savingsPercent % 1 === 0 ? 0 : 1)} %` : none],
    [t('plan.figures.throughput'), s.avgThroughputBps !== undefined ? formatThroughput(s.avgThroughputBps, locale) : none],
  ];
  return (
    <dl className="grid grid-cols-3 gap-x-4 gap-y-2">
      {items.map(([k, v]) => (
        <div key={k} className="min-w-0">
          <dt className="truncate text-[11px] text-fg-3">{k}</dt>
          <dd className="num mt-0.5 truncate text-sm text-fg-1">{v}</dd>
        </div>
      ))}
    </dl>
  );
}

function Charts({ stats }: { stats: PlanStatsDto }) {
  return (
    <>
      <Figures stats={stats} />
      <SizeChart stats={stats} />
      <DurationChart stats={stats} />
      <PhaseChart stats={stats} />
    </>
  );
}

function SizeChart({ stats }: { stats: PlanStatsDto }) {
  const { t } = useTranslation('charts');
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const points = sizePoints(stats);
  if (points.length === 0) return <p className="text-xs text-fg-3">{t('plan.size.empty')}</p>;
  const t0 = Date.parse(stats.from);
  const t1 = Date.parse(stats.to);
  const yMax = niceMax(Math.max(...points.map((p) => p.original)));
  const x = linear(t0, t1, PAD, W - PAD);
  const y = linear(0, yMax, H - PAD, PAD);
  const original = linePath(points.map((p) => ({ x: x(p.t), y: y(p.original) })));
  const stored = linePath(points.map((p) => ({ x: x(p.t), y: y(p.stored) })));
  const last = points[points.length - 1];
  const summary = t('plan.size.aria', {
    count: points.length,
    original: formatBytes(last?.original ?? 0, locale),
    stored: formatBytes(last?.stored ?? 0, locale),
  });
  const line = (d: string, color: string, dashed: boolean) => (
    <motion.path
      d={d}
      fill="none"
      stroke={color}
      strokeWidth={2}
      strokeLinejoin="round"
      strokeLinecap="round"
      strokeDasharray={dashed ? '4 3' : undefined}
      initial={reduced ? { opacity: 0 } : { pathLength: 0, opacity: 1 }}
      animate={reduced ? { opacity: 1 } : { pathLength: 1, opacity: 1 }}
      transition={reduced ? reducedPreset : draw}
    />
  );
  return (
    <ChartFrame
      testId="plan-stats-size"
      title={t('plan.size.title')}
      summary={summary}
      legend={
        <div className="flex gap-3">
          <LegendItem color="var(--fg-3)" label={t('plan.size.original')} dashed />
          <LegendItem color="var(--accent)" label={t('plan.size.stored')} />
        </div>
      }
      chart={
        <svg viewBox={`0 0 ${W} ${H}`} className="block w-full" aria-hidden>
          <line x1={PAD} x2={W - PAD} y1={H - PAD} y2={H - PAD} stroke="var(--border-1)" />
          <text x={W - PAD} y={PAD + 8} textAnchor="end" className="fill-fg-3 text-[9px]">
            {formatBytes(yMax, locale)}
          </text>
          {line(original, 'var(--fg-3)', true)}
          {line(stored, 'var(--accent)', false)}
          {points.length === 1 && last && <circle cx={x(last.t)} cy={y(last.stored)} r={3} fill="var(--accent)" />}
        </svg>
      }
      table={
        <DataTable
          head={[t('plan.columns.date'), t('plan.columns.original'), t('plan.columns.stored')]}
          rows={points.map((p) => [formatShortDate(new Date(p.t).toISOString(), locale), formatBytes(p.original, locale), formatBytes(p.stored, locale)])}
        />
      }
    />
  );
}

function DurationChart({ stats }: { stats: PlanStatsDto }) {
  const { t } = useTranslation('charts');
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const bars = durationBars(stats);
  const max = niceMax(Math.max(1, ...bars.map((b) => b.ms)));
  const slot = (W - PAD * 2) / Math.max(bars.length, 1);
  const width = Math.max(1.5, Math.min(14, slot * 0.7));
  const y = linear(0, max, 0, H - PAD * 2 - 10);
  const failed = bars.filter((b) => b.outcome === 'failed').length;
  const cancelled = bars.filter((b) => b.outcome === 'cancelled').length;
  const top = longest(bars);
  const summary = t('plan.duration.aria', { count: bars.length, failed, cancelled, max: formatDuration(top?.ms ?? 0, locale) });
  return (
    <ChartFrame
      testId="plan-stats-duration"
      title={t('plan.duration.title')}
      summary={summary}
      legend={
        <div className="flex flex-wrap gap-3 text-[11px] text-fg-3">
          <span className="inline-flex items-center gap-1">
            <span className="inline-block size-2 rounded-[2px] bg-ok" aria-hidden />
            {t('outcome.succeeded')}
          </span>
          <span className="inline-flex items-center gap-1">
            <X size={11} className="text-err" aria-hidden />
            {t('outcome.failed')}
          </span>
          <span className="inline-flex items-center gap-1">
            <Ban size={11} aria-hidden />
            {t('outcome.cancelled')}
          </span>
        </div>
      }
      chart={
        <svg viewBox={`0 0 ${W} ${H}`} className="block w-full" aria-hidden>
          <line x1={PAD} x2={W - PAD} y1={H - PAD} y2={H - PAD} stroke="var(--border-1)" />
          <text x={W - PAD} y={PAD + 8} textAnchor="end" className="fill-fg-3 text-[9px]">
            {formatDuration(max, locale)}
          </text>
          {bars.map((b, i) => {
            const h = Math.max(2, y(b.ms));
            const cx = PAD + slot * i + slot / 2;
            const mark = b.outcome === 'failed' ? '×' : b.outcome === 'cancelled' ? '–' : null;
            return (
              <g key={b.runId}>
                <title>
                  {t('plan.duration.bar', {
                    date: formatShortDate(new Date(b.t).toISOString(), locale),
                    outcome: t(`outcome.${b.outcome}`),
                    duration: formatDuration(b.ms, locale),
                  })}
                </title>
                <motion.rect
                  x={cx - width / 2}
                  y={H - PAD - h}
                  width={width}
                  height={h}
                  rx={1.5}
                  fill={OUTCOME_COLOR[b.outcome]}
                  style={{ transformBox: 'fill-box', transformOrigin: 'bottom' }}
                  initial={reduced ? { opacity: 0 } : { scaleY: 0 }}
                  animate={reduced ? { opacity: 1 } : { scaleY: 1 }}
                  transition={reduced ? reducedPreset : { ...spring.soft, delay: Math.min(i, stagger.listMax) * stagger.list }}
                />
                {mark && (
                  <text x={cx} y={H - PAD - h - 2} textAnchor="middle" className="fill-fg-2 text-[9px] font-semibold">
                    {mark}
                  </text>
                )}
              </g>
            );
          })}
        </svg>
      }
      table={
        <DataTable
          head={[t('plan.columns.date'), t('plan.columns.outcome'), t('plan.columns.duration')]}
          rows={bars.map((b) => [formatShortDate(new Date(b.t).toISOString(), locale), t(`outcome.${b.outcome}`), formatDuration(b.ms, locale)])}
        />
      }
    />
  );
}

function PhaseChart({ stats }: { stats: PlanStatsDto }) {
  const { t } = useTranslation('charts');
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const segments = phaseStack(stats.summary.phaseAvgMs);
  if (segments.length === 0) return null;
  const name = (phase: string) => t(`phase.${isKnownPhase(phase) ? phase : 'other'}`);
  const summary = t('plan.phases.aria', {
    list: segments.map((s) => t('plan.phases.item', { phase: name(s.phase), duration: formatDuration(s.ms, locale) })).join(', '),
  });
  return (
    <ChartFrame
      testId="plan-stats-phases"
      title={t('plan.phases.title')}
      summary={summary}
      legend={
        <div className="flex flex-wrap gap-x-3 gap-y-1">
          {segments.map((s) => (
            <span key={s.phase} className="inline-flex items-center gap-1 text-[11px] text-fg-3">
              <span className="inline-block size-2 rounded-[2px]" style={{ background: `var(--phase-${isKnownPhase(s.phase) ? s.phase : 'cleanup'})` }} aria-hidden />
              {name(s.phase)} <span className="num">{formatDuration(s.ms, locale)}</span>
            </span>
          ))}
        </div>
      }
      chart={
        <div className="flex h-3 w-full overflow-hidden rounded-full bg-hover">
          {segments.map((s, i) => (
            <motion.span
              key={s.phase}
              className="block h-full origin-left"
              style={{ width: `${s.fraction * 100}%`, background: `var(--phase-${isKnownPhase(s.phase) ? s.phase : 'cleanup'})` }}
              initial={reduced ? { opacity: 0 } : { scaleX: 0 }}
              animate={reduced ? { opacity: 1 } : { scaleX: 1 }}
              transition={reduced ? reducedPreset : { ...spring.soft, delay: Math.min(i, stagger.listMax) * stagger.list }}
            />
          ))}
        </div>
      }
      table={
        <DataTable
          head={[t('plan.columns.phase'), t('plan.columns.average'), t('plan.columns.share')]}
          rows={segments.map((s) => [name(s.phase), formatDuration(s.ms, locale), `${Math.round(s.fraction * 100)} %`])}
        />
      }
    />
  );
}
