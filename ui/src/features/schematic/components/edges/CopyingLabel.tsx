import { motion, useSpring, useTransform } from 'motion/react';
import { useEffect } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { progressSpring } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { formatPercent, formatThroughput } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { progressFraction, useLiveStore } from '@/lib/live-store';

/**
 * Floating "62 % · 48 MB/s" on a copying line. On an aggregated line (folded server or
 * group) with several copies, the throughput is the sum and the percentage the bytes of all.
 */
export function CopyingLabel({
  planIds,
  x,
  y,
  dimmed,
  color,
}: {
  planIds: readonly string[];
  x: number;
  y: number;
  dimmed: boolean;
  /** Identity colour of the line (its `vivid` tone). */
  color?: string;
}) {
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const active = useLiveStore(useShallow((s) => planIds.map((id) => s.progressByPlan[id]).filter((p) => p !== undefined)));
  const progress =
    active.length <= 1
      ? active[0]
      : {
          throughputBps: active.reduce((sum, p) => sum + p.throughputBps, 0),
          bytesDone: active.reduce((sum, p) => sum + p.bytesDone, 0),
          bytesTotal: active.every((p) => p.bytesTotal) ? active.reduce((sum, p) => sum + (p.bytesTotal ?? 0), 0) : undefined,
          completion: active.every((p) => p.completion !== undefined)
            ? active.reduce((sum, p) => sum + progressFraction(p) * Math.max(1, p.bytesTotal ?? 1), 0)
              / active.reduce((sum, p) => sum + Math.max(1, p.bytesTotal ?? 1), 0) * 10_000
            : undefined,
        };
  const fraction = progress ? progressFraction(progress) : 0;
  const spring = useSpring(fraction, progressSpring);
  const percent = useTransform(spring, (v) => formatPercent(v, locale));
  useEffect(() => {
    if (reduced) spring.jump(fraction);
    else spring.set(fraction);
  }, [fraction, reduced, spring]);

  if (!progress) return null;
  return (
    <div
      className="nodrag nopan pointer-events-none absolute"
      style={{
        transform: `translate(-50%, -50%) translate(${x}px, ${y - 16}px)`,
        opacity: dimmed ? 0.3 : 1,
        transition: 'opacity var(--motion-quick) var(--ease-standard)',
      }}
    >
      <div
        className="num flex items-center gap-1.5 rounded-full border bg-bg-1/90 px-2 py-0.5 text-[11px] font-semibold shadow-node backdrop-blur-sm"
        style={{ color: color ?? 'var(--line-active)', borderColor: color ?? 'var(--border-2)', transition: 'color 400ms, border-color 400ms' }}
      >
        <motion.span>{percent}</motion.span>
        <span className="text-fg-3">·</span>
        <span className="text-fg-2">{formatThroughput(progress.throughputBps, locale)}</span>
      </div>
    </div>
  );
}
