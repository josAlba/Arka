import { describe, expect, it } from 'vitest';
import type { PlanRunPointDto } from '@/lib/contracts-stats';
import { durationBars, longest, outcomeOf, phaseStack, sizePoints } from './planSeries';

const T0 = Date.UTC(2026, 10, 1, 3, 15);
const HOUR = 3_600_000;

function run(i: number, outcome: string, extra: Partial<PlanRunPointDto> = {}): PlanRunPointDto {
  return {
    runId: `r${i}`,
    finishedAt: new Date(T0 + i * 24 * HOUR).toISOString(),
    outcome,
    trigger: 'scheduled',
    durationMs: 60_000 * (i + 1),
    phases: [],
    warnings: 0,
    ...extra,
  };
}

describe('sizePoints', () => {
  it('keeps the successful runs with sizes, oldest first', () => {
    const runs = [
      run(2, 'succeeded', { originalBytes: 300, storedBytes: 30 }),
      run(0, 'succeeded', { originalBytes: 100, storedBytes: 10 }),
      run(1, 'failed'),
      run(3, 'succeeded'), // no version
    ];
    expect(sizePoints({ runs })).toEqual([
      { runId: 'r0', t: T0, original: 100, stored: 10 },
      { runId: 'r2', t: T0 + 48 * HOUR, original: 300, stored: 30 },
    ]);
  });
});

describe('durationBars', () => {
  it('gives every run a bar with its outcome', () => {
    const bars = durationBars({ runs: [run(1, 'failed'), run(0, 'succeeded'), run(2, 'cancelled'), run(3, 'weird')] });
    expect(bars.map((b) => [b.runId, b.outcome])).toEqual([
      ['r0', 'succeeded'],
      ['r1', 'failed'],
      ['r2', 'cancelled'],
      ['r3', 'other'],
    ]);
    expect(longest(bars)?.runId).toBe('r3');
    expect(longest([])).toBeUndefined();
  });

  it('knows the outcomes', () => {
    expect(outcomeOf('succeeded')).toBe('succeeded');
    expect(outcomeOf('retrying')).toBe('other');
  });
});

describe('phaseStack', () => {
  it('orders the phases like the pipeline and adds up to the whole bar', () => {
    const stack = phaseStack([
      { phase: 'verifying', ms: 100 },
      { phase: 'extracting', ms: 600 },
      { phase: 'cleanup', ms: 0 },
      { phase: 'mystery', ms: 100 },
      { phase: 'preparing', ms: 200 },
    ]);
    expect(stack.map((s) => s.phase)).toEqual(['preparing', 'extracting', 'verifying', 'mystery']);
    expect(stack.reduce((sum, s) => sum + s.fraction, 0)).toBeCloseTo(1, 10);
    expect(stack[1]).toMatchObject({ start: 0.2, fraction: 0.6 });
  });

  it('is empty without time', () => {
    expect(phaseStack([{ phase: 'preparing', ms: 0 }])).toEqual([]);
  });
});
