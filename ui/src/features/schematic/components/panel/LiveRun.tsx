/** Live run in the panel: phase track, interpolated bar, MB/s, ETA and current item. */
import { motion, useSpring } from 'motion/react';
import { useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { progressSpring, reduced as reducedPreset, spring } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { RunProgressDto } from '@/lib/contracts';
import { formatBytes, formatEta, formatPercent, formatThroughput } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { progressFraction } from '@/lib/live-store';
import { PHASE_ORDER } from '../../model/labels';

export function LiveRun({ progress }: { progress: RunProgressDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const fraction = progressFraction(progress);
  const bar = useSpring(fraction, progressSpring);
  useEffect(() => {
    if (reduced) bar.jump(fraction);
    else bar.set(fraction);
  }, [bar, fraction, reduced]);
  const current = PHASE_ORDER.indexOf(progress.phase);

  return (
    <div className="flex flex-col gap-3">
      <div className="flex items-baseline justify-between">
        <span className="text-sm font-medium text-ok">{t(`phase.${progress.phase}`)}</span>
        <span className="num text-2xl font-semibold tracking-[-0.03em] text-fg-1">{formatPercent(fraction, locale)}</span>
      </div>
      <div className="h-1.5 overflow-hidden rounded-full bg-hover">
        <motion.div className="h-full origin-left rounded-full bg-ok" style={{ scaleX: bar }} />
      </div>
      <ol className="flex gap-1" aria-label={t('panel.phases')}>
        {PHASE_ORDER.map((phase, i) => (
          <li key={phase} className="flex-1" title={t(`phase.${phase}`)}>
            <span className="sr-only">{t(`phase.${phase}`)}</span>
            <motion.span
              aria-hidden
              className={cx('block h-1 rounded-full', i <= current ? 'bg-ok' : 'bg-border-2')}
              animate={{ opacity: i === current && !reduced ? [1, 0.45, 1] : i < current ? 0.55 : 1 }}
              transition={
                reduced ? reducedPreset : i === current ? { duration: 1.2, repeat: Infinity, ease: 'easeInOut' } : spring.snappy
              }
            />
          </li>
        ))}
      </ol>
      <dl className="num grid grid-cols-3 gap-2 text-xs">
        <div>
          <dt className="font-sans text-fg-3">{t('panel.speed')}</dt>
          <dd className="text-fg-1">{formatThroughput(progress.throughputBps, locale)}</dd>
        </div>
        <div>
          <dt className="font-sans text-fg-3">{t('panel.eta')}</dt>
          <dd className="text-fg-1">{progress.etaS !== undefined ? formatEta(progress.etaS) : '—'}</dd>
        </div>
        <div>
          <dt className="font-sans text-fg-3">{t('panel.processed')}</dt>
          <dd className="truncate text-fg-1">
            {formatBytes(progress.bytesDone, locale)}
            {progress.bytesTotal ? ` / ${formatBytes(progress.bytesTotal, locale)}` : ''}
          </dd>
        </div>
      </dl>
      {progress.currentItem && <p className="num truncate text-[11px] text-fg-3">{progress.currentItem}</p>}
    </div>
  );
}
