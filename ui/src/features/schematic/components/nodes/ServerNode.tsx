/**
 * Server node: name, host, health dot with heartbeat, latency, access icons and
 * a quick switch for all its tasks. With one task the resource is integrated
 * (merged); with several it opens in branches or folds into one line.
 */
import type { Node, NodeProps } from '@xyflow/react';
import { ChevronRight } from 'lucide-react';
import { motion } from 'motion/react';
import { memo } from 'react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { Switch, Tooltip } from '@/design-system/primitives';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { ServerRestoreWave } from '@/features/restore/components/ServerRestoreWave';
import { ContainerBadge } from '@/features/containers/components/ContainerBadge';
import { SpaceBadge } from '@/features/alerts/space/SpaceBadge';
import { IdentityMark } from '@/shell/IdentityMark';
import { errorText } from '@/lib/errors';
import { useSetPlanEnabled } from '@/lib/ipc';
import { useLiveHealth, withLiveHealth } from '@/lib/server-health';
import { useToasts } from '@/shell/toasts';
import { formatClock, formatLatency } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { NODE_SIZE, type ServerNodeData } from '../../model/graph';
import { useOnRoute } from '../../hooks/useOnRoute';
import { useAlarm } from '../../hooks/useRunSignals';
import { useLowDetail } from '../../hooks/useLowDetail';
import { LowDetail } from './LowDetail';
import { useSchematicUi } from '../../store';
import { AccessChips } from '../AccessChips';
import { HealthDot } from '../HealthDot';
import { StateIcon } from '../StateIcon';
import { NodeCard } from './NodeCard';
import { ResourceBody } from './ResourceBody';
import { ResourceTooltip } from './ResourceTooltip';

export type ServerFlowNode = Node<ServerNodeData, 'server'>;

