import { useEffect, useState } from 'react';

/** `true` once `active` has held for `ms` (a pending action that takes longer than usual). */
export function useDelayedFlag(active: boolean, ms: number): boolean {
  const [late, setLate] = useState(false);
  useEffect(() => {
    if (!active) return;
    const timer = setTimeout(() => setLate(true), ms);
    return () => {
      clearTimeout(timer);
      setLate(false);
    };
  }, [active, ms]);
  return active && late;
}
