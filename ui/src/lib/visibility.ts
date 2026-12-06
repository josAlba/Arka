/**
 * Whether the app is actually visible (SDD §14.7): the document is not `hidden` and, under
 * Tauri, the window is visible too. Hiding the window pauses React Query refetches and the
 * live progress rendering; showing it resumes both. `frameLoop` reads the same flag, so the
 * shared rAF also stops when the window is hidden without a `visibilitychange`.
 */
import { focusManager } from '@tanstack/react-query';
import { useSyncExternalStore } from 'react';

let visible = true;
const listeners = new Set<(visible: boolean) => void>();

export function isAppVisible(): boolean {
  return visible;
}

export function setAppVisible(next: boolean): void {
  if (visible === next) return;
  visible = next;
  // `refetchOnWindowFocus` and the `refetchInterval` ticks use this: a hidden app skips them
  // (no `refetchIntervalInBackground`) and they resume when it is shown again.
  focusManager.setFocused(next);
  if (typeof document !== 'undefined') document.documentElement.dataset.hidden = String(!next);
  for (const listener of listeners) listener(next);
}

export function subscribeAppVisibility(listener: (visible: boolean) => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** `true` while the app is visible; re-renders the caller when it changes. */
export function useAppVisibility(): boolean {
  return useSyncExternalStore(
    (listener) => subscribeAppVisibility(() => listener()),
    isAppVisible,
    () => true,
  );
}

/**
 * Starts watching the document and, under Tauri, the window. Returns the cleanup. Call it once
 * at the root (it is idempotent enough for StrictMode: every call owns its own listeners).
 */
export function startVisibilityWatcher(): () => void {
  const documentVisible = () => typeof document === 'undefined' || document.visibilityState !== 'hidden';
  let windowVisible = true;
  let disposed = false;
  let unlisten: (() => void) | undefined;

  const sync = () => setAppVisible(documentVisible() && windowVisible);

  document.addEventListener('visibilitychange', sync);

  // A Tauri window can be hidden with the webview still reporting a "visible" document.
  if (typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window) {
    void import('@tauri-apps/api/window')
      .then(async ({ getCurrentWindow }) => {
        const current = getCurrentWindow();
        const refresh = async () => {
          try {
            windowVisible = await current.isVisible();
          } catch {
            windowVisible = true;
          }
          sync();
        };
        const off = await current.onFocusChanged(() => {
          void refresh();
        });
        if (disposed) off();
        else unlisten = off;
        await refresh();
      })
      .catch(() => {
        // Not in a Tauri window (a plain browser preview): the document is enough.
      });
  }

  sync();
  return () => {
    disposed = true;
    document.removeEventListener('visibilitychange', sync);
    unlisten?.();
  };
}
