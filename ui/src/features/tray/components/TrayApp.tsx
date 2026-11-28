/**
 * The quick panel as its own page of the Vite app (SDD §14.15): the `tray-panel` window loads
 * `index.html` with `window.__ARKA_VIEW__ = 'tray'` (in the browser, `?view=tray`), and
 * `main.tsx` lazy-loads this entry instead of the whole app. It shares the backend port, the
 * design system and the live stores; it refetches when shown and whenever a read model
 * changes, reports its height (the window follows, up to 520 px) and closes with Escape.
 */
import { QueryClient, QueryClientProvider, useQueryClient } from '@tanstack/react-query';
import { MotionConfig } from 'motion/react';
import { useEffect, useRef, useState } from 'react';
import { TooltipProvider } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useTheme } from '@/design-system/useTheme';
import { getBackend, useBackendEvents } from '@/lib/ipc';
import { trayKeys } from '@/lib/ipc-tray';
import { TrayPanel } from './TrayPanel';

/** Refetch on show and after every invalidation (the panel summarises every read model). */
function useTrayRefresh(): void {
  const queryClient = useQueryClient();
  useEffect(() => {
    const backend = getBackend();
    let timer: ReturnType<typeof setTimeout> | null = null;
    const refresh = () => {
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => void queryClient.invalidateQueries({ queryKey: trayKeys.all }), 150);
    };
    const offs = [backend.onReadModelInvalidated(refresh), backend.onRunState(refresh), backend.onRestoreState(refresh)];
    window.addEventListener('focus', refresh);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') void backend.hideTrayPanel();
    };
    window.addEventListener('keydown', onKey);
    return () => {
      offs.forEach((off) => off());
      window.removeEventListener('focus', refresh);
      window.removeEventListener('keydown', onKey);
      if (timer) clearTimeout(timer);
    };
  }, [queryClient]);
}

/** The window takes the height of the content. */
function useReportHeight(ref: React.RefObject<HTMLDivElement | null>): void {
  useEffect(() => {
    const el = ref.current;
    if (!el || typeof ResizeObserver === 'undefined') return;
    let last = 0;
    const observer = new ResizeObserver(() => {
      const h = Math.ceil(el.getBoundingClientRect().height);
      if (h > 0 && Math.abs(h - last) >= 1) {
        last = h;
        void getBackend().resizeTrayPanel(h);
      }
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [ref]);
}

function TrayRoot() {
  useBackendEvents();
  useTrayRefresh();
  const { theme } = useTheme();
  const { reduced } = useMotionPreference();
  const ref = useRef<HTMLDivElement>(null);
  useReportHeight(ref);
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    document.documentElement.dataset.motion = reduced ? 'reduced' : 'full';
    document.documentElement.dataset.view = 'tray';
  }, [theme, reduced]);
  return (
    <MotionConfig reducedMotion={reduced ? 'always' : 'never'}>
      <div ref={ref} className="w-[360px] overflow-hidden">
        <TrayPanel />
      </div>
    </MotionConfig>
  );
}

export function TrayApp() {
  const [queryClient] = useState(() => new QueryClient({ defaultOptions: { queries: { retry: 1, refetchOnWindowFocus: false } } }));
  return (
    <QueryClientProvider client={queryClient}>
      <TooltipProvider delayDuration={350}>
        <TrayRoot />
      </TooltipProvider>
    </QueryClientProvider>
  );
}
