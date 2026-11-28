import { beforeEach, describe, expect, it } from 'vitest';
import { resetRestoreLive, restoreFraction, restoreProgressOfPlans, useRestoreLive } from './restore-live';

beforeEach(() => resetRestoreLive());

const sample = { restoreId: 'r', itemId: 'i', serverId: 's', planId: 'p', phase: 'restoring' as const, bytesDone: 50, bytesTotal: 200, itemsDone: 0, throughputBps: 1 };

describe('restore live store', () => {
  it('tracks jobs, items and progress, then signals the servers that finished', () => {
    const live = useRestoreLive.getState();
    live.applyState({ restoreId: 'r', state: 'running' });
    live.applyProgress([sample]);
    expect(useRestoreLive.getState().jobs.r?.items.i).toMatchObject({ state: 'running', phase: 'restoring', planId: 'p' });
    expect(restoreFraction(sample)).toBe(0.25);
    expect(restoreProgressOfPlans(useRestoreLive.getState().progressByItem, ['p'])?.itemId).toBe('i');
    live.applyState({ restoreId: 'r', state: 'running', itemId: 'i', itemState: 'succeeded', serverId: 's' });
    live.applyState({ restoreId: 'r', state: 'succeeded' });
    const s = useRestoreLive.getState();
    expect(s.jobs.r).toBeUndefined();
    expect(s.progressByItem).toEqual({});
    expect(s.lastFinished).toMatchObject({ restoreId: 'r', serverIds: ['s'], state: 'succeeded' });
    // A late sample does not bring the finished job back.
    live.applyProgress([sample]);
    expect(useRestoreLive.getState().jobs.r).toBeUndefined();
  });

  it('marks a job as cancelling', () => {
    useRestoreLive.getState().applyState({ restoreId: 'r', state: 'running' });
    useRestoreLive.getState().markCancelling('r');
    expect(useRestoreLive.getState().jobs.r?.cancelling).toBe(true);
  });
});
