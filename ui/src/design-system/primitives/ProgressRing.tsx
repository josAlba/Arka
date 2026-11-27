import { motion, useSpring } from 'motion/react';
import { useEffect, type ReactNode } from 'react';
import { progressSpring } from '../motion';
import { useMotionPreference } from '../useMotionPreference';

export interface ProgressRingProps {
  /** 0..1 */
  value: number;
  size: number;
  stroke?: number;
  color?: string;
  trackColor?: string;
  children?: ReactNode;
  label?: string;
}

/** Ring interpolated between 10 Hz samples with a spring (never the raw value). */
export function ProgressRing({
  value,
  size,
  stroke = 2.5,
  color = 'var(--line-active)',
  trackColor = 'var(--ring-track)',
  children,
  label,
}: ProgressRingProps) {
  const { reduced } = useMotionPreference();
  const progress = useSpring(value, progressSpring);

  useEffect(() => {
    if (reduced) progress.jump(value);
    else progress.set(value);
  }, [value, reduced, progress]);

  const r = (size - stroke) / 2;
  return (
    <div
      className="relative grid shrink-0 place-items-center"
      style={{ width: size, height: size }}
      role={label ? 'progressbar' : undefined}
      aria-label={label}
      aria-valuemin={label ? 0 : undefined}
      aria-valuemax={label ? 100 : undefined}
      aria-valuenow={label ? Math.round(value * 100) : undefined}
    >
      <svg width={size} height={size} className="absolute inset-0 -rotate-90" aria-hidden>
        <circle cx={size / 2} cy={size / 2} r={r} fill="none" stroke={trackColor} strokeWidth={stroke} />
        <motion.circle
          cx={size / 2}
          cy={size / 2}
          r={r}
          fill="none"
          stroke={color}
          strokeWidth={stroke}
          strokeLinecap="round"
          style={{ pathLength: progress, opacity: value > 0 ? 1 : 0 }}
        />
      </svg>
      {children}
    </div>
  );
}
