import { motion, useSpring, useTransform } from 'motion/react';
import { useEffect } from 'react';
import { countUp } from '../motion';
import { useMotionPreference } from '../useMotionPreference';

export interface CountUpProps {
  value: number;
  format: (n: number) => string;
  /** Start from 0 on mount (first paint of KPIs). */
  fromZero?: boolean;
  className?: string;
}

/** Live number that springs to its new value (SDD §14.6 "count-up"). */
export function CountUp({ value, format, fromZero = false, className }: CountUpProps) {
  const { reduced } = useMotionPreference();
  const spring = useSpring(fromZero && !reduced ? 0 : value, countUp);
  const text = useTransform(spring, format);

  useEffect(() => {
    if (reduced) spring.jump(value);
    else spring.set(value);
  }, [value, reduced, spring]);

  return <motion.span className={className}>{text}</motion.span>;
}
