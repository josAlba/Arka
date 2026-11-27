/** The line Mac → destination (SDD §14.3 "Destinos"): its default inputs and effective state. */
import type { LineState } from '@/lib/contracts';

/** "Normal" tier (SDD §14.3): the default base width of a Mac → destination line. */
export const DELIVERY_STROKE_PX = 2.25;
/** "Normal" particle density. */
export const DELIVERY_DENSITY = 1;
/** A delivery carries ~one version at a time: the size that sets the spawn rate. */
export const DELIVERY_SIZE_BYTES = 0.5e9;

/** The effective state: delivering right now wins over the read model. */
export function deliveryState(state: LineState, delivering: boolean): LineState {
  if (delivering && state !== 'disabled') return 'copying';
  return state;
}

