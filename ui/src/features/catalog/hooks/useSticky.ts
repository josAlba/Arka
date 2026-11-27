import { DAY_HEADER_H } from '../components/DayHeader';
import { headerIndexFor, type LogRow } from '../model/rows';

/** Day header pinned at the top, pushed up by the next one (sticky look). */
export function useSticky<T>(
  scrollOffset: number,
  rows: readonly LogRow<T>[],
  virtualItems: readonly { index: number; start: number; end: number }[],
): { row: Extract<LogRow<T>, { kind: 'day' }>; push: number } | null {
  if (scrollOffset <= 0) return null;
  const top = virtualItems.find((v) => v.end > scrollOffset);
  if (!top) return null;
  const hi = headerIndexFor(rows, top.index);
  const row = rows[hi];
  if (!row || row.kind !== 'day') return null;
  const next = virtualItems.find((v) => v.index > hi && rows[v.index]?.kind === 'day');
  const push = next ? Math.min(0, next.start - scrollOffset - DAY_HEADER_H) : 0;
  return { row, push };
}
