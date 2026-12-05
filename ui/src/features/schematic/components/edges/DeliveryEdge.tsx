/**
 * Line Mac → destination (SDD §14.3 "Destinos"): the same states, tonalities and badges as the
 * resource lines, in the accent identity. While the destination receives copies (a run storing
 * there or the synchroniser delivering) it turns "copying" and the particle canvas runs it.
 *
 * The base stroke width and the particle density come from the measured speed of the
 * destination (`strokeWidth`, `particleDensity` in the edge data, SDD §6.11.1); a new tier
 * crossfades (`stateCrossfade`). Default "Normal": 2.25 px; "copying" adds 1 px + glow. A
 * destination that encrypts shows a small closed lock in the middle of the line and its
 * particles turn into sealed capsules past the ring near the Mac (SDD §14.3).
 */
import { EdgeLabelRenderer, type Edge, type EdgeProps } from '@xyflow/react';
import { AnimatePresence, motion } from 'motion/react';
import { memo, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { draw, reduced as reducedPreset, stateCrossfade } from '@/design-system/motion';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { Lock } from 'lucide-react';
import { formatThroughput } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useDeliveryLive } from '@/lib/ipc-destinations';
import type { DeliveryEdgeData } from '../../model/graph';
import { lineCurve } from '../../model/geometry';
import { DELIVERY_DENSITY, DELIVERY_SIZE_BYTES, DELIVERY_STROKE_PX, deliveryState } from '../../model/delivery';
import { lineColor, lineVisual } from '../../model/lineStates';
import { useLowDetail } from '../../hooks/useLowDetail';
import { useOnRoute } from '../../hooks/useOnRoute';
import { removeTrack, upsertTrack } from '../particles/registry';
import { LineBadge } from './LineBadge';
import { LineStroke } from './LineStroke';

export type DeliveryFlowEdge = Edge<DeliveryEdgeData, 'delivery'>;

const CURVATURE = 0.5;

/** The badge says the time of day only for today; older ones are in the node ("hace 3 d"). */
function recent(iso: string | undefined): string | undefined {
  if (!iso) return undefined;
  return Date.now() - Date.parse(iso) < 20 * 3_600_000 ? iso : undefined;
}

