import { motion, type HTMLMotionProps } from 'motion/react';
import { forwardRef, type ReactNode } from 'react';
import { cx } from '../cx';
import { instant } from '../motion';
import { useMotionPreference } from '../useMotionPreference';

type Variant = 'primary' | 'secondary' | 'ghost' | 'danger' | 'dangerSolid';
type Size = 'sm' | 'md';

export interface ButtonProps extends Omit<HTMLMotionProps<'button'>, 'children'> {
  variant?: Variant;
  size?: Size;
  icon?: ReactNode;
  /** Icon-only square button. */
  square?: boolean;
  children?: ReactNode;
}

const VARIANTS: Record<Variant, string> = {
  primary: 'action-fill bg-accent text-accent-fg hover:brightness-105 font-semibold',
  secondary: 'bg-raised text-fg-1 border border-border-2 hover:bg-hover',
  ghost: 'text-fg-2 hover:text-fg-1 hover:bg-hover',
  danger: 'text-err border border-border-2 hover:bg-tint-err',
  dangerSolid: 'bg-err text-accent-fg font-semibold hover:brightness-110',
};

const SIZES: Record<Size, string> = {
  sm: 'h-7 px-2.5 text-xs gap-1.5 rounded-sm',
  md: 'h-8 px-3 text-sm gap-2 rounded-sm',
};

const SQUARE: Record<Size, string> = {
  sm: 'size-7 text-xs rounded-sm',
  md: 'size-8 text-sm rounded-sm',
};

export const Button = forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { variant = 'secondary', size = 'md', icon, square = false, children, className, disabled, ...rest },
  ref,
) {
  const { reduced } = useMotionPreference();
  const interactive = !disabled && !reduced;
  return (
    <motion.button
      ref={ref}
      type="button"
      whileHover={interactive && variant === 'primary' ? { y: -1 } : undefined}
      whileTap={interactive ? { scale: 0.97, y: 0 } : undefined}
      transition={instant}
      disabled={disabled}
      className={cx(
        'inline-flex items-center justify-center whitespace-nowrap font-medium transition-[background-color,color,filter] select-none [&_svg]:shrink-0',
        'disabled:opacity-45 disabled:pointer-events-none',
        VARIANTS[variant],
        square ? SQUARE[size] : SIZES[size],
        className,
      )}
      {...rest}
    >
      {icon}
      {children}
    </motion.button>
  );
});
