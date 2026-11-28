/** Tasks screen helpers: search/server filter and counts per line state. Pure. */
import { UNGROUPED, type LineState, type PlanDto, type ServerGroupDto } from '@/lib/contracts';

const norm = (s: string) => s.normalize('NFD').replace(/\p{Diacritic}/gu, '').toLowerCase();

export function filterPlans(plans: readonly PlanDto[], search: string, serverId: string | null): PlanDto[] {
  const q = norm(search.trim());
  return plans.filter((p) => {
    if (serverId && p.serverId !== serverId) return false;
    if (!q) return true;
    const title = p.source.kind === 'database' ? p.source.database : p.source.root;
    return norm(`${p.name} ${p.serverName} ${title} ${planContainer(p) ?? ''}`).includes(q);
  });
}

/**
 * The state filters the KPI strip opens (SDD §14.2): the same groups of line states the KPIs
 * count (`computeKpis`), so the list shows exactly the tasks behind the figure.
 */
export type StateFilter = 'upToDate' | 'copying' | 'errors' | 'warnings';

export function matchesStateFilter(p: Pick<PlanDto, 'lineState' | 'enabled'>, filter: StateFilter | null): boolean {
  switch (filter) {
    case null:
      return true;
    case 'upToDate':
      return p.enabled && (p.lineState === 'healthy' || p.lineState === 'copying' || p.lineState === 'pending');
    case 'copying':
      return p.lineState === 'copying';
    case 'errors':
      return p.lineState === 'error' || p.lineState === 'offline';
    case 'warnings':
      return p.lineState === 'warning';
  }
}

/** Display order of the summary (most urgent first). */
export const STATE_ORDER: readonly LineState[] = ['copying', 'error', 'offline', 'warning', 'pending', 'healthy', 'disabled'];

export function countByState(plans: readonly Pick<PlanDto, 'lineState'>[]): { state: LineState; count: number }[] {
  const counts = new Map<LineState, number>();
  for (const p of plans) counts.set(p.lineState, (counts.get(p.lineState) ?? 0) + 1);
  return STATE_ORDER.filter((s) => (counts.get(s) ?? 0) > 0).map((state) => ({ state, count: counts.get(state) ?? 0 }));
}

/** The container of a database dumped with `docker exec` (RF-33), if any. */
export function planContainer(plan: Pick<PlanDto, 'source'>): string | null {
  return plan.source.kind === 'database' && plan.source.access === 'docker' ? (plan.source.container?.name ?? null) : null;
}

/** What the task copies: the database name or the root folder. */
export function planTitle(plan: Pick<PlanDto, 'source'>): string {
  return plan.source.kind === 'database' ? plan.source.database : plan.source.root;
}

/**
 * Sections of the task list by server group, in the order of the groups; "Sin grupo"
 * last. Empty sections are left out.
 */
export function groupPlans(
  plans: readonly PlanDto[],
  groups: readonly ServerGroupDto[],
): { key: string; group: ServerGroupDto | null; plans: PlanDto[] }[] {
  const ordered = [...groups].sort((a, b) => a.position - b.position);
  const known = new Set(ordered.map((g) => g.id));
  const sections = [
    ...ordered.map((g) => ({ key: g.id, group: g as ServerGroupDto | null, plans: plans.filter((p) => p.groupId === g.id) })),
    { key: UNGROUPED, group: null, plans: plans.filter((p) => !known.has(p.groupId ?? '')) },
  ];
  return sections.filter((s) => s.plans.length > 0);
}
