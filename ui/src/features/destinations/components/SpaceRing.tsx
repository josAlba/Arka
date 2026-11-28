/**
 * The space ring of a destination: what Arka uses, what others use and what is free
 * (SDD §14.3). With a maximum space (SDD §6.11.3) it shows what Arka uses against that
 * maximum instead, with a tick at the warning. Static SVG; the level colours the arcs and
 * the text nearby always says it too.
 */
import type { DestinationDto } from '@/lib/contracts-destinations';
import { spaceFractions } from '../model/destinations';
import { quotaFractions, quotaLevel } from '../model/quota';

type RingDestination = Pick<DestinationDto, 'totalBytes' | 'freeBytes' | 'usedByArka' | 'spaceLevel'> & Partial<Pick<DestinationDto, 'quota' | 'quotaExceeded'>>;

export function SpaceRing({ destination, size = 40, label }: { destination: RingDestination; size?: number; label: string }) {
  const r = size / 2 - 4;
  const c = 2 * Math.PI * r;
  const q = destination.quota ? quotaFractions({ usedByArka: destination.usedByArka, quota: destination.quota }) : null;
  if (q && destination.quota) {
    const level = quotaLevel(destination.usedByArka, destination.quota, destination.quotaExceeded === true);
    const usedColor = level === 'critical' ? 'var(--line-err)' : level === 'low' ? 'var(--line-warn)' : 'var(--accent)';
    const tick = q.warn * 2 * Math.PI;
    const cx = size / 2 + r * Math.cos(tick);
    const cy = size / 2 + r * Math.sin(tick);
    return (
      <svg
        width={size}
        height={size}
        viewBox={`0 0 ${size} ${size}`}
        role="img"
        aria-label={label}
        data-quota-level={level}
        className="shrink-0 -rotate-90"
      >
        <circle cx={size / 2} cy={size / 2} r={r} fill="none" stroke="var(--border-2)" strokeWidth={5} opacity={0.55} />
        <circle cx={size / 2} cy={size / 2} r={r} fill="none" stroke={usedColor} strokeWidth={5} strokeDasharray={`${q.used * c} ${c}`} />
        {/* The warning mark (`warnAtPercent`). */}
        <circle cx={cx} cy={cy} r={1.8} fill="var(--fg-1)" />
      </svg>
    );
  }
  const f = spaceFractions(destination);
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
