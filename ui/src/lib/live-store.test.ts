/** Live state: a late progress sample does not resurrect a finished run. */
import { afterEach, describe, expect, it } from 'vitest';
import { progressFraction, useLiveStore } from './live-store';
import type { RunProgressDto } from './contracts';

const sample: RunProgressDto = { runId: 'run-1', planId: 'plan-1', serverId: 'srv-1', phase: 'cleanup', bytesDone: 10, bytesTotal: 10, itemsDone: 1, throughputBps: 1 };

afterEach(() => useLiveStore.setState({ progressByPlan: {}, cancelling: {} }));

describe('live store', () => {
  it('uses the percentage of the attempt after a revised ZIP estimate', () => {
    expect(progressFraction({ bytesDone: 10, bytesTotal: 10, percent: 99 })).toBe(0.99);
    expect(progressFraction({ bytesDone: 5, bytesTotal: 10 })).toBe(0.5);
  });
  it('ignores a progress sample of a run that already ended', () => {
    const live = useLiveStore.getState();
    live.applyProgress([sample]);
    live.applyRunState({ runId: 'run-1', planId: 'plan-1', serverId: 'srv-1', state: 'succeeded' });
    // The sampler took this one before the run closed; it arrives after `run://state`.
    live.applyProgress([sample]);
    expect(useLiveStore.getState().progressByPlan['plan-1']).toBeUndefined();
  });

  it('a new run of the same task shows up again', () => {
    const live = useLiveStore.getState();
    live.applyProgress([sample]);
    live.applyRunState({ runId: 'run-1', planId: 'plan-1', serverId: 'srv-1', state: 'failed' });
    live.applyProgress([{ ...sample, runId: 'run-2' }]);
    expect(useLiveStore.getState().progressByPlan['plan-1']?.runId).toBe('run-2');
  });
});
