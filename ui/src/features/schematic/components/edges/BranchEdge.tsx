/**
 * Branch server → resource: a quiet connector in the identity colour of the server (its
 * `muted` tone, `vivid` while the resource copies; grey only when the resource is disabled).
 */
import { Position, getBezierPath, type Edge, type EdgeProps } from '@xyflow/react';
import { motion } from 'motion/react';
import { memo } from 'react';
import { draw, reduced as reducedPreset, stagger } from '@/design-system/motion';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { BranchEdgeData } from '../../model/graph';
import { spokeCurve } from '../../model/geometry';
import { useOnRoute } from '../../hooks/useOnRoute';

export type BranchFlowEdge = Edge<BranchEdgeData, 'branch'>;

function BranchEdgeImpl({ sourceX, sourceY, targetX, targetY, data }: EdgeProps<BranchFlowEdge>) {
  const { reduced } = useMotionPreference();
  const ends = data?.ends;
  const [path] = ends
    ? [spokeCurve(ends.sx, ends.sy, ends.tx, ends.ty).d]
    : getBezierPath({ sourceX, sourceY, sourcePosition: Position.Right, targetX, targetY, targetPosition: Position.Left, curvature: 0.5 });
  const tip = ends ? { x: ends.tx, y: ends.ty } : { x: targetX, y: targetY };
  const lit = useOnRoute({ serverId: data?.serverId, planIds: data?.planIds });
  const closing = data?.closing ?? false;
  const active = data?.state === 'copying' || data?.state === 'restoring';
  const tones = useIdentityTones(data?.hue);
  const stroke = data?.state === 'disabled' ? 'var(--line-off)' : active ? tones.vivid : tones.muted;
  const delay = (data?.index ?? 0) * stagger.nodes;

  return (
    <g style={{ opacity: lit ? 1 : 0.3, transition: 'opacity var(--motion-quick) var(--ease-standard)' }} aria-hidden>
      <motion.path
        d={path}
        fill="none"
        stroke={stroke}
        strokeWidth={1.5}
        opacity={active ? 0.85 : 0.6}
        style={{ transition: 'stroke var(--motion-crossfade) ease-in-out' }}
        strokeLinecap="round"
        initial={reduced ? { opacity: 0 } : { pathLength: 0 }}
        animate={reduced ? { opacity: closing ? 0 : 1 } : { pathLength: closing ? 0 : 1 }}
        transition={reduced ? reducedPreset : closing ? { ...draw, duration: 0.28 } : { ...draw, delay }}
      />
      <motion.circle
        cx={tip.x}
        cy={tip.y}
        r={2.5}
        fill={stroke}
        initial={{ opacity: 0 }}
        animate={{ opacity: closing ? 0 : 1 }}
        transition={reduced ? reducedPreset : { duration: 0.2, delay: closing ? 0 : delay + draw.duration * 0.8 }}
      />
    </g>
  );
}

export const BranchEdge = memo(BranchEdgeImpl);
