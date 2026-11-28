/** Pure helpers of "Comparar con…": the default other version, the table counters and the bar. */
import type { TableDiffDto, VersionDto } from '@/lib/contracts';

export interface ChangeCounts {
  added: number;
  modified: number;
  removed: number;
  unchanged: number;
}

/** The version to compare with by default: the one just before `from`, else the newest other one. */
export function defaultOther<T extends Pick<VersionDto, 'id' | 'createdAt'>>(candidates: readonly T[], from: Pick<VersionDto, 'id' | 'createdAt'>): string | undefined {
  const others = candidates.filter((v) => v.id !== from.id);
  const older = others.filter((v) => v.createdAt < from.createdAt).sort((a, b) => (a.createdAt < b.createdAt ? 1 : -1))[0];
  return (older ?? others[0])?.id;
}

/** Database versions: the counters are about tables (absent change = same rows and content). */
export function tableCounts(tables: readonly TableDiffDto[]): ChangeCounts {
  const out: ChangeCounts = { added: 0, modified: 0, removed: 0, unchanged: 0 };
  for (const t of tables) out[t.change ?? 'unchanged']++;
  return out;
}

/** Share of each kind of change (0..1, adds up to 1; all zero when there is nothing). */
export function shares(c: ChangeCounts): ChangeCounts {
  const total = c.added + c.modified + c.removed + c.unchanged;
  if (total === 0) return { added: 0, modified: 0, removed: 0, unchanged: 0 };
  return { added: c.added / total, modified: c.modified / total, removed: c.removed / total, unchanged: c.unchanged / total };
}

/** "+1 204" / "−18" / "±0" for a row count going from `a` to `b`. */
export function rowDelta(a: number | undefined, b: number | undefined): { sign: 'up' | 'down' | 'same'; value: number } {
  const d = (b ?? 0) - (a ?? 0);
  return { sign: d > 0 ? 'up' : d < 0 ? 'down' : 'same', value: Math.abs(d) };
}
