/**
 * Layout of the sunburst of the Mac panel (SDD §14.3): the inner ring are the servers, the outer
 * ring the tasks of each server, sized by the bytes each keeps in the destination. Angles are in
 * radians, clockwise from 12 o'clock.
 */
import type { StorageSliceDto } from '@/lib/contracts-stats';

export const TAU = Math.PI * 2;

export interface SunburstArc {
  /** `server:<id>` or `plan:<id>`. */
  key: string;
  serverId: string;
  /** Only in the outer ring. */
  planId?: string;
  bytes: number;
  versions: number;
  start: number;
  end: number;
}

export interface SunburstLayout {
  total: number;
  servers: SunburstArc[];
  plans: SunburstArc[];
}

/**
 * Servers by bytes (biggest first), their tasks by bytes inside them. The arc of a server spans
 * exactly the arcs of its tasks; slices without bytes are left out.
 */
export function sunburstLayout(slices: readonly StorageSliceDto[]): SunburstLayout {
  const byServer = new Map<string, StorageSliceDto[]>();
  for (const s of slices) {
    if (!(s.bytes > 0)) continue;
    const list = byServer.get(s.serverId) ?? [];
    list.push(s);
    byServer.set(s.serverId, list);
  }
  const sum = (list: readonly StorageSliceDto[]) => list.reduce((acc, s) => acc + s.bytes, 0);
  const groups = [...byServer.entries()]
    .map(([serverId, list]) => ({ serverId, list: [...list].sort((a, b) => b.bytes - a.bytes || a.planId.localeCompare(b.planId)), bytes: sum(list) }))
    .sort((a, b) => b.bytes - a.bytes || a.serverId.localeCompare(b.serverId));
  const total = groups.reduce((acc, g) => acc + g.bytes, 0);
  const servers: SunburstArc[] = [];
  const plans: SunburstArc[] = [];
  if (total <= 0) return { total: 0, servers, plans };

  let angle = 0;
  for (const g of groups) {
    const start = angle;
    for (const s of g.list) {
      const end = angle + (s.bytes / total) * TAU;
      plans.push({ key: `plan:${s.planId}`, serverId: s.serverId, planId: s.planId, bytes: s.bytes, versions: s.versions, start: angle, end });
      angle = end;
    }
    servers.push({
      key: `server:${g.serverId}`,
      serverId: g.serverId,
      bytes: g.bytes,
      versions: g.list.reduce((acc, s) => acc + s.versions, 0),
      start,
      end: angle,
    });
  }
  // Floating point: the last arc closes the circle exactly.
  const lastServer = servers[servers.length - 1];
  const lastPlan = plans[plans.length - 1];
  if (lastServer) lastServer.end = TAU;
  if (lastPlan) lastPlan.end = TAU;
  return { total, servers, plans };
}

const round = (v: number) => Math.round(v * 100) / 100;

function polar(cx: number, cy: number, radius: number, angle: number): [number, number] {
  return [round(cx + radius * Math.sin(angle)), round(cy - radius * Math.cos(angle))];
}

/**
 * The path of a ring segment between radii `r0 < r1` and angles `a0 < a1` (clockwise from 12
 * o'clock), shrunk by `pad` radians at each end. A full turn is drawn as two halves.
 */
export function arcPath(cx: number, cy: number, r0: number, r1: number, a0: number, a1: number, pad = 0): string {
  const span = a1 - a0;
  if (span >= TAU - 1e-6) {
    const mid = a0 + Math.PI;
    return `${arcPath(cx, cy, r0, r1, a0, mid)} ${arcPath(cx, cy, r0, r1, mid, a0 + TAU)}`;
  }
  const p = Math.min(pad, span / 4);
  const s = a0 + p;
  const e = a1 - p;
  const large = e - s > Math.PI ? 1 : 0;
  const [x0, y0] = polar(cx, cy, r1, s);
  const [x1, y1] = polar(cx, cy, r1, e);
  const [x2, y2] = polar(cx, cy, r0, e);
  const [x3, y3] = polar(cx, cy, r0, s);
  return `M${x0} ${y0} A${r1} ${r1} 0 ${large} 1 ${x1} ${y1} L${x2} ${y2} A${r0} ${r0} 0 ${large} 0 ${x3} ${y3} Z`;
}

/** The point in the middle of a ring segment (for labels and focus rings). */
export function arcCentroid(cx: number, cy: number, r0: number, r1: number, a0: number, a1: number): [number, number] {
  const [x, y] = polar(cx, cy, (r0 + r1) / 2, (a0 + a1) / 2);
  // `+ 0` turns a `-0` into `0` (a centroid on an axis).
  return [x + 0, y + 0];
}
