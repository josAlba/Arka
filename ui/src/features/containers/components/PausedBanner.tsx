/** The band of the global pause (SDD §14.8): "Monitorización pausada · Reanudar". */
import { PauseCircle } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, smooth } from '@/design-system/motion';
import { Button } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';

export function PausedBanner({ onResume, pending }: { onResume: () => void; pending: boolean }) {
  const { t } = useTranslation('containers');
  const { reduced } = useMotionPreference();
  return (
    <motion.div
      role="status"
      initial={{ opacity: 0, y: reduced ? 0 : -6 }}
      animate={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0 }}
      transition={reduced ? reducedPreset : smooth}
      className="flex items-center gap-3 rounded-md border border-border-2 bg-tint-off px-4 py-2.5"
      data-testid="containers-paused"
    >
      <PauseCircle size={16} className="shrink-0 text-fg-2" aria-hidden />
      <div className="min-w-0 flex-1">
        <p className="text-sm font-medium text-fg-1">{t('paused.title')}</p>
        <p className="text-xs text-fg-3">{t('paused.body')}</p>
      </div>
      <Button size="sm" variant="primary" onClick={onResume} disabled={pending}>
        {t('paused.resume')}
      </Button>
    </motion.div>
  );
}
