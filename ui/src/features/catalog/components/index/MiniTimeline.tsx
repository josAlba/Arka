/**
 * Mini timeline of one path across versions: a dot per version where it appears, on an axis
 * shared by every path of the search. A filled dot marks a new fingerprint (the file changed);
 * a hollow one, the same content as before. Each dot opens the report of its version.
 */
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, spring, stagger } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { formatDateTime } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import type { TimelineMark } from '../../model/index-format';

export function MiniTimeline({ marks, onPick, className }: { marks: TimelineMark[]; onPick?: (versionId: string) => void; className?: string }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  return (
    <div className={cx('relative h-6', className)} data-testid="mini-timeline">
      <span className="absolute inset-x-0 top-1/2 h-px -translate-y-1/2 bg-border-2" aria-hidden />
      {marks.map((m, i) => {
        const date = formatDateTime(m.createdAt, locale);
        const label = m.first
          ? t('catalog.index.search.pointFirst', { date })
          : m.changed
            ? t('catalog.index.search.pointChanged', { date })
            : t('catalog.index.search.pointSame', { date });
        return (
          <motion.button
            key={m.versionId}
            type="button"
            aria-label={label}
            title={label}
            data-changed={m.changed}
            onClick={() => onPick?.(m.versionId)}
            className="absolute top-1/2 grid size-4 -translate-x-1/2 -translate-y-1/2 place-items-center rounded-full outline-offset-1"
            style={{ left: `${m.x * 100}%` }}
            initial={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.3 }}
            animate={{ opacity: 1, scale: 1 }}
            transition={reduced ? reducedPreset : { ...spring.snappy, delay: Math.min(i, stagger.listMax) * stagger.list }}
          >
            <span
              aria-hidden
              className={cx(
                'block rounded-full transition-transform duration-150 hover:scale-125',
                m.changed ? 'size-2.5 bg-info ring-2 ring-[var(--tint-info)]' : 'size-2 border border-fg-3 bg-bg-1',
              )}
            />
          </motion.button>
        );
      })}
    </div>
  );
}
