/**
 * Particle simulation of the "copying" lines (SDD §14.3, preset `flow`).
 * Pure functions over plain objects so they are testable without a canvas:
 *  - speed ∝ MB/s, density ∝ source size;
 *  - while compressing, particles pile up at the Mac end (the "funnel");
 *  - when the copy ends, spawning stops but the last particles reach the Mac.
 */
import { flow } from '@/design-system/motion';
import type { RunPhase } from '@/lib/contracts';

export interface Particle {
  /** Position along the path, 0..1. */
  t: number;
  speedMul: number;
  /** Lateral offset in px. */
  lane: number;
}

export interface TrackSim {
  particles: Particle[];
  spawnAcc: number;
  funnel: number;
}

export interface LiveSample {
  throughputBps: number;
  phase: RunPhase;
}

export function createSim(): TrackSim {
  return { particles: [], spawnAcc: 0, funnel: 0 };
}

export function speedPxS(throughputBps: number): number {
  const mbps = throughputBps / 1e6;
  return Math.min(flow.maxSpeedPxS, flow.minSpeedPxS + mbps * flow.pxPerMBps);
}

export function spawnPerS(sizeBytes: number): number {
  return Math.min(flow.maxSpawnPerS, flow.baseSpawnPerS + (sizeBytes / 1e9) * flow.spawnPerGB);
}

const FUNNEL_AT = 0.965;
const FUNNEL_DRAIN_PER_S = 7;

/**
 * Advances one track by `dtS` seconds.
 * @param active the line is still in the "copying" state
 * @param live   the latest progress sample (undefined between samples / after the end)
 */
export function stepSim(
  sim: TrackSim,
  dtS: number,
  lengthPx: number,
  sizeBytes: number,
  active: boolean,
  live: LiveSample | undefined,
  random: () => number,
  /** Particle density factor (1 = "Normal"). */
  density = 1,
  overviewZoom?: number,
): void {
  const moving = live && live.throughputBps > 0;
  const compressing = active && live?.phase === 'compressing';
  // Particles keep a minimum pace so the last ones always arrive.
  const pace = moving ? speedPxS(live.throughputBps) : flow.minSpeedPxS * 1.6;
  const dt = (pace * dtS) / Math.max(1, lengthPx);

  if (active && moving) {
    // A long path shrinks to a short spoke in the overview. Keep the leading
    // particle, then limit new emissions by distance travelled on screen.
    const rate = spawnPerS(sizeBytes) * density;
    const spaced = overviewZoom !== undefined && sim.particles.length > 0
      ? Math.min(rate, (pace * overviewZoom) / flow.overviewSpacingPx)
      : rate;
    sim.spawnAcc += spaced * dtS;
    while (sim.spawnAcc >= 1) {
      sim.spawnAcc -= 1;
      sim.particles.push({ t: 0, speedMul: 0.97 + random() * 0.06, lane: (random() - 0.5) * 0.6 });
    }
  } else {
    sim.spawnAcc = 0;
  }

  const next: Particle[] = [];
  for (const p of sim.particles) {
    p.t += dt * p.speedMul;
    if (compressing && p.t >= FUNNEL_AT) {
      if (sim.funnel < flow.funnelCapacity) sim.funnel += 1;
      continue;
    }
    if (p.t < 1) next.push(p);
  }
  sim.particles = next;

  if (!compressing && sim.funnel > 0) sim.funnel = Math.max(0, sim.funnel - FUNNEL_DRAIN_PER_S * dtS);
}

/** True when nothing is left to draw on this track. */
export function simIdle(sim: TrackSim): boolean {
  return sim.particles.length === 0 && sim.funnel <= 0;
}

/** Fade in at the start and out at the end of the path. */
export function particleAlpha(t: number): number {
  if (t < 0.05) return t / 0.05;
  if (t > 0.97) return Math.max(0, (1 - t) / 0.03);
  return 1;
}
