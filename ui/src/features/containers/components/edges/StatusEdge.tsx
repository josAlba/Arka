/**
 * The line toward a project or a container, painted by its status (SDD §14.8): running —
 * green, solid and soft; starting — green dashes that drift (`pendingDrift`); degraded —
 * amber that blinks (`warnBlink`); failed — red, cut with ✕; stopped — grey dotted;
 * paused — grey dashed; no data — faint dashes. With "Mostrar tráfico", a flow above
 * 100 KB/s whose speed follows the network of the container.
 */
import { BaseEdge, getBezierPath, type Edge, type EdgeProps } from '@xyflow/react';
import { memo } from 'react';
import { useContainerLive } from '@/lib/ipc-containers';
import type { StatusEdgeData } from '../../model/graph';
import { STATUS_META, TONE_STROKE } from '../../model/status';
import { useContainersUi } from '../../store';

export type ContainerStatusEdge = Edge<StatusEdgeData, 'cstatus'>;

const DASH: Record<string, string | undefined> = {
  solid: undefined,
  dashed: '6 6',
  dotted: '1.5 5',
  cut: undefined,
  faint: '3 7',
};

function StatusEdgeImpl({ id, sourceX, sourceY, targetX, targetY, sourcePosition, targetPosition, data }: EdgeProps<ContainerStatusEdge>) {
  const status = data?.status ?? 'noData';
  const meta = STATUS_META[status];
  const traffic = useContainersUi((s) => s.traffic);
  const bps = useContainerLive((s) => (data?.containerId ? (s.latest[data.containerId]?.netRxBps ?? 0) + (s.latest[data.containerId]?.netTxBps ?? 0) : 0));
  const [path, labelX, labelY] = getBezierPath({ sourceX, sourceY, targetX, targetY, sourcePosition, targetPosition, curvature: 0.35 });
  const color = TONE_STROKE[meta.tone];
  const width = status === 'running' ? 2 : status === 'noData' ? 1.25 : 1.75;
  const opacity = status === 'running' ? 0.55 : status === 'noData' ? 0.45 : 0.85;
  const flowing = traffic && bps > 100_000;
  // 100 KB/s → 2.4 s per cycle; 10 MB/s → 0.6 s.
  const period = flowing ? Math.max(0.6, 2.4 - Math.log10(bps / 100_000) * 0.9) : 0;
  return (
    <g data-status={status}>
      <BaseEdge
        id={id}
        path={path}
        className={status === 'starting' ? 'loop-pending' : status === 'degraded' ? 'loop-warn' : undefined}
        style={{
          stroke: color,
          strokeWidth: width,
          strokeOpacity: opacity,
          ...(DASH[meta.stroke] ? { strokeDasharray: DASH[meta.stroke] } : {}),
        }}
      />
      {flowing && (
        <path
          d={path}
          fill="none"
          className="containers-flow"
          style={{ stroke: 'var(--line-active)', strokeWidth: 2.5, strokeDasharray: '2 14', ['--flow-period' as string]: `${period}s` }}
        />
      )}
      {status === 'failed' && (
        <g transform={`translate(${labelX} ${labelY})`} aria-hidden>
          <circle r={8} fill="var(--bg-1)" stroke={color} strokeWidth={1.5} />
          <path d="M-3 -3 L3 3 M3 -3 L-3 3" stroke={color} strokeWidth={1.6} strokeLinecap="round" />
        </g>
      )}
      {status === 'paused' && (
        <g transform={`translate(${labelX} ${labelY})`} aria-hidden>
          <circle r={7} fill="var(--bg-1)" stroke={color} strokeWidth={1.25} />
          <path d="M-2 -2.6 V2.6 M2 -2.6 V2.6" stroke={color} strokeWidth={1.5} strokeLinecap="round" />
        </g>
      )}
    </g>
  );
}

export const StatusEdge = memo(StatusEdgeImpl);
