/** A value that only changes once it rests for `ms` (the quota preview asks per pause, not per pixel). */
import { useEffect, useState } from 'react';

/** The preview of the maximum space asks once the slider rests. */
export const QUOTA_DEBOUNCE_MS = 250;

export function useDebounced<T>(value: T, ms: number): T {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setSettled(value), ms);
    return () => clearTimeout(timer);
  }, [value, ms]);
  return settled;
}
