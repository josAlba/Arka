/**
 * Schematic, side panel and Registro: the read models (same shapes, `null` →
 * absent), the filters and the pages.
 *
 * Filters: the backend takes ONE server, ONE task and ONE kind per query
 * (`VersionFilterInput`, `ActivityFilterInput`) and ONE server group, while the chips of the
 * Registro are multi-select. A UI filter becomes one backend filter per
 * combination (disjoint by construction) and the backend merges the pages
 * (`mergePages`). The level chip selects a minimum level (`minLevel`), so it
 * is always one query.
 */
import type {
  ActivityCursor as BActivityCursor,
  ActivityDto as BActivityDto,
  ActivityFilterInput,
  ActivityLevel,
  ActivityPage as BActivityPage,
  FinishedRunDto,
  ListRunOutcomes,
  Page,
  PageRequest,
  PlanDetailDto as BPlanDetailDto,
  SchematicDto as BSchematicDto,
  SourceKindDto,
  VersionDto as BVersionDto,
  VersionFilterInput,
  VersionStatusDto,
} from '@/bindings';
import type {
  ActivityCursorDto,
  ActivityDto,
  ActivityFilterDto,
  ActivityPageDto,
  PageDto,
  PageRequestDto,
  PlanDetailDto,
  RunOutcomeDto,
  RunOutcomeFilterDto,
  SchematicDto,
  VersionDto,
  VersionFilterDto,
} from '@/lib/contracts';
import type { DrillMethod, DrillOutcome, VersionDrillDto } from '@/lib/contracts-drill';
import { dropNulls } from './common';

// --- Read models -------------------------------------------------------------------------

export function schematicFromBackend(s: BSchematicDto): SchematicDto {
  return dropNulls(s);
}

export function planDetailFromBackend(d: BPlanDetailDto): PlanDetailDto {
  return { ...dropNulls(d), versions: d.versions.map(versionFromBackend) };
}

const OUTCOMES: readonly DrillOutcome[] = ['passed', 'failed', 'skipped'];
const METHODS: readonly DrillMethod[] = ['sqlite', 'testServer', 'fileSample', 'archive'];

/** The last restore drill of a version: its strings narrowed to the contract. */
function drillFromBackend(d: NonNullable<BVersionDto['drill']>): VersionDrillDto | undefined {
  const outcome = OUTCOMES.find((o) => o === d.outcome);
  const method = METHODS.find((m) => m === d.method);
  if (!outcome || !method) return undefined;
  return {
    drillId: d.drillId,
    outcome,
    method,
    reduced: d.reduced,
    checked: d.checked,
    total: d.total,
    finishedAt: d.finishedAt,
    ...(d.reason ? { reason: d.reason } : {}),
  };
}

export function versionFromBackend(v: BVersionDto): VersionDto {
  // The same fields without `drill` (narrowed below): the rest matches the contract.
  const rest = Object.fromEntries(Object.entries(dropNulls(v)).filter(([k]) => k !== 'drill')) as Omit<VersionDto, 'drill'>;
  const drill = v.drill ? drillFromBackend(v.drill) : undefined;
  return { ...rest, ...(drill ? { drill } : {}) };
}

export function activityFromBackend(a: BActivityDto): ActivityDto {
  return dropNulls(a);
}

function activityCursorFromBackend(cursor: BActivityCursor): ActivityCursorDto {
  return { ts: cursor.ts, id: cursor.id };
}

export function activityPageFromBackend(page: BActivityPage): ActivityPageDto {
  const nextCursor = page.nextCursor ? activityCursorFromBackend(page.nextCursor) : undefined;
  return {
    items: page.items.map(activityFromBackend),
    hasMore: page.hasMore,
    ...(nextCursor ? { nextCursor } : {}),
  };
}

/** `FinishedRunDto` is the `RunOutcomeDto` of the heatmap. */
export function runOutcomeFromBackend(r: FinishedRunDto): RunOutcomeDto {
  return {
    runId: r.runId,
    planId: r.planId,
    serverId: r.serverId,
    endedAt: r.endedAt,
    outcome: r.outcome,
    ...(r.startedAt != null ? { startedAt: r.startedAt } : {}),
    durationMs: r.durationMs,
    ...(r.error != null ? { error: r.error } : {}),
  };
}

export function runOutcomeFilterToBackend(f: RunOutcomeFilterDto): ListRunOutcomes {
  return { from: f.from, serverIds: [...(f.serverIds ?? [])], planIds: [...(f.planIds ?? [])] };
}

// --- Filters -----------------------------------------------------------------------------

/** Every value of a multi-select, or "any" (`undefined`) when nothing is selected. */
function anyOf<T>(values: readonly T[] | undefined): (T | undefined)[] {
  return values && values.length > 0 ? [...new Set(values)] : [undefined];
}

/**
 * Status chip → `{ statuses, pinnedOnly }` queries. `pinned` = available and
 * protected: it is part of `available`, and otherwise a query of its own.
 */
