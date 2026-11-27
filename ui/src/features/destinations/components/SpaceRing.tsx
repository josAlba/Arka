/**
 * The space ring of a destination: what Arka uses, what others use and what is free
 * (SDD §14.3). Static SVG; the level colours the free arc only through tone + text nearby.
 */
import type { DestinationDto } from '@/lib/contracts-destinations';
import { spaceFractions } from '../model/destinations';

export function SpaceRing({ destination, size = 40, label }: { destination: Pick<DestinationDto, 'totalBytes' | 'freeBytes' | 'usedByArka' | 'spaceLevel'>; size?: number; label: string }) {
  const f = spaceFractions(destination);
  const r = size / 2 - 4;
  const c = 2 * Math.PI * r;
  const level = destination.spaceLevel;
  const freeColor = level === 'critical' ? 'var(--line-err)' : level === 'low' ? 'var(--line-warn)' : 'var(--border-2)';
  return (
    <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`} role="img" aria-label={label} className="shrink-0 -rotate-90">
      <circle cx={size / 2} cy={size / 2} r={r} fill="none" stroke={freeColor} strokeWidth={5} opacity={0.55} />
      {f && (
        <>
          <circle
            cx={size / 2}
            cy={size / 2}
            r={r}
            fill="none"
            stroke="var(--fg-3)"
            strokeWidth={5}
            strokeDasharray={`${(f.arka + f.others) * c} ${c}`}
          />
          <circle cx={size / 2} cy={size / 2} r={r} fill="none" stroke="var(--accent)" strokeWidth={5} strokeDasharray={`${f.arka * c} ${c}`} />
        </>
      )}
    </svg>
  );
}
