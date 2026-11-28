/** Refs grouped by the commit they point to, in the order the pills show them. */
import type { GitRefDto } from '@/lib/contracts-git';

const RANK = { local: 0, remote: 1, tag: 2 } as const;

export function refsByCommit(refs: readonly GitRefDto[]): Map<string, GitRefDto[]> {
  const out = new Map<string, GitRefDto[]>();
  for (const r of refs) {
    const list = out.get(r.target) ?? [];
    list.push(r);
    out.set(r.target, list);
  }
  for (const list of out.values()) list.sort((a, b) => RANK[a.kind] - RANK[b.kind] || a.name.localeCompare(b.name));
  return out;
}

/** The local name a checkout of `ref` lands on (`origin/feature` → `feature`). */
export function checkoutName(ref: GitRefDto): string | null {
  if (ref.kind === 'local') return ref.name;
  if (ref.kind === 'remote') return ref.name.split('/').slice(1).join('/') || null;
  return null;
}
