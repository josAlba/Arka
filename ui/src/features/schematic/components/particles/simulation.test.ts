import { describe, expect, it } from 'vitest';
import { createRandom } from '@/lib/mock/random';
import { createSim, simIdle, speedPxS, spawnPerS, stepSim } from './simulation';

describe('particle flow', () => {
  it('speed grows with MB/s and density with size (both capped)', () => {
    expect(speedPxS(80e6)).toBeGreaterThan(speedPxS(20e6));
    expect(speedPxS(1e12)).toBeLessThanOrEqual(360);
    expect(spawnPerS(40e9)).toBeGreaterThan(spawnPerS(1e9));
  });

  it('keeps low-speed traffic readable without animating a stalled copy', () => {
    const sim = createSim();
    const random = createRandom(1);
    const tick = (throughputBps: number) => stepSim(sim, 1 / 60, 300, 1e6, true, { throughputBps, phase: 'extracting' }, random);
    for (let i = 0; i < 240; i++) tick(1e6);
    expect(sim.particles.length).toBeGreaterThan(0);
    expect(sim.particles.length).toBeLessThanOrEqual(5);
    for (let i = 0; i < 240; i++) tick(0);
    expect(simIdle(sim)).toBe(true);
  });

  it('spaces overview particles without delaying the first transfer signal', () => {
    const overview = createSim();
    const normal = createSim();
    const sample = { throughputBps: 40e6, phase: 'extracting' } as const;
    for (let frame = 0; frame < 300; frame++) {
      stepSim(overview, 1 / 60, 1200, 40e9, true, sample, () => 0.5, 1, 0.15);
      stepSim(normal, 1 / 60, 1200, 40e9, true, sample, () => 0.5);
    }
    expect(overview.particles[0]?.t).toBe(normal.particles[0]?.t);
    expect(overview.particles.length).toBeGreaterThan(1);
    expect(overview.particles.length).toBeLessThanOrEqual(5);
    expect(normal.particles.length).toBeGreaterThan(overview.particles.length);
  });

  it('piles particles up at the Mac while compressing and drains them after', () => {
    const sim = createSim();
    const r = createRandom(3);
    for (let i = 0; i < 300; i++) stepSim(sim, 1 / 60, 300, 2e9, true, { throughputBps: 60e6, phase: 'compressing' }, r);
    expect(sim.funnel).toBeGreaterThan(0);
    for (let i = 0; i < 600; i++) stepSim(sim, 1 / 60, 300, 2e9, true, { throughputBps: 60e6, phase: 'verifying' }, r);
    expect(sim.funnel).toBe(0);
  });

  it('after the copy ends no new particles spawn, but the last ones arrive', () => {
    const sim = createSim();
    const r = createRandom(4);
    for (let i = 0; i < 120; i++) stepSim(sim, 1 / 60, 300, 2e9, true, { throughputBps: 60e6, phase: 'extracting' }, r);
    const inFlight = sim.particles.length;
    expect(inFlight).toBeGreaterThan(0);
    stepSim(sim, 1 / 60, 300, 2e9, false, undefined, r);
    expect(sim.particles.length).toBeLessThanOrEqual(inFlight);
    for (let i = 0; i < 600; i++) stepSim(sim, 1 / 60, 300, 2e9, false, undefined, r);
    expect(simIdle(sim)).toBe(true);
  });
});
