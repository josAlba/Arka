/**
 * Group container (SDD §14.3): a rounded area with a thin border of the group colour and a
 * barely tinted background, behind its servers. "Sin grupo" has no colour (dashed). While a
 * server is dragged over it, it lights up in its colour.
 */
import type { Node, NodeProps } from '@xyflow/react';
import { AnimatePresence, motion } from 'motion/react';
import { memo } from 'react';
import { useTranslation } from 'react-i18next';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { quick, reduced as reducedPreset, smooth } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { EMPTY_GROUP_BODY, GROUP_PADDING, type GroupNodeData } from '../../model/graph';
import { onRoute } from '../../model/highlight';
import { useSchematicUi } from '../../store';
import { GroupHeader } from './GroupHeader';

export type GroupFlowNode = Node<GroupNodeData, 'serverGroup'>;

function GroupNodeImpl({ data, width, height }: NodeProps<GroupFlowNode>) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const { key, group, servers, resources, aggregate } = data;
  const toggle = useSchematicUi((s) => s.toggleGroupCollapsed);
  const target = useSchematicUi((s) => s.dropTarget === key);
  const lifted = useSchematicUi((s) => s.reorder?.key === key);
  const lit = useSchematicUi((s) => !s.hover || servers.some((sv) => onRoute(s.hover, { serverId: sv.id })));
  const tones = useIdentityTones(group?.identity.hue);
  const color = group ? tones.base : 'var(--fg-3)';
  const w = width ?? 0;
  const h = height ?? 0;

  return (
    <motion.div
      className="relative"
      style={{ width: w, height: h }}
      initial={{ opacity: 0 }}
      animate={{ opacity: lit ? 1 : 0.45 }}
      transition={reduced ? reducedPreset : smooth}
    >
      {/* The empty area moves the group (SDD §14.3 "Disposición personal"). */}
      <div
        aria-hidden
        title={t('groups.header.move', { name: group?.name ?? t('groups.ungrouped') })}
        className="absolute inset-0 cursor-grab rounded-[22px] transition-[background-color,border-color,opacity] duration-200 active:cursor-grabbing"
        style={{
          border: group
            ? `1px solid ${target ? color : `${color}61`}`
            : `1px dashed color-mix(in oklab, var(--fg-3) ${target ? 90 : 45}%, transparent)`,
          background: group ? (target ? tones.halo : tones.tint) : target ? 'var(--surface-hover)' : 'transparent',
          opacity: lifted ? 0.7 : 1,
        }}
      />
      {target && !reduced && (
        <motion.div
          aria-hidden
          className="absolute inset-0 rounded-[22px]"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          transition={quick}
          style={{ boxShadow: `0 0 0 3px ${tones.halo}, 0 0 40px -8px ${tones.glow}` }}
        />
      )}
      <div className="absolute inset-x-0 top-1" style={{ pointerEvents: 'none' }}>
        <GroupHeader
          group={group}
          serverCount={servers.length}
          taskCount={resources.length}
          aggregate={aggregate}
          folded={false}
          onToggleFold={group ? () => toggle(key, reduced) : undefined}
        />
      </div>
      {servers.length === 0 && (
        <div
          className="absolute grid place-items-center rounded-[14px] border border-dashed border-border-2 px-4 text-center text-xs text-fg-3"
          style={{ left: GROUP_PADDING.left, right: GROUP_PADDING.right, top: GROUP_PADDING.top, height: EMPTY_GROUP_BODY }}
        >
          {group ? t('groups.header.empty') : t('groups.header.emptyDrop')}
        </div>
      )}
      <AnimatePresence>
        {target && (
          <motion.span
            initial={{ opacity: 0, y: reduced ? 0 : 4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : quick}
            className="absolute right-4 bottom-3 rounded-full border px-2.5 py-0.5 text-[11px] font-medium"
            style={{ borderColor: color, color, background: 'var(--bg-1)' }}
          >
            {t('groups.header.dropHere')}
          </motion.span>
        )}
      </AnimatePresence>
    </motion.div>
  );
}

export const GroupNode = memo(GroupNodeImpl);
