/** Rough duration of a restore for the summary ("unos 2 min"). Pure. */

/** Rough restore speed (dump replay / file writes). */
const BPS = 35e6;
/** Rough duration of a safety backup when its size is unknown. */
const SAFETY_MS = 40_000;
/** Connecting, verifying and cleaning up. */
const OVERHEAD_MS = 4_000;

export function estimateMs(bytes: number, safety: boolean): number {
  return Math.round((bytes / BPS) * 1000) + (safety ? SAFETY_MS : 0) + OVERHEAD_MS;
}
