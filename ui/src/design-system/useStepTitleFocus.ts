import { useEffect, useRef } from 'react';

/**
 * Focus a wizard step's title when it appears, so keyboard and screen-reader users start on the
 * new step instead of the footer of the previous one. The element needs `tabIndex={-1}`.
 */
export function useStepTitleFocus<T extends HTMLElement = HTMLHeadingElement>() {
  const ref = useRef<T>(null);
  useEffect(() => {
    ref.current?.focus({ preventScroll: true });
  }, []);
  return ref;
}
