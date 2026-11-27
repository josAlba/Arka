import { useViewportStore } from '@xyflow/react';

/** Below this zoom the cards switch to a legible low-detail rendering (semantic zoom). */
export const LOW_DETAIL_ZOOM = 0.42;

/** Re-renders only when the threshold is crossed, not on every zoom step. */
export function useLowDetail(): boolean {
  return useViewportStore((s) => s.transform[2] < LOW_DETAIL_ZOOM);
}
