/**
 * Left rail of the server wizard: the server, the access being configured with its own steps
 * (nested under it) and the end. Same look as the task wizard's stepper, with a progress line.
 */
import { Check } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { StepId } from './model/flow';

export interface RailItem {
  id: StepId;
  label: string;
  hint?: string;
  /** A step of the current access (drawn nested). */
  nested: boolean;
}

export interface WizardRailProps {
  items: RailItem[];
  current: StepId;
  /** Steps whose data is valid. */
  done: ReadonlySet<StepId>;
  reachable: ReadonlySet<StepId>;
  onSelect: (step: StepId) => void;
}

export function WizardRail({ items, current, done, reachable, onSelect }: WizardRailProps) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const index = Math.max(0, items.findIndex((i) => i.id === current));
  return (
    <nav aria-label={t('serverWizard.stepsLabel')} className="relative">
      <span aria-hidden className="absolute top-4 bottom-4 left-[15px] w-px bg-border-2" />
      <motion.span
        aria-hidden
        className="absolute top-4 left-[15px] w-px origin-top bg-accent"
        style={{ height: 'calc(100% - 32px)' }}
        initial={false}
        animate={{ scaleY: items.length > 1 ? index / (items.length - 1) : 0 }}
        transition={reduced ? reducedPreset : spring.soft}
      />
      <ol className="relative flex flex-col gap-0.5">
        {items.map((item, i) => {
          const active = item.id === current;
          const isDone = done.has(item.id) && i < index;
          const can = reachable.has(item.id) && !active;
          return (
            <motion.li
              key={item.id}
              layout={reduced ? false : 'position'}
              initial={reduced ? { opacity: 0 } : { opacity: 0, x: -6 }}
              animate={{ opacity: 1, x: 0 }}
              transition={reduced ? reducedPreset : spring.soft}
            >
              <button
                type="button"
                onClick={() => can && onSelect(item.id)}
                disabled={!can && !active}
                aria-current={active ? 'step' : undefined}
                className={cx(
                  'group flex w-full items-center gap-3 rounded-md py-1.5 pr-2 text-left transition-colors duration-150',
                  can && 'hover:bg-hover',
                  !can && 'cursor-default',
                )}
              >
                <span className={cx('relative z-10 grid shrink-0 place-items-center', item.nested ? 'w-[31px]' : '')}>
                  <span
                    className={cx(
                      'grid place-items-center rounded-full border font-semibold transition-colors duration-200',
                      item.nested ? 'size-[21px] text-[10px]' : 'size-[31px] text-xs',
                      active ? 'border-accent bg-accent text-accent-fg' : isDone ? 'border-accent/60 bg-bg-1 text-ok' : 'border-border-2 bg-bg-1 text-fg-3',
                    )}
                  >
                    {isDone && !active ? <Check size={item.nested ? 11 : 14} strokeWidth={2.6} aria-hidden /> : <span className="num">{i + 1}</span>}
                  </span>
                </span>
                <span className="flex min-w-0 flex-col">
                  <span className={cx(item.nested ? 'text-xs' : 'text-sm', 'font-medium', active ? 'text-fg-1' : can ? 'text-fg-2' : 'text-fg-3')}>{item.label}</span>
                  {item.hint && <span className="truncate text-xs text-fg-3">{item.hint}</span>}
                </span>
              </button>
            </motion.li>
          );
        })}
      </ol>
    </nav>
  );
}
