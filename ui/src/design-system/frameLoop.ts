/**
 * One shared requestAnimationFrame for every JS-driven loop (particles, node tweens).
 * It stops when nobody listens and pauses while the app is hidden (`visibilitychange` or a
 * hidden Tauri window, see `lib/visibility`), as SDD §14.7 requires.
 */
import { isAppVisible, subscribeAppVisibility } from '@/lib/visibility';

type FrameListener = (dtMs: number, now: number) => void;

const listeners = new Set<FrameListener>();
let rafId: number | null = null;
let last = 0;

function frame(now: number) {
  const dt = last === 0 ? 16 : Math.min(64, now - last);
  last = now;
  for (const listener of listeners) listener(dt, now);
  rafId = listeners.size > 0 && isAppVisible() ? requestAnimationFrame(frame) : null;
}

function ensureRunning() {
  if (rafId === null && listeners.size > 0 && isAppVisible()) {
    last = 0;
    rafId = requestAnimationFrame(frame);
  }
}

subscribeAppVisibility((visible) => {
  if (visible) {
    ensureRunning();
  } else if (rafId !== null) {
    cancelAnimationFrame(rafId);
    rafId = null;
  }
});

export function subscribeFrame(listener: FrameListener): () => void {
  listeners.add(listener);
  ensureRunning();
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0 && rafId !== null) {
      cancelAnimationFrame(rafId);
      rafId = null;
    }
  };
}
