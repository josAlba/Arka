/** Geometry of the colour wheel of the appearance editor. */

/** Angle in degrees (0 at the top, clockwise) of a point relative to the centre. */
export function angleOf(x: number, y: number): number {
  const deg = (Math.atan2(x, -y) * 180) / Math.PI;
  return (deg + 360) % 360;
}

