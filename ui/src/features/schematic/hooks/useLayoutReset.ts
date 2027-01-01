/**
 * "Restablecer" (SDD §14.3 "Disposición personal"): back to the automatic layout — all of it,
 * only the framing or only one group — with the glide home (`spring.soft`, staggered; with
 * reduced motion a 120 ms fade), the view fitted, and "Deshacer" for 10 s.
 */
import { useReactFlow } from '@xyflow/react';
import { animate } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useToasts } from '@/shell/toasts';
import { fitPadding } from '../components/fit';
import type { LayoutPrefs } from '../model/personalLayout';
import { useSchematicUi, type LayoutResetScope } from '../store';

/** How long "Deshacer" is offered. */
export const UNDO_MS = 10_000;

/** With reduced motion the nodes change place behind a short fade (no glide). */
export function fadeMap(): void {
  const el = document.querySelector('.react-flow__viewport');
  if (el instanceof HTMLElement) void animate(el, { opacity: [0.25, 1] }, reducedPreset);
}

export function useLayoutReset(grouped: boolean, dense = false) {
  const { t } = useTranslation();
  const rf = useReactFlow();
  const { reduced } = useMotionPreference();
  const push = useToasts((s) => s.push);

  const fit = () => {
    // After the glide has started, so the fit sees where the nodes are going.
    setTimeout(() => void rf.fitView({ padding: fitPadding(false, grouped, dense), maxZoom: 1, duration: reduced ? 0 : 700 }), 80);
  };

  const undo = (before: LayoutPrefs) => {
    useSchematicUi.getState().restoreLayout(before);
    if (reduced) fadeMap();
    if (before.viewport) void rf.setViewport(before.viewport, { duration: reduced ? 0 : 600 });
  };

  return (scope: LayoutResetScope) => {
    const before = useSchematicUi.getState().resetLayout(scope);
    if (reduced && scope.kind !== 'viewport') fadeMap();
    if (scope.kind !== 'group') fit();
    push({
      tone: 'info',
      text: t(scope.kind === 'viewport' ? 'schematic.layout.viewportReset' : scope.kind === 'group' ? 'schematic.layout.groupReset' : 'schematic.layout.reset'),
      action: { label: t('schematic.layout.undo'), run: () => undo(before) },
      ttlMs: UNDO_MS,
    });
  };
}
