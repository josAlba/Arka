/**
 * Locale-aware formatting of the figures the backend sends raw (bytes, dates,
 * throughput). Pure functions: the locale is passed in, so they are testable.
 */

const KB = 1e3;
const MB = 1e6;
const GB = 1e9;
const TB = 1e12;

type ByteUnit = 'byte' | 'kilobyte' | 'megabyte' | 'gigabyte' | 'terabyte';

// Building an `Intl` formatter costs ~100× a `format` call, and the schematic and the mock
// format thousands of figures on their first render: the formatters are built once per
// locale and options and then reused.
const numberFormats = new Map<string, Intl.NumberFormat>();
const dateFormats = new Map<string, Intl.DateTimeFormat>();
const relativeFormats = new Map<string, Intl.RelativeTimeFormat>();

function cached<F, O>(cache: Map<string, F>, make: new (locale: string, options: O) => F, locale: string, options: O): F {
  const key = `${locale}|${JSON.stringify(options)}`;
  let formatter = cache.get(key);
  if (!formatter) {
    formatter = new make(locale, options);
    cache.set(key, formatter);
  }
  return formatter;
}

/** A shared `Intl.NumberFormat` for `locale` and `options`. */
export function numberFormat(locale: string, options: Intl.NumberFormatOptions = {}): Intl.NumberFormat {
  return cached(numberFormats, Intl.NumberFormat, locale, options);
}

/** A shared `Intl.DateTimeFormat` for `locale` and `options`. */
export function dateTimeFormat(locale: string, options: Intl.DateTimeFormatOptions = {}): Intl.DateTimeFormat {
  return cached(dateFormats, Intl.DateTimeFormat, locale, options);
}

/** A shared `Intl.RelativeTimeFormat` for `locale` and `options`. */
export function relativeTimeFormat(locale: string, options: Intl.RelativeTimeFormatOptions = {}): Intl.RelativeTimeFormat {
  return cached(relativeFormats, Intl.RelativeTimeFormat, locale, options);
}

export interface SplitValue {
  value: number;
  unit: string;
  /** Fraction digits to show. */
  digits: number;
}

const UNITS: readonly [number, ByteUnit][] = [
  [TB, 'terabyte'],
  [GB, 'gigabyte'],
  [MB, 'megabyte'],
  [KB, 'kilobyte'],
  [1, 'byte'],
];

function digitsFor(value: number): number {
  const abs = Math.abs(value);
  if (abs >= 100) return 0;
  if (abs >= 10) return 1;
  return 2;
}

/** Unit of `bytes`, moving up when the shown value rounds to 1000 ("999,9 kB" → "1 MB"). */
function byteUnit(bytes: number): [number, ByteUnit] {
  const abs = Math.abs(bytes);
  const i = UNITS.findIndex(([div]) => abs >= div);
  const [div, unit] = UNITS[i < 0 ? UNITS.length - 1 : i] ?? [1, 'byte'];
  const up = UNITS[i - 1];
  return up && Math.round(abs / div) >= 1000 ? up : [div, unit];
}

/** "1,38 GB" */
export function formatBytes(bytes: number, locale: string): string {
  const [div, unit] = byteUnit(bytes);
  const v = bytes / div;
  return numberFormat(locale, {
    style: 'unit',
    unit,
    unitDisplay: 'short',
    maximumFractionDigits: unit === 'byte' ? 0 : digitsFor(v),
  }).format(v);
}

/** Value + unit label separately, for count-up animations ("1,2" + "TB"). */
export function splitBytes(bytes: number, locale: string): SplitValue {
  const [div, unit] = byteUnit(bytes);
  const v = bytes / div;
  const parts = numberFormat(locale, { style: 'unit', unit, unitDisplay: 'short' }).formatToParts(1);
  const label = parts.find((p) => p.type === 'unit')?.value ?? '';
  return { value: v, unit: label, digits: unit === 'byte' ? 0 : digitsFor(v) };
}

const SPEED_UNITS: readonly [number, string][] = [
  [GB, 'GB/s'],
  [MB, 'MB/s'],
  [KB, 'KB/s'],
  [1, 'B/s'],
];

