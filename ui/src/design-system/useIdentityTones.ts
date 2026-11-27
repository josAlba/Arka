/** Tones of an identity for the current theme (memoised by hue and theme). */
import { useMemo } from 'react';
import { identityTones, type IdentityTones } from './identity';
import { useTheme } from './useTheme';
import type { IdentityColor, PaletteColor } from '@/lib/contracts';

export function useIdentityTones(input: number | PaletteColor | IdentityColor | null | undefined): IdentityTones {
  const { theme } = useTheme();
  const key = typeof input === 'object' && input !== null ? JSON.stringify(input) : String(input);
  // eslint-disable-next-line react-hooks/exhaustive-deps -- `key` is the stable form of `input`.
  return useMemo(() => identityTones(input, theme), [key, theme]);
}
