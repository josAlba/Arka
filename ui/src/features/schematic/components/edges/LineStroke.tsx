/**
 * The stroke of a line in one state, painted with its identity colour (SDD §14.3): the
 * tonality, width, pattern and loop of the state. Shared by the schematic edges and the live
 * preview of the appearance editor. Particles are not here: they live on the canvas layer.
 */
import type { IdentityTones } from '@/design-system/identity';
import { heartbeat } from '@/design-system/motion';
import type { LineState } from '@/lib/contracts';
import { heartbeatDelayS, lineColor, lineVisual } from '../../model/lineStates';

/** Colour changes (a new identity) crossfade like the states: 400 ms. */
const STROKE_TRANSITION = { transition: 'stroke var(--motion-crossfade) ease-in-out' } as const;

export function LineStroke({
  id,
  state,
  path,
  tones,
  reduced,
  /** Particles run under the line (canvas): keep it half transparent. */
  particles = !reduced,
  baseWidth,
}: {
  id: string;
  state: LineState;
  path: string;
  tones: IdentityTones;
  reduced: boolean;
  particles?: boolean;
  /**
   * Base width in px of the calm states (Mac → destination lines take it as an input):
   * "copying" / "restoring" add 1 px plus the glow. Absent: the widths of the state table.
   */
  baseWidth?: number | undefined;
}) {
  const table = lineVisual(state);
  const moving = state === 'copying' || state === 'restoring';
  const v = baseWidth === undefined ? table : { ...table, width: moving ? baseWidth + 1 : baseWidth };
  const glowWidth = baseWidth === undefined ? 10 : (baseWidth + 1) * 3.2;
  const color = lineColor(state, tones);
  const common = { d: path, fill: 'none', strokeLinecap: 'round' as const, style: STROKE_TRANSITION };
  switch (state) {
    case 'copying':
    case 'restoring':
      return (
        <>
          {!reduced && <path {...common} stroke={tones.glow} strokeWidth={glowWidth} opacity={0.75} style={{ ...STROKE_TRANSITION, filter: 'blur(5px)' }} />}
          <path {...common} stroke={color} strokeWidth={v.width} opacity={particles ? 0.55 : 1} />
          {reduced && (
            // Reduced motion: vivid tone with a static striped pattern (no particles).
            <path
              {...common}
              strokeLinecap="butt"
              stroke={color}
              strokeWidth={8}
              strokeDasharray={state === 'restoring' ? '3.5 1.5' : '1.5 3.5'}
              opacity={0.45}
              data-reduced-stripes=""
            />
          )}
        </>
      );
    case 'healthy':
      return (
        <>
          <path {...common} stroke={color} strokeWidth={v.width} />
          {!reduced && (
            // The "all good" heartbeat: a vivid flash runs toward the Mac every ~6 s.
            <path
              {...common}
              pathLength={1}
              stroke={tones.vivid}
              strokeWidth={v.width + 1}
              className="loop-heartbeat"
              style={{ ...STROKE_TRANSITION, animationDelay: `${heartbeatDelayS(id, heartbeat.periodS, heartbeat.staggerS)}s` }}
            />
          )}
        </>
      );
    case 'pending':
      return (
        <path
          {...common}
          stroke={color}
          strokeWidth={v.width}
          strokeDasharray={v.dash}
          strokeLinecap="butt"
          className={reduced ? undefined : 'loop-pending'}
        />
      );
    case 'warning':
      return <path {...common} stroke={color} strokeWidth={v.width} />;
    case 'error':
      // Cut at the centre: two halves with a gap where the ✕ sits.
      return <path {...common} pathLength={1} stroke={color} strokeWidth={v.width} strokeDasharray="0.455 0.09 0.455" strokeLinecap="butt" />;
    case 'offline':
      return <path {...common} stroke={color} strokeWidth={v.width} strokeDasharray={v.dash} strokeLinecap="butt" />;
    case 'disabled':
      // The only grey line.
      return <path {...common} stroke={color} strokeWidth={v.width + 0.5} strokeDasharray={v.dash} />;
  }
}
