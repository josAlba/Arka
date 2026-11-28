/**
 * Line resource → Mac (SDD §14.3): painted with the identity colour of its server; the state
 * is the tonality, width, pattern, motion and the badge in the middle. Each state is a layer
 * that crossfades in 400 ms; the particles of "copying" / "restoring" live on the canvas.
 */
import { EdgeLabelRenderer, type Edge, type EdgeProps } from '@xyflow/react';
import { AnimatePresence, motion } from 'motion/react';
import { memo, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { draw, reduced as reducedPreset, stateCrossfade } from '@/design-system/motion';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { LineState } from '@/lib/contracts';
import type { LineEdgeData } from '../../model/graph';
import { horizontalCurve } from '../../model/geometry';
import { lineColor, lineVisual } from '../../model/lineStates';
import { removeTrack, upsertTrack } from '../particles/registry';
import { useLowDetail } from '../../hooks/useLowDetail';
import { useOnRoute } from '../../hooks/useOnRoute';
import { CopyingLabel } from './CopyingLabel';
import { LineBadge } from './LineBadge';
import { LineStroke } from './LineStroke';
import { TransitLock } from './TransitLock';

export type LineFlowEdge = Edge<LineEdgeData, 'line'>;

const CURVATURE = 0.55;
/** Where the live label sits: before the midpoint, so converging labels spread out. */
const LABEL_T = 0.4;
/** Where the transit lock sits: next to the server (SDD §14.3). */
const LOCK_T = 0.08;

function LineEdgeImpl({ id, sourceX, sourceY, targetX, targetY, data }: EdgeProps<LineFlowEdge>) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const pathRef = useRef<SVGPathElement>(null);
  const state: LineState = data?.state ?? 'disabled';
  const tones = useIdentityTones(data?.hue);
  const curve = horizontalCurve(sourceX, sourceY, targetX, targetY + (data?.targetOffset ?? 0), CURVATURE);
  const path = curve.d;
  const mid = curve.at(0.5);
  const labelAt = curve.at(LABEL_T);
  const lockAt = curve.at(LOCK_T);
  const lit = useOnRoute({ serverId: data?.serverId, planIds: data?.planIds });
  const low = useLowDetail();
  const closing = data?.closing ?? false;
  const [drawn, setDrawn] = useState(reduced);
  const planIds = data?.planIds;
  const serverId = data?.serverId ?? '';
  const sizeBytes = data?.sizeBytes ?? 0;
  const delay = 0.12 + (data?.index ?? 0) * 0.04;
  const moving = state === 'copying' || state === 'restoring';
  const visual = lineVisual(state);

  // Register the path for the particle canvas (only meaningful while data moves).
  useEffect(() => {
    if (!planIds) return;
    upsertTrack(id, {
      el: pathRef.current,
      d: path,
      planIds,
      serverId,
      sizeBytes,
      active: moving && !reduced && !closing,
      color: { core: tones.vivid, glow: tones.glow },
      reverse: state === 'restoring',
    });
  }, [id, path, planIds, serverId, sizeBytes, moving, state, reduced, closing, tones]);
  useEffect(() => () => removeTrack(id), [id]);

  // Switch from the draw-in stroke to the state layers once the line is drawn.
  useEffect(() => {
    if (drawn) return;
    const id = setTimeout(() => setDrawn(true), (delay + draw.duration) * 1000 + 30);
    return () => clearTimeout(id);
  }, [drawn, delay]);

  const label = t('schematic.edge.aria', { title: data?.title ?? '', state: t(`lineState.${state}`) });

  return (
    <g
      role="img"
      aria-label={label}
      data-line-state={state}
      style={{ opacity: lit ? 1 : 0.3, transition: 'opacity var(--motion-quick) var(--ease-standard)' }}
    >
      {!drawn || closing ? (
        <motion.path
          d={path}
          fill="none"
          stroke={lineColor(state, tones)}
          strokeWidth={visual.width}
          strokeLinecap="round"
          initial={{ pathLength: closing ? 1 : 0, opacity: 1 }}
          animate={{ pathLength: closing ? 0 : 1, opacity: closing ? 0 : 1 }}
          transition={closing ? { ...draw, duration: 0.3 } : { ...draw, delay }}
        />
      ) : (
        <AnimatePresence initial={false}>
          <motion.g
            key={state}
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : stateCrossfade}
          >
            <LineStroke id={id} state={state} path={path} tones={tones} reduced={reduced} />
          </motion.g>
        </AnimatePresence>
      )}
      {/* Geometry for particles + generous hover target. */}
      <path ref={pathRef} d={path} fill="none" stroke="transparent" strokeWidth={16} className="react-flow__edge-interaction" />

      {drawn && !closing && !low && state === 'copying' && planIds && (
        <EdgeLabelRenderer>
          <CopyingLabel planIds={planIds} x={labelAt.x} y={labelAt.y} dimmed={!lit} color={tones.vivid} />
        </EdgeLabelRenderer>
      )}
      {drawn && !closing && !low && data?.transit && (
        <EdgeLabelRenderer>
          <TransitLock transit={data.transit} x={lockAt.x} y={lockAt.y} dimmed={!lit} tones={tones} />
        </EdgeLabelRenderer>
      )}
      {drawn && !closing && visual.badge && (
        <EdgeLabelRenderer>
          <LineBadge
            kind={visual.badge}
            x={mid.x}
            y={mid.y}
            dimmed={!lit}
            reduced={reduced}
            tones={tones}
            offlineSince={data?.offlineSince}
            planIds={planIds}
          />
        </EdgeLabelRenderer>
      )}
    </g>
  );
}

export const LineEdge = memo(LineEdgeImpl);
