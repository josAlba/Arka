/**
 * ECG-like trace of a server's health: a bright segment sweeps the pulse while
 * it is online (`ambient` timing), slower when degraded; flat and dashed when
 * offline, dotted when unchecked. Reduced motion: the static trace only.
 */
import { ambient } from '@/design-system/motion';
import { TONE_COLOR } from '@/design-system/tone';
import { heartbeatDelayS } from '@/features/schematic/model/lineStates';
import type { Health } from '@/lib/contracts';
import { HEALTH_TONE } from '../model/health';
import '../servers.css';

const PULSE = 'M0 18 H42 L47 18 L51 7 L56 27 L60 12 L63 18 H78 L81 15 L84 18 H140';
const FLAT = 'M0 18 H140';

export function Heartbeat({
  id,
  health,
  label,
  className,
  color: identity,
}: {
  id: string;
  health: Health;
  label: string;
  className?: string;
  /** Identity colour of the server (the trace keeps the health in its shape and motion). */
  color?: string | undefined;
}) {
  const color = identity ?? TONE_COLOR[HEALTH_TONE[health]];
  const alive = health === 'online' || health === 'degraded';
  const period = health === 'degraded' ? ambient.duration * 1.8 : ambient.duration;
  return (
    <svg viewBox="0 0 140 32" preserveAspectRatio="none" className={className} role="img" aria-label={label}>
      <path
        d={alive ? PULSE : FLAT}
        fill="none"
        stroke={color}
        strokeOpacity={alive ? 0.32 : 0.55}
        strokeWidth={1.5}
        strokeLinecap="round"
        strokeLinejoin="round"
        strokeDasharray={health === 'offline' ? '4 5' : health === 'unknown' ? '0.1 5' : undefined}
        vectorEffect="non-scaling-stroke"
      />
      {alive && (
        <path
          d={PULSE}
          pathLength={1}
          fill="none"
          stroke={color}
          strokeWidth={2}
          strokeLinecap="round"
          strokeLinejoin="round"
          vectorEffect="non-scaling-stroke"
          className="srv-ecg-sweep"
          style={{
            ['--srv-period' as string]: `${period}s`,
            animationDelay: `${heartbeatDelayS(id, period, 0.37)}s`,
          }}
        />
      )}
    </svg>
  );
}
