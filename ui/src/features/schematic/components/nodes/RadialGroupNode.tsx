/**
 * A group in Radial (SDD §14.3): an annular sector of the ring, in the group colour (a thin
 * border and a barely tinted fill; "Sin grupo" dashed and uncoloured), behind its servers and
 * their satellites, with its label just outside the arc. The sector is a backdrop: only the
 * label takes the pointer (fold, menu). It follows its members wherever they are.
 */
import type { Node, NodeProps } from '@xyflow/react';
import { motion } from 'motion/react';
import { memo } from 'react';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { reduced as reducedPreset, smooth } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { GroupNodeData } from '../../model/graph';
import { onRoute } from '../../model/highlight';
import type { XY } from '../../model/layout';
import { SECTOR_LABEL, sectorPath, type Sector } from '../../model/radialLayout';
import { useSchematicUi } from '../../store';
import { GroupHeader } from './GroupHeader';

export interface RadialGroupNodeData extends GroupNodeData {
  sector: Sector;
  /** Top-left of the node in flow coordinates (the sector is drawn relative to it). */
  origin: XY;
}

export type RadialGroupFlowNode = Node<RadialGroupNodeData, 'radialGroup'>;

function RadialGroupNodeImpl({ data, width, height }: NodeProps<RadialGroupFlowNode>) {
  const { reduced } = useMotionPreference();
  const { key, group, servers, resources, aggregate, sector, origin } = data;
  const toggle = useSchematicUi((s) => s.toggleGroupCollapsed);
  const lit = useSchematicUi((s) => !s.hover || servers.some((sv) => onRoute(s.hover, { serverId: sv.id })));
  const tones = useIdentityTones(group?.identity.hue);
  const w = width ?? 0;
  const h = height ?? 0;
  const label = { x: sector.label.x - origin.x, y: sector.label.y - origin.y };

  return (
    <motion.div
      className="relative"
      style={{ width: w, height: h, pointerEvents: 'none' }}
      initial={{ opacity: 0 }}
      animate={{ opacity: lit ? 1 : 0.45 }}
      transition={reduced ? reducedPreset : smooth}
      data-radial-group={key}
    >
      <svg width={w} height={h} className="absolute inset-0 overflow-visible" aria-hidden>
        <path
          d={sectorPath(sector, origin)}
          fill={group ? tones.tint : 'transparent'}
          fillOpacity={0.24}
          stroke={group ? tones.base : 'var(--fg-3)'}
          strokeOpacity={group ? 0.38 : 0.45}
          strokeWidth={1}
          strokeDasharray={group ? undefined : '5 5'}
          strokeLinejoin="round"
        />
      </svg>
      <div
        className="glass absolute rounded-full border shadow-float"
        style={{
          left: label.x,
          top: label.y,
          height: SECTOR_LABEL.height,
          maxWidth: SECTOR_LABEL.width,
          transform: 'translate(-50%, -50%)',
          borderColor: group ? `${tones.base}61` : 'var(--border-2)',
          pointerEvents: 'auto',
        }}
        data-testid={`radial-group-label-${key}`}
      >
        <GroupHeader
          group={group}
          serverCount={servers.length}
          taskCount={resources.length}
          aggregate={aggregate}
          folded={false}
          compact
          stateBadge
          reorderable={false}
          onToggleFold={group ? () => toggle(key, reduced) : undefined}
        />
      </div>
    </motion.div>
  );
}

export const RadialGroupNode = memo(RadialGroupNodeImpl);
