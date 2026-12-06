import { act, renderHook } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Positions } from '../model/layout';
import { useTweenedPositions, type TweenTarget } from './useTweenedPositions';

type Listener = (dtMs: number, now: number) => void;
const listeners = new Set<Listener>();

vi.mock('@/design-system/frameLoop', () => ({
  subscribeFrame: (listener: Listener) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  },
}));

const target = (x: number): TweenTarget => ({
  positions: new Map([['a', { x, y: 0 }]]) as Positions,
  originOf: () => undefined,
  orderOf: () => 0,
});

const tick = (frames: number) => {
  for (let i = 0; i < frames; i++) for (const listener of [...listeners]) listener(16, i * 16);
};

afterEach(() => listeners.clear());

describe('useTweenedPositions', () => {
  it('keeps gliding when a live update brings the same positions mid-animation', () => {
    const { result, rerender, unmount } = renderHook(({ t }) => useTweenedPositions(t, false), {
      initialProps: { t: target(0) },
    });
    rerender({ t: target(100) });
    act(() => tick(5));
    const halfway = result.current.positions.get('a')?.x ?? 0;
    expect(halfway).toBeGreaterThan(0);
    expect(halfway).toBeLessThan(100);

    // A new dto with the same layout: a new object, the same coordinates.
    rerender({ t: target(100) });
    expect(listeners.size).toBe(1);
    act(() => tick(400));
    expect(result.current.positions.get('a')?.x).toBe(100);
    expect(listeners.size).toBe(0);

    rerender({ t: target(0) });
    expect(listeners.size).toBe(1);
    unmount();
    expect(listeners.size).toBe(0);
  });
});
