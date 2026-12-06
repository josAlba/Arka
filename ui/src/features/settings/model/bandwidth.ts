/**
 * Bandwidth limits (SDD §10.17) in the UI: the same rules as `BandwidthPolicy` in the domain,
 * to edit, validate and describe a policy and to say which limits apply at a moment.
 * Rates are bytes per second (decimal units: KB = 10³ B, MB = 10⁶ B); days are a mask (bit 0
 * = Monday); times `HH:MM`.
 */
import type { BandwidthPolicyDto, BandwidthWindowDto } from '@/bindings';
import { formatThroughput } from '@/lib/format';

/** 64 KB/s: below that, transfers time out. */
export const MIN_BPS = 64_000;
export const MAX_WINDOWS = 16;
export const EVERY_DAY = 0b111_1111;
export const WEEKDAYS = 0b001_1111;
export const WEEKEND = 0b110_0000;

export interface Limits {
  upload: number | null;
  download: number | null;
}

/** `HH:MM` → minutes since midnight (`null` when it is not a time). */
export function parseTime(raw: string): number | null {
  const m = /^(\d{2}):(\d{2})$/.exec(raw.trim());
  if (!m) return null;
  const h = Number(m[1]);
  const min = Number(m[2]);
  return h < 24 && min < 60 ? h * 60 + min : null;
}

/** Monday = 0 … Sunday = 6 (the bits of a day mask). */
export function weekdayIndex(date: Date): number {
  return (date.getDay() + 6) % 7;
}

export function hasDay(mask: number, index: number): boolean {
  return (mask & (1 << index)) !== 0;
}

export function toggleDay(mask: number, index: number): number {
  return mask ^ (1 << index);
}

/**
 * Whether the window covers this local moment. A window that ends before it starts crosses
 * midnight, and the part after midnight belongs to the day it started.
 */
export function windowContains(w: BandwidthWindowDto, at: Date): boolean {
  const from = parseTime(w.from);
  const to = parseTime(w.to);
  if (from === null || to === null || from === to) return false;
  const day = weekdayIndex(at);
  const minute = at.getHours() * 60 + at.getMinutes();
  if (from < to) return hasDay(w.days, day) && from <= minute && minute < to;
  const yesterday = (day + 6) % 7;
  return (hasDay(w.days, day) && minute >= from) || (hasDay(w.days, yesterday) && minute < to);
}

/** The limits in force at a local moment: the first window that covers it, or the base ones. */
export function limitsAt(policy: BandwidthPolicyDto | null | undefined, at: Date): Limits {
  if (!policy) return { upload: null, download: null };
  const w = (policy.windows ?? []).find((x) => windowContains(x, at));
  const src = w ?? policy;
  return { upload: src.upload ?? null, download: src.download ?? null };
}

/** The strictest of two limits, direction by direction. */
export function strictest(a: Limits, b: Limits): Limits {
  const min = (x: number | null, y: number | null) => (x === null ? y : y === null ? x : Math.min(x, y));
  return { upload: min(a.upload, b.upload), download: min(a.download, b.download) };
}

/** No rate anywhere: the same as no policy. */
export function isUnlimited(policy: BandwidthPolicyDto | null | undefined): boolean {
  if (!policy) return true;
  return policy.upload == null && policy.download == null && (policy.windows ?? []).every((w) => w.upload == null && w.download == null);
}

const RATE_UNITS: Record<string, number> = { 'b/s': 1, 'kb/s': 1_000, 'mb/s': 1_000_000, 'gb/s': 1_000_000_000 };

/**
 * Rate typed by the user → bytes per second; `null` for empty, `NaN` if invalid.
 * A bare number is MB/s; an explicit `B/s`, `KB/s`, `MB/s` or `GB/s` suffix is honoured
 * (decimal units). Reads back exactly what `rateText` writes.
 */
export function parseRate(raw: string): number | null {
  const text = raw.trim().replace(',', '.');
  if (text === '') return null;
  const match = /^(\d+(?:\.\d+)?)\s*([kmg]?b\/s)?$/i.exec(text);
  if (!match) return Number.NaN;
  const value = Number(match[1]);
  if (!Number.isFinite(value) || value <= 0) return Number.NaN;
  const unit = RATE_UNITS[(match[2] ?? 'mb/s').toLowerCase()] ?? 1_000_000;
  return Math.round(value * unit);
}

