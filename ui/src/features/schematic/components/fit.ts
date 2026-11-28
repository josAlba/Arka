/** Fit padding that keeps the graph clear of the dock and the edges of the canvas. */
export function fitPadding(empty = false, grouped = false) {
  const dock = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--dock-h')) || 0;
  // Empty schematic: the Mac moves right so the invitation has room on the left.
  if (empty) return { top: '80px', bottom: '80px', left: '48%', right: '8%' } as const;
  // With groups, the chips bar sits on top of the canvas.
  return { top: grouped ? '68px' : '24px', bottom: `${Math.round(dock + 64)}px`, left: '56px', right: '56px' } as const;
}
