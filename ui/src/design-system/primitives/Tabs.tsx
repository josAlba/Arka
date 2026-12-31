/** Tabs with a sliding underline indicator (shared layout, `spring.snappy`). */
import { motion } from 'motion/react';
import { useId, type KeyboardEvent, type ReactNode } from 'react';
import { cx } from '../cx';
import { reduced as reducedPreset, spring } from '../motion';
import { useMotionPreference } from '../useMotionPreference';

export interface TabItem<T extends string> {
  value: T;
  label: ReactNode;
  icon?: ReactNode;
  badge?: ReactNode;
}

export interface TabsProps<T extends string> {
  value: T;
  onChange: (value: T) => void;
  items: readonly TabItem<T>[];
  label: string;
  /** id prefix to link `aria-controls` with the panels (`${idPrefix}-${value}`). */
  idPrefix: string;
  className?: string;
}

export function Tabs<T extends string>({ value, onChange, items, label, idPrefix, className }: TabsProps<T>) {
  const { reduced } = useMotionPreference();
  const id = useId();
  const onKey = (e: KeyboardEvent) => {
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
    e.preventDefault();
    const i = items.findIndex((x) => x.value === value);
    const next = items[(i + (e.key === 'ArrowLeft' ? -1 : 1) + items.length) % items.length];
    if (!next) return;
    onChange(next.value);
    (e.currentTarget as HTMLElement).querySelector<HTMLButtonElement>(`#${CSS.escape(`${idPrefix}-tab-${next.value}`)}`)?.focus();
  };
  return (
    <div role="tablist" aria-label={label} onKeyDown={onKey} className={cx('relative flex items-center gap-1', className)}>
      {items.map((item) => {
        const active = item.value === value;
        return (
          <button
            key={item.value}
            id={`${idPrefix}-tab-${item.value}`}
            type="button"
            role="tab"
            aria-selected={active}
            aria-controls={`${idPrefix}-${item.value}`}
            tabIndex={active ? 0 : -1}
            onClick={() => onChange(item.value)}
            className={cx(
              'relative flex h-10 items-center gap-2 px-3 text-md font-medium transition-colors',
              active ? 'text-fg-1 bg-hover rounded-sm' : 'text-fg-3 hover:text-fg-1',
            )}
          >
            {item.icon}
            {item.label}
            {item.badge}
            {active && (
              <motion.span
                layoutId={`tabs-${id}`}
                className="absolute right-2 -bottom-px left-2 h-[2px] rounded-full transfer-fill"
                transition={reduced ? reducedPreset : spring.snappy}
              />
            )}
          </button>
        );
      })}
    </div>
  );
}