/** Unit of a throughput in bytes per second, moving up when the shown value rounds to 1000. */
function throughputUnit(bps: number): [number, string] {
  const abs = Math.abs(bps);
  const i = SPEED_UNITS.findIndex(([div]) => abs >= div);
  const [div, unit] = SPEED_UNITS[i < 0 ? SPEED_UNITS.length - 1 : i] ?? [1, 'B/s'];
  const up = SPEED_UNITS[i - 1];
  return up && Math.round(abs / div) >= 1000 ? up : [div, unit];
}

/** "850 KB/s", "8,5 MB/s", "48 MB/s", "1,2 GB/s" (decimal units, B/s below 1 KB/s). */
export function formatThroughput(bps: number, locale: string): string {
  const [div, unit] = throughputUnit(bps);
  const v = bps / div;
  const value = numberFormat(locale, { maximumFractionDigits: unit === 'B/s' ? 0 : digitsFor(v) }).format(v);
  return `${value} ${unit}`;
}

export function formatNumber(n: number, locale: string, digits = 0): string {
  return numberFormat(locale, { maximumFractionDigits: digits, minimumFractionDigits: digits }).format(n);
}

/** "62 %" */
export function formatPercent(fraction: number, locale: string): string {
  return numberFormat(locale, { style: 'percent', maximumFractionDigits: 0 }).format(fraction);
}

/** "0:41" / "1:02:13" */
export function formatEta(seconds: number): string {
  const s = Math.max(0, Math.round(seconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  const pad = (n: number) => String(n).padStart(2, '0');
  return h > 0 ? `${h}:${pad(m)}:${pad(sec)}` : `${m}:${pad(sec)}`;
}

/** "2 min 31 s" */
export function formatDuration(ms: number, locale: string): string {
  const s = Math.round(ms / 1000);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  const fmt = (v: number, unit: 'hour' | 'minute' | 'second') =>
    numberFormat(locale, { style: 'unit', unit, unitDisplay: 'short' }).format(v);
  if (h > 0) return `${fmt(h, 'hour')} ${fmt(m, 'minute')}`;
  if (m > 0) return `${fmt(m, 'minute')} ${fmt(sec, 'second')}`;
  return fmt(sec, 'second');
}

const RELATIVE_STEPS: [Intl.RelativeTimeFormatUnit, number][] = [
  ['second', 60],
  ['minute', 60],
  ['hour', 24],
  ['day', 7],
  ['week', 4.35],
  ['month', 12],
  ['year', Infinity],
];

/** "hace 2 h" / "dentro de 4 min" */
export function formatRelative(iso: string, now: number, locale: string): string {
  let delta = (Date.parse(iso) - now) / 1000;
  const rtf = relativeTimeFormat(locale, { numeric: 'auto', style: 'narrow' });
  for (const [unit, size] of RELATIVE_STEPS) {
    // Compare what is shown (rounded): 59,6 min is "1 h", not "60 min".
    if (Math.abs(Math.round(delta)) < size) {
      if (unit === 'second') return rtf.format(0, 'minute');
      return rtf.format(Math.round(delta), unit);
    }
    delta /= size;
  }
  return rtf.format(Math.round(delta), 'year');
}

/** "04:00" today/tomorrow-ish, "dom 02:00" further away, relative when < 1 h. */
export function formatNextRun(iso: string, now: number, locale: string): string {
  const at = Date.parse(iso);
  const delta = at - now;
  if (delta < 60 * 60_000) return formatRelative(iso, now, locale);
  if (delta < 20 * 60 * 60_000) {
    return dateTimeFormat(locale, { hour: '2-digit', minute: '2-digit' }).format(at);
  }
  return dateTimeFormat(locale, { weekday: 'short', hour: '2-digit', minute: '2-digit' }).format(at);
}

/** "26/11/2026 03:15" */
export function formatDateTime(iso: string, locale: string): string {
  return dateTimeFormat(locale, { dateStyle: 'short', timeStyle: 'short' }).format(Date.parse(iso));
}

/** "10:42" */
export function formatClock(iso: string, locale: string): string {
  return dateTimeFormat(locale, { hour: '2-digit', minute: '2-digit' }).format(Date.parse(iso));
}

/** "26 nov" */
export function formatShortDate(iso: string, locale: string): string {
  return dateTimeFormat(locale, { day: 'numeric', month: 'short' }).format(Date.parse(iso));
}

/** "4 ms" */
export function formatLatency(ms: number, locale: string): string {
  return numberFormat(locale, { style: 'unit', unit: 'millisecond', unitDisplay: 'short' }).format(ms);
}
