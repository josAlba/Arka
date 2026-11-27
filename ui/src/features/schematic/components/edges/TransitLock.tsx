/**
 * The transit lock of a server → Mac line (SDD §14.3 "Seguridad a la vista"), next to the
 * server: a small closed lock in the base tone of the line when the connection is encrypted;
 * an open lock with an amber dot when the data travels in clear (the only amber a lock ever
 * uses). Static: no motion, so nothing changes with reduced motion. Positioned in flow
 * coordinates (inside `EdgeLabelRenderer`).
 */
import { Lock, LockOpen } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { IdentityTones } from '@/design-system/identity';
import { Tooltip } from '@/design-system/primitives';
import type { TransitDto } from '@/lib/contracts';
import { transitKey } from '../../model/transit';

export interface TransitLockProps {
  transit: TransitDto;
  x: number;
  y: number;
  dimmed: boolean;
  tones: IdentityTones;
}

export function TransitLock({ transit, x, y, dimmed, tones }: TransitLockProps) {
  const { t } = useTranslation();
  const channel = t(transitKey(transit.channel));
  const label = transit.encrypted ? `${t('schematic.transit.encrypted')} · ${channel}` : `${t('schematic.transit.plain')} · ${channel}`;
  return (
    <div
      className="nodrag nopan absolute top-0 left-0"
      style={{
        transform: `translate(-50%, -50%) translate(${x}px, ${y}px)`,
        opacity: dimmed ? 0.3 : 1,
        // Edge labels ignore the pointer by default: the lock has a tooltip.
        pointerEvents: 'all',
        transition: 'opacity var(--motion-quick) var(--ease-standard)',
      }}
      data-transit={transit.encrypted ? 'encrypted' : 'plain'}
    >
      <Tooltip
        content={
          transit.encrypted ? (
            label
          ) : (
            <span className="flex flex-col gap-1">
              <span className="font-medium">{label}</span>
              <span className="text-fg-3">{t('schematic.transit.howTo')}</span>
            </span>
          )
        }
      >
        <span
          role="img"
          tabIndex={0}
          aria-label={label}
          className="relative grid size-[18px] place-items-center rounded-full bg-bg-0 outline-none focus-visible:ring-2 focus-visible:ring-accent"
          style={{ boxShadow: `0 0 0 1px ${tones.faint}` }}
        >
          {transit.encrypted ? (
            <Lock size={11} strokeWidth={2.4} style={{ color: tones.base }} aria-hidden />
          ) : (
            <>
              <LockOpen size={11} strokeWidth={2.4} className="text-fg-2" aria-hidden />
              <span
                aria-hidden
                className="absolute -top-0.5 -right-0.5 size-[7px] rounded-full bg-warn"
                style={{ boxShadow: '0 0 0 1.5px var(--bg-0)' }}
              />
            </>
          )}
        </span>
      </Tooltip>
    </div>
  );
}