function statusQueries(statuses: VersionFilterDto['statuses']): { statuses: VersionStatusDto[]; pinnedOnly: boolean }[] {
  const chosen = statuses ?? [];
  const plain = chosen.filter((s): s is VersionStatusDto => s !== 'pinned');
  if (!chosen.includes('pinned') || plain.includes('available')) return [{ statuses: plain, pinnedOnly: false }];
  const pinned = { statuses: ['available' as const], pinnedOnly: true };
  return plain.length === 0 ? [pinned] : [pinned, { statuses: plain, pinnedOnly: false }];
}

/** One `VersionFilterInput` per combination of group × server × task × kind × status group. */
export function versionFiltersToBackend(f: VersionFilterDto): VersionFilterInput[] {
  const out: VersionFilterInput[] = [];
  for (const groupId of anyOf(f.groupIds))
  for (const serverId of anyOf(f.serverIds))
    for (const planId of anyOf(f.planIds))
      for (const kind of anyOf<SourceKindDto>(f.kinds))
        for (const status of statusQueries(f.statuses))
          out.push({
            serverId: serverId ?? null,
            groupId: groupId ?? null,
            planId: planId ?? null,
            kind: kind ?? null,
            statuses: status.statuses,
            pinnedOnly: status.pinnedOnly,
            from: f.from ?? null,
            to: f.to ?? null,
            search: f.search?.trim() || null,
          });
  return out;
}

const LEVEL_ORDER: readonly ActivityLevel[] = ['info', 'warn', 'error'];

/** The lowest selected level (the chip keeps the selection "this level or worse"). */
export function minLevelOf(levels: ActivityFilterDto['levels']): ActivityLevel | null {
  if (!levels || levels.length === 0) return null;
  return LEVEL_ORDER.find((l) => levels.includes(l)) ?? null;
}

/** One `ActivityFilterInput` per group × server × task. */
export function activityFiltersToBackend(f: ActivityFilterDto): ActivityFilterInput[] {
  const out: ActivityFilterInput[] = [];
  for (const groupId of anyOf(f.groupIds))
  for (const serverId of anyOf(f.serverIds))
    for (const planId of anyOf(f.planIds))
      out.push({
        categories: [...(f.categories ?? [])],
        minLevel: minLevelOf(f.levels),
        serverId: serverId ?? null,
        groupId: groupId ?? null,
        planId: planId ?? null,
        runId: null,
        from: f.from ?? null,
        to: f.to ?? null,
        search: f.search?.trim() || null,
      });
  return out;
}

// --- Pages -------------------------------------------------------------------------------

/** `PageRequest.MAX_PAGE_SIZE` of the backend. */
export const MAX_PAGE_SIZE = 500;

/** `{ offset, limit }` → the backend page, when it is one page of the backend. */
export function pageToBackend(p: PageRequestDto): PageRequest | null {
  if (p.limit < 1 || p.limit > MAX_PAGE_SIZE || p.offset % p.limit !== 0) return null;
  return { page: p.offset / p.limit, pageSize: p.limit };
}

export function pageFromBackend<B, T>(page: Page<B>, map: (item: B) => T): PageDto<T> {
  return { items: page.items.map(map), total: page.total, offset: page.page * page.pageSize };
}

/**
 * Merges the first `offset + limit` items of several disjoint queries (each
 * newest first) and cuts the requested window. `total` is the sum.
 */
export function mergePages<T>(parts: readonly { items: readonly T[]; total: number }[], p: PageRequestDto, newerFirst: (a: T, b: T) => number): PageDto<T> {
  const all = parts.flatMap((part) => part.items).sort(newerFirst);
  return { items: all.slice(p.offset, p.offset + p.limit), total: parts.reduce((s, part) => s + part.total, 0), offset: p.offset };
}

const desc = (a: string, b: string) => (a < b ? 1 : a > b ? -1 : 0);

/**
 * Merges the cursor pages of several disjoint backend queries (each already newest first)
 * and cuts one page. The next cursor is the last item shown: all parts compare against the
 * same `(ts, id)`, so no item is skipped or repeated.
 */
export function mergeActivityPages(parts: readonly ActivityPageDto[], limit: number): ActivityPageDto {
  const seen = new Set<number>();
  const all = parts
    .flatMap((part) => part.items)
    .filter((a) => (seen.has(a.id) ? false : (seen.add(a.id), true)))
    .sort(newerActivityFirst);
  const items = all.slice(0, Math.max(0, limit));
  const last = items.at(-1);
  const hasMore = all.length > items.length || parts.some((part) => part.hasMore);
  return { items, hasMore, ...(hasMore && last ? { nextCursor: { ts: last.ts, id: last.id } } : {}) };
}

export const newerVersionFirst = (a: VersionDto, b: VersionDto) => desc(a.createdAt, b.createdAt) || desc(a.id, b.id);
export const newerActivityFirst = (a: ActivityDto, b: ActivityDto) => desc(a.ts, b.ts) || b.id - a.id;
