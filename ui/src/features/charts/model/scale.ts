/**
 * Small, pure helpers of the SVG charts: linear scales, "nice" ticks (1-2-5) and paths.
 * No D3: the charts are a handful of lines and bars.
 */

export const DAY_MS = 86_400_000;

/** A linear map `[d0, d1] → [r0, r1]` (a flat domain maps to the middle of the range). */
export function linear(d0: number, d1: number, r0: number, r1: number): (value: number) => number {
  if (d1 === d0) return () => (r0 + r1) / 2;
  const k = (r1 - r0) / (d1 - d0);
  return (value) => r0 + (value - d0) * k;
}

/** The 1-2-5 step that splits `span` in about `count` parts. */
export function niceStep(span: number, count: number): number {
  if (!(span > 0) || count < 1) return 1;
  const raw = span / count;
  const magnitude = 10 ** Math.floor(Math.log10(raw));
  const norm = raw / magnitude;
  const factor = norm <= 1 ? 1 : norm <= 2 ? 2 : norm <= 5 ? 5 : 10;
  return factor * magnitude;
}

/** Ticks from 0 to the first multiple of a nice step that covers `max` (always ≥ 2 ticks). */
export function niceTicks(max: number, count = 4): number[] {
  if (!(max > 0)) return [0, 1];
  const step = niceStep(max, count);
  const top = Math.ceil(max / step - 1e-9) * step;
  const ticks: number[] = [];
  for (let v = 0; v <= top + step / 2; v += step) ticks.push(Math.round(v / step) * step);
  return ticks;
}

/** The top of the axis of `niceTicks(max, count)`. */
export function niceMax(max: number, count = 4): number {
  const ticks = niceTicks(max, count);
  return ticks[ticks.length - 1] ?? 1;
}

/** `count` evenly spaced instants from `t0` to `t1` (both included). */
export function timeTicks(t0: number, t1: number, count = 3): number[] {
  if (count <= 1 || t1 <= t0) return [t0];
  return Array.from({ length: count }, (_, i) => t0 + ((t1 - t0) * i) / (count - 1));
}

export interface Point {
  x: number;
  y: number;
}

const r = (v: number) => Math.round(v * 100) / 100;

/** `M x y L x y …` (empty without points). */
export function linePath(points: readonly Point[]): string {
  return points.map((p, i) => `${i === 0 ? 'M' : 'L'}${r(p.x)} ${r(p.y)}`).join(' ');
}

/** The closed area under a line, down to `baseY`. */
export function areaPath(points: readonly Point[], baseY: number): string {
  const first = points[0];
  const last = points[points.length - 1];
  if (!first || !last) return '';
  return `${linePath(points)} L${r(last.x)} ${r(baseY)} L${r(first.x)} ${r(baseY)} Z`;
}

/** UTC midnight of a `YYYY-MM-DD` day (NaN if it is not one). */
export function dayStart(day: string): number {
  return /^\d{4}-\d{2}-\d{2}$/.test(day) ? Date.parse(`${day}T00:00:00Z`) : Number.NaN;
}
