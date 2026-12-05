import { describe, expect, it } from 'vitest';
import type { Positions } from '../model/layout';
import { samePositions, shouldRestartTween, type TweenRun } from './useTweenedPositions';

const positions = (entries: [string, number, number][]): Positions =>
  new Map(entries.map(([id, x, y]) => [id, { x, y }]));

const run = (over: Partial<TweenRun> = {}): TweenRun => ({
  positions: positions([
    ['a', 10, 20],
    ['b', 30, 40],
  ]),
  kick: 0,
  reduced: false,
  ...over,
});

describe('tween restart', () => {
  it('treats a new map with the same coordinates as the same run', () => {
    expect(samePositions(run().positions, run().positions)).toBe(true);
    expect(shouldRestartTween(run(), run())).toBe(false);
  });

  it('restarts when a node moves or appears', () => {
    expect(shouldRestartTween(run(), run({ positions: positions([['a', 11, 20], ['b', 30, 40]]) }))).toBe(true);
    expect(shouldRestartTween(run(), run({ positions: positions([['a', 10, 20]]) }))).toBe(true);
  });

  it('restarts on a reset, a reduced-motion change or a release', () => {
    expect(shouldRestartTween(run(), run({ epoch: 1 }))).toBe(true);
    expect(shouldRestartTween(run(), run({ reduced: true }))).toBe(true);
    expect(shouldRestartTween(run(), run({ kick: 1 }))).toBe(true);
  });

  it('starts on the first target and stops on none', () => {
    expect(shouldRestartTween(null, run())).toBe(true);
    expect(shouldRestartTween(run(), null)).toBe(true);
    expect(shouldRestartTween(null, null)).toBe(false);
  });
});
