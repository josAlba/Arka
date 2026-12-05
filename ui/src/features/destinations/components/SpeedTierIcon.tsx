/**
 * The speed tier of a destination (SDD §6.11.1): `turtle`, `snail`, `gauge`, `rabbit` or
 * `zap`, and a dimmed gauge when it was never measured. Never a state colour; the tooltip says
 * it with text ("Rápido · 184 MB/s escribiendo · … · medido hace 2 h").
 */
import { Gauge, Rabbit, Snail, Turtle, Zap } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Tooltip } from '@/design-system/primitives';
import type { DestinationSpeedDto, SpeedTierDto } from '@/lib/contracts-destinations';
import { formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { speedTooltip } from '../model/speed';

const ICON: Record<SpeedTierDto, typeof Gauge> = { turtle: Turtle, slow: Snail, normal: Gauge, fast: Rabbit, lightning: Zap };

export function SpeedTierIcon({
  speed,
  size = 13,
  withLabel = false,
  focusable = true,
}: {
  speed: DestinationSpeedDto;
  size?: number;
  withLabel?: boolean;
  /** Inside a button (a card, a node) it is not a tab stop of its own. */
  focusable?: boolean;
}) {
  const { t } = useTranslation('destinations');
  const locale = useLocale();
  const now = useNow(60_000);
  const tier = speed.tier;
  const Icon = tier ? ICON[tier] : Gauge;
  const text = speedTooltip(t, speed, speed.measuredAt ? formatRelative(speed.measuredAt, now, locale) : undefined, locale);
  const label = tier ? t(`speed.tier.${tier}`) : t('speed.unmeasured');
  return (
    <Tooltip content={text}>
      <span
        tabIndex={focusable ? 0 : undefined}
        role="img"
        aria-label={text}
        data-testid="speed-tier"
        data-tier={tier ?? 'unmeasured'}
        className={`inline-flex shrink-0 items-center gap-1 rounded-sm text-[11px] focus-visible:outline-2 focus-visible:outline-info ${tier ? 'text-fg-2' : 'text-fg-3 opacity-60'}`}
      >
        <Icon size={size} aria-hidden />
        {withLabel && <span>{label}</span>}
      </span>
    </Tooltip>
  );
}