function ServerNodeImpl({ data }: NodeProps<ServerFlowNode>) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const { server: readModel, resources, mode, aggregate } = data;
  // `server://health` lives in its own per-server store: only this node re-renders on a probe.
  const liveHealth = useLiveHealth(readModel.id);
  const server = withLiveHealth(readModel, liveHealth);
  const toggleCollapsed = useSchematicUi((s) => s.toggleCollapsed);
  const setEnabled = useSetPlanEnabled();
  const toast = useToasts((s) => s.push);
  const planIds = resources.map((r) => r.id);
  const lit = useOnRoute({ serverId: server.id, planIds });
  const shakeKey = useAlarm(planIds);
  const tones = useIdentityTones(server.identity.hue);
  const merged = mode === 'merged' ? resources[0] : undefined;
  const size = mode === 'merged' ? NODE_SIZE.merged : NODE_SIZE.server;
  const allEnabled = resources.length > 0 && resources.every((r) => r.enabled);
  const allDisabled = resources.every((r) => !r.enabled);
  const offline = server.health === 'offline';
  const calm = aggregate === 'healthy' || aggregate === 'pending';
  const low = useLowDetail();

  const toggleAll = (enabled: boolean) => {
    for (const r of resources) {
      if (r.enabled === enabled) continue;
      // `mutate` callbacks only fire for the last call: report each failure through its promise.
      setEnabled.mutateAsync({ planId: r.id, enabled }).catch((e: unknown) =>
        toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }),
      );
    }
  };

  const header = (
    <div className="flex flex-col gap-1.5 py-3 pr-3 pl-5" data-server-header>
      <div className="flex items-center gap-2">
        <IdentityMark identity={server.identity} accesses={server.accesses} size={26} state={aggregate} badge />
        <h2 className="min-w-0 flex-1 truncate text-[15px] font-semibold tracking-[-0.01em] text-fg-1">{server.name}</h2>
        {resources.length > 0 && (
          <Switch checked={allEnabled} onCheckedChange={toggleAll} label={t('schematic.server.toggleAll', { name: server.name })} />
        )}
        {mode !== 'merged' && (
          <Tooltip content={t(mode === 'collapsed' ? 'schematic.server.expand' : 'schematic.server.collapse', { name: server.name })}>
            <button
              type="button"
              className="nodrag grid size-6 place-items-center rounded-[6px] text-fg-3 transition-colors hover:bg-hover hover:text-fg-1"
              aria-expanded={mode === 'branch'}
              aria-label={t(mode === 'collapsed' ? 'schematic.server.expand' : 'schematic.server.collapse', { name: server.name })}
              onClick={(e) => {
                e.stopPropagation();
                toggleCollapsed(server.id, reduced);
              }}
            >
              <motion.span
                animate={{ rotate: mode === 'collapsed' ? 0 : 90 }}
                transition={reduced ? reducedPreset : spring.snappy}
                className="grid place-items-center"
              >
                <ChevronRight size={15} aria-hidden />
              </motion.span>
            </button>
          </Tooltip>
        )}
      </div>
      <div className="num flex items-center gap-1.5 truncate pl-[34px] text-xs text-fg-3">
        <HealthDot health={server.health} label={t(`health.${server.health}`)} />
        {offline && server.offlineSince ? (
          <span className="truncate font-sans">
            {t('schematic.server.offlineSince', { time: formatClock(server.offlineSince, locale) })}
          </span>
        ) : allDisabled && resources.length > 0 ? (
          <>
            <span className="truncate">{server.host}</span>
            <span aria-hidden>·</span>
            <span className="font-sans">{t('schematic.server.disabled')}</span>
          </>
        ) : (
          <>
            <span className="truncate">{server.host}</span>
            {server.latencyMs !== undefined && (
              <>
                <span aria-hidden>·</span>
                <span className="shrink-0">{formatLatency(server.latencyMs, locale)}</span>
              </>
            )}
          </>
        )}
        {/* Low or critical space only (SDD §10.9): calm by default. */}
        <span className="ml-auto flex shrink-0 items-center pr-1 font-sans">
          <SpaceBadge serverId={server.id} />
        </span>
      </div>
      {(
        <div className="mt-1 flex items-center justify-between gap-2 pl-[34px]">
          <div className="flex min-w-0 items-center gap-1">
            {/* Docker is not a backup resource: it shows as the container badge instead of a chip. */}
            <AccessChips accesses={server.accesses.filter((a) => a !== 'docker')} />
            {server.accesses.includes('docker') && <ContainerBadge serverId={server.id} />}
          </div>
          {mode === 'collapsed' && (
            <span className="flex shrink-0 items-center gap-1.5 text-xs whitespace-nowrap text-fg-2">
              <StateIcon state={aggregate} size={12} />
              {t('schematic.server.resources', { count: resources.length })}
            </span>
          )}
        </div>
      )}
    </div>
  );

  const label = t('schematic.server.aria', {
    name: server.name,
    host: server.host,
    health: t(`health.${server.health}`),
    state: t(`lineState.${aggregate}`),
  });

  const card = (
    <NodeCard
      width={size.width}
      height={size.height}
      tones={tones}
      state={merged ? merged.lineState : aggregate}
      edgeStrength={mode === 'branch' ? 'none' : calm ? 'subtle' : 'strong'}
      halo={mode !== 'branch' && (aggregate === 'copying' || aggregate === 'restoring')}
      lit={lit}
      opacity={allDisabled ? 0.5 : 1}
      desaturate={offline}
      shakeKey={mode === 'branch' ? null : shakeKey}
      closing={data.closing}
      label={label}
    >
      {low ? (
        <LowDetail title={merged ? `${server.name} · ${merged.title}` : server.name} state={aggregate} identity={server.identity} />
      ) : merged ? (
        <div className="flex h-full">
          <div className="w-[216px] shrink-0 border-r border-border-1">{header}</div>
          <ResourceBody resource={merged} className="min-w-0 flex-1 pl-4" />
        </div>
      ) : (
        header
      )}
    </NodeCard>
  );

  return (
    <>
      {merged ? <ResourceTooltip resource={merged}>{card}</ResourceTooltip> : card}
      {/* A finished restore: the server celebrates (SDD §14.9). */}
      <ServerRestoreWave serverId={server.id} tones={tones} />
    </>
  );
}

export const ServerNode = memo(ServerNodeImpl);
