/**
 * UI filter state of the Registro → backend filter DTOs (SDD §9.3
 * `ListVersions(filter, page)` / `ListActivity(filter, page)`). Pure.
 */
import type { ActivityFilterDto, ActivityLevel, RunOutcomeFilterDto, VersionFilterDto } from '@/lib/contracts';
import type { CatalogFilters, CatalogTab, DateRange, RangeKind } from '../store';
import { addDays, dayRange, startOfDay } from './days';

export function toVersionFilter(f: CatalogFilters): VersionFilterDto {
  const out: VersionFilterDto = {};
  if (f.groupIds.length) out.groupIds = [...f.groupIds];
  if (f.serverIds.length) out.serverIds = [...f.serverIds];
  if (f.planIds.length) out.planIds = [...f.planIds];
  if (f.kinds.length) out.kinds = [...f.kinds];
  if (f.statuses.length) out.statuses = [...f.statuses];
  if (f.range) {
    out.from = f.range.from;
    out.to = f.range.to;
  }
  const q = f.search.trim();
  if (q) out.search = q;
  return out;
}

export function toActivityFilter(f: CatalogFilters): ActivityFilterDto {
  const out: ActivityFilterDto = {};
  if (f.categories.length) out.categories = [...f.categories];
  if (f.levels.length) out.levels = [...f.levels];
  if (f.groupIds.length) out.groupIds = [...f.groupIds];
  if (f.serverIds.length) out.serverIds = [...f.serverIds];
  if (f.planIds.length) out.planIds = [...f.planIds];
  if (f.range) {
    out.from = f.range.from;
    out.to = f.range.to;
  }
  const q = f.search.trim();
  if (q) out.search = q;
  return out;
}

/** A server id that matches nothing (the nil UUID): a filter on an empty group. */
export const NO_SERVER = '00000000-0000-0000-0000-000000000000';

/**
 * The heatmap follows the group/server/task chips (not the date: it is the date picker).
 * `groupServers` are the servers of the selected groups (the outcomes filter by server).
 */
export function toOutcomeFilter(f: CatalogFilters, from: number, groupServers?: readonly string[]): RunOutcomeFilterDto {
  const out: RunOutcomeFilterDto = { from: new Date(from).toISOString() };
  const servers = f.groupIds.length && groupServers ? (f.serverIds.length ? f.serverIds.filter((s) => groupServers.includes(s)) : [...groupServers]) : f.serverIds;
  // A group without servers matches nothing.
  if (f.groupIds.length && groupServers && servers.length === 0) out.serverIds = [NO_SERVER];
  else if (servers.length) out.serverIds = [...servers];
  if (f.planIds.length) out.planIds = [...f.planIds];
  return out;
}

/** Quick ranges of the date chip; `day` is a single local day (heatmap click). */
export function rangeOf(kind: Exclude<RangeKind, 'day'>, now: number): DateRange;
export function rangeOf(kind: 'day', now: number, day: number): DateRange;
export function rangeOf(kind: RangeKind, now: number, day?: number): DateRange {
  const end = new Date(addDays(now, 1)).toISOString();
  switch (kind) {
    case 'day':
      return { kind, ...dayRange(day ?? now) };
    case 'today':
      return { kind, from: new Date(startOfDay(now)).toISOString(), to: end };
    case '7d':
      return { kind, from: new Date(addDays(now, -6)).toISOString(), to: end };
    case '30d':
      return { kind, from: new Date(addDays(now, -29)).toISOString(), to: end };
  }
}

/** Number of active filters on a tab (chips + search), for "Quitar filtros". */
export function activeFilterCount(f: CatalogFilters, tab: CatalogTab): number {
  const shared = f.groupIds.length + f.serverIds.length + f.planIds.length + (f.range ? 1 : 0) + (f.search.trim() ? 1 : 0);
  return tab === 'versions' ? shared + f.kinds.length + f.statuses.length : shared + f.categories.length + f.levels.length;
}

/** Toggle a value in a list (chip menus). */
export function toggle<T>(list: readonly T[], value: T): T[] {
  return list.includes(value) ? list.filter((x) => x !== value) : [...list, value];
}

const LEVELS: readonly ActivityLevel[] = ['info', 'warn', 'error'];

/**
 * The level chip selects "this level or higher" (the backend filters the journal
 * by minimum level): clicking a level selects it and every higher one; clicking
 * the current minimum clears the chip.
 */
export function levelSelection(current: readonly ActivityLevel[], next: readonly ActivityLevel[]): ActivityLevel[] {
  const clicked = LEVELS.find((l) => current.includes(l) !== next.includes(l));
  if (!clicked) return [...current];
  const min = LEVELS.find((l) => current.includes(l));
  return min === clicked ? [] : LEVELS.slice(LEVELS.indexOf(clicked));
}
