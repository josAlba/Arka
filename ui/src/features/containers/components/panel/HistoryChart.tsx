/**
 * One history chart of a container (24 h / 7 d / 30 d) on a canvas (SDD §14.7: never one
 * DOM node per point). Lines are the averages, a soft band reaches the maxima, a gap
 * (nobody watching) stays empty and a dashed line marks the limit. Colours come from the
 * CSS tokens, the scale adapts to the DPR, and hovering shows the values of the nearest
 * point. No animation: it simply redraws, and only while visible.
 */
import { useEffect, useMemo, useRef, useState, type MouseEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { useTheme } from '@/design-system/useTheme';
import type { MetricsHistoryRange } from '@/lib/contracts-containers';
import { gapRuns, nearestIndex, scaleMax, STEP_MS, timeTicks, timeWindow, xOf, yOf } from '../../model/chart';

export interface ChartLine {
  label: string;
  /** A colour token name (`--line-active`). */
  token: string;
  values: readonly number[];
  /** Maxima drawn as a band above the line. */
  band?: readonly number[];
  dashed?: boolean;
}

export interface HistoryChartProps {
  title: string;
  range: MetricsHistoryRange;
  now: number;
  times: readonly number[];
  lines: readonly ChartLine[];
  format: (v: number) => string;
  /** Fixed top of the scale (e.g. 100 for one CPU); default from the data. */
  max?: number;
  limit?: number;
  locale: string;
  testId?: string;
}

const H = 112;
// Room for the widest axis label ("999 KB/s", "1,2 GB/s", "2,5 GB") in 10 px mono.
const PAD = { left: 66, right: 8, top: 8, bottom: 18 };

function token(el: Element, name: string): string {
  return getComputedStyle(el).getPropertyValue(name).trim() || 'currentColor';
}

function timeLabel(range: MetricsHistoryRange, t: number, locale: string): string {
  const options: Intl.DateTimeFormatOptions =
    range === '24h' ? { hour: '2-digit', minute: '2-digit' } : range === '7d' ? { weekday: 'short', day: 'numeric' } : { day: 'numeric', month: 'short' };
  return new Intl.DateTimeFormat(locale, options).format(t);
}

export function HistoryChart({ title, range, now, times, lines, format, max, limit, locale, testId }: HistoryChartProps) {
  const { t } = useTranslation('containers');
  const { theme } = useTheme();
  const wrapRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [width, setWidth] = useState(0);
  const [hover, setHover] = useState<number | null>(null);
  const [visible, setVisible] = useState(() => typeof document === 'undefined' || document.visibilityState !== 'hidden');
  const { t0, t1 } = timeWindow(range, now);
  const top = useMemo(
    () => max ?? scaleMax(lines.flatMap((l) => [...l.values, ...(l.band ?? [])]), limit),
    [lines, max, limit],
  );
  const runs = useMemo(() => gapRuns(times, STEP_MS[range]), [times, range]);

  useEffect(() => {
    const el = wrapRef.current;
    if (!el) return;
    const ro = new ResizeObserver(([entry]) => setWidth(Math.floor(entry?.contentRect.width ?? 0)));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    const onVisibility = () => setVisible(document.visibilityState !== 'hidden');
    document.addEventListener('visibilitychange', onVisibility);
    return () => document.removeEventListener('visibilitychange', onVisibility);
  }, []);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || width <= 0 || !visible) return;
    const frame = requestAnimationFrame(() => {
      const ctx = canvas.getContext('2d');
      if (!ctx) return;
      const dpr = globalThis.devicePixelRatio || 1;
      canvas.width = Math.round(width * dpr);
      canvas.height = Math.round(H * dpr);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, width, H);
      const plotW = width - PAD.left - PAD.right;
      const plotH = H - PAD.top - PAD.bottom;
      const X = (time: number) => xOf(time, t0, t1, PAD.left, plotW);
      const Y = (v: number) => yOf(v, top, PAD.top, plotH);
      const mono = getComputedStyle(document.documentElement).getPropertyValue('--font-mono').trim() || 'monospace';
      const grid = token(canvas, '--border-1');
      const muted = token(canvas, '--fg-3');

      // Grid and labels: 0, half and the top; the time guides.
      ctx.font = `10px ${mono}`;
      ctx.lineWidth = 1;
      ctx.textBaseline = 'middle';
      ctx.textAlign = 'right';
      for (const v of [0, top / 2, top]) {
        const y = Math.round(Y(v)) + 0.5;
        ctx.strokeStyle = grid;
        ctx.beginPath();
        ctx.moveTo(PAD.left, y);
        ctx.lineTo(width - PAD.right, y);
        ctx.stroke();
        ctx.fillStyle = muted;
        ctx.fillText(format(v), PAD.left - 6, y);
      }
      ctx.textAlign = 'center';
      ctx.textBaseline = 'alphabetic';
      for (const tick of timeTicks(range, t0, t1)) {
        const x = Math.round(X(tick)) + 0.5;
        ctx.strokeStyle = grid;
        ctx.setLineDash([2, 3]);
        ctx.beginPath();
        ctx.moveTo(x, PAD.top);
        ctx.lineTo(x, PAD.top + plotH);
        ctx.stroke();
        ctx.setLineDash([]);
        ctx.fillStyle = muted;
        const label = timeLabel(range, tick, locale);
        const w = ctx.measureText(label).width;
        ctx.fillText(label, Math.min(width - PAD.right - w / 2, Math.max(PAD.left + w / 2, x)), H - 4);
      }

      // The limit (memory).
      if (limit !== undefined && limit > 0) {
        const y = Math.round(Y(limit)) + 0.5;
        ctx.strokeStyle = token(canvas, '--line-warn');
        ctx.setLineDash([5, 4]);
        ctx.beginPath();
        ctx.moveTo(PAD.left, y);
        ctx.lineTo(width - PAD.right, y);
        ctx.stroke();
        ctx.setLineDash([]);
      }

      // Bands (maxima), then lines (averages), run by run: never across a gap.
      for (const line of lines) {
        const color = token(canvas, line.token);
        const band = line.band;
        if (band) {
          ctx.globalAlpha = 0.16;
          ctx.fillStyle = color;
          for (const [a, b] of runs) {
            ctx.beginPath();
            for (let i = a; i < b; i++) {
              const x = X(times[i] ?? 0);
              if (i === a) ctx.moveTo(x, Y(band[i] ?? 0));
              else ctx.lineTo(x, Y(band[i] ?? 0));
            }
            for (let i = b - 1; i >= a; i--) ctx.lineTo(X(times[i] ?? 0) + (b - a === 1 ? 1.5 : 0), Y(line.values[i] ?? 0));
            ctx.closePath();
            ctx.fill();
          }
          ctx.globalAlpha = 1;
        }
        ctx.strokeStyle = color;
        ctx.fillStyle = color;
        ctx.lineWidth = 1.5;
        ctx.lineJoin = 'round';
        ctx.setLineDash(line.dashed ? [4, 3] : []);
        for (const [a, b] of runs) {
          if (b - a === 1) {
            ctx.beginPath();
            ctx.arc(X(times[a] ?? 0), Y(line.values[a] ?? 0), 1.5, 0, Math.PI * 2);
            ctx.fill();
            continue;
          }
          ctx.beginPath();
          for (let i = a; i < b; i++) {
            const x = X(times[i] ?? 0);
            if (i === a) ctx.moveTo(x, Y(line.values[i] ?? 0));
            else ctx.lineTo(x, Y(line.values[i] ?? 0));
          }
          ctx.stroke();
        }
        ctx.setLineDash([]);
      }

      // The hovered point.
      if (hover !== null && times[hover] !== undefined) {
        const x = Math.round(X(times[hover] ?? 0)) + 0.5;
        ctx.strokeStyle = token(canvas, '--fg-2');
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(x, PAD.top);
        ctx.lineTo(x, PAD.top + plotH);
        ctx.stroke();
        for (const line of lines) {
          ctx.fillStyle = token(canvas, line.token);
          ctx.beginPath();
          ctx.arc(x, Y(line.values[hover] ?? 0), 3, 0, Math.PI * 2);
          ctx.fill();
        }
      }
    });
    return () => cancelAnimationFrame(frame);
  }, [width, visible, theme, lines, times, runs, top, limit, hover, range, t0, t1, format, locale]);

  const onMove = (e: MouseEvent<HTMLCanvasElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const plotW = width - PAD.left - PAD.right;
    if (x < PAD.left || x > width - PAD.right || times.length === 0) {
      setHover(null);
      return;
    }
    const time = t0 + ((x - PAD.left) / plotW) * (t1 - t0);
    const i = nearestIndex(times, time);
    // Far from any point (inside a gap): nothing to show.
    setHover(i >= 0 && Math.abs((times[i] ?? 0) - time) <= STEP_MS[range] * 3 ? i : null);
  };

  const summary = lines
    .map((l) => {
      const peak = Math.max(0, ...l.values);
      return `${l.label}: ${times.length ? format(peak) : t('metricsHistory.noData')}`;
    })
    .join(' · ');
  const hoverAt = hover !== null ? times[hover] : undefined;
  const hoverX = hoverAt !== undefined && width > 0 ? xOf(hoverAt, t0, t1, PAD.left, width - PAD.left - PAD.right) : 0;

  return (
    <figure className="flex flex-col gap-1" data-testid={testId}>
      <figcaption className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-0.5">
        <span className="text-xs font-medium text-fg-1">{title}</span>
        <span className="flex flex-wrap items-center gap-x-2.5 gap-y-0.5 text-2xs text-fg-3">
          {lines.map((l) => (
            <span key={l.label} className="inline-flex items-center gap-1">
              <span
                aria-hidden
                className="inline-block h-0 w-3 border-t-2"
                style={{ borderColor: `var(${l.token})`, borderTopStyle: l.dashed ? 'dashed' : 'solid' }}
              />
              {l.label}
            </span>
          ))}
          {limit !== undefined && limit > 0 && (
            <span className="inline-flex items-center gap-1">
              <span aria-hidden className="inline-block h-0 w-3 border-t-2 border-dashed" style={{ borderColor: 'var(--line-warn)' }} />
              {t('metricsHistory.limit')}
            </span>
          )}
        </span>
      </figcaption>
      <div ref={wrapRef} className="relative w-full" style={{ height: H }}>
        <canvas
          ref={canvasRef}
          role="img"
          aria-label={`${title} · ${summary}`}
          className="block"
          style={{ width: width || '100%', height: H }}
          onMouseMove={onMove}
          onMouseLeave={() => setHover(null)}
        />
        {hover !== null && hoverAt !== undefined && (
          <div
            className="pointer-events-none absolute top-1 z-10 flex min-w-36 flex-col gap-0.5 rounded-sm border border-border-2 bg-bg-1/95 px-2.5 py-1.5 text-2xs shadow-float backdrop-blur"
            style={{ left: Math.min(Math.max(hoverX + 10, PAD.left), Math.max(PAD.left, width - 160)) }}
            data-testid="history-tooltip"
          >
            <span className="num text-fg-3">
              {new Intl.DateTimeFormat(locale, { dateStyle: 'medium', timeStyle: 'short' }).format(hoverAt)}
            </span>
            {lines.map((l) => (
              <span key={l.label} className="num flex justify-between gap-3 text-fg-1">
                <span className="text-fg-2">{l.label}</span>
                <span>
                  {format(l.values[hover] ?? 0)}
                  {l.band ? <span className="text-fg-3"> · {t('metricsHistory.max')} {format(l.band[hover] ?? 0)}</span> : null}
                </span>
              </span>
            ))}
          </div>
        )}
      </div>
    </figure>
  );
}
