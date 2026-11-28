/** Colours of the group chips (filters, pickers): the identity of the group, never a hex. */
import { identityTones, type IdentityTones, type ThemeName } from '@/design-system/identity';
import type { GroupIdentity } from './GroupDot';

/** Border and background of a selected chip of a group (`null` = "Sin grupo"). */
export function chipColors(identity: GroupIdentity | null | undefined, theme: ThemeName, strength: 'soft' | 'strong' = 'strong') {
  if (!identity) return { borderColor: 'var(--fg-3)', background: 'var(--surface-hover)' };
  const tones: IdentityTones = identityTones(identity.hue, theme);
  return strength === 'strong'
    ? { borderColor: tones.base, background: tones.tint }
    : { borderColor: `${tones.base}73`, background: tones.tint };
}
