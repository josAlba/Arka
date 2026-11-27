/**
 * Hover highlight (SDD §14.3 "Interacción"): the route server → resource → Mac
 * stays lit, everything else dims to 30 %.
 */
export type HoverTarget =
  | { kind: 'plan'; planId: string; serverId: string }
  | { kind: 'plans'; planIds: string[]; serverId: string }
  | { kind: 'server'; serverId: string }
  /** A destination of the fourth column: the tasks that keep copies there (SDD §14.3). */
  | { kind: 'destination'; destinationId: string; planIds: string[]; serverIds: string[] }
  | null;

export const DIM_OPACITY = 0.3;

export function hoverPlanIds(hover: HoverTarget): string[] | null {
  if (!hover) return null;
  if (hover.kind === 'plan') return [hover.planId];
  if (hover.kind === 'plans' || hover.kind === 'destination') return hover.planIds;
  return null;
}

/** An element of the schematic as the highlight sees it. */
export interface RouteElement {
  serverId?: string;
  planIds?: readonly string[];
  isMac?: boolean;
  /** A destination node or its line Mac → destination. */
  destinationId?: string;
  /** Servers whose tasks use that destination. */
  serverIds?: readonly string[];
}

/** Is an element (identified by its server and plans) on the hovered route? */
export function onRoute(hover: HoverTarget, element: RouteElement): boolean {
  if (!hover) return true;
  if (element.isMac) return true;
  if (hover.kind === 'destination') {
    // Hovering a destination lights it and the tasks that keep copies there.
    if (element.destinationId !== undefined) return element.destinationId === hover.destinationId;
    if (element.planIds) return element.planIds.some((p) => hover.planIds.includes(p));
    return element.serverId !== undefined && hover.serverIds.includes(element.serverId);
  }
  if (element.destinationId !== undefined) {
    // A destination is on the route of the tasks (or servers) that use it.
    if (hover.kind === 'server') return (element.serverIds ?? []).includes(hover.serverId);
    const planIds = hoverPlanIds(hover) ?? [];
    return (element.planIds ?? []).some((p) => planIds.includes(p));
  }
  if (hover.kind === 'server') return element.serverId === hover.serverId;
  if (element.serverId !== hover.serverId) return false;
  const planIds = hoverPlanIds(hover) ?? [];
  // A server card is on the route of any of its plans.
  if (!element.planIds) return true;
  return element.planIds.some((p) => planIds.includes(p));
}
