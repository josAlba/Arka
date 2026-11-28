/** Resource node (a branch of a server with several tasks). */
import type { Node, NodeProps } from '@xyflow/react';
import { memo } from 'react';
import { useTranslation } from 'react-i18next';
import { NODE_SIZE, type ResourceNodeData } from '../../model/graph';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { lineVisual } from '../../model/lineStates';
import { useOnRoute } from '../../hooks/useOnRoute';
import { useAlarm } from '../../hooks/useRunSignals';
import { useLowDetail } from '../../hooks/useLowDetail';
import { LowDetail } from './LowDetail';
import { NodeCard } from './NodeCard';
import { ResourceBody } from './ResourceBody';
import { ResourceTooltip } from './ResourceTooltip';

export type ResourceFlowNode = Node<ResourceNodeData, 'resource'>;

function ResourceNodeImpl({ data }: NodeProps<ResourceFlowNode>) {
  const { t } = useTranslation();
  const { resource: r, server, index, closing } = data;
  const lit = useOnRoute({ serverId: server.id, planIds: [r.id] });
  const shakeKey = useAlarm([r.id]);
  const visual = lineVisual(r.lineState);
  const tones = useIdentityTones(r.identity?.hue ?? server.identity.hue);
  const calm = r.lineState === 'healthy' || r.lineState === 'pending';
  const low = useLowDetail();
  return (
    <ResourceTooltip resource={r}>
      <NodeCard
        width={NODE_SIZE.resource.width}
        height={NODE_SIZE.resource.height}
        tones={tones}
        state={r.lineState}
        edgeStrength={calm ? 'subtle' : 'strong'}
        halo={r.lineState === 'copying' || r.lineState === 'restoring'}
        lit={lit}
        opacity={visual.nodeOpacity}
        closing={closing}
        order={index + 1}
        shakeKey={shakeKey}
        target
        label={t('schematic.resource.aria', { title: r.title, server: server.name, state: t(`lineState.${r.lineState}`) })}
      >
        {low ? <LowDetail title={r.title} state={r.lineState} identity={r.identity ?? server.identity} mono={r.kind === 'files'} /> : <ResourceBody resource={r} />}
      </NodeCard>
    </ResourceTooltip>
  );
}

export const ResourceNode = memo(ResourceNodeImpl);
