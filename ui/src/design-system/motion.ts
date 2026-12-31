/**
 * Motion presets — SDD §14.6. Every animation in the app starts here.
 * CSS loops (heartbeat, pending dashes, warning blink, ambient pulse) read the
 * same values through the custom properties written by `applyMotionTokens()`.
 */
import type { Transition } from 'motion/react';

type Bezier = [number, number, number, number];

export const EASE_STANDARD: Bezier = [0.2, 0, 0, 1];

/** 90 ms easeOut — hover, focus, toggles. */
export const instant = { duration: 0.09, ease: 'easeOut' } as const satisfies Transition;

/** 160 ms — menus, tooltips, chips. */
export const quick = { duration: 0.16, ease: EASE_STANDARD } as const satisfies Transition;

/** 280 ms — panels, view changes. */
export const smooth = { duration: 0.28, ease: EASE_STANDARD } as const satisfies Transition;

export const spring = {
  /** Navigation indicator, reordering. */
  snappy: { type: 'spring', stiffness: 500, damping: 35 },
  /** Node expansion, side panel. */
  soft: { type: 'spring', stiffness: 180, damping: 22 },
} as const satisfies Record<string, Transition>;

/** 500 ms easeInOut on `pathLength` — lines appearing. */
export const draw = { duration: 0.5, ease: 'easeInOut' } as const satisfies Transition;

/** Particles on a copying line: speed = f(MB/s), density = f(size). */
export const flow = {
  minSpeedPxS: 38,
  pxPerMBps: 2.6,
  maxSpeedPxS: 360,
  /** Particles per second at the reference density. */
  baseSpawnPerS: 7,
  /** Extra particles per second per GB of source (capped). */
  spawnPerGB: 1.1,
  maxSpawnPerS: 16,
  radiusPx: 2.1,
  /** Particles that can pile up at the Mac end while compressing. */
  funnelCapacity: 14,
  funnelPulseS: 0.9,
} as const;

/** 6 s loop — a flash runs along a healthy line. */
export const heartbeat = { periodS: 6, flashS: 1.3, staggerS: 0.83 } as const;

/** 600 ms — ring closes → ✓ draws → wave (resource + Mac). */
export const celebrate = {
  duration: 0.6,
  ring: { duration: 0.24, ease: EASE_STANDARD },
  check: { duration: 0.18, delay: 0.2, ease: 'easeOut' },
  wave: { duration: 0.6, ease: [0.1, 0.6, 0.3, 1] },
  waveScale: 1.55,
} as const;

/** 300 ms, 3 cycles of ±4 px — error, once. */
export const alarm = {
  duration: 0.3,
  ease: 'easeInOut',
  x: [0, -4, 4, -4, 4, -4, 4, 0],
} as const;

/** 2.4 s easeInOut loop — health dot heartbeat. */
export const ambient = { duration: 2.4, ease: 'easeInOut', repeat: Infinity } as const satisfies Transition;

/** "Probar acceso": dots go to the server and come back while the handshake runs. */
export const handshake = { periodS: 1.4, dots: 3, staggerS: 0.22 } as const;

/** Crossfade between line states. */
export const stateCrossfade = { duration: 0.4, ease: 'easeInOut' } as const satisfies Transition;

/** Warning line: opacity 0.6 ↔ 1 every 2 s. */
export const warnBlink = { periodS: 2, min: 0.6 } as const;

/** Pending line: dashes slowly drifting toward the Mac. */
export const pendingDrift = { periodS: 1.6 } as const;

/** Reduced motion: every animation becomes a short fade. */
export const reduced = { duration: 0.12, ease: 'easeOut' } as const satisfies Transition;

/** Staggered list entrance (30 ms, max 8 items) and node emergence (40 ms). */
export const stagger = { list: 0.03, listMax: 8, nodes: 0.04 } as const;

/** Count-up for live numbers. */
export const countUp = { stiffness: 90, damping: 22 } as const;

/** Progress interpolation between 10 Hz samples. */
export const progressSpring = { stiffness: 120, damping: 26, restDelta: 0.0005 } as const;

/** Picks the reduced variant when needed. */
export function pick<T extends Transition>(full: T, isReduced: boolean): Transition {
  return isReduced ? reduced : full;
}

/**
 * Writes the presets as CSS custom properties (single source of truth). With reduced motion the
 * durations of the CSS transitions collapse to the short fade, as `pick()` does for Motion.
 */
export function applyMotionTokens(isReduced = false, root: HTMLElement = document.documentElement): void {
  const s = (v: number) => `${v}s`;
  const transition = (v: number) => s(isReduced ? Math.min(v, reduced.duration) : v);
  root.style.setProperty('--motion-instant', transition(instant.duration));
  root.style.setProperty('--motion-quick', transition(quick.duration));
  root.style.setProperty('--motion-smooth', transition(smooth.duration));
  root.style.setProperty('--motion-draw', transition(draw.duration));
  root.style.setProperty('--motion-reduced', s(reduced.duration));
  root.style.setProperty('--motion-heartbeat', s(heartbeat.periodS));
  root.style.setProperty('--motion-warn', s(warnBlink.periodS));
  root.style.setProperty('--motion-warn-min', String(warnBlink.min));
  root.style.setProperty('--motion-pending', s(pendingDrift.periodS));
  root.style.setProperty('--motion-ambient', s(ambient.duration));
  root.style.setProperty('--motion-crossfade', transition(stateCrossfade.duration));
  root.style.setProperty('--ease-standard', `cubic-bezier(${EASE_STANDARD.join(',')})`);
}
