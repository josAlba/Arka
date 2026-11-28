/** Checkbox with an indeterminate state (hierarchical selections). The check draws in (`draw`). */
import { motion } from 'motion/react';
import type { MouseEvent } from 'react';
import { cx } from '../cx';
import { instant, reduced as reducedPreset } from '../motion';
import { useMotionPreference } from '../useMotionPreference';

export type CheckState = boolean | 'mixed';

export interface CheckboxProps {
  checked: CheckState;
  onChange: (checked: boolean) => void;
  label: string;
  disabled?: boolean;
  className?: string;
  id?: string;
}

export function Checkbox({ checked, onChange, label, disabled, className, id }: CheckboxProps) {
  const { reduced } = useMotionPreference();
  const on = checked !== false;
  return (
    <button
      id={id}
      type="button"
      role="checkbox"
      aria-checked={checked === 'mixed' ? 'mixed' : checked}
      aria-label={label}
      disabled={disabled}
      onClick={(e: MouseEvent) => {
        e.stopPropagation();
        onChange(checked !== true);
      }}
      className={cx(
        'grid size-4 shrink-0 place-items-center rounded-[5px] border transition-colors duration-150 disabled:opacity-40',
        on ? 'border-accent bg-accent text-accent-fg' : 'border-border-2 bg-bg-0/60 hover:border-fg-3',
        className,
      )}
    >
      <svg viewBox="0 0 16 16" className="size-3" aria-hidden>
        {checked === 'mixed' ? (
          <motion.path key="mixed" d="M4 8h8" stroke="currentColor" strokeWidth={2.2} strokeLinecap="round" initial={false} />
        ) : (
          <motion.path
            key="check"
            d="M3.5 8.5l3 3 6-7"
            fill="none"
            stroke="currentColor"
            strokeWidth={2.2}
            strokeLinecap="round"
            strokeLinejoin="round"
            initial={false}
            animate={{ pathLength: checked ? 1 : 0, opacity: checked ? 1 : 0 }}
            transition={reduced ? reducedPreset : instant}
          />
        )}
      </svg>
    </button>
  );
}
