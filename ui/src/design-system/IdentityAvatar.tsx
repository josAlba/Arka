/**
 * The identity of a server or a group (SDD §14.4): its icon — or its uploaded image — inside
 * a circle of its identity colour. A small badge in the corner names a problem (✕ error,
 * ⚠ warning, ⦸ offline) so it reads at a glance even among many colours; red and amber only
 * ever appear in those badges. Presentational: tones and the image URL come from the caller.
 */
import { TriangleAlert, Unplug, X, type LucideIcon } from 'lucide-react';
import type { CSSProperties } from 'react';
import { cx } from './cx';
import type { IdentityTones } from './identity';

export type AvatarBadge = 'error' | 'warning' | 'offline';

export interface IdentityAvatarProps {
  tones: IdentityTones;
  /** Library icon (ignored when `imageSrc` is set). */
  icon: LucideIcon;
  imageSrc?: string | undefined;
  size?: number;
  /** `solid`: filled circle (servers, groups); `soft`: tinted circle with a coloured icon. */
  variant?: 'solid' | 'soft';
  badge?: AvatarBadge | null | undefined;
  /** Disabled: grey, the only grey identity (SDD §14.3). */
  muted?: boolean;
  /** Accessible name; without it the avatar is decorative. */
  label?: string | undefined;
  className?: string | undefined;
  style?: CSSProperties;
}

const BADGE: Record<AvatarBadge, { Icon: LucideIcon; bg: string; fg: string }> = {
  error: { Icon: X, bg: 'var(--line-err)', fg: 'var(--bg-0)' },
  warning: { Icon: TriangleAlert, bg: 'var(--line-warn)', fg: 'var(--bg-0)' },
  offline: { Icon: Unplug, bg: 'var(--fg-3)', fg: 'var(--bg-0)' },
};

export function IdentityAvatar({
  tones,
  icon: Icon,
  imageSrc,
  size = 28,
  variant = 'solid',
  badge,
  muted = false,
  label,
  className,
  style,
}: IdentityAvatarProps) {
  const solid = variant === 'solid';
  const fill = muted ? 'var(--line-off)' : solid ? tones.base : tones.tint;
  const fg = muted ? 'var(--bg-1)' : solid ? tones.ink : tones.base;
  const ring = muted ? 'var(--line-off)' : tones.base;
  const b = badge ? BADGE[badge] : null;
  const badgeSize = Math.max(12, Math.round(size * 0.46));
  return (
    <span
      role={label ? 'img' : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
      className={cx('relative inline-grid shrink-0 place-items-center rounded-full', className)}
      style={{
        width: size,
        height: size,
        background: imageSrc ? 'var(--bg-1)' : fill,
        boxShadow: imageSrc || !solid ? `inset 0 0 0 ${size >= 28 ? 2 : 1.5}px ${ring}` : undefined,
        transition: 'background-color var(--motion-crossfade) ease-in-out, box-shadow var(--motion-crossfade) ease-in-out',
        ...style,
      }}
      data-identity-avatar=""
    >
      {imageSrc ? (
        <img
          src={imageSrc}
          alt=""
          draggable={false}
          className="rounded-full object-cover"
          style={{
            width: size - 4,
            height: size - 4,
            filter: muted ? 'grayscale(1)' : undefined,
            opacity: muted ? 0.7 : 1,
          }}
        />
      ) : (
        <Icon size={Math.round(size * 0.52)} strokeWidth={2.1} color={fg} aria-hidden />
      )}
      {b && (
        <span
          className="absolute grid place-items-center rounded-full"
          style={{
            width: badgeSize,
            height: badgeSize,
            right: -Math.round(badgeSize * 0.28),
            bottom: -Math.round(badgeSize * 0.28),
            background: b.bg,
            boxShadow: '0 0 0 2px var(--bg-2)',
          }}
        >
          <b.Icon size={Math.round(badgeSize * 0.62)} strokeWidth={3} color={b.fg} aria-hidden />
        </span>
      )}
    </span>
  );
}
