/**
 * Read side of the Registro (SDD §8) in the mock: the filters behind
 * `ListVersions` and `ListActivity`, and paging. Pure functions.
 */
import type { ActivityDto, ActivityFilterDto, PageDto, PageRequestDto, VersionDto, VersionFilterDto } from '../contracts';

const has = <T>(list: readonly T[] | undefined, value: T) => !list || list.length === 0 || list.includes(value);

function inRange(ts: string, from?: string, to?: string): boolean {
  const t = Date.parse(ts);
  if (from && t < Date.parse(from)) return false;
  if (to && t >= Date.parse(to)) return false;
  return true;
}

function norm(s: string): string {
  return s.normalize('NFD').replace(/\p{Diacritic}/gu, '').toLowerCase();
}

export function matchesVersion(v: VersionDto, f: VersionFilterDto): boolean {
  if (!has(f.serverIds, v.serverId) || !has(f.planIds, v.planId) || !has(f.kinds, v.kind)) return false;
  if (f.statuses && f.statuses.length > 0) {
    const pinned = v.pinned && v.status === 'available';
    const ok = f.statuses.some((s) => (s === 'pinned' ? pinned : s === 'available' ? v.status === 'available' : v.status === s));
    if (!ok) return false;
  }
  if (!inRange(v.createdAt, f.from, f.to)) return false;
  const q = f.search?.trim();
  if (q) {
    const needle = norm(q);
    const hay = norm(`${v.planName} ${v.serverName} ${v.file} ${v.contents} ${v.absolutePath}`);
    if (!hay.includes(needle) && !v.sha256.startsWith(needle)) return false;
  }
  return true;
}

export function matchesActivity(a: ActivityDto, f: ActivityFilterDto): boolean {
  if (!has(f.categories, a.category) || !has(f.levels, a.level)) return false;
  if (f.serverIds && f.serverIds.length > 0 && (!a.serverId || !f.serverIds.includes(a.serverId))) return false;
  if (f.planIds && f.planIds.length > 0 && (!a.planId || !f.planIds.includes(a.planId))) return false;
  if (!inRange(a.ts, f.from, f.to)) return false;
  const q = f.search?.trim();
  if (q && !norm(a.message).includes(norm(q))) return false;
  return true;
}

export function page<T>(items: readonly T[], req: PageRequestDto): PageDto<T> {
  const offset = Math.max(0, req.offset);
  return { items: items.slice(offset, offset + Math.max(0, req.limit)), total: items.length, offset };
}
