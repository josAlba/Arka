/**
 * User preferences that the design system reacts to (theme and motion),
 * persisted in localStorage. Ephemeral UI state → zustand (AGENTS.md §5.2).
 */
import { create } from 'zustand';

export type MotionSetting = 'system' | 'reduced' | 'full';
export type ThemeSetting = 'system' | 'dark' | 'light';

export const MOTION_KEY = 'arka.motion';
export const THEME_KEY = 'arka.theme';

function read<T extends string>(key: string, allowed: readonly T[], fallback: T): T {
  try {
    const raw = globalThis.localStorage?.getItem(key);
    return allowed.find((a) => a === raw) ?? fallback;
  } catch {
    return fallback;
  }
}

function write(key: string, value: string): void {
  try {
    globalThis.localStorage?.setItem(key, value);
  } catch {
    // Storage can be unavailable (private mode); the setting still applies in memory.
  }
}

interface PreferencesState {
  motion: MotionSetting;
  theme: ThemeSetting;
  setMotion: (motion: MotionSetting) => void;
  setTheme: (theme: ThemeSetting) => void;
}

export const usePreferences = create<PreferencesState>()((set) => ({
  motion: read<MotionSetting>(MOTION_KEY, ['system', 'reduced', 'full'], 'system'),
  theme: read<ThemeSetting>(THEME_KEY, ['system', 'dark', 'light'], 'dark'),
  setMotion: (motion) => {
    write(MOTION_KEY, motion);
    set({ motion });
  },
  setTheme: (theme) => {
    write(THEME_KEY, theme);
    set({ theme });
  },
}));

/** Re-reads localStorage (used by tests and by the storage event). */
export function reloadPreferences(): void {
  usePreferences.setState({
    motion: read<MotionSetting>(MOTION_KEY, ['system', 'reduced', 'full'], 'system'),
    theme: read<ThemeSetting>(THEME_KEY, ['system', 'dark', 'light'], 'dark'),
  });
}
