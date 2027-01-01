/**
 * The ONE canvas that draws every particle of the schematic (SDD §14.7).
 * It sits between the dot grid and React Flow's viewport, so particles run
 * under the (semi-transparent) copying line and dive under the Mac card.
 * Synced with React Flow's viewport (pan/zoom), driven by the shared rAF and
 * paused with `visibilitychange`. Not mounted at all with reduced motion.
 */
import { useReactFlowStoreApi } from '@xyflow/react';
import { useEffect, useRef } from 'react';
import { subscribeFrame } from '@/design-system/frameLoop';
import { flow } from '@/design-system/motion';
import { useDeliveryLive } from '@/lib/ipc-destinations';
import { useLiveStore } from '@/lib/live-store';
import { restoreProgressOfPlans, useRestoreLive } from '@/lib/restore-live';
import { LOW_DETAIL_ZOOM } from '../../hooks/useLowDetail';
import { DIM_OPACITY, onRoute } from '../../model/highlight';
import { useSchematicUi } from '../../store';
import { allTracks, refreshLut, removeTrack, sample } from './registry';
import { particleAlpha, simIdle, stepSim, type LiveSample } from './simulation';

/** Where the ring sits on a line Mac → encrypting destination (fraction from the Mac). */
const SEAL_AT = 0.16;

/** A rounded capsule of radius-height `r` along the tangent (`tx`, `ty`). */
function capsule(ctx: CanvasRenderingContext2D, x: number, y: number, tx: number, ty: number, r: number): void {
  const half = r * 1.9;
  const ax = x - tx * half;
  const ay = y - ty * half;
  const bx = x + tx * half;
  const by = y + ty * half;
  const angle = Math.atan2(ty, tx);
  ctx.arc(bx, by, r, angle - Math.PI / 2, angle + Math.PI / 2);
  ctx.arc(ax, ay, r, angle + Math.PI / 2, angle + (3 * Math.PI) / 2);
  ctx.closePath();
}

