import { describe, expect, it } from 'vitest';
import { areaPath, dayStart, linear, linePath, niceMax, niceStep, niceTicks, timeTicks } from './scale';

describe('linear', () => {
  it('maps the domain onto the range (also inverted, like a y axis)', () => {
    const y = linear(0, 100, 200, 0);
    expect(y(0)).toBe(200);
    expect(y(100)).toBe(0);
    expect(y(25)).toBe(150);
  });

  it('puts a flat domain in the middle', () => {
    expect(linear(5, 5, 0, 10)(5)).toBe(5);
  });
});

describe('nice ticks', () => {
  it('uses 1-2-5 steps', () => {
    expect(niceStep(10, 4)).toBe(5);
    expect(niceStep(1_000, 4)).toBe(500);
    expect(niceStep(7, 4)).toBe(2);
    expect(niceStep(0.9, 4)).toBe(0.5);
  });

  it('covers the maximum from zero', () => {
    expect(niceTicks(1_380_000_000)).toEqual([0, 500_000_000, 1_000_000_000, 1_500_000_000]);
    expect(niceTicks(100)).toEqual([0, 50, 100]);
    expect(niceMax(212_000_000)).toBe(300_000_000);
  });

  it('never returns fewer than two ticks', () => {
    expect(niceTicks(0)).toEqual([0, 1]);
    expect(niceTicks(-3)).toEqual([0, 1]);
  });
});

describe('timeTicks', () => {
  it('spreads the instants evenly, both ends included', () => {
    expect(timeTicks(0, 100, 3)).toEqual([0, 50, 100]);
    expect(timeTicks(10, 10, 3)).toEqual([10]);
  });
});

describe('paths', () => {
  it('draws a polyline and its area', () => {
    const pts = [
      { x: 0, y: 10 },
      { x: 5, y: 2.345 },
    ];
    expect(linePath(pts)).toBe('M0 10 L5 2.35');
    expect(areaPath(pts, 20)).toBe('M0 10 L5 2.35 L5 20 L0 20 Z');
    expect(areaPath([], 20)).toBe('');
  });

  it('reads a UTC day', () => {
    expect(dayStart('2026-11-26')).toBe(Date.UTC(2026, 10, 26));
    expect(dayStart('26/11/2026')).toBeNaN();
  });
});
