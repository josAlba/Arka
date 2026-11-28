/**
 * The identity of a server or a group as every screen shows it (schematic, cards, chips,
 * tasks, registry): its icon or image in a circle of its resolved colour.
 */
import { IdentityAvatar } from '@/design-system/IdentityAvatar';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import type { AccessKind, IdentityDto, LineState } from '@/lib/contracts';
import { defaultIcon, resolveIcon, stateBadge, type IdentityKind } from './identity';

export interface IdentityMarkProps {
  identity: Pick<IdentityDto, 'hue' | 'icon'> | undefined;
  kind?: IdentityKind;
  accesses?: readonly AccessKind[];
  size?: number;
  state?: LineState | undefined;
  /** Show the problem badge of `state`. */
  badge?: boolean;
  variant?: 'solid' | 'soft';
  label?: string;
  className?: string;
}

export function IdentityMark({
  identity,
  kind = 'server',
  accesses,
  size = 24,
  state,
  badge = false,
  variant = 'solid',
  label,
  className,
}: IdentityMarkProps) {
  const tones = useIdentityTones(identity?.hue);
  const { Icon, src } = resolveIcon(identity?.icon, defaultIcon(kind, accesses));
  return (
    <IdentityAvatar
      tones={tones}
      icon={Icon}
      imageSrc={src}
      size={size}
      variant={variant}
      badge={badge ? stateBadge(state) : null}
      muted={state === 'disabled'}
      label={label}
      className={className}
    />
  );
}

/** Name of a server with its identity, for lists (tasks, registry). */
export function ServerName({
  name,
  identity,
  accesses,
  size = 16,
  className,
}: {
  name: string;
  identity: Pick<IdentityDto, 'hue' | 'icon'> | undefined;
  accesses?: readonly AccessKind[];
  size?: number;
  className?: string;
}) {
  return (
    <span className={className ?? 'inline-flex min-w-0 items-center gap-1.5'}>
      <IdentityMark identity={identity} {...(accesses ? { accesses } : {})} size={size} />
      <span className="truncate" title={name}>
        {name}
      </span>
    </span>
  );
}