/**
 * Bytes per second → the text of a field, with its unit ("1 MB/s", "64 KB/s", "1,234 MB/s").
 * Unlike `formatRate` it never rounds nor groups thousands: reopening a limit and saving it
 * again keeps the exact value (`parseRate(rateText(x)) === x`).
 */
export function rateText(bps: number | null | undefined, locale: string): string {
  if (bps == null) return '';
  const [div, unit] =
    bps >= 1_000_000_000 ? [1_000_000_000, 'GB/s'] : bps >= 1_000_000 ? [1_000_000, 'MB/s'] : bps >= 1_000 ? [1_000, 'KB/s'] : [1, 'B/s'];
  const value = new Intl.NumberFormat(locale, { useGrouping: false, maximumFractionDigits: 9 }).format(bps / div);
  return `${value} ${unit}`;
}

/** "1,5 MB/s" / "64 KB/s". */
export function formatRate(bps: number, locale: string): string {
  return formatThroughput(bps, locale);
}

export type PolicyError = 'rate' | 'time' | 'same' | 'days' | 'tooMany';

/** What is wrong with a policy (empty: valid). Window errors carry their index. */
export function validatePolicy(policy: BandwidthPolicyDto): { field: string; error: PolicyError }[] {
  const out: { field: string; error: PolicyError }[] = [];
  const rate = (field: string, v: number | null | undefined) => {
    if (v != null && (!Number.isFinite(v) || v < MIN_BPS)) out.push({ field, error: 'rate' });
  };
  rate('upload', policy.upload);
  rate('download', policy.download);
  const windows = policy.windows ?? [];
  if (windows.length > MAX_WINDOWS) out.push({ field: 'windows', error: 'tooMany' });
  windows.forEach((w, i) => {
    rate(`windows.${i}.upload`, w.upload);
    rate(`windows.${i}.download`, w.download);
    const from = parseTime(w.from);
    const to = parseTime(w.to);
    if (from === null) out.push({ field: `windows.${i}.from`, error: 'time' });
    if (to === null) out.push({ field: `windows.${i}.to`, error: 'time' });
    if (from !== null && from === to) out.push({ field: `windows.${i}.to`, error: 'same' });
    if ((w.days & EVERY_DAY) === 0) out.push({ field: `windows.${i}.days`, error: 'days' });
  });
  return out;
}

/** The policy to send: `null` when it limits nothing. */
export function normalizePolicy(policy: BandwidthPolicyDto): BandwidthPolicyDto | null {
  return isUnlimited(policy) ? null : { upload: policy.upload ?? null, download: policy.download ?? null, windows: policy.windows ?? [] };
}

/** A new window: weekdays from 08:00 to 20:00 with 1 MB/s of upload. */
export function officeHours(): BandwidthWindowDto {
  return { days: WEEKDAYS, from: '08:00', to: '20:00', upload: 1_000_000, download: null };
}

/** The days of a window as a word when it is a common set (`null` otherwise). */
export function commonDays(mask: number): 'everyDay' | 'weekdays' | 'weekend' | null {
  if (mask === EVERY_DAY) return 'everyDay';
  if (mask === WEEKDAYS) return 'weekdays';
  if (mask === WEEKEND) return 'weekend';
  return null;
}

/** The text fields of the editor (rates as typed, with their unit). */
export interface WindowDraft {
  days: number;
  from: string;
  to: string;
  upload: string;
  download: string;
}

export interface PolicyDraft {
  upload: string;
  download: string;
  windows: WindowDraft[];
}

export function draftOf(policy: BandwidthPolicyDto | null | undefined, locale: string): PolicyDraft {
  return {
    upload: rateText(policy?.upload, locale),
    download: rateText(policy?.download, locale),
    windows: (policy?.windows ?? []).map((w) => ({
      days: w.days,
      from: w.from,
      to: w.to,
      upload: rateText(w.upload, locale),
      download: rateText(w.download, locale),
    })),
  };
}

export function policyOf(draft: PolicyDraft): BandwidthPolicyDto {
  return {
    upload: parseRate(draft.upload),
    download: parseRate(draft.download),
    windows: draft.windows.map((w) => ({ days: w.days, from: w.from, to: w.to, upload: parseRate(w.upload), download: parseRate(w.download) })),
  };
}
