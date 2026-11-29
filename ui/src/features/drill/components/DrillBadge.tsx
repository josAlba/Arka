/**
 * The restore drill of a version, in one line (SDD §10.11): "Probada hace 3 días ✓",
 * "Prueba fallida", "Prueba sin hacer" or, while it runs, "Probando…" with a soft pulse.
 * The state is always icon + text (and the full sentence as tooltip and aria-label); the
 * pulse uses the `ambient` preset and goes away with reduced motion.
 */
import { Loader2, ShieldAlert, ShieldCheck, ShieldX } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { ambient, reduced as reducedPreset, stateCrossfade } from '@/design-system/motion';
import { TONE_COLOR } from '@/design-system/tone';
import { Tooltip } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { VersionDto } from '@/lib/contracts';
import type { ActiveDrillDto } from '@/lib/contracts-drill';
import { useLocale, useNow } from '@/lib/hooks';
import { badgeText, drillSentence, drillTone } from '../model/drill';

interface Props {
  version: Pick<VersionDto, 'id' | 'drill'>;
  /** The drill running for the version, if any. */
  active?: ActiveDrillDto | undefined;
  className?: string;
}

export function DrillBadge({ version, active, className }: Props) {
  const { t } = useTranslation('drill');
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const now = useNow(60_000);
  const d = version.drill;
  if (!active && !d) return null;
  const key = active ? 'running' : (d?.outcome ?? 'none');
  const tone = active ? 'info' : d ? drillTone(d) : 'neutral';
  const label = active ? `${t('badge.running')} · ${t(`phase.${active.phase}`)}` : d ? drillSentence(t, d, now, locale) : '';
  const text = active ? t('badge.running') : d ? badgeText(t, d, now, locale) : '';
  const Icon = active ? Loader2 : d?.outcome === 'failed' ? ShieldX : d?.outcome === 'skipped' ? ShieldAlert : ShieldCheck;
  return (
    <Tooltip content={label}>
      <span
        className={cx('inline-flex max-w-full items-center gap-1 truncate text-[11px]', className)}
        style={{ color: TONE_COLOR[tone] }}
        role="status"
        aria-label={label}
        data-testid="drill-badge"
        data-drill={key}
      >
        <AnimatePresence mode="wait" initial={false}>
          <motion.span
            key={key}
            className="inline-flex items-center gap-1 truncate"
            initial={{ opacity: 0 }}
            animate={active && !reduced ? { opacity: [1, 0.45, 1] } : { opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={active && !reduced ? ambient : reduced ? reducedPreset : stateCrossfade}
          >
            <Icon size={11} aria-hidden className="shrink-0" />
            <span className="truncate">{text}</span>
          </motion.span>
        </AnimatePresence>
      </span>
    </Tooltip>
  );
}
