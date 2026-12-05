/**
 * A volume mounted that Arka does not know yet (SDD §14.3): a ghost node
 * "¿Usar KINGSTON como destino?" that opens the destination wizard with it preselected.
 */
import type { Node, NodeProps } from '@xyflow/react';
import { Plus } from 'lucide-react';
import { motion } from 'motion/react';
import { memo } from 'react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { formatBytes } from '@/lib/format';
import { useVolumeFreeBytes } from '@/lib/ipc-destinations';
import { useLocale } from '@/lib/hooks';
import { DestinationIcon } from '@/features/destinations/components/DestinationIcon';
import { NODE_SIZE, type GhostNodeData } from '../../model/graph';
import { useOnRoute } from '../../hooks/useOnRoute';

export type GhostFlowNode = Node<GhostNodeData, 'ghost'>;

function GhostVolumeNodeImpl({ data }: NodeProps<GhostFlowNode>) {
  const { t } = useTranslation('destinations');
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const v = data.volume;
  // Free space changes every few seconds: it lives outside the graph, so it never re-tweens it.
  const free = useVolumeFreeBytes(v.uuid).data;
  const lit = useOnRoute({ destinationId: `ghost:${v.uuid}` });
  return (
    <motion.div
      initial={reduced ? { opacity: 0 } : { x: 56, opacity: 0 }}
      animate={{ x: 0, opacity: lit ? 1 : 0.3 }}
      transition={reduced ? reducedPreset : { ...spring.soft, delay: 0.15 + data.index * 0.05 }}
      className="node-card group flex cursor-pointer items-center gap-3 rounded-node border border-dashed border-border-2 px-3.5 text-left text-fg-2 transition-[color,border-color,background-color] duration-150 hover:border-fg-3 hover:bg-hover hover:text-fg-1"
      style={{ width: NODE_SIZE.ghost.width, height: NODE_SIZE.ghost.height }}
      role="button"
      data-testid={`ghost-volume-${v.uuid}`}
    >
      <span className="relative grid size-8 shrink-0 place-items-center rounded-full border border-border-2">
        <DestinationIcon kind={v.suggestedKind} size={15} />
        <span className="absolute -right-1 -bottom-1 grid size-4 place-items-center rounded-full bg-bg-2 ring-1 ring-border-2 transition-transform duration-150 group-hover:scale-110">
          <Plus size={10} aria-hidden />
        </span>
      </span>
      <span className="flex min-w-0 flex-col">
        <span className="line-clamp-2 text-sm leading-snug font-medium">{t('schematic.ghost', { name: v.name })}</span>
        <span className="num truncate text-xs text-fg-3">
          {t('schematic.ghostHint', { fs: v.fileSystem.toUpperCase(), free: formatBytes(free ?? 0, locale) })}
        </span>
      </span>
    </motion.div>
  );
}

export const GhostVolumeNode = memo(GhostVolumeNodeImpl);
