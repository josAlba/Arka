/**
 * The padlock that closes (activating encryption) or opens (unlocking to restore) — SDD §14.3
 * "Seguridad a la vista": the shackle moves in 300 ms; with reduced motion the icon just
 * changes.
 */
import { motion } from 'motion/react';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';

/** `closeIn`: it appears open and closes (the summary of the wizard: "se cierra con un clic"). */
export function LockGlyph({ open, size = 28, flash = false, closeIn = false }: { open: boolean; size?: number; flash?: boolean; closeIn?: boolean }) {
  const { reduced } = useMotionPreference();
  const t = reduced ? reducedPreset : { ...quick, duration: 0.3 };
  return (
    <span className="relative inline-grid place-items-center" data-testid="lock-glyph" data-open={open ? 'true' : 'false'} aria-hidden>
      {flash && !reduced && !open && (
        <motion.span
          className="absolute inset-0 rounded-full bg-[var(--tint-ok)]"
          initial={{ opacity: 0.9, scale: 0.6 }}
          animate={{ opacity: 0, scale: 1.8 }}
          transition={{ ...quick, duration: 0.6, delay: closeIn ? 0.3 : 0 }}
        />
      )}
      <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round">
        <rect x="4" y="11" width="16" height="10" rx="2" />
        <motion.path
          d="M8 11V7a4 4 0 0 1 8 0v4"
          initial={closeIn && !reduced ? { y: -3, rotate: -18 } : false}
          animate={reduced ? { y: 0, rotate: 0, opacity: 1 } : { y: open ? -3 : 0, rotate: open ? -18 : 0 }}
          style={{ originX: '33%', originY: '100%' }}
          transition={closeIn ? { ...t, delay: 0.15 } : t}
        />
      </svg>
    </span>
  );
}
