/**
 * A folded group (SDD §14.3): one compact node — name, counts and mini state indicators —
 * with one aggregated line to the Mac in the colour of the group (particles and summed
 * throughput while it copies).
 */
import type { Node, NodeProps } from '@xyflow/react';
import { memo } from 'react';
import { useTranslation } from 'react-i18next';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import type { LineState } from '@/lib/contracts';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { NODE_SIZE, groupRouteId, type FoldedGroupNodeData } from '../../model/graph';
import { AGGREGATE_PRIORITY } from '../../model/lineStates';
import { useOnRoute } from '../../hooks/useOnRoute';
import { useAlarm } from '../../hooks/useRunSignals';
import { useSchematicUi } from '../../store';
import { StateIcon } from '../StateIcon';
import { GroupHeader } from './GroupHeader';
import { NodeCard } from './NodeCard';

export type FoldedFlowNode = Node<FoldedGroupNodeData, 'folded'>;

function FoldedGroupNodeImpl({ data, width }: NodeProps<FoldedFlowNode>) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const { key, group, servers, resources, aggregate } = data;
  const toggle = useSchematicUi((s) => s.toggleGroupCollapsed);
  const target = useSchematicUi((s) => s.dropTarget === key);
  // Radial has no column of groups to reorder: no grip there.
  const reorderable = useSchematicUi((s) => s.layoutMode !== 'radial');
  const planIds = resources.map((r) => r.id);
  const lit = useOnRoute({ serverId: groupRouteId(key), planIds });
  const shakeKey = useAlarm(planIds);
  const counts = new Map<LineState, number>();
  for (const r of resources) counts.set(r.lineState, (counts.get(r.lineState) ?? 0) + 1);
  const states = AGGREGATE_PRIORITY.filter((s) => counts.has(s));
  const tones = useIdentityTones(group.identity.hue);
  const color = tones.base;
  const calm = aggregate === 'healthy' || aggregate === 'pending' || aggregate === 'disabled';

  return (
    <NodeCard
      width={width ?? NODE_SIZE.folded.width}
      height={NODE_SIZE.folded.height}
      tones={tones}
      state={aggregate}
      edgeStrength={calm ? 'subtle' : 'strong'}
      halo={aggregate === 'copying' || aggregate === 'restoring'}
      lit={lit}
      shakeKey={shakeKey}
      label={t('groups.folded.aria', {
        name: group.name,
        servers: t('groups.servers', { count: servers.length }),
        tasks: t('groups.tasks', { count: resources.length }),
        state: t(`lineState.${aggregate}`),
      })}
      style={{
        borderColor: target ? color : `${color}73`,
        background: `linear-gradient(90deg, ${tones.tint}, transparent 60%), var(--bg-2)`,
        ...(target && !reduced ? { boxShadow: `0 0 0 3px ${tones.halo}, var(--shadow-node)` } : {}),
      }}
    >
      <div className="flex h-full flex-col pl-1">
        <GroupHeader group={group} serverCount={servers.length} taskCount={resources.length} aggregate={aggregate} folded reorderable={reorderable} onToggleFold={() => toggle(key, reduced)} />
        <ul aria-label={t('groups.folded.states')} className="flex items-center gap-1.5 pr-4 pl-[38px]">
          {states.map((s) => (
            <li
              key={s}
              title={t(`lineState.${s}`)}
              className="num flex h-6 items-center gap-1 rounded-full border border-border-1 bg-bg-0/40 px-2 text-[11px] text-fg-2"
            >
              <StateIcon state={s} size={11} />
              <span>{counts.get(s)}</span>
              <span className="sr-only">{t(`lineState.${s}`)}</span>
            </li>
          ))}
          <li className="num ml-auto text-xs whitespace-nowrap text-fg-3">
            {t('groups.folded.space', { size: formatBytes(resources.reduce((sum, r) => sum + r.storedBytes, 0), locale) })}
          </li>
        </ul>
      </div>
    </NodeCard>
  );
}

export const FoldedGroupNode = memo(FoldedGroupNodeImpl);
