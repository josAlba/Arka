import type { ReactNode } from 'react';
import { cx } from '../cx';
import { TONE_COLOR, TONE_TINT, type Tone } from '../tone';

export interface BadgeProps {
  tone?: Tone;
  icon?: ReactNode;
  children: ReactNode;
  className?: string;
}

/** Status pill: color is never alone, it always carries an icon and text. */
export function Badge({ tone = 'neutral', icon, children, className }: BadgeProps) {
  return (
    <span
      className={cx('inline-flex h-6 items-center gap-1.5 rounded-full px-2.5 text-xs font-medium', className)}
      style={{ color: TONE_COLOR[tone], background: TONE_TINT[tone] }}
    >
      {icon}
      {children}
    </span>
  );
}
