/**
 * Segmented control (radio group) with a sliding indicator (`spring.snappy`,
 * shared layout). Arrow keys move the selection.
 */
import { motion } from 'motion/react';
import { useId, type KeyboardEvent, type ReactNode } from 'react';
import { cx } from '../cx';
import { reduced as reducedPreset, spring } from '../motion';
import { useMotionPreference } from '../useMotionPreference';

export interface SegmentedOption<T extends string> {
  value: T;
  label: ReactNode;
  icon?: ReactNode;
  disabled?: boolean;
  /** Accessible name when the label is only an icon. */
  ariaLabel?: string;
}

export interface SegmentedProps<T extends string> {
  value: T;
  onChange: (value: T) => void;
  options: readonly SegmentedOption<T>[];
  label: string;
  size?: 'sm' | 'md';
  className?: string;
  stretch?: boolean;
}

export function Segmented<T extends string>({ value, onChange, options, label, size = 'md', className, stretch }: SegmentedProps<T>) {
  const { reduced } = useMotionPreference();
  const id = useId();
  const enabled = options.filter((o) => !o.disabled);
  const onKey = (e: KeyboardEvent) => {
    if (!['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(e.key)) return;
    e.preventDefault();
    const i = enabled.findIndex((o) => o.value === value);
    const delta = e.key === 'ArrowLeft' || e.key === 'ArrowUp' ? -1 : 1;
    const next = enabled[(i + delta + enabled.length) % enabled.length];
    if (next) {
      onChange(next.value);
      const el = (e.currentTarget as HTMLElement).querySelector<HTMLButtonElement>(`[data-value="${next.value}"]`);
      el?.focus();
    }
  };
  return (
    <div
      role="radiogroup"
      aria-label={label}
      onKeyDown={onKey}
      className={cx(
        'relative inline-flex items-center gap-0.5 rounded-sm border border-border-1 bg-bg-0/50 p-0.5',
        stretch && 'flex w-full',
        className,
      )}
    >
      {options.map((o) => {
        const active = o.value === value;
        return (
          <button
            key={o.value}
            type="button"
            role="radio"
            aria-checked={active}
            aria-label={o.ariaLabel}
            data-value={o.value}
            tabIndex={active ? 0 : -1}
            disabled={o.disabled}
            onClick={() => onChange(o.value)}
            className={cx(
              'relative inline-flex items-center justify-center gap-1.5 rounded-[6px] font-medium whitespace-nowrap transition-colors duration-150 disabled:opacity-40',
              size === 'sm' ? 'h-6 px-2.5 text-xs' : 'h-7 px-3 text-sm',
              stretch && 'flex-1',
              active ? 'text-fg-1' : 'text-fg-3 hover:text-fg-1',
            )}
          >
            {active && (
              <motion.span
                layoutId={`seg-${id}`}
                className="absolute inset-0 rounded-[6px] border border-border-2 bg-raised shadow-node"
                transition={reduced ? reducedPreset : spring.snappy}
              />
            )}
            <span className="relative inline-flex items-center gap-1.5 [&_svg]:shrink-0">
              {o.icon}
              {o.label}
            </span>
          </button>
        );
      })}
    </div>
  );
}
