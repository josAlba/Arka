/**
 * The identity of a group in small: a dot of its colour or, with `icon`, its icon in a
 * circle of its colour. Never alone: the name or an `aria-label` goes with it. "Sin grupo"
 * (`null`) is a dashed ring.
 */
import { cx } from '@/design-system/cx';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import type { IdentityDto } from '@/lib/contracts';
import { IdentityMark } from '@/shell/IdentityMark';

export type GroupIdentity = Pick<IdentityDto, 'hue' | 'icon'>;

export function GroupDot({
  identity,
  size = 9,
  icon = false,
  className,
}: {
  identity: GroupIdentity | null | undefined;
  size?: number;
  icon?: boolean;
  className?: string;
}) {
  const tones = useIdentityTones(identity?.hue);
  if (identity && icon) return <IdentityMark identity={identity} kind="group" size={size} {...(className ? { className } : {})} />;
  return (
    <span
      aria-hidden
      className={cx('inline-block shrink-0 rounded-full', !identity && 'border border-dashed border-fg-3', className)}
      style={{ width: size, height: size, background: identity ? tones.base : undefined, transition: 'background-color var(--motion-crossfade) ease-in-out' }}
    />
  );
}
