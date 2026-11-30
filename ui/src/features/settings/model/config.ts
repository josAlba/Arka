/**
 * Pure model of "Exportar e importar la configuración" (SDD §9.5): the selection
 * tree groups → servers → tasks, and the decisions of an import.
 */
import type { CheckState } from '@/design-system/primitives';
import { passwordAccepted } from '@/features/destinations/model/crypto';
import { THIS_MAC_DESTINATION } from '@/lib/contracts-destinations';
import type { PlanDto, ServerDto, ServerGroupDto } from '@/lib/contracts';
import type { ConfigSelectionDto, ImportActionDto, ImportItemDto, ImportPreviewDto } from '@/lib/contracts-ops';
import type { ExportPreselection } from '../store/opsDialogs';

export interface TreeTask { id: string; name: string }
export interface TreeServer { id: string; name: string; host: string; tasks: TreeTask[] }
/** `id = null`: the servers without a group. */
export interface TreeGroup { id: string | null; name: string; servers: TreeServer[] }

/** A destination of the tree (never Este Mac) and the tasks that use it. */
export interface TreeDestination { id: string; name: string; planIds: string[] }

export interface Selection {
  groups: ReadonlySet<string>;
  servers: ReadonlySet<string>;
  plans: ReadonlySet<string>;
  /** Destinations picked by hand (the ones a selected task uses travel anyway). */
  destinations: ReadonlySet<string>;
  settings: boolean;
}

/** Groups by position, then "Sin grupo"; servers and tasks by name. */
export function buildTree(groups: readonly ServerGroupDto[], servers: readonly ServerDto[], plans: readonly PlanDto[], ungroupedName: string): TreeGroup[] {
  const byName = <T extends { name: string }>(a: T, b: T) => a.name.localeCompare(b.name);
  const serverNode = (s: ServerDto): TreeServer => ({
    id: s.id,
    name: s.name,
    host: s.host,
    tasks: plans.filter((p) => p.serverId === s.id).map((p) => ({ id: p.id, name: p.name })).sort(byName),
  });
  const out: TreeGroup[] = [...groups]
    .sort((a, b) => a.position - b.position)
    .map((g) => ({ id: g.id, name: g.name, servers: servers.filter((s) => s.groupId === g.id).map(serverNode).sort(byName) }));
  const known = new Set(groups.map((g) => g.id));
  const loose = servers.filter((s) => !s.groupId || !known.has(s.groupId)).map(serverNode).sort(byName);
  if (loose.length > 0) out.push({ id: null, name: ungroupedName, servers: loose });
  return out;
}

/** The destinations that can be picked: every one but Este Mac, which travels with the settings. */
export function buildDestinations(destinations: readonly { id: string; name: string }[], plans: readonly PlanDto[]): TreeDestination[] {
  return destinations
    .filter((d) => d.id !== THIS_MAC_DESTINATION)
    .map((d) => ({ id: d.id, name: d.name, planIds: plans.filter((p) => p.targets?.some((x) => x.destinationId === d.id)).map((p) => p.id) }))
    .sort((a, b) => a.name.localeCompare(b.name));
}

/** A destination used by a selected task travels anyway and cannot be unticked. */
export function isDestinationForced(sel: Selection, dest: TreeDestination): boolean {
  return dest.planIds.some((id) => sel.plans.has(id));
}

export function destinationState(sel: Selection, dest: TreeDestination): boolean {
  return sel.destinations.has(dest.id) || isDestinationForced(sel, dest);
}

export function toggleDestination(sel: Selection, id: string, on: boolean): Selection {
  return { ...sel, destinations: withIds(sel.destinations, [id], on) };
}

export function selectAll(tree: readonly TreeGroup[], dests: readonly TreeDestination[] = []): Selection {
  return {
    groups: new Set(tree.flatMap((g) => (g.id ? [g.id] : []))),
    servers: new Set(tree.flatMap((g) => g.servers.map((s) => s.id))),
    plans: new Set(tree.flatMap((g) => g.servers.flatMap((s) => s.tasks.map((t) => t.id)))),
    destinations: new Set(dests.map((d) => d.id)),
    settings: true,
  };
}

export function selectNone(): Selection {
  return { groups: new Set(), servers: new Set(), plans: new Set(), destinations: new Set(), settings: false };
}

/** "Exportar este grupo / servidor…": the group or server with everything below it. */
export function preselect(tree: readonly TreeGroup[], pre: ExportPreselection | null, dests: readonly TreeDestination[] = []): Selection {
  if (!pre) return selectAll(tree, dests);
  let sel = selectNone();
  for (const g of tree) if (g.id && pre.groupIds?.includes(g.id)) sel = toggleGroup(sel, g, true);
  for (const g of tree) for (const s of g.servers) if (pre.serverIds?.includes(s.id)) sel = toggleServer(sel, g, s, true);
  for (const id of pre.planIds ?? []) sel = togglePlan(sel, id, true);
  return sel;
}

const withIds = (set: ReadonlySet<string>, ids: readonly string[], on: boolean): Set<string> => {
  const next = new Set(set);
  for (const id of ids) {
    if (on) next.add(id);
    else next.delete(id);
  }
  return next;
};

export function toggleGroup(sel: Selection, group: TreeGroup, on: boolean): Selection {
  return {
    ...sel,
    groups: group.id ? withIds(sel.groups, [group.id], on) : sel.groups,
    servers: withIds(sel.servers, group.servers.map((s) => s.id), on),
    plans: withIds(sel.plans, group.servers.flatMap((s) => s.tasks.map((t) => t.id)), on),
  };
}

