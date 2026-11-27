/**
 * Visual specification of the line states — SDD §14.3 ("Color de identidad y tonalidad de
 * estado"). Every line is painted with the IDENTITY colour of its server; the state never
 * changes the hue, only the tonality (`vivid`, `base`, `muted`, `faint`), the width, the
 * pattern, the motion and a badge. Grey (`--line-off`) is only for "disabled"; red and
 * amber appear only in the ✕ / ⚠ badges, never as the colour of a line.
 *
 * Pure data: the edge, node and badge components only read it.
 */
import type { LineState } from '@/lib/contracts';
import type { IdentityTones } from '@/design-system/identity';
import type { Tone } from '@/design-system/tone';

export type LineAnimation = 'flow' | 'reverse-flow' | 'heartbeat' | 'dash-drift' | 'badge-pulse' | 'cut-shake' | 'none';
export type LineIcon = 'copying' | 'restoring' | 'check' | 'clock' | 'alert' | 'cross' | 'unplug' | 'pause';
/** Tonality of the identity colour (`off` = the grey of disabled lines, not an identity tone). */
export type LineTone = 'vivid' | 'base' | 'muted' | 'faint' | 'off';
/** Badge in the middle of the line. */
export type LineBadge = 'restore' | 'warn' | 'cut' | 'offline';

export interface LineVisual {
  /** Tonality of the identity colour the line is drawn with. */
  stroke: LineTone;
  /** Semantic tone of the texts and icons that name the state (badges, chips). */
  tone: Tone;
  /** Stroke width in px. */
  width: number;
  /** Static dash pattern (px), undefined = solid. */
  dash?: string;
  /** Line glow (copying and restoring — the only places `filter` is allowed). */
  glow: boolean;
  /** The line is drawn cut at the center (the ✕ sits in the gap). */
  cut: boolean;
  badge?: LineBadge;
  /** Full-motion animation. */
  animation: LineAnimation;
  /** What remains with reduced motion (never loops, particles or shake). */
  reducedAnimation: 'static-stripes' | 'none';
  /** Opacity of the resource node (disabled = 50 %). */
  nodeOpacity: number;
  /** The server node is dimmed (keeps its colour, very attenuated). */
  dimServer: boolean;
  icon: LineIcon;
}

export const LINE_VISUALS: Record<LineState, LineVisual> = {
  copying: {
    stroke: 'vivid',
    tone: 'ok',
    width: 3,
    glow: true,
    cut: false,
    animation: 'flow',
    reducedAnimation: 'static-stripes',
    nodeOpacity: 1,
    dimServer: false,
    icon: 'copying',
  },
  restoring: {
    stroke: 'vivid',
    tone: 'info',
    width: 3,
    glow: true,
    cut: false,
    badge: 'restore',
    animation: 'reverse-flow',
    reducedAnimation: 'static-stripes',
    nodeOpacity: 1,
    dimServer: false,
    icon: 'restoring',
  },
  healthy: {
    stroke: 'base',
    tone: 'ok',
    width: 2,
    glow: false,
    cut: false,
    animation: 'heartbeat',
    reducedAnimation: 'none',
    nodeOpacity: 1,
    dimServer: false,
    icon: 'check',
  },
  pending: {
    stroke: 'base',
    tone: 'ok',
    width: 2,
    dash: '6 7',
    glow: false,
    cut: false,
    animation: 'dash-drift',
    reducedAnimation: 'none',
    nodeOpacity: 1,
    dimServer: false,
    icon: 'clock',
  },
  warning: {
    stroke: 'muted',
    tone: 'warn',
    width: 2,
    glow: false,
    cut: false,
    badge: 'warn',
    animation: 'badge-pulse',
    reducedAnimation: 'none',
    nodeOpacity: 1,
    dimServer: false,
    icon: 'alert',
  },
  error: {
    stroke: 'muted',
    tone: 'err',
    width: 2,
    glow: false,
    cut: true,
    badge: 'cut',
    animation: 'cut-shake',
    reducedAnimation: 'none',
    nodeOpacity: 1,
    dimServer: false,
    icon: 'cross',
  },
  offline: {
    stroke: 'faint',
    tone: 'off',
    width: 2,
    dash: '12 8',
    glow: false,
    cut: false,
    badge: 'offline',
    animation: 'none',
    reducedAnimation: 'none',
    nodeOpacity: 1,
    dimServer: true,
    icon: 'unplug',
  },
  disabled: {
    stroke: 'off',
    tone: 'off',
    width: 2,
    dash: '0.1 6',
    glow: false,
    cut: false,
    animation: 'none',
    reducedAnimation: 'none',
    nodeOpacity: 0.5,
    dimServer: false,
    icon: 'pause',
  },
};

export function lineVisual(state: LineState): LineVisual {
  return LINE_VISUALS[state];
}

/** The colour of a tonality: an identity tone, or the grey of disabled lines. */
export function toneColor(tone: LineTone, tones: IdentityTones): string {
  return tone === 'off' ? 'var(--line-off)' : tones[tone];
}

/** The stroke colour of a line in `state` painted with `tones`. */
export function lineColor(state: LineState, tones: IdentityTones): string {
  return toneColor(LINE_VISUALS[state].stroke, tones);
}

/** Colour of the state edge / halo of a node in `state` (calm states use `base`). */
export function nodeAccent(state: LineState, tones: IdentityTones): string {
  return lineColor(state, tones);
}

/**
 * Priority of an aggregated line — a folded server or group (SDD §14.3):
 * restoring > copying > error > offline > warning > pending > healthy > disabled.
 */
export const AGGREGATE_PRIORITY: readonly LineState[] = [
  'restoring',
  'copying',
  'error',
  'offline',
  'warning',
  'pending',
  'healthy',
  'disabled',
];

export function aggregateLineState(states: readonly LineState[]): LineState {
  if (states.length === 0) return 'disabled';
  let best = AGGREGATE_PRIORITY.length - 1;
  for (const s of states) best = Math.min(best, AGGREGATE_PRIORITY.indexOf(s));
  return AGGREGATE_PRIORITY[best] ?? 'disabled';
}

/** Stable pseudo-random stagger so heartbeats never synchronise. */
export function heartbeatDelayS(id: string, periodS: number, staggerS: number): number {
  let h = 0;
  for (let i = 0; i < id.length; i++) h = (h * 31 + id.charCodeAt(i)) >>> 0;
  return -((h % 997) * staggerS) % periodS;
}
