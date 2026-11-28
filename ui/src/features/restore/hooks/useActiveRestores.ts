import { useShallow } from 'zustand/react/shallow';
import { useRestoreLive, type LiveRestore } from '@/lib/restore-live';

/** Active restore jobs, oldest first (the dock lists them above the copies). */
export function useActiveRestores(): LiveRestore[] {
  return useRestoreLive(useShallow((s) => Object.values(s.jobs).sort((a, b) => a.seq - b.seq)));
}
