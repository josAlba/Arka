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
