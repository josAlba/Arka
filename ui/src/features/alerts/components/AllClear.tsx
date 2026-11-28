/** "Todo en orden": nothing is open — a calm miniature of the schematic (static on purpose). */
import { CheckCircle2 } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, smooth } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';

const SERVERS = [36, 80, 124];

export function AllClear() {
  const { t } = useTranslation('alerts');
  const { reduced } = useMotionPreference();
  return (
    <motion.div
      data-testid="alerts-all-clear"
      initial={{ opacity: 0, y: reduced ? 0 : 6 }}
      animate={{ opacity: 1, y: 0 }}
      transition={reduced ? reducedPreset : smooth}
      className="flex flex-1 flex-col items-center justify-center gap-4 py-16 text-center"
    >
      <svg width="240" height="160" viewBox="0 0 240 160" aria-hidden className="opacity-90">
        {SERVERS.map((y) => (
          <g key={y}>
            <path d={`M 52 ${y} C 110 ${y}, 120 80, 168 80`} fill="none" stroke="var(--line-active)" strokeOpacity="0.35" strokeWidth="2" />
            <rect x="16" y={y - 11} width="36" height="22" rx="6" fill="var(--bg-2)" stroke="var(--border-2)" />
            <circle cx="27" cy={y} r="3" fill="var(--line-active)" />
          </g>
        ))}
        <rect x="168" y="56" width="56" height="48" rx="10" fill="var(--bg-2)" stroke="var(--border-2)" />
        <rect x="182" y="70" width="28" height="16" rx="3" fill="none" stroke="var(--fg-3)" strokeOpacity="0.6" />
      </svg>
      <div>
        <p className="flex items-center justify-center gap-2 text-lg font-semibold text-fg-1">
          <CheckCircle2 size={18} className="text-[var(--line-active)]" aria-hidden />
          {t('view.allClear')}
        </p>
        <p className="mt-1 max-w-md text-sm text-fg-3">{t('view.allClearHint')}</p>
      </div>
    </motion.div>
  );
}
