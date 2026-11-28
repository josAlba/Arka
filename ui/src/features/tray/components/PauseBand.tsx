/**
 * "Copias en pausa hasta las 18:00 · Reanudar" over the schematic (SDD §14.15): only while
 * the scheduled copies are paused. It leaves when the pause ends (by "Reanudar", the menu bar
 * or by itself at its time).
 */
import { PauseCircle, Play } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { Button, Tooltip } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useLocale, useNow } from '@/lib/hooks';
import { useResumeSchedule, useTrayStatus } from '@/lib/ipc-tray';
import { untilParts } from '../model/pause';

export function PauseBand() {
  const { t } = useTranslation('tray');
  const locale = useLocale();
  const now = useNow(30_000);
  const { reduced } = useMotionPreference();
  const status = useTrayStatus();
  const resume = useResumeSchedule();
  const pause = status.data?.pause;
  const until = pause?.until ? Date.parse(pause.until) : null;
  const refetch = status.refetch;
  // The pause ends by itself: ask again when it is due.
  useEffect(() => {
    if (until === null) return;
    const id = setTimeout(() => void refetch(), Math.max(0, until - Date.now()) + 1_500);
    return () => clearTimeout(id);
  }, [until, refetch]);
  const active = pause && (until === null || until > now);
  const parts = pause ? untilParts(pause, new Date(now), locale) : null;
  return (
    <AnimatePresence>
      {active && parts && (
        <motion.div
          key="pause-band"
          role="status"
          data-testid="pause-band"
          initial={{ opacity: 0, y: reduced ? 0 : -6 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, y: reduced ? 0 : -6 }}
          transition={reduced ? reducedPreset : quick}
          className="glass absolute top-3 right-4 z-20 flex items-center gap-2 rounded-md border border-border-1 py-1 pr-1 pl-3 text-sm shadow-float"
        >
          <PauseCircle size={15} className="text-fg-2" aria-hidden />
          <Tooltip content={t('band.hint')}>
            <span className="font-medium text-fg-1">{t('band.paused', { until: t(`panel.until.${parts.key}`, { time: parts.time ?? '', date: parts.date ?? '' }) })}</span>
          </Tooltip>
          <span aria-hidden className="text-fg-3">
            ·
          </span>
          <Button size="sm" variant="ghost" icon={<Play size={13} />} disabled={resume.isPending} onClick={() => resume.mutate()}>
            {t('band.resume')}
          </Button>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
