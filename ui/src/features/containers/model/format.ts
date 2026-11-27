/** Short figures of the container nodes (`tabular-nums` in the UI). */
import { formatBytes, formatThroughput } from '@/lib/format';

/** "4 d", "3 h", "12 min", "40 s". */
export function shortUptime(ms: number, locale: string): string {
  const s = Math.max(0, Math.round(ms / 1000));
  const fmt = (v: number, unit: 'day' | 'hour' | 'minute' | 'second') =>
    new Intl.NumberFormat(locale, { style: 'unit', unit, unitDisplay: 'narrow' }).format(v);
  if (s >= 86_400) return fmt(Math.floor(s / 86_400), 'day');
  if (s >= 3_600) return fmt(Math.floor(s / 3_600), 'hour');
  if (s >= 60) return fmt(Math.floor(s / 60), 'minute');
  return fmt(s, 'second');
}

/** "12 %". */
export function percent(value: number, locale: string): string {
  return new Intl.NumberFormat(locale, { maximumFractionDigits: value < 10 ? 1 : 0 }).format(value) + ' %';
}

/** "1,9 GB / 4 GB" (the limit when there is one). */
export function memory(used: number, limit: number | undefined, locale: string): string {
  return limit ? `${formatBytes(used, locale)} / ${formatBytes(limit, locale)}` : formatBytes(used, locale);
}

export function rate(bps: number, locale: string): string {
  return formatThroughput(bps, locale);
}
