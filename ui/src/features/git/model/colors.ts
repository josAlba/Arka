/**
 * The palette of the branch lanes (SDD §14.10): tones of the identity palette (no state reds
 * or ambers, AA contrast in both themes), spread around the wheel so neighbour lanes differ.
 */
const LANE_TONES = [8, 5, 11, 2, 9, 6, 12, 3, 10, 7, 1, 4] as const;

export function laneColor(index: number): string {
  return `var(--identity-${LANE_TONES[((index % LANE_TONES.length) + LANE_TONES.length) % LANE_TONES.length] ?? 8})`;
}

/** Two letters of a name ("Ana García" → "AG"). */
export function initials(name: string): string {
  const parts = name.trim().split(/\s+/).filter(Boolean);
  const first = parts[0]?.[0] ?? '?';
  const second = parts.length > 1 ? (parts.at(-1)?.[0] ?? '') : (parts[0]?.[1] ?? '');
  return (first + second).toUpperCase();
}
