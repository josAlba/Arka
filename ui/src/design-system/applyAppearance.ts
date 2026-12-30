/**
 * Writes the resolved theme and motion on `<html>`: the tokens (`data-theme`), the loops
 * (`data-motion`) and the durations of the CSS transitions. The entry point calls it before the
 * first render, so a light theme never flashes dark, and every root repeats it on a change.
 */
import { applyMotionTokens } from './motion';
import { usePreferences } from './preferences';
import { resolveReducedMotion } from './useMotionPreference';
import { resolveTheme, type ResolvedTheme } from './useTheme';

export function applyAppearance(theme: ResolvedTheme, reduced: boolean, root: HTMLElement = document.documentElement): void {
  root.dataset.theme = theme;
  root.dataset.motion = reduced ? 'reduced' : 'full';
  applyMotionTokens(reduced, root);
}

export function applyInitialAppearance(): void {
  const { theme, motion } = usePreferences.getState();
  const asks = (query: string) => window.matchMedia(query).matches;
  applyAppearance(
    resolveTheme(theme, asks('(prefers-color-scheme: light)')),
    resolveReducedMotion(motion, asks('(prefers-reduced-motion: reduce)')),
  );
}
