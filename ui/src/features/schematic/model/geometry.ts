/**
 * Bézier geometry of the lines. The curve is point-symmetric (horizontal
 * tangents at both ends), so t = 0.5 is also the arc-length midpoint — where an
 * error line is cut and its ✕ sits.
 */
export interface Curve {
  d: string;
  at: (t: number) => { x: number; y: number };
}

export function horizontalCurve(sx: number, sy: number, tx: number, ty: number, curvature = 0.5): Curve {
  const dx = Math.max(40, Math.abs(tx - sx) * curvature);
  const c1x = sx + dx;
  const c2x = tx - dx;
  return {
    d: `M${sx},${sy} C${c1x},${sy} ${c2x},${ty} ${tx},${ty}`,
    at: (t) => {
      const u = 1 - t;
      const a = u * u * u;
      const b = 3 * u * u * t;
      const c = 3 * u * t * t;
      const e = t * t * t;
      return { x: a * sx + b * c1x + c * c2x + e * tx, y: a * sy + b * sy + c * ty + e * ty };
    },
  };
}

/** End points of a line computed by the layout (Radial), instead of the node handles. */
export interface LineEnds {
  sx: number;
  sy: number;
  tx: number;
  ty: number;
}

/**
 * Radial (SDD §14.3): a spoke towards the Mac, as a cubic with its controls on the segment
 * (straight, so t = 0.5 is also the midpoint where a cut line breaks and its ✕ sits).
 */
export function spokeCurve(sx: number, sy: number, tx: number, ty: number): Curve {
  const c1x = sx + (tx - sx) / 3;
  const c1y = sy + (ty - sy) / 3;
  const c2x = sx + ((tx - sx) * 2) / 3;
  const c2y = sy + ((ty - sy) * 2) / 3;
  return {
    d: `M${sx},${sy} C${c1x},${c1y} ${c2x},${c2y} ${tx},${ty}`,
    at: (t) => ({ x: sx + (tx - sx) * t, y: sy + (ty - sy) * t }),
  };
}

/** The curve of a line: the spoke of Radial when the layout gave its ends, else the horizontal one. */
export function lineCurve(ends: LineEnds | undefined, sx: number, sy: number, tx: number, ty: number, curvature: number): Curve {
  return ends ? spokeCurve(ends.sx, ends.sy, ends.tx, ends.ty) : horizontalCurve(sx, sy, tx, ty, curvature);
}
