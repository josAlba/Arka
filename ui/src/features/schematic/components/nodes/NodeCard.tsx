/**
 * "Matte glass" node card (SDD §14.5): bg-2, 1 px border, soft shadow, the
 * state on a 3 px left edge and on the halo — never by filling the card. Both are painted
 * with the IDENTITY colour of the server in the tonality of the state (§14.3); the tones are
 * also exposed to the content as `--id-*` custom properties.
 * Handles entrance (spring.soft, staggered), closing (back into the parent),
 * route dimming (30 %), alarm shake and the disabled/offline treatments.
 */
import { Handle, Position } from '@xyflow/react';
import { motion, useAnimate } from 'motion/react';
import { useEffect, type CSSProperties, type ReactNode } from 'react';
import { cx } from '@/design-system/cx';
import { alarm, quick, reduced as reducedPreset, spring, stagger } from '@/design-system/motion';
import { identityVars, type IdentityTones } from '@/design-system/identity';
import type { LineState } from '@/lib/contracts';
import { nodeAccent } from '../../model/lineStates';
import { useMotionPreference } from '@/design-system/useMotionPreference';

export interface NodeCardProps {
  width: number;
  height: number;
  /** Identity tones of the server (or group). */
  tones: IdentityTones;
  /** State whose tonality paints the edge and the halo. */
  state: LineState;
  /** Draw the 3 px state edge (calm states keep it subtle). */
  edgeStrength?: 'strong' | 'subtle' | 'none';
  halo?: boolean;
  lit: boolean;
  opacity?: number;
  desaturate?: boolean;
  closing?: boolean;
  /** Entrance order (staggered 40 ms). */
  order?: number;
  /** Changing this value plays the alarm shake once. */
  shakeKey?: number | null;
  source?: boolean;
  target?: boolean;
  className?: string;
  label: string;
  children: ReactNode;
  style?: CSSProperties;
}

export function NodeCard({
  width,
  height,
  tones,
  state,
  edgeStrength = 'strong',
  halo = false,
  lit,
  opacity = 1,
  desaturate = false,
  closing = false,
  order = 0,
  shakeKey = null,
  source = true,
  target = false,
  className,
  label,
  children,
  style,
}: NodeCardProps) {
  const { reduced } = useMotionPreference();
  const color = nodeAccent(state, tones);
  const moving = state === 'copying' || state === 'restoring';
  const [scope, animate] = useAnimate<HTMLDivElement>();

  // Alarm: a single 3-cycle shake when a copy of this node fails.
  useEffect(() => {
    if (shakeKey === null || reduced || !scope.current) return;
    void animate(scope.current, { x: [...alarm.x] }, { duration: alarm.duration, ease: alarm.ease });
  }, [shakeKey, reduced, animate, scope]);

  return (
    <div
      style={{
        ...identityVars(tones),
        width,
        height,
        opacity: (lit ? 1 : 0.3) * opacity,
        transition: 'opacity var(--motion-quick) var(--ease-standard)',
      }}
    >
      {target && <Handle type="target" position={Position.Left} isConnectable={false} />}
      <motion.div
        ref={scope}
        role="group"
        aria-label={label}
        initial={reduced ? { opacity: 0 } : { opacity: 0, y: 6 }}
        whileHover={reduced || closing ? undefined : { y: -2, transition: quick }}
        animate={closing ? { opacity: 0, scale: reduced ? 1 : 0.86 } : { opacity: 1, scale: 1, y: 0 }}
        transition={
          reduced
            ? reducedPreset
            : closing
              ? { duration: 0.24, ease: [0.4, 0, 1, 1] }
              : { ...spring.soft, delay: Math.min(order, stagger.listMax - 1) * stagger.nodes }
        }
        className={cx(
          'node-card relative h-full w-full overflow-hidden rounded-node border border-border-2 bg-bg-2 shadow-node hover:border-[var(--signal)]/70',
          className,
        )}
        style={{
          // Offline: the node keeps its colour, very attenuated (only "disabled" is grey).
          filter: desaturate ? 'saturate(0.4)' : undefined,
          boxShadow: halo ? `0 0 0 1.5px ${moving ? 'var(--signal)' : color}, 0 0 30px -6px ${moving ? tones.glow : tones.halo}, var(--shadow-node)` : undefined,
          transition: 'box-shadow var(--motion-crossfade) ease-in-out',
          ...style,
        }}
      >
        {edgeStrength !== 'none' && (
          <span
            aria-hidden
            className="absolute top-3.5 bottom-3.5 left-0 w-[3px] rounded-r-full"
            style={{ background: color, opacity: edgeStrength === 'strong' ? 1 : 0.6, transition: 'background-color var(--motion-crossfade) ease-in-out' }}
          />
        )}
        {children}
      </motion.div>
      {source && <Handle type="source" position={Position.Right} isConnectable={false} />}
    </div>
  );
}
