/**
 * The 90-day retention simulation (SDD §7.3): every copy the schedule would
 * make, kept ones solid, deleted ones as ghosts, and one lane per rule showing
 * which versions that rule saves. A policy change sweeps across the timeline
 * from the past to today. Plain SVG (up to ~2 200 marks), CSS transitions on
 * opacity/transform only; keyboard: ←/→ move through the marks.
 */
import { useState, type KeyboardEvent } from 'react';
import type { TFunction } from 'i18next';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import type { RetentionPolicyDto, RetentionPreviewDto } from '@/lib/contracts';
import { formatBytes } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useElementWidth } from '../../hooks/useElementWidth';
import { activeLanes, buildMarks, calendarTicks, chooseDensity, LANE_COLOR, nearestMark, REASON_COLOR, timeScale, type LaneId, type Mark } from '../../model/timeline';
import '../../tasks.css';

const GUTTER = 136;
const PAD_R = 14;
const TOP = 26; // month labels above
const TRACK_H = 40;
const LANE_GAP = 14;
const LANE_H = 22;
const BOTTOM = 24;
/** Duration of the left → right sweep of a policy change. */
const SWEEP_MS = 260;

export function RetentionTimeline({ preview, policy, loading }: { preview: RetentionPreviewDto | undefined; policy: RetentionPolicyDto; loading: boolean }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const [ref, width] = useElementWidth<HTMLDivElement>(900);
  const [active, setActive] = useState<number | null>(null);

  const now = useNow(60_000);
  const from = preview ? Date.parse(preview.from) : now - 90 * 86_400_000;
  const to = preview ? Date.parse(preview.to) : now;
  const days = Math.round((to - from) / 86_400_000);
  const x0 = GUTTER;
  const x1 = width - PAD_R;
  const points = preview?.points ?? [];
  const density = chooseDensity(points.length, days, x1 - x0);
  const x = timeScale(from, to, x0, x1);
  const marks = buildMarks(points, density, x);
  const lanes = activeLanes(policy, points);
  const ticks = calendarTicks(from, to);
  const height = TOP + TRACK_H + LANE_GAP + lanes.length * LANE_H + BOTTOM;
  const trackTop = TOP;
  const cy = trackTop + TRACK_H / 2;
  const colW = Math.max(2, ((x1 - x0) / Math.max(1, days)) * 0.62);
  const month = new Intl.DateTimeFormat(locale, { month: 'short' });
  const activeMark = active !== null ? marks[active] : undefined;
  const delay = (m: Mark) => `${Math.round(((m.x - x0) / Math.max(1, x1 - x0)) * SWEEP_MS)}ms`;

  const laneLabel = (lane: LaneId): string => {
    const n =
      lane === 'keepLast'
        ? policy.keepLast
        : lane === 'keepWithin'
          ? policy.keepWithinDays
          : lane === 'minKeep'
            ? policy.minKeep
            : lane === 'daily' || lane === 'weekly' || lane === 'monthly' || lane === 'yearly'
              ? policy.gfs?.[lane]
              : undefined;
    return t(`tasks.wizard.retention.lanes.${lane}`, { n: n ?? 0 });
  };

  const onKey = (e: KeyboardEvent) => {
    if (marks.length === 0) return;
    const last = marks.length - 1;
    const map: Record<string, number> = {
      ArrowLeft: Math.max(0, (active ?? last + 1) - 1),
      ArrowRight: Math.min(last, (active ?? -1) + 1),
      Home: 0,
      End: last,
    };
    const next = map[e.key];
    if (next === undefined) return;
    e.preventDefault();
    setActive(next);
  };

  const keptCount = preview?.keptCount ?? 0;
  const deletedCount = preview?.deletedCount ?? 0;

  return (
    <div
      ref={ref}
      tabIndex={0}
      role="group"
      aria-label={t('tasks.wizard.retention.timelineAria', { kept: keptCount, deleted: deletedCount })}
      onKeyDown={onKey}
      onBlur={() => setActive(null)}
      className={cx('relative rounded-md outline-none focus-visible:ring-2 focus-visible:ring-info/50', loading && 'opacity-80')}
    >
      <svg
        width={width}
        height={height}
        className="block select-none"
        onPointerMove={(e) => {
          const rect = e.currentTarget.getBoundingClientRect();
          const px = e.clientX - rect.left;
          setActive(px >= x0 - 6 ? nearestMark(marks, px) : null);
        }}
        onPointerLeave={() => setActive(null)}
        aria-hidden
      >
        {/* Calendar: month lines (labelled) and Monday ticks. */}
        {ticks.map((tick) =>
          tick.kind === 'month' ? (
            <g key={tick.at}>
              <line x1={x(tick.at)} x2={x(tick.at)} y1={TOP - 14} y2={height - BOTTOM + 4} stroke="var(--border-2)" />
              <text x={x(tick.at) + 5} y={TOP - 5} className="fill-[var(--fg-3)] text-[11px] capitalize">
                {month.format(tick.at)}
              </text>
            </g>
          ) : (
            <line key={tick.at} x1={x(tick.at)} x2={x(tick.at)} y1={trackTop + TRACK_H - 4} y2={trackTop + TRACK_H} stroke="var(--border-2)" />
          ),
        )}

        {/* keep_within window. */}
        {policy.keepWithinDays !== undefined && (
          <rect
            className="rt-band"
            x={0}
            y={trackTop - 4}
            width={1}
            height={height - BOTTOM - trackTop + 8}
            fill="color-mix(in oklab, var(--rule-within) 9%, transparent)"
            style={{
              transform: `translateX(${x(to - policy.keepWithinDays * 86_400_000)}px) scaleX(${Math.max(0, x1 - x(to - policy.keepWithinDays * 86_400_000))})`,
            }}
          />
        )}

        {/* Main track. */}
        <rect x={x0 - 8} y={trackTop} width={x1 - x0 + 16} height={TRACK_H} rx={10} fill="var(--surface-hover)" />
        <text x={0} y={cy + 4} className="fill-[var(--fg-1)] text-[12px] font-semibold">
          {t('tasks.wizard.retention.track')}
        </text>

        {density === 'versions'
          ? marks.map((m) => (
              <g key={m.key} transform={`translate(${m.x} ${cy})`}>
                <circle
                  className="rt-mark"
                  r={3.6}
                  fill="none"
                  stroke="var(--fg-3)"
                  strokeWidth={1.2}
                  style={{ opacity: m.kept ? 0 : 0.55, transitionDelay: delay(m) }}
                />
                <circle
                  className="rt-mark"
                  r={5}
                  fill="var(--accent)"
                  style={{ opacity: m.kept ? 1 : 0, transform: m.kept ? 'scale(1)' : 'scale(0.3)', transitionDelay: delay(m) }}
                />
              </g>
            ))
          : marks.map((m) => (
              <g key={m.key}>
                <rect x={m.x - colW / 2} y={trackTop + 6} width={colW} height={TRACK_H - 12} rx={1.5} fill="var(--fg-3)" opacity={0.16} />
                <rect
                  className="rt-col"
                  x={m.x - colW / 2}
                  y={trackTop + 6}
                  width={colW}
                  height={TRACK_H - 12}
                  rx={1.5}
                  fill="var(--accent)"
                  style={{ transform: `scaleY(${m.kept === 0 ? 0 : Math.max(0.22, m.kept / m.total)})`, transitionDelay: delay(m) }}
                />
              </g>
            ))}

        {/* Lanes: which rule keeps each version. */}
        {lanes.map((lane, li) => {
          const y = trackTop + TRACK_H + LANE_GAP + li * LANE_H + LANE_H / 2;
          const color = LANE_COLOR[lane];
          return (
            <g key={lane}>
              <circle cx={6} cy={y} r={3.5} fill={color} />
              <text x={16} y={y + 4} className="fill-[var(--fg-2)] text-[11.5px]">
                {laneLabel(lane)}
              </text>
              <line x1={x0} x2={x1} y1={y} y2={y} stroke="var(--border-1)" strokeDasharray="2 4" />
              {marks.map((m) =>
                m.reasons.includes(lane) ? (
                  density === 'versions' ? (
                    <circle key={`${policyKey(policy)}-${m.key}`} className="rt-pop" cx={m.x} cy={y} r={3.4} fill={color} style={{ animationDelay: delay(m) }} />
                  ) : (
                    <rect
                      key={`${policyKey(policy)}-${m.key}`}
                      className="rt-pop"
                      x={m.x - colW / 2}
                      y={y - 4}
                      width={colW}
                      height={8}
                      rx={1.5}
                      fill={color}
                      style={{ animationDelay: delay(m) }}
                    />
                  )
                ) : null,
              )}
            </g>
          );
        })}

        {/* "Today" edge. */}
        <line x1={x1} x2={x1} y1={trackTop - 6} y2={height - BOTTOM + 4} stroke="var(--accent)" strokeOpacity={0.5} strokeDasharray="3 3" />

        {/* Hover / keyboard guide. */}
        {activeMark && (
          <g pointerEvents="none">
            <line x1={activeMark.x} x2={activeMark.x} y1={trackTop - 4} y2={height - BOTTOM + 2} stroke="var(--fg-2)" strokeOpacity={0.5} />
            <circle cx={activeMark.x} cy={cy} r={8.5} fill="none" stroke="var(--fg-1)" strokeWidth={1.5} />
          </g>
        )}

        <text x={x0} y={height - 6} className="fill-[var(--fg-3)] text-[11px]">
          {t('tasks.wizard.retention.daysAgo', { n: days })}
        </text>
        <text x={x1} y={height - 6} textAnchor="end" className="fill-[var(--fg-3)] text-[11px]">
          {t('tasks.wizard.retention.now')}
        </text>
      </svg>
      <MarkTooltip mark={activeMark} density={density} width={width} preview={preview} locale={locale} top={trackTop} />
      <p className="sr-only" aria-live="polite">
        {activeMark ? describeMark(activeMark, density, t, locale) : ''}
      </p>
    </div>
  );
}

