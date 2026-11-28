/** Mini ring of the repository volume: Arka / other / free (same colors as the Mac node). */
import { motion } from 'motion/react';
import { reduced as reducedPreset, smooth } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { spaceShares } from '../model/settings';

const SIZE = 64;
const STROKE = 7;

export function SpaceRing({ total, free, arka, label }: { total: number; free: number; arka: number; label: string }) {
  const { reduced } = useMotionPreference();
  const s = spaceShares(total, free, arka);
  const r = (SIZE - STROKE) / 2;
  const c = SIZE / 2;
  const tr = reduced ? reducedPreset : { ...smooth, duration: 0.6 };
  return (
    <svg width={SIZE} height={SIZE} className="-rotate-90 shrink-0" role="img" aria-label={label}>
      <circle cx={c} cy={c} r={r} fill="none" stroke="var(--ring-track)" strokeWidth={STROKE} />
      <motion.circle
        cx={c}
        cy={c}
        r={r}
        fill="none"
        stroke="var(--ring-other)"
        strokeWidth={STROKE}
        initial={{ pathLength: 0, pathOffset: 0 }}
        animate={{ pathLength: s.other, pathOffset: s.arka }}
        transition={tr}
      />
      <motion.circle
        cx={c}
        cy={c}
        r={r}
        fill="none"
        stroke="var(--accent)"
        strokeWidth={STROKE}
        strokeLinecap="round"
        initial={{ pathLength: 0 }}
        animate={{ pathLength: s.arka }}
        transition={tr}
        style={{ opacity: s.arka > 0 ? 1 : 0 }}
      />
    </svg>
  );
}
