/** The deferred scheduled copy of a task, if any (SDD §10.13). */
import { useDeferredRuns } from '@/lib/ipc-daily';

export function useDeferred(planId: string) {
  return useDeferredRuns().data?.find((d) => d.planId === planId);
}
