import { useMediaQuery } from './useMediaQuery';
import { usePreferences, type ThemeSetting } from './preferences';

export type ResolvedTheme = 'dark' | 'light';

export function useTheme(): { theme: ResolvedTheme; setting: ThemeSetting; setSetting: (t: ThemeSetting) => void } {
  const prefersLight = useMediaQuery('(prefers-color-scheme: light)');
  const setting = usePreferences((s) => s.theme);
  const setSetting = usePreferences((s) => s.setTheme);
  const theme: ResolvedTheme = setting === 'system' ? (prefersLight ? 'light' : 'dark') : setting;
  return { theme, setting, setSetting };
}
