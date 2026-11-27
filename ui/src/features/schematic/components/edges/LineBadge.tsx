/**
 * The badge in the middle of a line (SDD §14.3): ✕ red (error, a single shake on entry),
 * ⚠ amber (warning, a slow 2 s pulse), ⦸ offline ("sin conexión desde 10:42") and ⟲ restoring.
 * Red and amber only ever appear here, never as the colour of a line. Positioned in flow
 * coordinates (inside `EdgeLabelRenderer`) or in any relatively positioned box.
 */
import { Ban, RotateCcw, TriangleAlert, X } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import type { IdentityTones } from '@/design-system/identity';
import { alarm, reduced as reducedPreset, warnBlink } from '@/design-system/motion';
import { formatClock } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import type { LineBadge as Kind } from '../../model/lineStates';
import { RestoringText } from '@/features/restore/components/RestoringText';

export interface LineBadgeProps {
  kind: Kind;
  x: number;
  y: number;
  dimmed: boolean;
  reduced: boolean;
  tones: IdentityTones;
  offlineSince?: string | undefined;
  /** Resources of the line (the restore badge reads their live progress). */
  planIds?: readonly string[] | undefined;
}

export function LineBadge({ kind, x, y, dimmed, reduced, tones, offlineSince, planIds }: LineBadgeProps) {
  const { t } = useTranslation();
  const locale = useLocale();
  return (
    <div
      className="nodrag nopan pointer-events-none absolute top-0 left-0"
      style={{
        transform: `translate(-50%, -50%) translate(${x}px, ${y}px)`,
        opacity: dimmed ? 0.3 : 1,
        transition: 'opacity var(--motion-quick) var(--ease-standard)',
      }}
      data-line-badge={kind}
    >
      {kind === 'cut' && (
        <motion.div
          role="img"
          aria-label={t('schematic.edge.cut')}
          initial={reduced ? { opacity: 0 } : { scale: 0.4, opacity: 0 }}
          animate={reduced ? { opacity: 1 } : { scale: 1, opacity: 1, x: [...alarm.x] }}
          transition={
            reduced
              ? reducedPreset
              : { scale: { duration: 0.18 }, opacity: { duration: 0.18 }, x: { duration: alarm.duration, ease: alarm.ease, delay: 0.16 } }
          }
          className="grid size-[22px] place-items-center rounded-full bg-err text-bg-0 shadow-node"
          style={{ boxShadow: '0 0 0 3px var(--bg-0)' }}
        >
          <X size={13} strokeWidth={3.2} aria-hidden />
        </motion.div>
      )}
      {kind === 'warn' && (
        <motion.div
          role="img"
          aria-label={t('appearance.line.warn')}
          initial={{ opacity: 0 }}
          animate={reduced ? { opacity: 1 } : { opacity: [1, warnBlink.min, 1], scale: [1, 1.12, 1] }}
          transition={reduced ? reducedPreset : { duration: warnBlink.periodS, repeat: Infinity, ease: 'easeInOut' }}
          className="grid size-[22px] place-items-center rounded-full bg-warn text-bg-0"
          style={{ boxShadow: '0 0 0 3px var(--bg-0)' }}
        >
          <TriangleAlert size={12} strokeWidth={2.8} aria-hidden />
        </motion.div>
      )}
      {kind === 'offline' && (
        <div
          role="img"
          aria-label={offlineSince ? t('appearance.line.offlineSince', { time: formatClock(offlineSince, locale) }) : t('appearance.line.offline')}
          className="flex items-center gap-1 rounded-full border bg-bg-1 py-0.5 pr-2 pl-1 text-[11px] font-medium whitespace-nowrap text-fg-2 shadow-node"
          style={{ borderColor: tones.faint }}
        >
          <Ban size={12} strokeWidth={2.4} className="text-fg-3" aria-hidden />
          {offlineSince ? t('appearance.line.offlineSince', { time: formatClock(offlineSince, locale) }) : t('appearance.line.offline')}
        </div>
      )}
      {kind === 'restore' && (
        <div
          role="img"
          aria-label={t('appearance.line.restoringShort')}
          className="flex items-center gap-1 rounded-full border bg-bg-1 py-0.5 pr-2 pl-1 text-[11px] font-semibold whitespace-nowrap shadow-node"
          style={{ borderColor: tones.vivid, color: tones.vivid }}
        >
          <RotateCcw size={12} strokeWidth={2.6} aria-hidden className={reduced ? undefined : 'loop-spin-reverse'} />
          <RestoringText planIds={planIds ?? []} />
        </div>
      )}
    </div>
  );
}
