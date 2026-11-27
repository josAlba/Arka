/** Pure helpers of the Settings screen: validation and the concurrency model. */
import type { SettingsDto } from '@/lib/contracts';

export const CONCURRENCY = { min: 1, max: 8 } as const;
export const LOG_DAYS = { min: 7, max: 365 } as const;

export type PathIssue = 'required' | 'relative';

/** A repository/staging path must be absolute (`/…`) or home-relative (`~/…`). */
export function validatePath(path: string): PathIssue | null {
  const p = path.trim();
  if (!p) return 'required';
  return p.startsWith('/') || p === '~' || p.startsWith('~/') ? null : 'relative';
}

export function clamp(n: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, Math.round(n)));
}

/** Effective limit of a server: its override or the default. */
export function serverLimit(settings: Pick<SettingsDto, 'perServerConcurrency' | 'serverConcurrency'>, serverId: string): number {
  return settings.serverConcurrency[serverId] ?? settings.perServerConcurrency;
}

/** Sets (or clears, when equal to the default) a per-server override. */
export function withServerLimit(
  settings: Pick<SettingsDto, 'perServerConcurrency' | 'serverConcurrency'>,
  serverId: string,
  limit: number,
): Record<string, number> {
  const next = { ...settings.serverConcurrency };
  const value = clamp(limit, CONCURRENCY.min, CONCURRENCY.max);
  if (value === settings.perServerConcurrency) delete next[serverId];
  else next[serverId] = value;
  return next;
}

/** Arka / other / free fractions of the repository volume (sum ≤ 1). */
export function spaceShares(total: number, free: number, arka: number): { arka: number; other: number; free: number } {
  if (total <= 0) return { arka: 0, other: 0, free: 0 };
  const a = Math.max(0, arka) / total;
  const f = Math.max(0, free) / total;
  return { arka: a, free: f, other: Math.max(0, 1 - a - f) };
}

/** Plain-text diagnostics block (to paste in an issue). */
export function diagnosticsText(lines: readonly [string, string][]): string {
  const width = Math.max(...lines.map(([k]) => k.length));
  return lines.map(([k, v]) => `${k.padEnd(width)}  ${v}`).join('\n');
}

// --- 2A-ops ------------------------------------------------------------------------------

export const VERIFY_DAYS = { min: 1, max: 90 } as const;

/** An http(s) URL with a host (the backend checks it again). */
export function validWebhookUrl(raw: string): boolean {
  const url = raw.trim();
  if (url.length > 2048 || !/^https?:\/\//i.test(url)) return false;
  try {
    return new URL(url).host !== '';
  } catch {
    return false;
  }
}

/** The quiet window covers every hour when it starts and ends at the same hour. */
export function isAnyHour(start: number, end: number): boolean {
  return start === end;
}

/** Fraction of a verification pass done (0 while nothing is counted yet). */
export function passFraction(checked: number, total: number): number {
  return total > 0 ? Math.min(1, checked / total) : 0;
}
