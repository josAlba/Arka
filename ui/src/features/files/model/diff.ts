/**
 * Line diff for the save conflict and "Versiones en las copias" (Myers' O(ND) algorithm).
 * Pure.
 */

export type DiffLine = { kind: 'same' | 'add' | 'del'; text: string; a?: number; b?: number };

export interface DiffResult {
  lines: DiffLine[];
  added: number;
  removed: number;
  /** Too different to compare line by line: only the counts. */
  truncated: boolean;
}

const MAX_EDITS = 4000;

export function diffLines(before: string, after: string): DiffResult {
  const a = before.split('\n');
  const b = after.split('\n');
  const n = a.length;
  const m = b.length;
  const max = n + m;
  const v = new Map<number, number>([[1, 0]]);
  const trace: Map<number, number>[] = [];
  let found = false;
  for (let d = 0; d <= Math.min(max, MAX_EDITS); d++) {
    trace.push(new Map(v));
    for (let k = -d; k <= d; k += 2) {
      const down = k === -d || (k !== d && (v.get(k - 1) ?? -1) < (v.get(k + 1) ?? -1));
      let x = down ? (v.get(k + 1) ?? 0) : (v.get(k - 1) ?? 0) + 1;
      let y = x - k;
      while (x < n && y < m && a[x] === b[y]) {
        x++;
        y++;
      }
      v.set(k, x);
      if (x >= n && y >= m) {
        found = true;
        break;
      }
    }
    if (found) break;
  }
  if (!found) {
    return { lines: [], added: m, removed: n, truncated: true };
  }
  // Walk the trace back.
  const out: DiffLine[] = [];
  let x = n;
  let y = m;
  for (let d = trace.length - 1; d >= 0; d--) {
    const vd = trace[d] ?? new Map<number, number>();
    const k = x - y;
    const down = k === -d || (k !== d && (vd.get(k - 1) ?? -1) < (vd.get(k + 1) ?? -1));
    const prevK = down ? k + 1 : k - 1;
    const prevX = vd.get(prevK) ?? 0;
    const prevY = prevX - prevK;
    while (x > prevX && y > prevY) {
      x--;
      y--;
      out.push({ kind: 'same', text: a[x] ?? '', a: x + 1, b: y + 1 });
    }
    if (d > 0) {
      if (down) {
        y--;
        out.push({ kind: 'add', text: b[y] ?? '', b: y + 1 });
      } else {
        x--;
        out.push({ kind: 'del', text: a[x] ?? '', a: x + 1 });
      }
    }
  }
  out.reverse();
  return { lines: out, added: out.filter((l) => l.kind === 'add').length, removed: out.filter((l) => l.kind === 'del').length, truncated: false };
}

/** Only the changes with `context` lines around them (`null` = a fold of hidden lines). */
export function hunks(lines: readonly DiffLine[], context = 3): (DiffLine | { kind: 'fold'; count: number })[] {
  const keep = new Set<number>();
  lines.forEach((l, i) => {
    if (l.kind !== 'same') for (let j = Math.max(0, i - context); j <= Math.min(lines.length - 1, i + context); j++) keep.add(j);
  });
  const out: (DiffLine | { kind: 'fold'; count: number })[] = [];
  let hidden = 0;
  lines.forEach((l, i) => {
    if (keep.has(i)) {
      if (hidden > 0) out.push({ kind: 'fold', count: hidden });
      hidden = 0;
      out.push(l);
    } else hidden++;
  });
  if (hidden > 0) out.push({ kind: 'fold', count: hidden });
  return out;
}
