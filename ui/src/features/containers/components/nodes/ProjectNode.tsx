/** A compose project (two or more containers with the same label); it can be folded. */
import type { Node, NodeProps } from '@xyflow/react';
import { ChevronRight, Layers } from 'lucide-react';
import { motion } from 'motion/react';
import { memo } from 'react';
import { useTranslation } from 'react-i18next';
import { identityTones } from '@/design-system/identity';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useTheme } from '@/design-system/useTheme';
import { NodeCard } from '@/features/schematic/components/nodes/NodeCard';
import { SIZE, type ProjectNodeData } from '../../model/graph';
import { STATUS_META } from '../../model/status';
import { useContainersUi } from '../../store';
import { StatusLabel } from '../StatusLabel';

export type ContainerProjectFlowNode = Node<ProjectNodeData, 'cproject'>;

function ProjectNodeImpl({ data }: NodeProps<ContainerProjectFlowNode>) {
  const { t } = useTranslation('containers');
  const { reduced } = useMotionPreference();
  const { theme } = useTheme();
  const toggleFold = useContainersUi((s) => s.toggleFold);
  const key = `p:${data.serverId}:${data.project}`;
  const tones = identityTones(null, theme);
  return (
    <NodeCard
      width={SIZE.project.width}
      height={SIZE.project.height}
      tones={tones}
      state={STATUS_META[data.status].line}
      edgeStrength="subtle"
      lit
      target
      opacity={data.live ? 1 : 0.5}
      desaturate={!data.live}
      label={t('project.aria', { name: data.project, count: data.containers.length, state: t(`status.${data.status}`) })}
    >
      <div className="flex h-full flex-col justify-center gap-1 py-2.5 pr-2.5 pl-4">
        <div className="flex items-center gap-2">
          <Layers size={14} className="shrink-0 text-fg-3" aria-hidden />
          <h3 className="min-w-0 flex-1 truncate text-sm font-semibold text-fg-1">{data.project}</h3>
          <span className="rounded-[5px] border border-border-1 px-1.5 text-[10px] font-medium tracking-wide text-fg-3 uppercase">
            {t('project.compose')}
          </span>
          <button
            type="button"
            className="nodrag grid size-6 place-items-center rounded-[6px] text-fg-3 transition-colors hover:bg-hover hover:text-fg-1"
            aria-expanded={!data.folded}
            aria-label={t(data.folded ? 'server.unfold' : 'server.fold', { name: data.project })}
            onClick={(e) => {
              e.stopPropagation();
              toggleFold(key);
            }}
          >
            <motion.span animate={{ rotate: data.folded ? 0 : 90 }} transition={reduced ? reducedPreset : spring.snappy} className="grid place-items-center">
              <ChevronRight size={14} aria-hidden />
            </motion.span>
          </button>
        </div>
        <div className="flex items-center justify-between gap-2 pl-[22px] text-xs">
          <span className="text-fg-3">{t('project.containers', { count: data.containers.length })}</span>
          <StatusLabel status={data.status} size={11} />
        </div>
      </div>
    </NodeCard>
  );
}

export const ContainerProjectNode = memo(ProjectNodeImpl);
