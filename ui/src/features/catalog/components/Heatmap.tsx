/**
 * 12-week calendar of copies (SDD §14.4): one cell per day, green intensity =
 * successful copies, a red mark = failures. Clicking (or Enter on) a day
 * filters the Registro to it. Arrow keys move between days (roving tabindex).
 */
import { motion } from 'motion/react';
import { useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset, smooth } from '@/design-system/motion';
import { CountUp } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { RunOutcomeDto } from '@/lib/contracts';
import { formatPercent } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { aggregateHeatmap, monthStarts, type HeatDay } from '../model/heatmap';

const CELL = 15;
const GAP = 4;
const STEP = CELL + GAP;

const LEVEL_BG = [
  'var(--ring-track)',
  'color-mix(in oklab, var(--line-active) 24%, var(--bg-2))',
  'color-mix(in oklab, var(--line-active) 44%, var(--bg-2))',
  'color-mix(in oklab, var(--line-active) 68%, var(--bg-2))',
  'var(--line-active)',
] as const;

export interface HeatmapProps {
  outcomes: readonly RunOutcomeDto[];
  now: number;
  /** Local midnight of the selected day, if the date filter is a heatmap day. */
  selected: number | null;
  onSelect: (day: HeatDay | null) => void;
}

export function Heatmap({ outcomes, now, selected, onSelect }: HeatmapProps) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const map = useMemo(() => aggregateHeatmap(outcomes, now), [outcomes, now]);
  const days = useMemo(() => map.weeks.flat(), [map]);
  const months = useMemo(() => monthStarts(map), [map]);
  const todayIndex = days.findIndex((d) => d.today);
  const selectedIndex = selected === null ? -1 : days.findIndex((d) => d.start === selected);
  const [focusIndex, setFocusIndex] = useState<number | null>(null);
  const [hover, setHover] = useState<number | null>(null);
  const gridRef = useRef<HTMLDivElement>(null);
  const tabIndex = focusIndex ?? (selectedIndex >= 0 ? selectedIndex : todayIndex);

  const dayLabel = (d: HeatDay) => new Intl.DateTimeFormat(locale, { weekday: 'short', day: 'numeric', month: 'short' }).format(d.start);
  const detail = (d: HeatDay) => {
    if (d.future) return t('catalog.heatmap.future');
    const parts = [];
    if (d.ok > 0) parts.push(t('catalog.heatmap.ok', { count: d.ok }));
    if (d.failed > 0) parts.push(t('catalog.heatmap.failed', { count: d.failed }));
    if (d.cancelled > 0) parts.push(t('catalog.heatmap.cancelled', { count: d.cancelled }));
    return parts.length > 0 ? parts.join(', ') : t('catalog.heatmap.none');
  };

  const move = (from: number, delta: number) => {
    let i = from + delta;
    if (i < 0 || i >= days.length) return;
    while (days[i]?.future && i > 0) i--;
    setFocusIndex(i);
    gridRef.current?.querySelector<HTMLButtonElement>(`[data-index="${i}"]`)?.focus();
  };

  const onKey = (e: KeyboardEvent, i: number) => {
    const deltas: Record<string, number> = { ArrowUp: -1, ArrowDown: 1, ArrowLeft: -7, ArrowRight: 7 };
    const d = deltas[e.key];
    if (d !== undefined) {
      e.preventDefault();
      move(i, d);
    } else if (e.key === 'Home') {
      e.preventDefault();
      move(0, 0);
    } else if (e.key === 'End') {
      e.preventDefault();
      move(todayIndex, 0);
    }
  };

  const total = map.totals.ok + map.totals.failed;
  // Floor to whole percents: a period with failures never reads "100 %".
  const rate = total > 0 ? Math.floor((map.totals.ok / total) * 100) / 100 : 1;
  const weekdayLabels: [number, string][] = [
    [0, t('catalog.heatmap.weekdays.mon')],
    [2, t('catalog.heatmap.weekdays.wed')],
    [4, t('catalog.heatmap.weekdays.fri')],
  ];

  return (
    <section aria-label={t('catalog.heatmap.label')} className="flex items-stretch gap-8 rounded-lg border border-border-1 bg-bg-1/70 px-5 py-4">
      <div className="flex gap-2">
        <div className="relative mt-[18px] w-3 text-[10px] text-fg-3" aria-hidden>
          {weekdayLabels.map(([row, label]) => (
            <span key={row} className="absolute left-0 leading-none" style={{ top: row * STEP + 3 }}>
              {label}
            </span>
          ))}
        </div>
        <div>
          <div className="relative h-[18px] text-[11px] text-fg-3" style={{ width: map.weeks.length * STEP }} aria-hidden>
            {months.map((m) => (
              <span key={m.start} className="absolute top-0 capitalize" style={{ left: m.column * STEP }}>
                {new Intl.DateTimeFormat(locale, { month: 'short' }).format(m.start).replace('.', '')}
              </span>
            ))}
          </div>
          <div
            ref={gridRef}
            role="group"
            aria-label={t('catalog.heatmap.hint')}
            className="relative grid grid-flow-col"
            style={{ gridTemplateRows: `repeat(7, ${CELL}px)`, gridAutoColumns: `${CELL}px`, gap: GAP }}
            onMouseLeave={() => setHover(null)}
          >
            {days.map((d, i) => {
              const isSelected = i === selectedIndex;
              const failedOnly = d.failed > 0 && d.ok === 0;
              return (
                <motion.button
                  key={d.key}
                  type="button"
                  data-index={i}
                  disabled={d.future}
                  tabIndex={i === tabIndex ? 0 : -1}
                  aria-pressed={isSelected}
                  aria-label={t('catalog.heatmap.cell', { day: dayLabel(d), detail: detail(d) })}
                  onClick={() => onSelect(isSelected ? null : d)}
                  onKeyDown={(e) => onKey(e, i)}
                  onFocus={() => {
                    setFocusIndex(i);
                    setHover(i);
                  }}
                  onBlur={() => setHover(null)}
                  onMouseEnter={() => setHover(i)}
                  initial={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.4 }}
                  animate={{ opacity: d.future ? 0.35 : 1, scale: isSelected && !reduced ? 1.18 : 1 }}
                  transition={reduced ? reducedPreset : { ...quick, delay: Math.floor(i / 7) * 0.025 }}
                  className={cx(
                    'relative rounded-[4px] outline-offset-2 transition-[box-shadow] duration-150 disabled:cursor-default',
                    d.today && !isSelected && 'ring-1 ring-fg-2 ring-offset-1 ring-offset-bg-1',
                  )}
                  style={{
                    background: d.future ? 'transparent' : failedOnly ? 'var(--tint-err)' : LEVEL_BG[d.level],
                    boxShadow: isSelected
                      ? '0 0 0 2px var(--info)'
                      : d.future
                        ? 'inset 0 0 0 1px var(--border-1)'
                        : failedOnly
                          ? 'inset 0 0 0 1.5px var(--line-err)'
                          : undefined,
                  }}
                >
                  {d.failed > 0 && !failedOnly && (
                    <span
                      aria-hidden
                      className="absolute -top-[2px] -right-[2px] size-[7px] rounded-full bg-err"
                      style={{ boxShadow: '0 0 0 1.5px var(--bg-1)' }}
                    />
                  )}
                </motion.button>
              );
            })}
            {hover !== null && days[hover] && (
              <motion.div
                key={hover}
                role="presentation"
                initial={{ opacity: 0, y: reduced ? 0 : 2 }}
                animate={{ opacity: 1, y: 0 }}
                transition={reduced ? reducedPreset : quick}
                className="pointer-events-none absolute z-10 -translate-x-1/2 rounded-sm border border-border-2 bg-bg-1 px-2 py-1 text-[11px] whitespace-nowrap text-fg-1 shadow-float"
                style={{ left: Math.floor(hover / 7) * STEP + CELL / 2, top: (hover % 7) * STEP - 30 }}
              >
                <span className="text-fg-2 capitalize">{dayLabel(days[hover])}</span> · {detail(days[hover])}
              </motion.div>
            )}
          </div>
        </div>
      </div>

      <div className="flex min-w-0 flex-1 flex-col justify-between border-l border-border-1 pl-8">
        <div>
          <p className="text-xs text-fg-3">{t('catalog.heatmap.title')}</p>
          <p className="mt-1 flex items-baseline gap-2">
            <CountUp
              value={rate * 100}
              format={(n) => formatPercent(n / 100, locale)}
              className="num text-[32px] leading-none font-semibold tracking-[-0.03em] text-fg-1"
            />
            <span className="text-sm text-fg-2">{t('catalog.heatmap.rate')}</span>
          </p>
          <p className="mt-2 flex flex-wrap gap-x-3 text-sm">
            <span className="text-fg-2">{t('catalog.heatmap.ok', { count: map.totals.ok })}</span>
            <span className={map.totals.failed > 0 ? 'text-err' : 'text-fg-3'}>{t('catalog.heatmap.failed', { count: map.totals.failed })}</span>
          </p>
        </div>
        <motion.p
          key={selectedIndex}
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          transition={reduced ? reducedPreset : smooth}
          className="mt-3 min-h-4 truncate text-xs text-fg-3"
        >
          {selectedIndex >= 0 && days[selectedIndex]
            ? t('catalog.heatmap.selected', { day: dayLabel(days[selectedIndex]) })
            : t('catalog.heatmap.hint')}
        </motion.p>
        <div className="mt-2 flex items-center gap-4 text-[11px] text-fg-3" aria-hidden>
          <span className="flex items-center gap-1">
            {t('catalog.heatmap.less')}
            {LEVEL_BG.map((bg) => (
              <span key={bg} className="size-[11px] rounded-[3px]" style={{ background: bg }} />
            ))}
            {t('catalog.heatmap.more')}
          </span>
          <span className="flex items-center gap-1.5">
            <span className="relative size-[11px] rounded-[3px]" style={{ background: LEVEL_BG[2] }}>
              <span className="absolute -top-[2px] -right-[2px] size-[6px] rounded-full bg-err" />
            </span>
            {t('catalog.heatmap.withFailures')}
          </span>
        </div>
      </div>
    </section>
  );
}
