/**
 * `prefers-reduced-motion` + the app's own "Movimiento reducido" setting.
 * Every animated component asks this hook (AGENTS.md §5.3).
 */
import { useMediaQuery } from './useMediaQuery';
import { usePreferences, type MotionSetting } from './preferences';

export interface MotionPreference {
  /** True when animations must collapse to short fades (no loops, particles or shake). */
  reduced: boolean;
  /** What the OS asks for. */
  systemReduced: boolean;
  /** What the user chose in the app. */
  setting: MotionSetting;
  setSetting: (setting: MotionSetting) => void;
}

export function resolveReducedMotion(setting: MotionSetting, systemReduced: boolean): boolean {
  if (setting === 'reduced') return true;
  if (setting === 'full') return false;
  return systemReduced;
}

export function useMotionPreference(): MotionPreference {
  const systemReduced = useMediaQuery('(prefers-reduced-motion: reduce)');
  const setting = usePreferences((s) => s.motion);
  const setSetting = usePreferences((s) => s.setMotion);
  return { reduced: resolveReducedMotion(setting, systemReduced), systemReduced, setting, setSetting };
}
