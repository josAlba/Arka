/**
 * Hover highlight (SDD §14.3 "Interacción"): the route server → resource → Mac
 * stays lit, everything else dims to 30 %.
 */
export type HoverTarget =
  | { kind: 'plan'; planId: string; serverId: string }
  | { kind: 'plans'; planIds: string[]; serverId: string }
  | { kind: 'server'; serverId: string }
  | null;

export const DIM_OPACITY = 0.3;

export function hoverPlanIds(hover: HoverTarget): string[] | null {
  if (!hover) return null;
  if (hover.kind === 'plan') return [hover.planId];
  if (hover.kind === 'plans') return hover.planIds;
  return null;
}

/** Is an element (identified by its server and plans) on the hovered route? */
export function onRoute(hover: HoverTarget, element: { serverId?: string; planIds?: readonly string[]; isMac?: boolean }): boolean {
  if (!hover) return true;
  if (element.isMac) return true;
  if (hover.kind === 'server') return element.serverId === hover.serverId;
  if (element.serverId !== hover.serverId) return false;
  const planIds = hoverPlanIds(hover) ?? [];
  // A server card is on the route of any of its plans.
  if (!element.planIds) return true;
  return element.planIds.some((p) => planIds.includes(p));
}
