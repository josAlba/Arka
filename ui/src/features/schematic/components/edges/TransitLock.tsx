/**
 * The transit lock of a server → Mac line (SDD §14.3 "Seguridad a la vista"), next to the
 * server: a small closed lock in the base tone of the line when the connection is encrypted
 * to a verified server; a neutral closed lock with an amber ring when it is encrypted but the
 * certificate was never checked; an open lock with an amber dot when the data travels (or may
 * travel) in clear (the only ambers a lock ever uses). Static: no motion, so nothing changes
 * with reduced motion. Positioned in flow coordinates (inside `EdgeLabelRenderer`).
 */
import { Lock, LockOpen } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { IdentityTones } from '@/design-system/identity';
import { Tooltip } from '@/design-system/primitives';
import type { TransitDto } from '@/lib/contracts';
import { hintKey, securityKey, transitAttr, transitKey } from '../../model/transit';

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
  const label = `${t(securityKey(transit))} · ${channel}`;
  const hint = hintKey(transit);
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
      data-transit={transitAttr(transit)}
    >
      <Tooltip
        content={
          hint === undefined ? (
            label
          ) : (
            <span className="flex flex-col gap-1">
              <span className="font-medium">{label}</span>
              <span className="text-fg-3">{t(hint)}</span>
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
          {transit.security === 'verified' ? (
            <Lock size={11} strokeWidth={2.4} style={{ color: tones.base }} aria-hidden />
          ) : transit.security === 'unverified' ? (
            <>
              <Lock size={11} strokeWidth={2.4} className="text-fg-2" aria-hidden />
              <span
                aria-hidden
                className="absolute -top-0.5 -right-0.5 size-[7px] rounded-full border-[1.5px] border-warn bg-bg-0"
              />
            </>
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