export function toggleServer(sel: Selection, group: TreeGroup, server: TreeServer, on: boolean): Selection {
  const servers = withIds(sel.servers, [server.id], on);
  const plans = withIds(sel.plans, server.tasks.map((t) => t.id), on);
  // A group stays selected while any of its servers is (a server brings its group).
  const anyLeft = group.servers.some((s) => servers.has(s.id));
  const groups = group.id ? withIds(sel.groups, [group.id], on || anyLeft) : sel.groups;
  return { ...sel, groups, servers, plans };
}

export function togglePlan(sel: Selection, planId: string, on: boolean): Selection {
  return { ...sel, plans: withIds(sel.plans, [planId], on) };
}

function state(on: number, total: number): CheckState {
  if (total === 0) return false;
  return on === 0 ? false : on === total ? true : 'mixed';
}

export function groupState(sel: Selection, group: TreeGroup): CheckState {
  const ids = [...group.servers.map((s) => s.id), ...group.servers.flatMap((s) => s.tasks.map((t) => t.id))];
  const on = ids.filter((id) => sel.servers.has(id) || sel.plans.has(id)).length;
  if (ids.length === 0) return group.id && sel.groups.has(group.id) ? true : false;
  return state(on, ids.length);
}

export function serverState(sel: Selection, server: TreeServer): CheckState {
  const ids = [server.id, ...server.tasks.map((t) => t.id)];
  return state(ids.filter((id) => sel.servers.has(id) || sel.plans.has(id)).length, ids.length);
}

/** What ends up in the file: a task brings its server, a server its group (the backend's closure). */
export function closure(sel: Selection, tree: readonly TreeGroup[], dests: readonly TreeDestination[] = []): { groups: number; servers: number; tasks: number; destinations: number } {
  let groups = 0;
  let servers = 0;
  let tasks = 0;
  for (const g of tree) {
    let groupUsed = g.id !== null && sel.groups.has(g.id);
    for (const s of g.servers) {
      const own = s.tasks.filter((t) => sel.plans.has(t.id)).length;
      tasks += own;
      if (sel.servers.has(s.id) || own > 0) {
        servers++;
        groupUsed = true;
      }
    }
    if (groupUsed && g.id !== null) groups++;
  }
  const destinations = dests.filter((d) => destinationState(sel, d)).length;
  return { groups, servers, tasks, destinations };
}

export function isEmpty(sel: Selection, tree: readonly TreeGroup[], dests: readonly TreeDestination[] = []): boolean {
  const c = closure(sel, tree, dests);
  return c.groups + c.servers + c.tasks + c.destinations === 0 && !sel.settings;
}

export function toRequest(sel: Selection, tree: readonly TreeGroup[], dests: readonly TreeDestination[] = []): ConfigSelectionDto {
  const all = selectAll(tree, dests);
  const everything = all.destinations.size === sel.destinations.size && all.servers.size === sel.servers.size && all.plans.size === sel.plans.size && all.groups.size === sel.groups.size && sel.settings;
  return { all: everything, groupIds: [...sel.groups], serverIds: [...sel.servers], planIds: [...sel.plans], destinationIds: dests.filter((d) => sel.destinations.has(d.id) && !isDestinationForced(sel, d)).map((d) => d.id), settings: sel.settings };
}

export type PasswordIssue = 'weak' | 'mismatch';

/** The password of the secrets: the policy of the destinations (12 characters, strength 3). */
export function passwordIssue(password: string, repeat: string): PasswordIssue | null {
  if (!passwordAccepted(password)) return 'weak';
  return password === repeat ? null : 'mismatch';
}

// --- Import decisions ----------------------------------------------------------------------

/** What happens to an item: invalid ones are always skipped, new ones created. */
export function effectiveAction(item: ImportItemDto, decisions: Readonly<Record<string, ImportActionDto>>, fallback: ImportActionDto): ImportActionDto | 'create' {
  if (item.status === 'invalid') return 'skip';
  if (item.status === 'new') return 'create';
  const chosen = decisions[item.key] ?? fallback;
  // The settings cannot be imported "as a copy".
  return item.kind === 'settings' && chosen === 'copy' ? 'replace' : chosen;
}

/** The explicit decisions sent with `ImportConfig` (only conflicts). */
export function decisionList(items: readonly ImportItemDto[], decisions: Readonly<Record<string, ImportActionDto>>): { key: string; action: ImportActionDto }[] {
  return items.flatMap((i) => {
    const action = decisions[i.key];
    return i.status === 'conflict' && action ? [{ key: i.key, action }] : [];
  });
}

/** "Aplicar a todos": the same decision for every conflict. */
export function applyToAll(items: readonly ImportItemDto[], action: ImportActionDto): Record<string, ImportActionDto> {
  const out: Record<string, ImportActionDto> = {};
  for (const i of items) if (i.status === 'conflict') out[i.key] = i.kind === 'settings' && action === 'copy' ? 'replace' : action;
  return out;
}

/** Something would change: at least one item is created, replaced or copied. */
export function importChangesSomething(preview: ImportPreviewDto, decisions: Readonly<Record<string, ImportActionDto>>, fallback: ImportActionDto): boolean {
  return preview.items.some((i) => effectiveAction(i, decisions, fallback) !== 'skip');
}

/** Group, server, destination, task, settings: the order of the preview list. */
export function sortItems(items: readonly ImportItemDto[]): ImportItemDto[] {
  const rank = { group: 0, server: 1, destination: 2, task: 3, settings: 4 } as const;
  return [...items].sort((a, b) => rank[a.kind] - rank[b.kind]);
}
