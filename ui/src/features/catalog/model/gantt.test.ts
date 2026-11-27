import { describe, expect, it } from 'vitest';
import type { RunPhaseDto } from '@/lib/contracts';
import { formatTick, ganttBars, ganttTicks, MIN_BAR } from './gantt';

const T0 = Date.parse('2026-11-26T03:15:00Z');
const phase = (p: RunPhaseDto['phase'], startS: number, durS: number, outcome: RunPhaseDto['outcome'] = 'succeeded'): RunPhaseDto => ({
  phase: p,
  startedAt: new Date(T0 + startS * 1000).toISOString(),
  durationMs: durS * 1000,
  outcome,
});

describe('gantt', () => {
  it('places each phase by start and duration over the run', () => {
    const bars = ganttBars([phase('preparing', 0, 10), phase('extracting', 10, 60), phase('compressing', 70, 30)], new Date(T0).toISOString(), 100_000);
    expect(bars).toHaveLength(8);
    expect(bars[0]).toMatchObject({ phase: 'preparing', offset: 0, width: 0.1 });
    expect(bars[1]?.offset).toBeCloseTo(0.1);
    expect(bars[1]?.width).toBeCloseTo(0.6);
    expect(bars[2]?.offset).toBeCloseTo(0.7);
    expect(bars[3]).toMatchObject({ phase: 'verifying', outcome: 'notReached', width: 0 });
  });

  it('keeps tiny phases visible and marks the failed one', () => {
    const bars = ganttBars([phase('preparing', 0, 0.05), phase('extracting', 1, 99, 'failed')], new Date(T0).toISOString(), 100_000);
    expect(bars[0]?.width).toBe(MIN_BAR);
    expect(bars[1]?.outcome).toBe('failed');
  });

  it('never overflows when the phases outlast the reported total', () => {
    const bars = ganttBars([phase('preparing', 0, 50), phase('extracting', 50, 100)], new Date(T0).toISOString(), 10_000);
    for (const b of bars) expect(b.offset + b.width).toBeLessThanOrEqual(1.0000001);
  });

  it('ticks on round steps', () => {
    expect(ganttTicks(150_000)).toEqual([0, 30_000, 60_000, 90_000, 120_000, 150_000]);
    expect(ganttTicks(9_000).length).toBeLessThanOrEqual(6);
    expect(formatTick(150_000)).toBe('2:30');
    expect(formatTick(3_720_000)).toBe('1:02:00');
  });
});
