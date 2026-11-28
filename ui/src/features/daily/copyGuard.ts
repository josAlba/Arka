/**
 * "Copiar ahora" with run conditions (SDD §10.13): `guardRunNow` checks the conditions of a
 * task and either runs the copy or asks through `<CopyNowGuard />` (mounted at the root).
 */
import { create } from 'zustand';
import type { UnmetCondition } from '@/lib/contracts-daily';
import { getBackend } from '@/lib/ipc';

interface Pending {
  name: string;
  reason: UnmetCondition;
  run: () => void;
}

export const useCopyGuard = create<{ pending: Pending | null }>()(() => ({ pending: null }));

/** Runs `run` at once if the conditions of `planId` hold (or cannot be checked); asks otherwise. */
export async function guardRunNow(planId: string, name: string, run: () => void): Promise<void> {
  try {
    const check = await getBackend().checkRunConditions(planId);
    if (check.met || !check.unmet) {
      run();
      return;
    }
    useCopyGuard.setState({ pending: { name, reason: check.unmet, run } });
  } catch {
    // The check is advisory: the copy goes on and its own errors are shown.
    run();
  }
}

