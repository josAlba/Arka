import type { VersionDto } from '@/lib/contracts';

export interface TimelinePoint {
  version: VersionDto;
  /** 0..1 along the time axis (oldest → newest). */
  x: number;
  latest: boolean;
}

/** Places the versions on a time axis that ends at `now`. */
export function timelinePoints(versions: readonly VersionDto[], now: number): { points: TimelinePoint[]; from: number; to: number } {
  if (versions.length === 0) return { points: [], from: now, to: now };
  const times = versions.map((v) => Date.parse(v.createdAt));
  const from = Math.min(...times);
  const to = Math.max(now, ...times);
  const span = Math.max(1, to - from);
  const latestAvailable = versions
    .filter((v) => v.status === 'available')
    .reduce<VersionDto | null>((best, v) => (!best || v.createdAt > best.createdAt ? v : best), null);
  return {
    points: versions.map((version) => ({
      version,
      x: (Date.parse(version.createdAt) - from) / span,
      latest: version.id === latestAvailable?.id,
    })),
    from,
    to,
  };
}
