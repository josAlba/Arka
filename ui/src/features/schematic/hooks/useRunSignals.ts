import { useEffect, useState } from 'react';
import { useLiveStore, type RunSignal } from '@/lib/live-store';

type LiveState = ReturnType<typeof useLiveStore.getState>;

/**
 * The signal's sequence number for `durationMs` after a matching run signal
 * (celebrate on success, alarm on failure), otherwise null. Signals older than
 * the component are ignored so remounts do not replay them.
 */
function useSignal(select: (s: LiveState) => RunSignal | null, match: (s: RunSignal) => boolean, durationMs: number): number | null {
  const signal = useLiveStore(select);
  const [mountedAt] = useState(() => Date.now());
  const [expired, setExpired] = useState<number | null>(null);
  const matched = signal !== null && signal.at >= mountedAt && match(signal);

  useEffect(() => {
    if (!matched || !signal) return;
    const id = setTimeout(() => setExpired(signal.seq), durationMs);
    return () => clearTimeout(id);
  }, [signal, matched, durationMs]);

  return matched && signal && expired !== signal.seq ? signal.seq : null;
}

export function useCelebration(planIds: readonly string[] | null, durationMs = 1600): number | null {
  return useSignal((s) => s.lastSuccess, (sig) => planIds === null || planIds.includes(sig.planId), durationMs);
}

export function useAlarm(planIds: readonly string[], durationMs = 600): number | null {
  return useSignal((s) => s.lastFailure, (sig) => planIds.includes(sig.planId), durationMs);
}
