import { cx } from '../cx';

export interface VersionBarProps {
  kept: number;
  max?: number;
  label: string;
  className?: string;
}

const MAX_SEGMENTS = 14;

/** "▮▮▮▮▮▮▯ 6/7" — versions kept against the retention cap. */
export function VersionBar({ kept, max, label, className }: VersionBarProps) {
  const total = Math.max(1, Math.min(MAX_SEGMENTS, max ?? kept));
  const filled = max ? Math.round((Math.min(kept, max) / max) * total) : total;
  const full = max !== undefined && kept >= max;
  return (
    <div className={cx('flex items-center gap-2', className)} role="img" aria-label={label}>
      <div className="flex items-center gap-[2px]" aria-hidden>
        {Array.from({ length: total }, (_, i) => (
          <span
            key={i}
            className="h-2.5 w-[5px] rounded-[1.5px]"
            style={{
              background: i < filled ? (full ? 'var(--fg-2)' : 'var(--fg-3)') : 'transparent',
              boxShadow: i < filled ? undefined : 'inset 0 0 0 1px var(--border-2)',
            }}
          />
        ))}
      </div>
      <span className="num text-xs text-fg-3">
        {kept}
        {max !== undefined && <span className="text-fg-3/70">/{max}</span>}
      </span>
    </div>
  );
}
