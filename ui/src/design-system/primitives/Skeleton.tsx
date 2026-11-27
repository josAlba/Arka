import { cx } from '../cx';

/** Loading placeholder with the shimmer loop (paused with reduced motion). */
export function Skeleton({ className }: { className?: string }) {
  return (
    <div className={cx('relative overflow-hidden rounded-sm bg-hover', className)} aria-hidden>
      <div className="loop-shimmer absolute inset-0 bg-gradient-to-r from-transparent via-[var(--surface-hover)] to-transparent" />
    </div>
  );
}