function policyKey(p: RetentionPolicyDto): string {
  return `${p.keepLast ?? ''}.${p.keepWithinDays ?? ''}.${p.gfs ? Object.values(p.gfs).join('.') : ''}.${p.maxTotalBytes ?? ''}.${p.minKeep}`;
}

type T = TFunction<'translation'>;

function describeMark(m: Mark, density: 'versions' | 'days', t: T, locale: string): string {
  const date = new Intl.DateTimeFormat(locale, density === 'versions' ? { dateStyle: 'medium', timeStyle: 'short' } : { dateStyle: 'medium' }).format(m.at);
  const status = density === 'versions' ? (m.kept ? t('tasks.wizard.retention.kept') : t('tasks.wizard.retention.deleted')) : t('tasks.wizard.retention.dayKept', { kept: m.kept, total: m.total });
  return `${date}: ${status}`;
}

function MarkTooltip({
  mark,
  density,
  width,
  preview,
  locale,
  top,
}: {
  mark: Mark | undefined;
  density: 'versions' | 'days';
  width: number;
  preview: RetentionPreviewDto | undefined;
  locale: string;
  top: number;
}) {
  const { t } = useTranslation();
  if (!mark) return null;
  const W = 232;
  const left = Math.min(width - W - 4, Math.max(4, mark.x - W / 2));
  const point = density === 'versions' ? preview?.points[mark.first] : undefined;
  const date = new Intl.DateTimeFormat(locale, density === 'versions' ? { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' } : { weekday: 'short', day: 'numeric', month: 'long' }).format(mark.at);
  const reasons = mark.reasons.filter((r) => r !== 'latest' || mark.reasons.length === 1);
  return (
    <div
      className="pointer-events-none absolute z-10 rounded-md border border-border-2 bg-bg-1/95 px-3 py-2 text-xs shadow-float backdrop-blur"
      style={{ left, top: top + 46, width: W }}
    >
      <p className="font-medium text-fg-1 first-letter:uppercase">{date}</p>
      {density === 'versions' ? (
        <p className={cx('mt-0.5 font-semibold', mark.kept ? 'text-ok' : 'text-fg-3')}>
          {mark.kept
            ? t('tasks.wizard.retention.kept')
            : point?.cause === 'quota'
              ? t('tasks.wizard.retention.deletedQuota')
              : t('tasks.wizard.retention.deleted')}
          <span className="num ml-2 font-normal text-fg-3">{formatBytes(mark.bytes, locale)}</span>
        </p>
      ) : (
        <p className="mt-0.5 text-fg-2">
          <span className="num">{t('tasks.wizard.retention.dayMarks', { count: mark.total })}</span> ·{' '}
          <span className={mark.kept > 0 ? 'text-ok' : 'text-fg-3'}>{t('tasks.wizard.retention.dayKept', { kept: mark.kept, total: mark.total })}</span>
        </p>
      )}
      {reasons.length > 0 && (
        <ul className="mt-1.5 flex flex-wrap gap-1">
          {reasons.map((r) => (
            <li key={r} className="inline-flex items-center gap-1 rounded-full bg-hover px-1.5 py-0.5 text-[11px] text-fg-2">
              <span className="size-1.5 rounded-full" style={{ background: REASON_COLOR[r] }} />
              {t(`tasks.wizard.retention.reasons.${r}`)}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
