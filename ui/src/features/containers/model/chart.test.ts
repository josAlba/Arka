import { describe, expect, it } from 'vitest';
import { gapRuns, nearestIndex, niceCeil, scaleMax, STEP_MS, timeTicks, timeWindow, xOf, yOf } from './chart';

const MIN = 60_000;
const HOUR = 60 * MIN;

describe('history chart geometry', () => {
  it('splits the points at the gaps (never drawn across)', () => {
    const t = [0, 1, 2, 3, 10, 11, 20].map((m) => m * MIN);
    expect(gapRuns(t, MIN)).toEqual([
      [0, 4],
      [4, 6],
      [6, 7],
    ]);
    expect(gapRuns([], MIN)).toEqual([]);
    expect(gapRuns([5 * MIN], MIN)).toEqual([[0, 1]]);
    // A little jitter is not a gap.
    expect(gapRuns([0, 61_000, 120_000], MIN)).toEqual([[0, 3]]);
  });

  it('rounds the scale up to nice numbers', () => {
    expect(niceCeil(0)).toBe(1);
    expect(niceCeil(7)).toBe(10);
    expect(niceCeil(12)).toBe(20);
    expect(niceCeil(21)).toBe(25);
    expect(niceCeil(100)).toBe(100);
    expect(niceCeil(3.2e9)).toBe(5e9);
    expect(scaleMax([1, 30, 12])).toBe(50);
    // The limit is part of the scale.
    expect(scaleMax([1e9], 4e9)).toBe(5e9);
  });

  it('maps values and times into the plot, clamped', () => {
    expect(yOf(0, 100, 10, 80)).toBe(90);
    expect(yOf(100, 100, 10, 80)).toBe(10);
    expect(yOf(250, 100, 10, 80)).toBe(10);
    expect(yOf(-5, 100, 10, 80)).toBe(90);
    expect(xOf(50, 0, 100, 40, 200)).toBe(140);
  });

  it('the window ends at the current step and spans the range', () => {
    const now = Date.UTC(2026, 10, 27, 10, 30, 42);
    const w = timeWindow('24h', now);
    expect(w.t1 % STEP_MS['24h']).toBe(0);
    expect(w.t1 - w.t0).toBe(24 * HOUR - MIN);
    const m = timeWindow('30d', now);
    expect(m.t1 - m.t0).toBe(30 * 24 * HOUR - HOUR);
  });

  it('time guides fall on round local times', () => {
    const now = new Date(2026, 10, 27, 10, 30).getTime();
    const day = timeWindow('24h', now);
    const ticks = timeTicks('24h', day.t0, day.t1);
    expect(ticks.length).toBe(4);
    for (const t of ticks) expect(new Date(t).getHours() % 6).toBe(0);
    const week = timeWindow('7d', now);
    for (const t of timeTicks('7d', week.t0, week.t1)) expect(new Date(t).getHours()).toBe(0);
    expect(timeTicks('30d', timeWindow('30d', now).t0, now).length).toBeGreaterThanOrEqual(4);
  });

  it('finds the nearest point', () => {
    const t = [0, 10, 20, 40];
    expect(nearestIndex(t, -5)).toBe(0);
    expect(nearestIndex(t, 14)).toBe(1);
    expect(nearestIndex(t, 16)).toBe(2);
    expect(nearestIndex(t, 100)).toBe(3);
    expect(nearestIndex([], 3)).toBe(-1);
  });
});
