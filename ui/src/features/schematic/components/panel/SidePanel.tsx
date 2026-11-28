/**
 * Side panel with a shared-layout entrance: it grows out of the clicked node
 * (FLIP from the node's rect, `spring.soft`) and its content fades in after.
 */
import { motion, useAnimate } from 'motion/react';
import { useLayoutEffect, type ReactNode } from 'react';
import { reduced as reducedPreset, smooth, spring } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { OriginRect } from '../../store';

export function SidePanel({ origin, label, children }: { origin: OriginRect | null; label: string; children: ReactNode }) {
  const { reduced } = useMotionPreference();
  const [scope, animate] = useAnimate<HTMLElement>();

  useLayoutEffect(() => {
    const el = scope.current;
    if (!el) return;
    if (reduced || !origin) {
      void animate(el, { opacity: [0, 1], x: reduced ? 0 : [24, 0] }, reduced ? reducedPreset : smooth);
      return;
    }
    const to = el.getBoundingClientRect();
    const dx = origin.x - to.left;
    const dy = origin.y - to.top;
    const sx = origin.width / to.width;
    const sy = origin.height / to.height;
    void animate(
      el,
      { x: [dx, 0], y: [dy, 0], scaleX: [sx, 1], scaleY: [sy, 1], opacity: [0.85, 1] },
      { ...spring.soft, opacity: { duration: 0.12 } },
    );
    // origin is captured once per open: re-running would replay the entrance.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <motion.aside
      ref={scope}
      aria-label={label}
      exit={reduced ? { opacity: 0, transition: reducedPreset } : { opacity: 0, x: 28, transition: smooth }}
      style={{ transformOrigin: '0 0', top: 16, bottom: 'calc(var(--dock-h, 0px) + 16px)' }}
      className="absolute right-4 z-30 bg-bg-1/95 backdrop-blur-xl flex w-[420px] flex-col overflow-hidden rounded-lg border border-border-2 shadow-float"
    >
      <motion.div
        initial={{ opacity: 0 }}
        animate={{ opacity: 1 }}
        transition={reduced ? reducedPreset : { ...smooth, delay: 0.14 }}
        className="flex min-h-0 flex-1 flex-col"
      >
        {children}
      </motion.div>
    </motion.aside>
  );
}
