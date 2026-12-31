/** Fit padding that keeps the graph clear of the dock and the edges of the canvas. */
export function fitPadding(empty = false, grouped = false, dense = false) {
  const dock = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--dock-h')) || 0;
  // Empty schematic: the Mac moves right so the invitation has room on the left.
  if (empty) return { top: '80px', bottom: '80px', left: '48%', right: '8%' } as const;
  // With groups, the chips bar sits on top of the canvas.
  return { top: grouped ? '68px' : '60px', bottom: `${Math.round(dock + 64)}px`, left: dense ? '284px' : '56px', right: '56px' } as const;
}

export interface Box {
  x: number;
  y: number;
  width: number;
  height: number;
}

/**
 * How many of `boxes` (the destination nodes, SDD §14.3) are entirely outside `view` (the
 * canvas): a framing saved before a destination existed can leave the fourth column out of
 * sight. A box that could not be measured does not count.
 */
export function countOutside(boxes: readonly (Box | null)[], view: Box): number {
  return boxes.filter(
    (b) => b !== null && (b.x + b.width <= view.x || b.x >= view.x + view.width || b.y + b.height <= view.y || b.y >= view.y + view.height),
  ).length;
}