function DeliveryEdgeImpl({ id, sourceX, sourceY, targetX, targetY, data }: EdgeProps<DeliveryFlowEdge>) {
  const { t } = useTranslation();
  const { t: td } = useTranslation('destinations');
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const pathRef = useRef<SVGPathElement>(null);
  const destinationId = data?.destinationId ?? '';
  const live = useDeliveryLive((s) => s.byDestination[destinationId]);
  // The source of a transfer (SDD §6.11.2): its particles go to the Mac.
  const source = useDeliveryLive((s) => s.sources[destinationId] === true);
  const state = deliveryState(data?.state ?? 'disabled', live !== undefined);
  const tones = useIdentityTones(data?.hue);
  const strokeWidth = data?.strokeWidth ?? DELIVERY_STROKE_PX;
  const density = data?.particleDensity ?? DELIVERY_DENSITY;
  const curve = lineCurve(data?.ends, sourceX, sourceY, targetX, targetY, CURVATURE);
  const path = curve.d;
  const mid = curve.at(0.5);
  const labelAt = curve.at(0.82);
  const planIds = data?.planIds;
  const serverIds = data?.serverIds;
  const lit = useOnRoute({ destinationId, planIds, serverIds });
  const low = useLowDetail();
  const closing = data?.closing ?? false;
  const [drawn, setDrawn] = useState(reduced);
  const delay = 0.2 + (data?.index ?? 0) * 0.05;
  const moving = state === 'copying';
  const visual = lineVisual(state);

  useEffect(() => {
    upsertTrack(id, {
      el: pathRef.current,
      d: path,
      planIds: planIds ?? [],
      serverId: '',
      sizeBytes: DELIVERY_SIZE_BYTES,
      active: moving && !reduced && !closing,
      color: { core: tones.vivid, glow: tones.glow },
      reverse: source,
      destinationId,
      serverIds: serverIds ?? [],
      density,
      sealed: data?.encrypted === true,
    });
  }, [id, path, planIds, serverIds, moving, reduced, closing, tones, destinationId, density, source, data?.encrypted]);
  useEffect(() => () => removeTrack(id), [id]);

  useEffect(() => {
    if (drawn) return;
    const timer = setTimeout(() => setDrawn(true), (delay + draw.duration) * 1000 + 30);
    return () => clearTimeout(timer);
  }, [drawn, delay]);

  const label = td('schematic.lineAria', { name: data?.title ?? '', state: t(`lineState.${state}`) });

  return (
    <g
      role="img"
      aria-label={label}
      data-line-state={state}
      data-delivery-line={destinationId}
      data-stroke-width={strokeWidth}
      style={{ opacity: lit ? 1 : 0.3, transition: 'opacity var(--motion-quick) var(--ease-standard)' }}
    >
      {!drawn || closing ? (
        <motion.path
          d={path}
          fill="none"
          stroke={lineColor(state, tones)}
          strokeWidth={strokeWidth}
          strokeLinecap="round"
          initial={{ pathLength: closing ? 1 : 0, opacity: 1 }}
          animate={{ pathLength: closing ? 0 : 1, opacity: closing ? 0 : 1 }}
          transition={reduced ? reducedPreset : closing ? { ...draw, duration: 0.3 } : { ...draw, delay }}
        />
      ) : (
        <AnimatePresence initial={false}>
          <motion.g
            key={`${state}-${strokeWidth}`}
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : stateCrossfade}
          >
            <LineStroke id={id} state={state} path={path} tones={tones} reduced={reduced} baseWidth={strokeWidth} />
          </motion.g>
        </AnimatePresence>
      )}
      <path ref={pathRef} d={path} fill="none" stroke="transparent" strokeWidth={16} className="react-flow__edge-interaction" />

      {drawn && !closing && !low && (data?.copy || (live && live.throughputBps > 0)) && (
        <EdgeLabelRenderer>
          <div
            className="nodrag nopan pointer-events-none absolute top-0 left-0"
            style={{
              transform: `translate(-50%, -50%) translate(${labelAt.x}px, ${labelAt.y - 14}px)`,
              opacity: lit ? 1 : 0.3,
              transition: 'opacity var(--motion-quick) var(--ease-standard)',
            }}
          >
            <span
              className="num flex items-center gap-1 rounded-full border bg-bg-1/90 px-1.5 py-px text-[10px] font-semibold shadow-node backdrop-blur-sm"
              style={{ color: live ? tones.vivid : 'var(--fg-2)', borderColor: live ? tones.vivid : 'var(--border-2)' }}
              data-testid={live ? 'delivery-live' : 'delivery-copy-label'}
            >
              {data?.copy && <span>{td('schematic.copyLabel')}</span>}
              {data?.copy && live && live.throughputBps > 0 && <span className="text-fg-3">·</span>}
              {live && live.throughputBps > 0 && <span>{formatThroughput(live.throughputBps, locale)}</span>}
            </span>
          </div>
        </EdgeLabelRenderer>
      )}
      {drawn && !closing && !low && !visual.badge && data?.encrypted && (
        <EdgeLabelRenderer>
          <div
            className="nodrag nopan pointer-events-none absolute top-0 left-0"
            style={{
              transform: `translate(-50%, -50%) translate(${mid.x}px, ${mid.y}px)`,
              opacity: lit ? 1 : 0.3,
              transition: 'opacity var(--motion-quick) var(--ease-standard)',
            }}
            data-testid="delivery-lock"
          >
            <span
              role="img"
              aria-label={td('crypto.lineLock')}
              className="grid size-[16px] place-items-center rounded-full bg-bg-0"
              style={{ boxShadow: `0 0 0 1px ${tones.faint}` }}
            >
              <Lock size={9} strokeWidth={2.6} style={{ color: tones.base }} aria-hidden />
            </span>
          </div>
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
            offlineSince={recent(data?.offlineSince)}
          />
        </EdgeLabelRenderer>
      )}
    </g>
  );
}

export const DeliveryEdge = memo(DeliveryEdgeImpl);
