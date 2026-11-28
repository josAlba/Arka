/**
 * A usage bar interpolated between samples (`progressSpring`, SDD §14.6); with reduced
 * motion it changes with a short fade. Only `transform` animates.
 */
import { motion, useSpring } from 'motion/react';
import { useEffect } from 'react';
import { progressSpring, reduced as reducedPreset } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { Tone } from '../model/status';
import { TONE_STROKE } from '../model/status';

export function MetricBar({ fraction, tone, label }: { fraction: number; tone: Tone; label: string }) {
  const { reduced } = useMotionPreference();
  const clamped = Math.max(0, Math.min(1, fraction));
  const spring = useSpring(clamped, progressSpring);
  useEffect(() => {
    if (reduced) spring.jump(clamped);
    else spring.set(clamped);
  }, [clamped, reduced, spring]);
  return (
    <div
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(clamped * 100)}
      className="h-1.5 w-full overflow-hidden rounded-full bg-hover"
    >
      <motion.div
        className="h-full w-full origin-left rounded-full"
        style={{ scaleX: spring, background: TONE_STROKE[tone] }}
        transition={reduced ? reducedPreset : undefined}
      />
    </div>
  );
}
