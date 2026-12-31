/**
 * The "you are here" mark of the top bar (SDD §14.2): a soft background and an accent underline
 * that slide between the nav tabs, the bell (Notificaciones) and the gear (Ajustes) with
 * `spring.snappy` (shared layout ids). With reduced motion it just appears.
 */
import { motion } from 'motion/react';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';

export function NavIndicator({ icon = false }: { icon?: boolean }) {
  const { reduced } = useMotionPreference();
  const transition = reduced ? reducedPreset : spring.snappy;
  return (
    <>
      <motion.span aria-hidden layoutId="nav-indicator" className="absolute inset-0 rounded-sm bg-[var(--signal)]/10" transition={transition} />
      <motion.span
        aria-hidden
        layoutId="nav-underline"
        className={cx('absolute bottom-0 h-[2px] rounded-full bg-[var(--signal)]/60', icon ? 'right-1.5 left-1.5' : 'right-3 left-3')}
        transition={transition}
      />
    </>
  );
}
