/** Overall progress of a conversion: rows over the expected rows, else bytes, else tables. */
import type { ExplorerProgressDto } from '@/lib/contracts-explorer';

export function progressFraction(p: ExplorerProgressDto): number {
  if (p.state === 'ready') return 1;
  const expected = p.tables.reduce((s, x) => s + (x.rowsExpected ?? 0), 0);
  if (expected > 0) return Math.min(1, p.rowsDone / expected);
  if (p.bytesTotal) return Math.min(1, p.bytesDone / p.bytesTotal);
  return p.tablesTotal ? p.tablesDone / p.tablesTotal : 0;
}
