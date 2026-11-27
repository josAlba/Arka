/**
 * One shared requestAnimationFrame for every JS-driven loop (particles today).
 * It stops when nobody listens and pauses while the document is hidden
 * (`visibilitychange`), as SDD §14.7 requires.
 */
type FrameListener = (dtMs: number, now: number) => void;

const listeners = new Set<FrameListener>();
let rafId: number | null = null;
let last = 0;

function hidden(): boolean {
  return typeof document !== 'undefined' && document.visibilityState === 'hidden';
}

function frame(now: number) {
  const dt = last === 0 ? 16 : Math.min(64, now - last);
  last = now;
  for (const listener of listeners) listener(dt, now);
  rafId = listeners.size > 0 && !hidden() ? requestAnimationFrame(frame) : null;
}

function ensureRunning() {
  if (rafId === null && listeners.size > 0 && !hidden()) {
    last = 0;
    rafId = requestAnimationFrame(frame);
  }
}

if (typeof document !== 'undefined') {
  document.addEventListener('visibilitychange', () => {
    document.documentElement.dataset.hidden = String(hidden());
    if (hidden()) {
      if (rafId !== null) cancelAnimationFrame(rafId);
      rafId = null;
    } else {
      ensureRunning();
    }
  });
}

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
