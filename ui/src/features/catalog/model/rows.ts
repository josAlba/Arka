/** Rows of the virtualized logs: a header per local day, then its entries (newest first). Pure. */
import { dayKey, startOfDay } from './days';

export type LogRow<T> =
  | { kind: 'day'; key: string; day: number; count: number; bytes: number }
  | { kind: 'item'; key: string; item: T; day: number };

export function groupByDay<T>(items: readonly T[], tsOf: (item: T) => string, idOf: (item: T) => string, bytesOf?: (item: T) => number): LogRow<T>[] {
  const rows: LogRow<T>[] = [];
  let header: Extract<LogRow<T>, { kind: 'day' }> | null = null;
  for (const item of items) {
    const at = Date.parse(tsOf(item));
    const key = dayKey(at);
    if (!header || header.key !== `day-${key}`) {
      header = { kind: 'day', key: `day-${key}`, day: startOfDay(at), count: 0, bytes: 0 };
      rows.push(header);
    }
    header.count++;
    header.bytes += bytesOf?.(item) ?? 0;
    rows.push({ kind: 'item', key: idOf(item), item, day: header.day });
  }
  return rows;
}

/** Index of the day header that owns row `index` (sticky header). */
export function headerIndexFor<T>(rows: readonly LogRow<T>[], index: number): number {
  for (let i = Math.min(index, rows.length - 1); i >= 0; i--) if (rows[i]?.kind === 'day') return i;
  return -1;
}

/** Space saved by compression, 0..1 ("85 % ahorro"). */
export function savings(original: number, stored: number): number {
  if (!(original > 0)) return 0;
  return Math.min(1, Math.max(0, 1 - stored / original));
}

/** "9f2c…e41a" */
export function shortHash(sha: string, head = 4, tail = 4): string {
  return sha.length <= head + tail + 1 ? sha : `${sha.slice(0, head)}…${sha.slice(-tail)}`;
}

/** An incremental (deduplicated) version: its file is its tree (`….tree.zst`, ADR-013). */
export function isIncremental(v: { file: string }): boolean {
  return v.file.endsWith('.tree.zst') || v.file.endsWith('.tree.zst.age');
}