export function ParticleLayer() {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const storeApi = useReactFlowStoreApi();

  useEffect(() => {
    const canvas = canvasRef.current;
    const ctx = canvas?.getContext('2d');
    if (!canvas || !ctx) return;

    const pixelRatio = (zoom: number) => zoom < LOW_DETAIL_ZOOM ? 1 : window.devicePixelRatio || 1;
    let dpr = pixelRatio(storeApi.viewportStore.getState().transform[2]);
    let cssW = 0;
    let cssH = 0;
    const resize = () => {
      const rect = canvas.parentElement?.getBoundingClientRect();
      if (!rect) return;
      cssW = rect.width;
      cssH = rect.height;
      canvas.width = Math.round(cssW * dpr);
      canvas.height = Math.round(cssH * dpr);
      canvas.style.width = `${cssW}px`;
      canvas.style.height = `${cssH}px`;
    };
    resize();
    const resizeObserver = new ResizeObserver(resize);
    if (canvas.parentElement) resizeObserver.observe(canvas.parentElement);

    const pt = { x: 0, y: 0, nx: 0, ny: 0 };
    let drewLastFrame = false;

    const unsubscribe = subscribeFrame((dtMs, now) => {
      const dtS = dtMs / 1000;
      const progress = useLiveStore.getState().progressByPlan;
      const restoring = useRestoreLive.getState().progressByItem;
      const delivering = useDeliveryLive.getState().byDestination;
      const hover = useSchematicUi.getState().hover;
      const [tx, ty, zoom] = storeApi.viewportStore.getState().transform;
      const nextRatio = pixelRatio(zoom);
      if (nextRatio !== dpr) {
        dpr = nextRatio;
        resize();
      }

      let anything = false;
      for (const track of allTracks()) {
        if (!track.el?.isConnected) {
          removeTrack(track.id);
          continue;
        }
        let live: LiveSample | undefined;
        // Mac → destination: the pace of the delivery (sync) or of the run storing there.
        const delivery = track.destinationId !== undefined ? delivering[track.destinationId] : undefined;
        if (delivery) live = { throughputBps: delivery.throughputBps, phase: 'storing' };
        for (const planId of track.destinationId !== undefined ? [] : track.planIds) {
          const p = progress[planId];
          if (p) live = { throughputBps: (live?.throughputBps ?? 0) + p.throughputBps, phase: live?.phase ?? p.phase };
        }
        // Restoring: the pace of the restore writing into the resource (steady until it reports).
        if (!live && track.reverse && track.active) {
          const r = restoreProgressOfPlans(restoring, track.planIds);
          live = { throughputBps: r && r.throughputBps > 0 ? r.throughputBps : 30e6, phase: 'extracting' };
        }
        refreshLut(track);
        stepSim(
          track.sim, dtS, track.length, track.sizeBytes, track.active, live, Math.random,
          track.density ?? 1, zoom < LOW_DETAIL_ZOOM ? zoom : undefined,
        );
        if (!track.active && simIdle(track.sim)) {
          removeTrack(track.id);
          continue;
        }
        if (!simIdle(track.sim)) anything = true;
      }

      if (!anything && !drewLastFrame) return;
      ctx.setTransform(1, 0, 0, 1, 0, 0);
      ctx.clearRect(0, 0, canvas.width, canvas.height);
      drewLastFrame = anything;
      if (!anything) return;

      ctx.setTransform(dpr * zoom, 0, 0, dpr * zoom, dpr * tx, dpr * ty);
      const r = Math.max(flow.radiusPx, 1.5 / zoom);
      for (const track of allTracks()) {
        if (track.length === 0) continue;
        const element =
          track.destinationId !== undefined
            ? { destinationId: track.destinationId, planIds: track.planIds, serverIds: track.serverIds ?? [] }
            : { serverId: track.serverId, planIds: track.planIds };
        const dim = onRoute(hover, element) ? 1 : DIM_OPACITY;
        // Each line carries its identity colour (SDD §14.3).
        const colors = track.color;

        for (const p of track.sim.particles) {
          // Restoring: the same simulation, travelled from the Mac to the server.
          sample(track, track.reverse ? 1 - p.t : p.t, pt);
          const a = particleAlpha(p.t) * dim;
          const x = pt.x + pt.nx * p.lane;
          const y = pt.y + pt.ny * p.lane;
          ctx.globalAlpha = a * 0.35;
          ctx.fillStyle = colors.glow;
          ctx.beginPath();
          ctx.arc(x, y, r * 3.6, 0, Math.PI * 2);
          ctx.fill();
          ctx.globalAlpha = a;
          ctx.beginPath();
          ctx.arc(x, y, r * 2, 0, Math.PI * 2);
          ctx.fill();
          ctx.fillStyle = colors.core;
          ctx.beginPath();
          if (track.sealed && !track.reverse && p.t > SEAL_AT) {
            // Encrypted past the ring near the Mac: a sealed capsule along the line (SDD §14.3).
            capsule(ctx, x, y, pt.ny, -pt.nx, r);
          } else {
            ctx.arc(x, y, r, 0, Math.PI * 2);
            ctx.fill();
            ctx.globalCompositeOperation = 'lighter';
            ctx.beginPath();
            ctx.arc(x, y, r * 0.67, 0, Math.PI * 2);
          }
          ctx.fill();
          ctx.globalCompositeOperation = 'source-over';
        }

        // The encryption ring next to the Mac: where the particles get sealed.
        if (track.sealed && !track.reverse && track.active) {
          sample(track, SEAL_AT, pt);
          ctx.globalAlpha = 0.7 * dim;
          ctx.strokeStyle = colors.core;
          ctx.lineWidth = 1.2;
          ctx.beginPath();
          ctx.arc(pt.x, pt.y, r * 3.4, 0, Math.PI * 2);
          ctx.stroke();
        }

        // Compressing: particles pile up in a small pulsing funnel at the Mac end.
        const count = track.reverse ? 0 : Math.round(track.sim.funnel);
        if (count > 0) {
          sample(track, 0.985, pt);
          const ex = pt.x;
          const ey = pt.y;
          const dx = pt.ny; // tangent = normal rotated back
          const dy = -pt.nx;
          const pulse = 1 + 0.18 * Math.sin((now / 1000) * ((Math.PI * 2) / flow.funnelPulseS));
          let row = 0;
          let col = 0;
          for (let i = 0; i < count; i++) {
            const inRow = row + 1;
            const back = (3 + row * 4.2) * pulse;
            const side = (col - (inRow - 1) / 2) * 4.2 * pulse;
            const x = ex - dx * back + pt.nx * side;
            const y = ey - dy * back + pt.ny * side;
            ctx.globalAlpha = (0.9 - row * 0.12) * dim;
            ctx.fillStyle = colors.core;
            ctx.beginPath();
            ctx.arc(x, y, r * 0.9, 0, Math.PI * 2);
            ctx.fill();
            col++;
            if (col >= inRow) {
              row++;
              col = 0;
            }
          }
        }
      }
      ctx.globalAlpha = 1;
    });

    return () => {
      unsubscribe();
      resizeObserver.disconnect();
    };
  }, [storeApi]);

  return <canvas ref={canvasRef} aria-hidden className="pointer-events-none absolute inset-0 z-[1]" />;
}
