import { cx } from '../cx';

/**
 * Progress bar without a known end (Preparing): a segment sweeps the track with the
 * `ambient` timing. Reduced motion: a still, faded track (no loop). Paused while hidden.
 */
export function IndeterminateBar({ label, className, tone = 'bg-ok' }: { label: string; className?: string; tone?: string }) {
  return (
    <span className={cx('relative block h-1.5 overflow-hidden rounded-full bg-hover', className)} role="progressbar" aria-label={label} aria-busy="true">
      <span className={cx('loop-indeterminate absolute inset-y-0 left-0 block w-2/5 rounded-full', tone)} aria-hidden />
    </span>
  );
}
