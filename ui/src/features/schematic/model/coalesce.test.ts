import { afterEach, describe, expect, it, vi } from 'vitest';
import { createCoalescer } from './coalesce';

afterEach(() => {
  vi.useRealTimers();
});

describe('createCoalescer', () => {
  it('writes the latest value once per window', () => {
    vi.useFakeTimers();
    const writes: number[] = [];
    const c = createCoalescer<number>(500, (v) => writes.push(v));
    c.push(1);
    c.push(2);
    vi.advanceTimersByTime(499);
    c.push(3);
    expect(writes).toEqual([]);
    expect(c.pending).toBe(true);
    vi.advanceTimersByTime(1);
    expect(writes).toEqual([3]);
    expect(c.pending).toBe(false);
    // A new change opens a new window.
    c.push(4);
    vi.advanceTimersByTime(500);
    expect(writes).toEqual([3, 4]);
    vi.advanceTimersByTime(5_000);
    expect(writes).toEqual([3, 4]);
  });

  it('flush writes now; cancel forgets', () => {
    vi.useFakeTimers();
    const writes: string[] = [];
    const c = createCoalescer<string>(500, (v) => writes.push(v));
    c.flush();
    expect(writes).toEqual([]);
    c.push('a');
    c.flush();
    expect(writes).toEqual(['a']);
    vi.advanceTimersByTime(500);
    expect(writes).toEqual(['a']);
    c.push('b');
    c.cancel();
    vi.advanceTimersByTime(500);
    expect(writes).toEqual(['a']);
  });
});
