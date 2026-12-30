import { useMediaQuery } from './useMediaQuery';
import { usePreferences, type ThemeSetting } from './preferences';

export type ResolvedTheme = 'dark' | 'light';

export function resolveTheme(setting: ThemeSetting, prefersLight: boolean): ResolvedTheme {
  return setting === 'system' ? (prefersLight ? 'light' : 'dark') : setting;
}

export function useTheme(): { theme: ResolvedTheme; setting: ThemeSetting; setSetting: (t: ThemeSetting) => void } {
  const prefersLight = useMediaQuery('(prefers-color-scheme: light)');
  const setting = usePreferences((s) => s.theme);
  const setSetting = usePreferences((s) => s.setTheme);
  return { theme: resolveTheme(setting, prefersLight), setting, setSetting };
}
