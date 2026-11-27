/**
 * Form building blocks: a labelled field (hint + error with `aria-describedby`),
 * a text input and a numeric stepper. Errors carry an icon, never color alone.
 */
import { CircleAlert, Minus, Plus } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { forwardRef, useId, type InputHTMLAttributes, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '../cx';
import { quick, reduced as reducedPreset } from '../motion';
import { useMotionPreference } from '../useMotionPreference';

export interface FieldProps {
  label: ReactNode;
  hint?: ReactNode;
  error?: string | null | undefined;
  /** Render prop receives the ids to wire the control. */
  children: (ids: { id: string; describedBy: string | undefined; invalid: boolean }) => ReactNode;
  className?: string;
  aside?: ReactNode;
}

export function Field({ label, hint, error, children, className, aside }: FieldProps) {
  const { reduced } = useMotionPreference();
  const id = useId();
  const hintId = `${id}-hint`;
  const errorId = `${id}-error`;
  const describedBy = [hint ? hintId : null, error ? errorId : null].filter(Boolean).join(' ') || undefined;
  return (
    <div className={cx('flex min-w-0 flex-col gap-1.5', className)}>
      <div className="flex items-baseline justify-between gap-2">
        <label htmlFor={id} className="text-xs font-medium text-fg-2">
          {label}
        </label>
        {aside}
      </div>
      {children({ id, describedBy, invalid: Boolean(error) })}
      <AnimatePresence initial={false} mode="wait">
        {error ? (
          <motion.p
            key="error"
            id={errorId}
            initial={{ opacity: 0, y: reduced ? 0 : -2 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : quick}
            className="flex items-center gap-1.5 text-xs text-err"
          >
            <CircleAlert size={12} aria-hidden />
            {error}
          </motion.p>
        ) : hint ? (
          <motion.p key="hint" id={hintId} className="text-xs leading-relaxed text-fg-3" initial={false}>
            {hint}
          </motion.p>
        ) : null}
      </AnimatePresence>
    </div>
  );
}

export const INPUT_CLASS =
  'h-8 w-full min-w-0 rounded-sm border border-border-2 bg-bg-0/60 px-2.5 text-sm text-fg-1 outline-none transition-[border-color,box-shadow] duration-150 placeholder:text-fg-3 hover:border-fg-3/60 focus-visible:border-info focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-info/30 aria-[invalid=true]:border-err/70 disabled:opacity-50';

export interface TextInputProps extends InputHTMLAttributes<HTMLInputElement> {
  mono?: boolean;
  leading?: ReactNode;
}

export const TextInput = forwardRef<HTMLInputElement, TextInputProps>(function TextInput({ className, mono, leading, ...rest }, ref) {
  if (leading) {
    return (
      <div className={cx('relative', className)}>
        <span className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-fg-3 [&_svg]:block">{leading}</span>
        <input ref={ref} className={cx(INPUT_CLASS, 'pl-8', mono && 'num')} {...rest} />
      </div>
    );
  }
  return <input ref={ref} className={cx(INPUT_CLASS, mono && 'num', className)} {...rest} />;
});

export interface NumberFieldProps {
  id?: string;
  value: number;
  onChange: (value: number) => void;
  min?: number;
  max?: number;
  step?: number;
  suffix?: ReactNode;
  label: string;
  describedBy?: string | undefined;
  invalid?: boolean;
  disabled?: boolean;
  className?: string;
}

/** Integer stepper: − [ 7 ] + with a unit suffix. */
export function NumberField({ id, value, onChange, min = 0, max = Number.MAX_SAFE_INTEGER, step = 1, suffix, label, describedBy, invalid, disabled, className }: NumberFieldProps) {
  const { t } = useTranslation();
  const clamp = (v: number) => Math.min(max, Math.max(min, v));
  return (
    <div
      className={cx(
        'inline-flex h-8 items-center rounded-sm border border-border-2 bg-bg-0/60 focus-within:border-info focus-within:ring-2 focus-within:ring-info/30',
        invalid && 'border-err/70',
        disabled && 'opacity-50',
        className,
      )}
    >
      <button
        type="button"
        aria-label={`${t('common.decrease')} ${label}`}
        disabled={disabled || value <= min}
        onClick={() => onChange(clamp(value - step))}
        className="grid h-full w-7 place-items-center text-fg-3 hover:text-fg-1 disabled:opacity-30"
      >
        <Minus size={13} aria-hidden />
      </button>
      <input
        id={id}
        type="number"
        inputMode="numeric"
        aria-label={label}
        aria-describedby={describedBy}
        aria-invalid={invalid || undefined}
        disabled={disabled}
        value={Number.isFinite(value) ? value : ''}
        min={min}
        max={max}
        step={step}
        onChange={(e) => {
          const v = e.target.valueAsNumber;
          if (Number.isFinite(v)) onChange(clamp(Math.round(v)));
        }}
        className="num h-full w-12 [appearance:textfield] bg-transparent text-center text-sm text-fg-1 outline-none [&::-webkit-inner-spin-button]:appearance-none [&::-webkit-outer-spin-button]:appearance-none"
      />
      {suffix && <span className="pr-1 text-xs text-fg-3">{suffix}</span>}
      <button
        type="button"
        aria-label={`${t('common.increase')} ${label}`}
        disabled={disabled || value >= max}
        onClick={() => onChange(clamp(value + step))}
        className="grid h-full w-7 place-items-center text-fg-3 hover:text-fg-1 disabled:opacity-30"
      >
        <Plus size={13} aria-hidden />
      </button>
    </div>
  );
}
