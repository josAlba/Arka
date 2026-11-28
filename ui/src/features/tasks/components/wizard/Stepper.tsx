/** Left rail of the wizard: the 6 steps with their state and a progress line that fills. */
import { Check, Lock } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { STEPS, type StepId } from '../../model/draft';

export interface StepperProps {
  current: StepId;
  /** Steps whose data is valid. */
  done: ReadonlySet<StepId>;
  /** Steps the user can jump to. */
  reachable: ReadonlySet<StepId>;
  locked: ReadonlySet<StepId>;
  onSelect: (step: StepId) => void;
}

export function Stepper({ current, done, reachable, locked, onSelect }: StepperProps) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const index = STEPS.indexOf(current);
  return (
    <nav aria-label={t('tasks.wizard.stepsLabel')} className="relative">
      {/* Progress line behind the step dots. */}
      <span aria-hidden className="absolute top-4 bottom-4 left-[15px] w-px bg-border-2" />
      <motion.span
        aria-hidden
        className="absolute top-4 left-[15px] w-px origin-top bg-accent"
        style={{ height: `calc(100% - 32px)` }}
        initial={false}
        animate={{ scaleY: index / (STEPS.length - 1) }}
        transition={reduced ? reducedPreset : spring.soft}
      />
      <ol className="relative flex flex-col gap-1">
        {STEPS.map((step, i) => {
          const active = step === current;
          const isDone = done.has(step) && i < index;
          const can = reachable.has(step);
          return (
            <li key={step}>
              <button
                type="button"
                onClick={() => can && onSelect(step)}
                disabled={!can}
                aria-current={active ? 'step' : undefined}
                className={cx(
                  'group flex w-full items-center gap-3 rounded-md py-2 pr-2 text-left transition-colors duration-150',
                  can && !active && 'hover:bg-hover',
                  !can && 'cursor-default',
                )}
              >
                <span
                  className={cx(
                    'relative z-10 grid size-[31px] shrink-0 place-items-center rounded-full border text-xs font-semibold transition-colors duration-200',
                    active
                      ? 'border-accent bg-accent text-accent-fg'
                      : isDone
                        ? 'border-accent/60 bg-bg-1 text-ok'
                        : 'border-border-2 bg-bg-1 text-fg-3',
                  )}
                >
                  {locked.has(step) && !active ? (
                    <Lock size={12} aria-hidden />
                  ) : isDone && !active ? (
                    <Check size={14} strokeWidth={2.6} aria-hidden />
                  ) : (
                    <span className="num">{i + 1}</span>
                  )}
                </span>
                <span className="flex min-w-0 flex-col">
                  <span className={cx('text-sm font-medium', active ? 'text-fg-1' : can ? 'text-fg-2' : 'text-fg-3')}>
                    {t(`tasks.wizard.steps.${step}`)}
                  </span>
                  <span className="truncate text-xs text-fg-3">{t(`tasks.wizard.stepHints.${step}`)}</span>
                </span>
              </button>
            </li>
          );
        })}
      </ol>
    </nav>
  );
}
