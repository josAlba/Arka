import { Check, CirclePause, Clock, LoaderCircle, RotateCcw, TriangleAlert, Unplug, X } from 'lucide-react';
import { TONE_COLOR } from '@/design-system/tone';
import type { LineState } from '@/lib/contracts';
import { lineVisual, type LineIcon } from '../model/lineStates';

const ICONS: Record<LineIcon, typeof Check> = {
  copying: LoaderCircle,
  restoring: RotateCcw,
  check: Check,
  clock: Clock,
  alert: TriangleAlert,
  cross: X,
  unplug: Unplug,
  pause: CirclePause,
};

/** Icon of a line state (state is never shown by color alone). */
/** `color` overrides the semantic tone (e.g. the identity colour of a copying line). */
export function StateIcon({ state, size = 14, className, color }: { state: LineState; size?: number; className?: string; color?: string }) {
  const visual = lineVisual(state);
  const Icon = ICONS[visual.icon];
  return (
    <Icon
      size={size}
      strokeWidth={2.25}
      aria-hidden
      className={state === 'copying' ? `loop-spin ${className ?? ''}` : state === 'restoring' ? `loop-spin-reverse ${className ?? ''}` : className}
      style={{ color: color ?? TONE_COLOR[visual.tone] }}
    />
  );
}
