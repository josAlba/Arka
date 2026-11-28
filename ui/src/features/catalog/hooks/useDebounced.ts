import { useEffect, useState } from 'react';

/** The value, once it has been stable for `ms` (search boxes). */
export function useDebounced<T>(value: T, ms = 220): T {
  const [out, setOut] = useState(value);
  useEffect(() => {
    const id = setTimeout(() => setOut(value), ms);
    return () => clearTimeout(id);
  }, [value, ms]);
  return out;
}
