/** Animated treemap of the resource contents (tables by size / files by type). */
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, spring, stagger } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { BreakdownItemDto } from '@/lib/contracts';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { squarify } from '../../model/treemap';

const W = 380;
const H = 132;
const GAP = 2;

export function Breakdown({ items }: { items: BreakdownItemDto[] }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const rects = squarify(items, (i) => i.bytes, W, H);
  const max = Math.max(...items.map((i) => i.bytes));

  return (
    <div className="relative w-full overflow-hidden rounded-sm" style={{ aspectRatio: `${W} / ${H}` }} role="list">
      {rects.map((r, i) => {
        const share = r.item.bytes / max;
        const big = r.w > 70 && r.h > 34;
        return (
          <motion.div
            role="listitem"
            key={r.item.label}
            aria-label={`${r.item.label}: ${formatBytes(r.item.bytes, locale)}`}
            title={`${r.item.label} · ${formatBytes(r.item.bytes, locale)}${r.item.items !== undefined ? ` · ${t('schematic.resource.files', { count: r.item.items })}` : ''}`}
            initial={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.85 }}
            animate={{ opacity: 1, scale: 1 }}
            transition={reduced ? reducedPreset : { ...spring.soft, delay: 0.2 + i * stagger.list }}
            className="absolute flex flex-col justify-end overflow-hidden rounded-[6px] p-2"
            style={{
              left: `${(r.x / W) * 100}%`,
              top: `${(r.y / H) * 100}%`,
              width: `calc(${(r.w / W) * 100}% - ${GAP}px)`,
              height: `calc(${(r.h / H) * 100}% - ${GAP}px)`,
              background: `color-mix(in oklab, var(--line-active) ${Math.round(10 + share * 26)}%, var(--bg-2))`,
              transformOrigin: 'top left',
            }}
          >
            {big && (
              <>
                <span className="truncate text-xs font-medium text-fg-1">{r.item.label}</span>
                <span className="num truncate text-[11px] text-fg-2">{formatBytes(r.item.bytes, locale)}</span>
              </>
            )}
          </motion.div>
        );
      })}
    </div>
  );
}
