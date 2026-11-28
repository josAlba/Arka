/**
 * "Seguridad a la vista" (SDD §14.3): restoring from an encrypted destination. The wizard shows
 * the closed lock of the destination; with the right password its shackle OPENS (300 ms) and
 * "Desbloqueado para esta restauración" appears; a wrong one shakes it (`alarm`).
 *
 * Prepared for phase 3 (encryption of destinations does not exist yet): nothing renders it today.
 * With reduced motion the icon swaps without animation. Never coloured with state colours.
 */
import { motion, useAnimate } from 'motion/react';
import { useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import { alarm } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';

export function DestinationLock({ unlocked, failedKey, size = 28 }: { unlocked: boolean; failedKey?: number | null; size?: number }) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const [scope, animate] = useAnimate<HTMLSpanElement>();

  useEffect(() => {
    if (failedKey === null || failedKey === undefined || reduced || !scope.current) return;
    void animate(scope.current, { x: [...alarm.x] }, { duration: alarm.duration, ease: alarm.ease });
  }, [failedKey, reduced, animate, scope]);

  return (
    <span ref={scope} role="img" aria-label={unlocked ? t('restore.lock.unlocked') : t('restore.lock.locked')} className="inline-grid place-items-center text-fg-1">
      <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round" aria-hidden>
        <rect x="4.5" y="10.5" width="15" height="10" rx="2.2" />
        {/* The shackle rotates open around its right foot. */}
        <motion.path
          d="M8 10.5V7.5a4 4 0 0 1 8 0v3"
          style={{ originX: '16px', originY: '10.5px' }}
          initial={false}
          animate={{ rotate: unlocked ? -32 : 0, y: unlocked ? -1.5 : 0 }}
          transition={reduced ? { duration: 0 } : { duration: 0.3, ease: [0.2, 0, 0, 1] }}
        />
        <circle cx="12" cy="15.5" r="1.2" fill="currentColor" stroke="none" />
      </svg>
    </span>
  );
}
