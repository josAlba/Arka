/**
 * `PointInTimeResolver` (SDD §6.12), the same pure rule as the domain service, so the cursor of
 * the step "Cuándo" moves without a round trip: in every lane, the LAST restorable version with
 * `createdAt ≤ t` (on a tie, the greater id), and the gap between the picked versions (a
 * warning above one hour). The mock backend answers `GetRestorePlan` with it too.
 */

export interface ResolvablePoint {
  id: string;
  createdAt: string;
  restorable: boolean;
}

export interface ResolvableLane<P extends ResolvablePoint = ResolvablePoint> {
  planId: string;
  versions: readonly P[];
}

/** The gap above which the UI warns: 1 h. */
export const GAP_WARNING_S = 3_600;

/** The version picked in a lane at `t` (ms), or undefined before the first restorable one. */
export function resolveLane<P extends ResolvablePoint>(versions: readonly P[], t: number): P | undefined {
  let best: P | undefined;
  let bestAt = -Infinity;
  for (const v of versions) {
    if (!v.restorable) continue;
    const at = Date.parse(v.createdAt);
    if (at > t) continue;
    if (at > bestAt || (at === bestAt && best !== undefined && v.id > best.id)) {
      best = v;
      bestAt = at;
    }
  }
  return best;
}

export interface Resolution<P extends ResolvablePoint = ResolvablePoint> {
  /** planId → picked version (absent when the lane has none at `t`). */
  picked: Record<string, P>;
  /** Seconds between the oldest and the newest picked versions (undefined with fewer than two). */
  gapSeconds?: number;
  warns: boolean;
}

/**
 * Resolves every lane at `t`; `pins` (planId → versionId) override the cursor in their lane
 * ("un clic fija esa versión solo para ese carril").
 */
export function resolveAt<P extends ResolvablePoint>(
  lanes: readonly ResolvableLane<P>[],
  t: number,
  pins: Readonly<Record<string, string>> = {},
): Resolution<P> {
  const picked: Record<string, P> = {};
  for (const lane of lanes) {
    const pinned = pins[lane.planId];
    const v = pinned ? lane.versions.find((x) => x.id === pinned && x.restorable) : resolveLane(lane.versions, t);
    if (v) picked[lane.planId] = v;
  }
  const times = Object.values(picked).map((v) => Date.parse(v.createdAt));
  if (times.length < 2) return { picked, warns: false };
  const gapSeconds = Math.round((Math.max(...times) - Math.min(...times)) / 1000);
  return { picked, gapSeconds, warns: gapSeconds > GAP_WARNING_S };
}
